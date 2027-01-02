//! One authenticated connection per project, owned entirely by a background worker.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use plintel_acp::{AcpEvent, PermissionAnswer, SessionId, SessionSummary};
use plintel_agents::AgentKind;
use plintel_client::{
  Client, ClientError, EventReceiver, SavedHost, SavedHosts, SessionCursor, project_error_message,
};
use plintel_core::protocol::{
  AgentInfo, AgentKind as WireKind, ErrorCode, ExitReason, PendingPermission, RequestPayload,
  ResponsePayload, ServerFrame, SessionInfo, SessionState,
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

pub(super) enum HostEndpoint {
  Saved(SavedHost),
  #[cfg(unix)]
  Local(super::local_host::LocalHost),
}

impl HostEndpoint {
  pub(super) fn saved(id: &str) -> Result<Self, &'static str> {
    SavedHosts::load()
      .map_err(|_| "Couldn't read saved hosts.")?
      .hosts()
      .iter()
      .find(|host| host.id() == id)
      .cloned()
      .map(Self::Saved)
      .ok_or("This host is no longer saved.")
  }

  fn connect(&self) -> Result<Client, ClientError> {
    match self {
      Self::Saved(host) => Client::connect_named(
        host.address().clone(),
        host.token().clone(),
        Duration::from_secs(15),
        "plintel-desktop",
      ),
      #[cfg(unix)]
      Self::Local(host) => host.connect(),
    }
  }

  fn name(&self) -> &str {
    match self {
      Self::Saved(host) => host.name(),
      #[cfg(unix)]
      Self::Local(_) => "this computer",
    }
  }

  // A local pick is explicit. Only saved hosts may substitute another agent.
  fn accepts(&self, agent: WireKind, preferred: Option<AgentKind>) -> bool {
    matches!(self, Self::Saved(_)) || Some(agent_kind(agent)) == preferred
  }
}

// The host may return verbatim Windows paths even when the desktop runs on Unix.
fn project_key(path: &str) -> &str {
  path.strip_prefix(r"\\?\").unwrap_or(path)
}

fn live_session(
  sessions: Vec<SessionInfo>,
  project: &str,
  preferred: Option<AgentKind>,
) -> Option<SessionInfo> {
  let project = project_key(project);
  sessions
    .into_iter()
    .filter(|s| s.status != SessionState::Exited && project_key(&s.project) == project)
    .max_by_key(|s| (Some(agent_kind(s.agent)) == preferred, s.last_seq))
}

fn active_sessions(client: &Client) -> Result<Vec<SessionInfo>, ClientError> {
  match client.request(RequestPayload::SessionsActive)? {
    ResponsePayload::SessionsActive { sessions } => Ok(sessions),
    _ => Err(ClientError::InvalidFrame),
  }
}

fn start_or_load(
  client: &Client,
  project: String,
  agent: WireKind,
  target: Option<&SessionId>,
) -> Result<SessionInfo, ClientError> {
  let request = match target {
    Some(id) => RequestPayload::SessionLoad {
      project,
      agent,
      session_id: id.to_string(),
    },
    None => RequestPayload::SessionStart { project, agent },
  };
  match client.request(request)? {
    ResponsePayload::SessionStarted { session } => Ok(session),
    _ => Err(ClientError::InvalidFrame),
  }
}

// Bind commands to the active host ID only when the worker executes them.
enum Command {
  Prompt(String),
  Cancel,
  Respond {
    request_id: u64,
    option: Option<String>,
  },
  Stop,
  List,
  Switch(Option<SessionId>),
}

/// The view owns the sole command sender. Dropping it interrupts reconnect backoff.
pub struct RemoteSession {
  agent: AgentKind,
  commands: mpsc::Sender<Command>,
  reconnecting: Arc<AtomicBool>,
  generation: Arc<AtomicUsize>,
}

impl RemoteSession {
  pub(super) fn start(
    host: HostEndpoint,
    project: String,
    preferred: Option<AgentKind>,
    reattach: bool,
  ) -> Result<(Self, EventStream), String> {
    let client = host.connect().map_err(session_error)?;
    let ResponsePayload::AgentsList { mut agents } = client
      .request(RequestPayload::AgentsList)
      .map_err(session_error)?
    else {
      return Err("Expected an agent list from the host.".into());
    };
    let live = if reattach {
      let mut sessions = active_sessions(&client).map_err(session_error)?;
      sessions.retain(|session| host.accepts(session.agent, preferred));
      live_session(sessions, &project, preferred)
    } else {
      None
    };
    let fresh = live.is_none();
    let session = match live {
      Some(session) => session,
      None => {
        agents.retain(|agent| host.accepts(agent.kind, preferred));
        let agent = choose_agent(&agents, preferred)
          .ok_or_else(|| format!("No available agent on {}.", host.name()))?;
        start_or_load(&client, project.clone(), agent, None).map_err(session_error)?
      }
    };
    let agent = session.agent;
    let active = ActiveSession::new(session, fresh, None);
    let connection = Connection::subscribe(client, &active.id, None).map_err(session_error)?;
    let (events, stream) = unbounded();
    let (commands, requests) = mpsc::channel();
    let reconnecting = Arc::new(AtomicBool::new(false));
    let generation = Arc::new(AtomicUsize::new(0));
    let worker = Worker {
      active,
      project,
      agent,
      host,
      requests,
      events,
      generation: 0,
      reconnecting: Arc::clone(&reconnecting),
    };
    thread::Builder::new()
      .name("plintel-remote-session".into())
      .spawn(move || worker.run(connection))
      .map_err(|_| "Couldn't start the remote session worker.")?;
    let session = Self {
      agent: agent_kind(agent),
      commands,
      reconnecting,
      generation: Arc::clone(&generation),
    };
    // Host ID filtering cannot retract events already buffered for the UI.
    let stream = stream.filter_map(move |(source, event)| {
      futures::future::ready((source == generation.load(Ordering::Acquire)).then_some(event))
    });
    Ok((session, stream.boxed()))
  }

  pub fn agent(&self) -> AgentKind {
    self.agent
  }

  fn send(&self, command: Command) -> Result<(), String> {
    if self.reconnecting.load(Ordering::Acquire) {
      return Err("Reconnecting to the host.".into());
    }
    let switching = matches!(command, Command::Switch(_));
    if switching {
      self.generation.fetch_add(1, Ordering::AcqRel);
    }
    self.commands.send(command).map_err(|_| {
      // Preserve a queued exit reason if the session closed before the click.
      if switching {
        self.generation.fetch_sub(1, Ordering::AcqRel);
      }
      "The remote session is closed.".into()
    })
  }

  pub(super) fn prompt(&self, text: String) -> Result<(), String> {
    self.send(Command::Prompt(text))
  }

  pub(super) fn cancel(&self) -> Result<(), String> {
    self.send(Command::Cancel)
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
    self.send(Command::Respond { request_id, option })
  }

  pub fn stop(&self) -> Result<(), String> {
    self.send(Command::Stop)
  }

  pub(super) fn list_sessions(&self) -> Result<(), String> {
    self.send(Command::List)
  }

  pub(super) fn switch_session(&self, target: Option<SessionId>) -> Result<(), String> {
    self.send(Command::Switch(target))
  }
}

struct Connection {
  client: Client,
  receiver: EventReceiver,
  pending: Vec<PendingPermission>,
}

impl Connection {
  fn subscribe(client: Client, id: &str, after: Option<u64>) -> Result<Self, ClientError> {
    let receiver = client.events().ok_or(ClientError::Disconnected)?;
    let mut connection = Self {
      client,
      receiver,
      pending: Vec::new(),
    };
    connection.subscribe_to(id, after)?;
    Ok(connection)
  }

  fn subscribe_to(&mut self, id: &str, after: Option<u64>) -> Result<(), ClientError> {
    let ResponsePayload::SessionSubscribed {
      host_session_id,
      pending_permissions,
      ..
    } = self.client.subscribe(id, after)?
    else {
      return Err(ClientError::InvalidFrame);
    };
    if host_session_id != id {
      return Err(ClientError::InvalidFrame);
    }
    self.pending = pending_permissions;
    Ok(())
  }

  fn unsubscribe(&self, id: &str) -> Result<(), ClientError> {
    self.client.request(RequestPayload::SessionUnsubscribe {
      host_session_id: id.into(),
    })?;
    Ok(())
  }
}

struct ActiveSession {
  id: String,
  cursor: SessionCursor,
  unused: bool,
  snapshot: SessionState,
  snapshot_seq: u64,
  loading: Option<SessionId>,
}

impl ActiveSession {
  fn new(session: SessionInfo, fresh: bool, loading: Option<SessionId>) -> Self {
    Self {
      id: session.host_session_id,
      cursor: SessionCursor::default(),
      unused: fresh,
      snapshot: session.status,
      snapshot_seq: session.last_seq,
      loading,
    }
  }
}

/// One owner swaps the command client and event receiver together. The client's
/// transport thread continues to buffer wire events while a command is in flight.
struct Worker {
  active: ActiveSession,
  host: HostEndpoint,
  project: String,
  agent: WireKind,
  requests: mpsc::Receiver<Command>,
  events: UnboundedSender<(usize, BackendEvent)>,
  generation: usize,
  reconnecting: Arc<AtomicBool>,
}

enum PumpExit {
  Finished,
  Disconnected,
}

impl Worker {
  fn emit(&self, event: BackendEvent) -> bool {
    self.events.unbounded_send((self.generation, event)).is_ok()
  }

  fn run(mut self, mut connection: Connection) {
    while let PumpExit::Disconnected = self.pump(&mut connection) {
      self.reconnecting.store(true, Ordering::Release);
      drop(connection);
      if !self.emit(BackendEvent::Reconnecting) {
        return;
      }
      let Some(next) = self.reconnect() else { return };
      connection = next;
      self.reconnecting.store(false, Ordering::Release);
      if !self.emit(BackendEvent::Reconnected) {
        return;
      }
      // Only re-enable interrupted decisions that are still pending on the host.
      for request in &connection.pending {
        self.emit(BackendEvent::PermissionStillPending {
          request_id: request.request_id,
        });
      }
    }
  }

  fn pump(&mut self, connection: &mut Connection) -> PumpExit {
    loop {
      match self.requests.try_recv() {
        Ok(command) => {
          if let Some(exit) = self.command(connection, command) {
            return exit;
          }
        }
        Err(mpsc::TryRecvError::Disconnected) => {
          // Back and restart detach only, after any queued explicit stop.
          let _ = connection.unsubscribe(&self.active.id);
          return PumpExit::Finished;
        }
        Err(mpsc::TryRecvError::Empty) => {}
      }
      let frame = match connection.receiver.recv_timeout(Duration::from_millis(20)) {
        Ok(frame) => frame,
        Err(ClientError::Timeout) => continue,
        Err(_) => return PumpExit::Disconnected,
      };
      if let Some(exit) = self.receive(frame, &mut connection.pending) {
        return exit;
      }
    }
  }

  fn receive(
    &mut self,
    frame: ServerFrame,
    pending: &mut Vec<PendingPermission>,
  ) -> Option<PumpExit> {
    let ServerFrame::Event {
      host_session_id: Some(id),
      seq,
      ..
    } = &frame
    else {
      return None;
    };
    if id != &self.active.id {
      return None;
    }
    let seq = *seq;
    // A full subscription (after_seq: None) has no gap marker if the host
    // already evicted the beginning. Accept the retained suffix exactly once.
    if seq > 1 && self.active.cursor.after_seq(id).is_none() {
      self.active.cursor.reset(id, seq - 1);
      self.emit(BackendEvent::ReplayGap {
        pending_permissions: std::mem::take(pending),
      });
      self.emit(BackendEvent::ReplayState(self.active.snapshot));
    }
    let event = match events::convert(frame, &self.active.id, &mut self.active.cursor, pending) {
      Ok(event) => event?,
      Err(events::MissingHistory) => return Some(PumpExit::Disconnected),
    };
    match &event {
      BackendEvent::Acp(AcpEvent::SessionLoaded { .. }) => self.active.loading = None,
      BackendEvent::Acp(AcpEvent::SessionStarted { .. } | AcpEvent::UserMessageChunk(_)) => {
        self.active.unused = false;
      }
      _ => {}
    }
    let exited = matches!(event, BackendEvent::RemoteExited(_));
    if !self.emit(event) || exited {
      return Some(PumpExit::Finished);
    }
    if seq == self.active.snapshot_seq {
      // A live session originally started by a prompt has no SessionLoaded frame.
      if let Some(session_id) = self.active.loading.take() {
        self.emit(BackendEvent::Acp(AcpEvent::SessionLoaded { session_id }));
      }
      if self.active.snapshot == SessionState::Running {
        self.emit(BackendEvent::ReplayState(SessionState::Running));
      }
    }
    None
  }

  fn list(&self, client: &Client) {
    let result = client.request(RequestPayload::SessionListSaved {
      project: self.project.clone(),
      agent: self.agent,
    });
    let event = match result {
      Ok(ResponsePayload::SavedSessions { sessions }) => AcpEvent::SessionsListed(
        sessions
          .into_iter()
          .map(|s| SessionSummary {
            id: s.session_id.into(),
            title: s.title,
            updated_at: s.updated_at,
          })
          .collect(),
      ),
      _ => AcpEvent::SessionListFailed,
    };
    self.emit(BackendEvent::Acp(event));
  }

  fn leave(&self, connection: &Connection) -> Result<(), ClientError> {
    let id = &self.active.id;
    connection.unsubscribe(id)?;
    // Another desktop can prompt a session we started. The host assigns an
    // ACP ID on first prompt, so an existing load target is also protected.
    if self.active.unused
      && active_sessions(&connection.client)?.iter().any(|s| {
        s.host_session_id == *id
          && s.session_id.is_none()
          && matches!(s.status, SessionState::Starting | SessionState::Ready)
      })
    {
      connection.client.request(RequestPayload::SessionStop {
        host_session_id: id.clone(),
      })?;
    }
    Ok(())
  }

  fn switch(&mut self, connection: &mut Connection, target: Option<SessionId>) -> Option<PumpExit> {
    let result = self.leave(connection).and_then(|()| {
      start_or_load(
        &connection.client,
        self.project.clone(),
        self.agent,
        target.as_ref(),
      )
    });
    let session = match result {
      Ok(session) => session,
      Err(error) => {
        if target.is_some() {
          self.emit(BackendEvent::RemoteExited(ExitReason::LoadFailed));
        } else {
          self.error(session_error(error));
          self.emit(BackendEvent::Acp(AcpEvent::Exited));
        }
        return Some(PumpExit::Finished);
      }
    };
    // Unsubscribe has been acknowledged. Discard queued frames even if the
    // host reused the very same ID for the new subscription.
    while connection.receiver.recv_timeout(Duration::ZERO).is_ok() {}
    let fresh = target.is_none();
    self.active = ActiveSession::new(session, fresh, target);
    if fresh {
      self.emit(BackendEvent::Acp(AcpEvent::SessionCleared));
    }
    match connection.subscribe_to(&self.active.id, None) {
      Ok(()) => None,
      Err(ClientError::Disconnected | ClientError::Timeout) => Some(PumpExit::Disconnected),
      Err(error) => {
        self.error(session_error(error));
        self.emit(BackendEvent::SessionEndedOnHost);
        Some(PumpExit::Finished)
      }
    }
  }

  fn command(&mut self, connection: &mut Connection, command: Command) -> Option<PumpExit> {
    let host_session_id = self.active.id.clone();
    let request = match command {
      Command::Prompt(text) => {
        self.active.unused = false;
        RequestPayload::SessionPrompt {
          host_session_id,
          text,
        }
      }
      Command::Cancel => RequestPayload::SessionCancel { host_session_id },
      Command::Stop => RequestPayload::SessionStop { host_session_id },
      Command::Respond { request_id, option } => RequestPayload::SessionRespondPermission {
        host_session_id,
        request_id,
        option,
      },
      Command::Switch(target) => {
        self.generation = self.generation.wrapping_add(1);
        return self.switch(connection, target);
      }
      Command::List => {
        self.list(&connection.client);
        return None;
      }
    };
    self.send_request(&connection.client, request)
  }

  fn send_request(&self, client: &Client, request: RequestPayload) -> Option<PumpExit> {
    let permission = match &request {
      RequestPayload::SessionRespondPermission { request_id, .. } => Some(*request_id),
      _ => None,
    };
    let prompt = matches!(request, RequestPayload::SessionPrompt { .. });
    let error = match client.request(request) {
      Ok(ResponsePayload::SessionAccepted { host_session_id })
        if host_session_id == self.active.id =>
      {
        return None;
      }
      Ok(_) => ClientError::InvalidFrame,
      Err(ClientError::Host {
        code: ErrorCode::SessionClosed | ErrorCode::NotFound,
        ..
      }) => {
        self.emit(BackendEvent::SessionEndedOnHost);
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
      self.emit(BackendEvent::PermissionConflict { request_id });
    } else {
      self.error(session_error(error));
    }
    None
  }

  fn error(&self, message: &str) {
    self.emit(BackendEvent::Acp(AcpEvent::Error(message.into())));
  }

  fn reconnect(&mut self) -> Option<Connection> {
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
          Ok(Command::Prompt(_)) => self.error("Couldn't send the message while disconnected."),
          Ok(Command::List) => {
            self.emit(BackendEvent::Acp(AcpEvent::SessionListFailed));
          }
          Ok(Command::Switch(_)) => {
            self.generation = self.generation.wrapping_add(1);
            self.error("Couldn't switch sessions while disconnected.");
            self.emit(BackendEvent::Acp(AcpEvent::Exited));
            return None;
          }
          Ok(_) => {}
        }
      }
      let result = self.host.connect().and_then(|client| {
        Connection::subscribe(
          client,
          &self.active.id,
          self.active.cursor.after_seq(&self.active.id),
        )
      });
      match result {
        Ok(connection) => return Some(connection),
        Err(ClientError::Host {
          code: ErrorCode::NotFound | ErrorCode::SessionClosed,
          ..
        }) => {
          self.emit(BackendEvent::SessionEndedOnHost);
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
          self.emit(BackendEvent::Acp(AcpEvent::Exited));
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

  fn session(
    id: &str,
    project: &str,
    agent: WireKind,
    status: SessionState,
    last_seq: u64,
  ) -> SessionInfo {
    SessionInfo {
      host_session_id: id.into(),
      project: project.into(),
      agent,
      status,
      last_seq,
      subscribers: 0,
      session_id: None,
      pending_permissions: 0,
    }
  }

  #[test]
  fn reattach_ignores_windows_verbatim_prefix_on_either_path() {
    let plain = r"C:\projects\demo";
    let verbatim = r"\\?\C:\projects\demo";
    for (host, requested) in [(verbatim, plain), (plain, verbatim)] {
      let live = session("live", host, WireKind::Codex, SessionState::Ready, 1);
      assert!(live_session(vec![live], requested, None).is_some());
    }
  }

  #[test]
  fn reattach_prefers_agent_then_sequence_then_last_matching_live_session() {
    let sessions = vec![
      session("other", "/other", WireKind::Codex, SessionState::Ready, 100),
      session("ended", "/p", WireKind::Codex, SessionState::Exited, 90),
      session("preferred", "/p", WireKind::Codex, SessionState::Running, 2),
      session("older", "/p", WireKind::OpenCode, SessionState::Ready, 6),
      session("latest", "/p", WireKind::OpenCode, SessionState::Ready, 6),
      session("short", "/p", WireKind::OpenCode, SessionState::Starting, 1),
    ];
    for (preferred, expected) in [
      (Some(AgentKind::Codex), "preferred"),
      (Some(AgentKind::ClaudeCode), "latest"),
      (None, "latest"),
    ] {
      assert_eq!(
        live_session(sessions.clone(), "/p", preferred)
          .unwrap()
          .host_session_id,
        expected
      );
    }
    assert!(live_session(sessions[..2].to_vec(), "/p", None).is_none());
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
