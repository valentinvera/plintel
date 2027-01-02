//! One authenticated connection per project, owned entirely by background workers.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use futures::channel::mpsc::{UnboundedSender, unbounded};
use plintel_acp::{AcpEvent, EventStream, PermissionAnswer};
use plintel_agents::AgentKind;
use plintel_client::{Client, ClientError, EventReceiver, SavedHosts, project_error_message};
use plintel_core::protocol::{
  AgentInfo, AgentKind as WireKind, ErrorCode, RequestPayload, ResponsePayload, ServerFrame,
};

use super::events;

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

/// The view owns only this sender. The blocking Client never reaches the UI thread.
pub struct RemoteSession {
  id: String,
  agent: AgentKind,
  commands: mpsc::Sender<RequestPayload>,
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
    let client = Client::connect_named(
      host.address().clone(),
      host.token().clone(),
      Duration::from_secs(15),
      "plintel-desktop",
    )
    .map_err(session_error)?;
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
    if !matches!(client.subscribe(&id, None).map_err(session_error)?,
      ResponsePayload::SessionSubscribed { host_session_id, .. } if host_session_id == id)
    {
      return Err("Couldn't subscribe to the remote session.".into());
    }

    let receiver = client.events().ok_or("Couldn't read remote events.")?;
    let (events, stream) = unbounded();
    let (commands, requests) = mpsc::channel();
    let session_id = id.clone();
    let output = events.clone();
    thread::Builder::new()
      .name("plintel-session-events".into())
      .spawn(move || pump_events(receiver, &session_id, output))
      .map_err(|_| "Couldn't start the remote event reader.")?;
    let session_id = id.clone();
    thread::Builder::new()
      .name("plintel-session-commands".into())
      .spawn(move || run_commands(client, session_id, requests, events))
      .map_err(|_| "Couldn't start the remote command worker.")?;
    Ok((
      Self {
        id,
        agent: agent_kind(session.agent),
        commands,
      },
      stream,
    ))
  }

  pub fn agent(&self) -> AgentKind {
    self.agent
  }

  fn send(&self, request: RequestPayload) -> Result<(), String> {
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

fn run_commands(
  client: Client,
  id: String,
  requests: mpsc::Receiver<RequestPayload>,
  events: UnboundedSender<AcpEvent>,
) {
  for request in requests {
    let error = match client.request(request) {
      Ok(ResponsePayload::SessionAccepted { host_session_id }) if host_session_id == id => continue,
      Ok(_) => ClientError::InvalidFrame,
      // The pump drains buffered events before reporting a disconnect.
      Err(ClientError::Disconnected) => return,
      Err(error) => error,
    };
    let closed = matches!(
      error,
      ClientError::Host {
        code: ErrorCode::SessionClosed | ErrorCode::NotFound,
        ..
      }
    );
    let message = if closed {
      "The remote session is closed."
    } else {
      session_error(error)
    };
    let _ = events.unbounded_send(AcpEvent::Error(message.into()));
    if closed {
      let _ = events.unbounded_send(AcpEvent::Exited);
      break;
    }
  }

  // The last sender was dropped (Back, restart or a stale startup). Drain queued
  // commands first, including an explicit stop, but never stop just to detach.
  let _ = client.request(RequestPayload::SessionUnsubscribe {
    host_session_id: id,
  });
  events.close_channel();
  client.close();
}

fn pump_events(receiver: EventReceiver, id: &str, events: UnboundedSender<AcpEvent>) {
  while let Ok(frame) = receiver.recv() {
    let ServerFrame::Event {
      host_session_id: Some(session),
      payload,
      ..
    } = frame
    else {
      continue;
    };
    if session != id {
      continue;
    }
    let Some(event) = events::convert(payload) else {
      continue;
    };
    let exited = matches!(event, AcpEvent::Exited);
    if events.unbounded_send(event).is_err() || exited {
      events.close_channel();
      return;
    }
  }
  let _ = events.unbounded_send(AcpEvent::Error("Lost connection to the host.".into()));
  let _ = events.unbounded_send(AcpEvent::Exited);
  events.close_channel();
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
