//! ACP v1 sessions over a single child process's stdin and stdout.
//!
//! Start the client off the UI thread, then consume [`EventStream`] asynchronously.
//! Commands only enqueue work. The stream ends after [`AcpEvent::Exited`].

mod permissions;
mod worker;

use std::{fmt, io, path::PathBuf, sync, thread};

pub use agent_client_protocol::v1::schema::{
  AuthMethod, PermissionOption, PermissionOptionId, PermissionOptionKind, SessionId, StopReason,
  ToolCallId, ToolCallStatus, ToolKind,
};
use futures::channel::mpsc;

/// The program and arguments are passed directly to the OS, without a shell.
pub struct AcpConfig {
  pub program: PathBuf,
  pub args: Vec<String>,
  /// Extra environment variables set on the agent process, on top of the
  /// inherited environment. Values are never logged.
  pub env: Vec<(String, String)>,
  /// Absolute workspace directory for session requests.
  pub cwd: PathBuf,
}

/// Select an option supplied by this request, or decline to make a selection.
#[derive(Debug, PartialEq, Eq)]
pub enum PermissionAnswer {
  Selected(PermissionOptionId),
  Cancelled,
}

/// Full file contents proposed by a permission request.
#[derive(Debug, PartialEq, Eq)]
pub struct FileDiff {
  pub path: PathBuf,
  /// Absent for a new file, even when the new file is empty.
  pub old_text: Option<String>,
  pub new_text: String,
}

/// Metadata from the agent's first page of project sessions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
  pub id: SessionId,
  pub title: Option<String>,
  pub updated_at: Option<String>,
}

/// The ordered events for the lifetime of a single client.
pub type EventStream = mpsc::UnboundedReceiver<AcpEvent>;

/// Updates from one agent. Content and permission details may be sensitive.
#[derive(Debug, PartialEq, Eq)]
pub enum AcpEvent {
  /// The agent is ready to accept prompts or load a saved session.
  Initialized {
    agent_name: Option<String>,
    agent_version: Option<String>,
    auth_methods: Vec<AuthMethod>,
    can_load_sessions: bool,
    can_list_sessions: bool,
  },
  /// The first prompt created a session and its turn is still running.
  SessionStarted {
    session_id: SessionId,
  },
  /// The client cleared the current session without creating another.
  SessionCleared,
  SessionsListed(Vec<SessionSummary>),
  /// All replay updates precede this event.
  SessionLoaded {
    session_id: SessionId,
  },
  UserMessageChunk(String),
  AgentMessageChunk(String),
  AgentThoughtChunk(String),
  ToolCall {
    id: ToolCallId,
    title: String,
    kind: ToolKind,
    status: ToolCallStatus,
    locations: Vec<PathBuf>,
    command: Option<String>,
    diffs: Vec<FileDiff>,
  },
  ToolCallUpdate {
    id: ToolCallId,
    title: Option<String>,
    kind: Option<ToolKind>,
    status: Option<ToolCallStatus>,
    locations: Option<Vec<PathBuf>>,
    command: Option<String>,
    diffs: Option<Vec<FileDiff>>,
  },
  PermissionRequested {
    request_id: u64,
    tool_call_id: ToolCallId,
    title: String,
    options: Vec<PermissionOption>,
    diffs: Vec<FileDiff>,
  },
  /// All earlier permission requests have been cancelled by the worker.
  PermissionsCancelled,
  /// The following Error or AuthRequired ends the current turn.
  TurnFailed,
  /// The following Error or AuthRequired ends the current load attempt.
  LoadFailed,
  TurnEnded {
    stop_reason: StopReason,
  },
  AuthRequired {
    message: String,
  },
  /// A background refresh failed without interrupting the active session.
  SessionListFailed,
  Error(String),
  Exited,
}

/// Launch and command delivery failures. Protocol errors arrive on the event stream.
#[derive(Debug)]
pub enum AcpError {
  RelativeCwd,
  Worker(io::Error),
  LaunchFailed,
  Closed,
}

impl fmt::Display for AcpError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::RelativeCwd => f.write_str("ACP requires an absolute working directory"),
      Self::Worker(error) => write!(f, "could not start ACP worker ({error})"),
      Self::LaunchFailed => f.write_str("could not launch ACP agent"),
      Self::Closed => f.write_str("ACP client is closed"),
    }
  }
}

impl std::error::Error for AcpError {
  fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
    match self {
      Self::Worker(error) => Some(error),
      _ => None,
    }
  }
}

enum Command {
  ListSessions,
  LoadSession(SessionId),
  NewSession,
  Prompt(String),
  Cancel,
  Respond(u64, PermissionAnswer),
}

/// The sole command sender. Dropping it closes the queue and triggers shutdown.
pub struct AcpClient {
  commands: mpsc::UnboundedSender<Command>,
}

impl AcpClient {
  /// Waits for process launch. Initialization and session creation run on the worker.
  pub fn start(config: AcpConfig) -> Result<(Self, EventStream), AcpError> {
    if !config.cwd.is_absolute() {
      return Err(AcpError::RelativeCwd);
    }

    let (commands, receiver) = mpsc::unbounded();
    let (events, stream) = mpsc::unbounded();
    let (started, launch) = sync::mpsc::channel();
    thread::Builder::new()
      .name("plintel-acp".into())
      .spawn(move || futures::executor::block_on(worker::run(config, receiver, events, started)))
      .map_err(AcpError::Worker)?;
    launch.recv().map_err(|_| AcpError::LaunchFailed)?;
    Ok((Self { commands }, stream))
  }

  /// Refresh the first page for the configured directory when supported.
  pub fn list_sessions(&self) -> Result<(), AcpError> {
    self.send(Command::ListSessions)
  }

  /// Replay a saved session and direct subsequent prompts to it.
  pub fn load_session(&self, session_id: SessionId) -> Result<(), AcpError> {
    self.send(Command::LoadSession(session_id))
  }

  /// Clear the current session. The next prompt creates a fresh one.
  pub fn new_session(&self) -> Result<(), AcpError> {
    self.send(Command::NewSession)
  }

  /// Enqueue a text prompt, even during initialization or replay. A second prompt
  /// before the turn finishes produces an [`AcpEvent::Error`].
  pub fn prompt(&self, text: impl Into<String>) -> Result<(), AcpError> {
    self.send(Command::Prompt(text.into()))
  }

  /// Cancel the current turn and all outstanding permission requests.
  pub fn cancel(&self) -> Result<(), AcpError> {
    self.send(Command::Cancel)
  }

  /// Answer a request using the local ID from [`AcpEvent::PermissionRequested`].
  /// An unrecognized option cancels the request. Late answers are ignored.
  pub fn respond_permission(
    &self,
    request_id: u64,
    answer: PermissionAnswer,
  ) -> Result<(), AcpError> {
    self.send(Command::Respond(request_id, answer))
  }

  /// Close the command queue without blocking. Await [`AcpEvent::Exited`] for completion.
  pub fn shutdown(&self) {
    self.commands.close_channel();
  }

  fn send(&self, command: Command) -> Result<(), AcpError> {
    self
      .commands
      .unbounded_send(command)
      .map_err(|_| AcpError::Closed)
  }
}
