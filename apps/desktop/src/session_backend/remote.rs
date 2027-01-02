//! One authenticated connection per project, owned entirely by a background worker.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use plintel_acp::{AcpEvent, PermissionAnswer};
use plintel_agents::AgentKind;
use plintel_client::{
  Client, ClientError, EventReceiver, SavedHost, SavedHosts, SessionCursor, project_error_message,
};
use plintel_core::protocol::{
  AgentInfo, AgentKind as WireKind, ErrorCode, PendingPermission, RequestPayload, ResponsePayload,
};

use super::{BackendEvent, EventStream, events};

fn agent_kind(kind: WireKind) -> AgentKind {
  match kind {
    WireKind::Codex => AgentKind::Codex,
    WireKind::OpenCode => AgentKind::OpenCode,
    WireKind::ClaudeCode => AgentKind::ClaudeCode,
  }
}

fn choose_agent(agents: &[AgentInfo], preferred: Option<AgentKind>) -> Option<WireKind> {
  let mut available = agents.iter().filter(|agent| agent.launchable);
  let preferred = preferred.and_then(|kind| {
    available
      .clone()
      .find(|agent| agent_kind(agent.kind) == kind)
  });
  preferred
    .or_else(|| available.next())
    .map(|agent| agent.kind)
}

// Host-provided diagnostics can contain private data. Use only known codes.
fn session_error(error: ClientError) -> &'static str {
  match error {
    ClientError::Host { code, .. } => match code {
      ErrorCode::AgentUnavailable => "The selected agent is unavailable on this host.",
      ErrorCode::SessionClosed => "The remote session is closed.",
      ErrorCode::Conflict => "The host can't accept this request right now.",
      ErrorCode::Unauthenticated => "Invalid pairing token.",
      ErrorCode::UnsupportedProtocolVersion => "This host uses an incompatible Plintel version.",
      ErrorCode::Timeout => "The host request timed out.",
      ErrorCode::Internal | ErrorCode::InvalidRequest | ErrorCode::Unsupported => {
        "The host couldn't complete the session request."
      }
      _ => project_error_message(&error),
    },
    ClientError::RequestTooLarge => "The message exceeds the host's 256 KiB limit.",
    ClientError::InvalidFrame => "Unexpected response from host.",
    ClientError::Disconnected => "Lost connection to the host.",
    _ => project_error_message(&error),
  }
}

fn connect(host: &SavedHost) -> Result<Client, ClientError> {
  Client::connect_named(
    host.address().clone(),
    host.token().clone(),
    Duration::from_secs(15),
    "plintel-desktop",
  )
}

/// The view owns the sole command sender. Dropping it interrupts reconnect backoff.
pub struct RemoteSession {
  id: String,
  agent: AgentKind,
  commands: mpsc::Sender<RequestPayload>,
  reconnecting: Arc<AtomicBool>,
}

impl RemoteSession {
  pub(super) fn start(
    host_id: &str,
    project: String,
    preferred: Option<AgentKind>,
  ) -> Result<(Self, EventStream), String> {
    let hosts = SavedHosts::load().map_err(|_| "Couldn't read saved hosts.")?;
    let host = hosts
      .hosts()
      .iter()
      .find(|host| host.id() == host_id)
      .ok_or("This host is no longer saved.")?;
    let client = connect(host).map_err(session_error)?;
    let ResponsePayload::AgentsList { agents } = client
      .request(RequestPayload::AgentsList)
      .map_err(session_error)?
    else {
      return Err("Expected an agent list from the host.".into());
    };
    let agent = choose_agent(&agents, preferred)
      .ok_or_else(|| format!("No available agent on {}.", host.name()))?;
    let ResponsePayload::SessionStarted { session } = client
      .request(RequestPayload::SessionStart { project, agent })
      .map_err(session_error)?
    else {
      return Err("Expected a new session from the host.".into());
    };
    let id = session.host_session_id;
    let mut cursor = SessionCursor::default();
    // An explicit zero asks the host to signal even a gap before the first event.
    cursor.reset(&id, 0);
    let connection = Connection::subscribe(client, &id, &cursor).map_err(session_error)?;
    let (events, stream) = unbounded();
    let (commands, requests) = mpsc::channel();
    let reconnecting = Arc::new(AtomicBool::new(false));
    let worker = Worker {
      id: id.clone(),
      host: host.clone(),
      cursor,
      requests,
      events,
      reconnecting: Arc::clone(&reconnecting),
    };
    thread::Builder::new()
      .name("plintel-remote-session".into())
      .spawn(move || worker.run(connection))
      .map_err(|_| "Couldn't start the remote session worker.")?;
    Ok((
      Self {
        id,
        agent: agent_kind(session.agent),
        commands,
        reconnecting,
      },
      stream.boxed(),
    ))
  }

  pub fn agent(&self) -> AgentKind {
    self.agent
  }

  fn send(&self, request: RequestPayload) -> Result<(), String> {
    if self.reconnecting.load(Ordering::Acquire) {
      return Err("Reconnecting to the host.".into());
    }
    self
      .commands
      .send(request)
      .map_err(|_| "The remote session is closed.".into())
  }

  pub(super) fn prompt(&self, text: String) -> Result<(), String> {
    self.send(RequestPayload::SessionPrompt {
      host_session_id: self.id.clone(),
      text,
    })
  }

  pub(super) fn cancel(&self) -> Result<(), String> {
    self.send(RequestPayload::SessionCancel {
      host_session_id: self.id.clone(),
    })
  }

  pub(super) fn respond_permission(
    &self,
    request_id: u64,
    answer: PermissionAnswer,
  ) -> Result<(), String> {
    let option = match answer {
      PermissionAnswer::Selected(id) => Some(id.to_string()),
      PermissionAnswer::Cancelled => None,
    };
    self.send(RequestPayload::SessionRespondPermission {
      host_session_id: self.id.clone(),
      request_id,
      option,
    })
  }

  pub fn stop(&self) -> Result<(), String> {
    self.send(RequestPayload::SessionStop {
      host_session_id: self.id.clone(),
    })
  }
}

struct Connection {
  client: Client,
  receiver: EventReceiver,
  pending: Vec<PendingPermission>,
}

impl Connection {
  fn subscribe(client: Client, id: &str, cursor: &SessionCursor) -> Result<Self, ClientError> {
    let ResponsePayload::SessionSubscribed {
      host_session_id,
      pending_permissions,
      ..
    } = client.subscribe(id, cursor.after_seq(id))?
    else {
      return Err(ClientError::InvalidFrame);
    };
    if host_session_id != id {
      return Err(ClientError::InvalidFrame);
    }
    let receiver = client.events().ok_or(ClientError::Disconnected)?;
    Ok(Self {
      client,
      receiver,
      pending: pending_permissions,
    })
  }
}

/// One owner swaps the command client and event receiver together. The client's
/// transport thread continues to buffer wire events while a command is in flight.
struct Worker {
  id: String,
  host: SavedHost,
  cursor: SessionCursor,
  requests: mpsc::Receiver<RequestPayload>,
  events: UnboundedSender<BackendEvent>,
  reconnecting: Arc<AtomicBool>,
}

enum PumpExit {
  Finished,
  Disconnected,
}

impl Worker {
  fn run(mut self, mut connection: Connection) {
    while let PumpExit::Disconnected = self.pump(&mut connection) {
      self.reconnecting.store(true, Ordering::Release);
      drop(connection);
      if self
        .events
        .unbounded_send(BackendEvent::Reconnecting)
        .is_err()
      {
        return;
      }
      let Some(next) = self.reconnect() else { return };
      connection = next;
      self.reconnecting.store(false, Ordering::Release);
      if self
        .events
        .unbounded_send(BackendEvent::Reconnected)
        .is_err()
      {
        return;
      }
      // Only re-enable interrupted decisions that are still pending on the host.
      // Other decisions remain disabled until the replayed resolution arrives.
      for request in &connection.pending {
        let _ = self
          .events
          .unbounded_send(BackendEvent::PermissionStillPending {
            request_id: request.request_id,
          });
      }
    }
  }

  fn pump(&mut self, connection: &mut Connection) -> PumpExit {
    loop {
      match self.requests.try_recv() {
        Ok(request) => {
          if let Some(exit) = self.command(&connection.client, request) {
            return exit;
          }
        }
        Err(mpsc::TryRecvError::Disconnected) => {
          // Back and restart detach only, after any queued explicit stop.
          let _ = connection
            .client
            .request(RequestPayload::SessionUnsubscribe {
              host_session_id: self.id.clone(),
            });
          return PumpExit::Finished;
        }
        Err(mpsc::TryRecvError::Empty) => {}
      }
      let frame = match connection.receiver.recv_timeout(Duration::from_millis(20)) {
        Ok(frame) => frame,
        Err(ClientError::Timeout) => continue,
        Err(_) => return PumpExit::Disconnected,
      };
      let event = match events::convert(frame, &self.id, &mut self.cursor, &mut connection.pending)
      {
        Ok(Some(event)) => event,
        Ok(None) => continue,
        Err(events::MissingHistory) => return PumpExit::Disconnected,
      };
      let exited = matches!(event, BackendEvent::Acp(AcpEvent::Exited));
      if self.events.unbounded_send(event).is_err() || exited {
        return PumpExit::Finished;
      }
    }
  }

  fn command(&self, client: &Client, request: RequestPayload) -> Option<PumpExit> {
    let permission = match &request {
      RequestPayload::SessionRespondPermission { request_id, .. } => Some(*request_id),
      _ => None,
    };
    let prompt = matches!(request, RequestPayload::SessionPrompt { .. });
    let error = match client.request(request) {
      Ok(ResponsePayload::SessionAccepted { host_session_id }) if host_session_id == self.id => {
        return None;
      }
      Ok(_) => ClientError::InvalidFrame,
      Err(ClientError::Host {
        code: ErrorCode::SessionClosed | ErrorCode::NotFound,
        ..
      }) => {
        let _ = self.events.unbounded_send(BackendEvent::SessionEndedOnHost);
        return Some(PumpExit::Finished);
      }
      // Drain buffered events, including a possible exit, before reconnecting.
      Err(ClientError::Disconnected) => {
        if prompt {
          self.error("Couldn't confirm delivery of the message.");
        }
        return None;
      }
      Err(error) => error,
    };
    if let Some(request_id) = permission
      && matches!(
        error,
        ClientError::Host {
          code: ErrorCode::Conflict,
          ..
        }
      )
    {
      let _ = self
        .events
        .unbounded_send(BackendEvent::PermissionConflict { request_id });
    } else {
      self.error(session_error(error));
    }
    None
  }

  fn error(&self, message: &str) {
    let _ = self
      .events
      .unbounded_send(BackendEvent::Acp(AcpEvent::Error(message.into())));
  }

  fn reconnect(&self) -> Option<Connection> {
    for seconds in [1, 2, 5].into_iter().chain(std::iter::repeat(10)) {
      let deadline = Instant::now() + Duration::from_secs(seconds);
      loop {
        match self
          .requests
          .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
          Err(mpsc::RecvTimeoutError::Disconnected) => return None,
          Err(mpsc::RecvTimeoutError::Timeout) => break,
          // Never replay a command that raced the disconnect.
          Ok(RequestPayload::SessionPrompt { .. }) => {
            self.error("Couldn't send the message while disconnected.")
          }
          Ok(_) => {}
        }
      }
      let result = connect(&self.host)
        .and_then(|client| Connection::subscribe(client, &self.id, &self.cursor));
      match result {
        Ok(connection) => return Some(connection),
        Err(ClientError::Host {
          code: ErrorCode::NotFound | ErrorCode::SessionClosed,
          ..
        }) => {
          let _ = self.events.unbounded_send(BackendEvent::SessionEndedOnHost);
          return None;
        }
        Err(
          error @ (ClientError::Unauthorized
          | ClientError::ProtocolMismatch
          | ClientError::Host {
            code: ErrorCode::Unauthenticated | ErrorCode::UnsupportedProtocolVersion,
            ..
          }),
        ) => {
          self.error(session_error(error));
          let _ = self
            .events
            .unbounded_send(BackendEvent::Acp(AcpEvent::Exited));
          return None;
        }
        Err(_) => continue,
      }
    }
    None
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use plintel_core::protocol::{AgentAdapter, AgentLogin};

  fn agent(kind: WireKind, launchable: bool) -> AgentInfo {
    AgentInfo {
      kind,
      name: agent_kind(kind).display_name().into(),
      installed: true,
      version: None,
      adapter: AgentAdapter::NotNeeded,
      login: AgentLogin::Unknown,
      launchable,
    }
  }

  #[test]
  fn prefers_launchable_agent_then_host_order() {
    let agents = [
      agent(WireKind::Codex, false),
      agent(WireKind::OpenCode, true),
      agent(WireKind::ClaudeCode, true),
    ];
    assert_eq!(
      choose_agent(&agents, Some(AgentKind::ClaudeCode)),
      Some(WireKind::ClaudeCode)
    );
    assert_eq!(
      choose_agent(&agents, Some(AgentKind::Codex)),
      Some(WireKind::OpenCode)
    );
    assert_eq!(choose_agent(&agents, None), Some(WireKind::OpenCode));
    assert_eq!(choose_agent(&agents[..1], Some(AgentKind::Codex)), None);
    assert_eq!(choose_agent(&[], None), None);
  }

  #[test]
  fn session_errors_use_safe_messages_without_host_diagnostics() {
    for (code, expected) in [
      (ErrorCode::AgentUnavailable, "unavailable"),
      (ErrorCode::SessionClosed, "closed"),
      (ErrorCode::Unauthenticated, "Invalid pairing"),
      (ErrorCode::UnsupportedProtocolVersion, "incompatible"),
    ] {
      let error = ClientError::Host {
        code,
        message: "sensitive detail".into(),
      };
      let message = session_error(error);
      assert!(!message.contains("sensitive detail"));
      assert!(message.contains(expected));
    }
    assert!(session_error(ClientError::Unauthorized).contains("Invalid pairing"));
    assert!(session_error(ClientError::ProtocolMismatch).contains("incompatible"));
    assert!(
      session_error(ClientError::Connect(std::io::ErrorKind::ConnectionRefused)).contains("reach")
    );
  }
}
