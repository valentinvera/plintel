//! Owned, fixed-width protocol values for the mobile boundary.
use plintel_core::protocol as wire;

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileErrorCode {
  UnsupportedProtocolVersion,
  InvalidRequest,
  Unauthenticated,
  Internal,
  NotFound,
  NotADirectory,
  AlreadyExists,
  InvalidName,
  InvalidPath,
  AgentUnavailable,
  SessionClosed,
  Conflict,
  Unsupported,
  Timeout,
}

impl From<wire::ErrorCode> for MobileErrorCode {
  fn from(value: wire::ErrorCode) -> Self {
    match value {
      wire::ErrorCode::UnsupportedProtocolVersion => Self::UnsupportedProtocolVersion,
      wire::ErrorCode::InvalidRequest => Self::InvalidRequest,
      wire::ErrorCode::Unauthenticated => Self::Unauthenticated,
      wire::ErrorCode::Internal => Self::Internal,
      wire::ErrorCode::NotFound => Self::NotFound,
      wire::ErrorCode::NotADirectory => Self::NotADirectory,
      wire::ErrorCode::AlreadyExists => Self::AlreadyExists,
      wire::ErrorCode::InvalidName => Self::InvalidName,
      wire::ErrorCode::InvalidPath => Self::InvalidPath,
      wire::ErrorCode::AgentUnavailable => Self::AgentUnavailable,
      wire::ErrorCode::SessionClosed => Self::SessionClosed,
      wire::ErrorCode::Conflict => Self::Conflict,
      wire::ErrorCode::Unsupported => Self::Unsupported,
      wire::ErrorCode::Timeout => Self::Timeout,
    }
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileAgentKind {
  Codex,
  OpenCode,
  ClaudeCode,
}

impl From<wire::AgentKind> for MobileAgentKind {
  fn from(value: wire::AgentKind) -> Self {
    match value {
      wire::AgentKind::Codex => Self::Codex,
      wire::AgentKind::OpenCode => Self::OpenCode,
      wire::AgentKind::ClaudeCode => Self::ClaudeCode,
    }
  }
}

impl From<MobileAgentKind> for wire::AgentKind {
  fn from(value: MobileAgentKind) -> Self {
    match value {
      MobileAgentKind::Codex => Self::Codex,
      MobileAgentKind::OpenCode => Self::OpenCode,
      MobileAgentKind::ClaudeCode => Self::ClaudeCode,
    }
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileAgentAdapter {
  NotNeeded,
  Missing,
  Installed,
}

impl From<wire::AgentAdapter> for MobileAgentAdapter {
  fn from(value: wire::AgentAdapter) -> Self {
    match value {
      wire::AgentAdapter::NotNeeded => Self::NotNeeded,
      wire::AgentAdapter::Missing => Self::Missing,
      wire::AgentAdapter::Installed => Self::Installed,
    }
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileAgentLogin {
  SignedIn,
  SignedOut,
  Unknown,
}

impl From<wire::AgentLogin> for MobileAgentLogin {
  fn from(value: wire::AgentLogin) -> Self {
    match value {
      wire::AgentLogin::SignedIn => Self::SignedIn,
      wire::AgentLogin::SignedOut => Self::SignedOut,
      wire::AgentLogin::Unknown => Self::Unknown,
    }
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileSessionState {
  Starting,
  Loading,
  Ready,
  Running,
  Exited,
}

impl From<wire::SessionState> for MobileSessionState {
  fn from(value: wire::SessionState) -> Self {
    match value {
      wire::SessionState::Starting => Self::Starting,
      wire::SessionState::Loading => Self::Loading,
      wire::SessionState::Ready => Self::Ready,
      wire::SessionState::Running => Self::Running,
      wire::SessionState::Exited => Self::Exited,
    }
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileExitReason {
  Stopped,
  Idle,
  Shutdown,
  AgentExited,
  LoadFailed,
}

impl From<wire::ExitReason> for MobileExitReason {
  fn from(value: wire::ExitReason) -> Self {
    match value {
      wire::ExitReason::Stopped => Self::Stopped,
      wire::ExitReason::Idle => Self::Idle,
      wire::ExitReason::Shutdown => Self::Shutdown,
      // Keep the Kotlin gateway's exhaustive enum compatible. Both indicate
      // an unexpected agent exit, with finer detail on the host feed.
      wire::ExitReason::AgentExited | wire::ExitReason::Error => Self::AgentExited,
      wire::ExitReason::LoadFailed => Self::LoadFailed,
    }
  }
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileHostInfo {
  pub protocol_version: u32,
  pub host_id: String,
  pub host_name: String,
  pub host_version: String,
  pub os: String,
  pub projects_dir: String,
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileProjectInfo {
  pub path: String,
  pub name: String,
}

impl From<wire::ProjectInfo> for MobileProjectInfo {
  fn from(value: wire::ProjectInfo) -> Self {
    Self {
      path: value.path,
      name: value.name,
    }
  }
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileProjectsList {
  pub projects_dir: String,
  pub projects: Vec<MobileProjectInfo>,
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileAgentInfo {
  pub kind: MobileAgentKind,
  pub name: String,
  pub installed: bool,
  pub version: Option<String>,
  pub adapter: MobileAgentAdapter,
  pub login: MobileAgentLogin,
  pub launchable: bool,
}

impl From<wire::AgentInfo> for MobileAgentInfo {
  fn from(value: wire::AgentInfo) -> Self {
    Self {
      kind: value.kind.into(),
      name: value.name,
      installed: value.installed,
      version: value.version,
      adapter: value.adapter.into(),
      login: value.login.into(),
      launchable: value.launchable,
    }
  }
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileSessionInfo {
  pub host_session_id: String,
  pub project: String,
  pub agent: MobileAgentKind,
  pub status: MobileSessionState,
  pub last_seq: u64,
  pub subscribers: u64,
  pub session_id: Option<String>,
  pub pending_permissions: u64,
}

impl From<wire::SessionInfo> for MobileSessionInfo {
  fn from(value: wire::SessionInfo) -> Self {
    Self {
      host_session_id: value.host_session_id,
      project: value.project,
      agent: value.agent.into(),
      status: value.status.into(),
      last_seq: value.last_seq,
      subscribers: value.subscribers as u64,
      session_id: value.session_id,
      pending_permissions: value.pending_permissions as u64,
    }
  }
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileSavedSession {
  pub session_id: String,
  pub title: Option<String>,
  pub updated_at: Option<String>,
  pub host_session_id: Option<String>,
}

impl From<wire::SavedSession> for MobileSavedSession {
  fn from(value: wire::SavedSession) -> Self {
    Self {
      session_id: value.session_id,
      title: value.title,
      updated_at: value.updated_at,
      host_session_id: value.host_session_id,
    }
  }
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobilePermissionOption {
  pub option_id: String,
  pub name: String,
  pub kind: String,
}

impl From<wire::PermissionOptionInfo> for MobilePermissionOption {
  fn from(value: wire::PermissionOptionInfo) -> Self {
    Self {
      option_id: value.option_id,
      name: value.name,
      kind: value.kind,
    }
  }
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileFileDiff {
  pub path: String,
  pub old_text: Option<String>,
  pub new_text: String,
}

impl From<wire::WireFileDiff> for MobileFileDiff {
  fn from(value: wire::WireFileDiff) -> Self {
    Self {
      path: value.path,
      old_text: value.old_text,
      new_text: value.new_text,
    }
  }
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileTranscriptSnapshot {
  pub host_session_id: String,
  pub session_id: Option<String>,
  pub status: MobileSessionState,
  pub connection: MobileConnectionState,
  pub items: Vec<MobileTranscriptItem>,
  pub pending_permission_count: u64,
  pub exit_reason: Option<MobileExitReason>,
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileConnectionState {
  Connected,
  Reconnecting { attempt: u32 },
  Disconnected { reason: String },
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobilePermissionStatus {
  Pending,
  Sending,
  Answered { option_name: String },
  AnsweredElsewhere { option_name: Option<String> },
  Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileTranscriptItem {
  UserMessage {
    id: u64,
    text: String,
  },
  AgentMessage {
    id: u64,
    text: String,
  },
  AgentThought {
    id: u64,
    text: String,
  },
  ToolCall {
    id: String,
    title: String,
    kind: String,
    status: String,
    locations: Vec<String>,
    command: Option<String>,
    diffs: Vec<MobileFileDiff>,
  },
  Permission {
    request_id: u64,
    tool_call_id: String,
    title: String,
    options: Vec<MobilePermissionOption>,
    diffs: Vec<MobileFileDiff>,
    status: MobilePermissionStatus,
  },
  Notice {
    id: u64,
    text: String,
  },
  Error {
    id: u64,
    message: String,
  },
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileEvent {
  ConnectionChanged {
    state: MobileConnectionState,
  },
  TranscriptUpdated {
    snapshot: MobileTranscriptSnapshot,
  },
  ReplayGap {
    host_session_id: String,
    requested_after_seq: u64,
    earliest_available_seq: u64,
    latest_seq: u64,
  },
  PermissionConflict {
    host_session_id: String,
    request_id: u64,
  },
  SessionExited {
    host_session_id: String,
    reason: MobileExitReason,
  },
  Error {
    message: String,
  },
}

#[uniffi::export(callback_interface)]
pub trait MobileEventListener: Send + Sync {
  fn on_event(&self, event: MobileEvent);
}
