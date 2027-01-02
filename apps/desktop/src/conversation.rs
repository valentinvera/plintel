//! Conversation transcript and session status, independent of the desktop UI.
//!
//! The view owns the ACP client and transport; this module owns what changed
//! and what the user should see.

mod file_change;
mod session_time;

pub use file_change::FileChange;
pub use session_time::relative_time;
use std::path::{Path, PathBuf};

use plintel_acp::{
  AcpEvent, FileDiff, PermissionOptionId, PermissionOptionKind, SessionSummary, StopReason,
  ToolCallId, ToolCallStatus, ToolKind,
};
use plintel_agents::AgentKind;
use plintel_core::agent_launch::agent_name;

/// Lifecycle state of the agent session currently shown by the view.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SessionStatus {
  /// The agent process is launching and initializing.
  #[default]
  Starting,
  /// The agent accepts a prompt with or without a current session.
  Ready,
  /// Replaying a saved conversation.
  Loading,
  /// Waiting for the worker to clear the current session.
  Clearing,
  /// A prompt is being answered.
  Working,
  /// No agent is ready to launch.
  NotInstalled,
  /// The agent asked for credentials and cannot continue.
  AuthRequired,
  /// The agent process exited.
  Exited,
}

impl SessionStatus {
  /// Interface copy for the agent selected when opening the project.
  pub fn label(self, agent: Option<AgentKind>) -> String {
    let name = agent_name(agent);
    match (self, agent) {
      (Self::Starting, _) => format!("Starting {name}…"),
      (Self::Ready, _) => "Ready".into(),
      (Self::Loading, _) => "Loading session…".into(),
      (Self::Clearing, _) => "Clearing session…".into(),
      (Self::Working, _) => "Working…".into(),
      (Self::NotInstalled | Self::AuthRequired, None) => "No agent is ready.".into(),
      (Self::NotInstalled, Some(_)) => format!("{name} isn't installed."),
      (Self::AuthRequired, Some(agent)) => {
        let command = match agent {
          AgentKind::OpenCode => "opencode auth login",
          AgentKind::Codex => "codex login",
          AgentKind::ClaudeCode => "claude auth login",
        };
        format!(
          "{name} needs you to sign in. Run `{command}` in a terminal, then restart the session."
        )
      }
      (Self::Exited, _) => format!("{name} stopped."),
    }
  }

  /// Whether a fresh session can be started from this status.
  pub const fn can_restart(self) -> bool {
    matches!(self, Self::AuthRequired | Self::Exited)
  }
}

/// One option offered on a permission card.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PermissionChoice {
  pub option_id: PermissionOptionId,
  pub name: String,
  /// Whether the agent marked this option as a rejection.
  pub is_reject: bool,
}

/// Current state of a permission card in the transcript.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PermissionOutcome {
  /// Waiting for the user to choose an option.
  Pending,
  /// The user chose this option.
  Answered { option_name: String },
  /// The request ended without an answer.
  Cancelled,
}

/// An inline permission request shown in the transcript.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PermissionCard {
  pub request_id: u64,
  pub title: String,
  pub options: Vec<PermissionChoice>,
  pub diffs: Vec<FileChange>,
  pub outcome: PermissionOutcome,
}

impl PermissionCard {
  /// The muted one-line record for a resolved card, or `None` while pending.
  pub fn result_line(&self) -> Option<String> {
    let title = self.title.trim_end();
    match &self.outcome {
      PermissionOutcome::Pending => None,
      PermissionOutcome::Answered { option_name } => Some(format!("{title}: {option_name}")),
      PermissionOutcome::Cancelled => Some(format!("{title}: cancelled")),
    }
  }
}

/// Display state of a tool call row in the transcript.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolCallState {
  /// Pending or in progress.
  Running,
  /// Completed successfully.
  Done,
  /// Failed with an error.
  Failed,
  /// Cancelled by stopping the turn.
  Cancelled,
}

impl ToolCallState {
  fn from_status(status: ToolCallStatus) -> Self {
    match status {
      ToolCallStatus::Completed => Self::Done,
      ToolCallStatus::Failed => Self::Failed,
      _ => Self::Running,
    }
  }

  /// Status copy shown on the right of the row.
  pub const fn label(self) -> &'static str {
    match self {
      Self::Running => "Running",
      Self::Done => "Done",
      Self::Failed => "Failed",
      Self::Cancelled => "Cancelled",
    }
  }
}

/// One compact tool call row in the transcript.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolCallRow {
  pub id: ToolCallId,
  pub title: String,
  pub kind: ToolKind,
  pub locations: Vec<PathBuf>,
  pub state: ToolCallState,
  pub command: Option<String>,
  pub diffs: Vec<FileChange>,
}

impl ToolCallRow {
  /// Human-readable verb for the tool kind.
  pub const fn verb(&self) -> &'static str {
    match self.kind {
      ToolKind::Read => "Read",
      ToolKind::Edit => "Edit",
      ToolKind::Delete => "Delete",
      ToolKind::Move => "Move",
      ToolKind::Search => "Search",
      ToolKind::Execute => "Run",
      ToolKind::Think => "Think",
      ToolKind::Fetch => "Fetch",
      ToolKind::SwitchMode | ToolKind::Other => "Tool",
      _ => "Tool",
    }
  }

  /// The row label: verb plus the shell command, a location, or a non-empty title.
  pub fn label(&self, project_root: &Path) -> String {
    if self.is_code_mode_execute(project_root) {
      return "Run code".to_owned();
    }
    let verb = self.verb();
    let target = if self.kind == ToolKind::Execute {
      self
        .command
        .as_deref()
        .filter(|command| !command.is_empty())
        .map(truncate_command)
        .or_else(|| self.title_target(true))
        .or_else(|| self.location_target(project_root))
    } else {
      self.location_target(project_root).or_else(|| {
        self
          .title_target(false)
          .filter(|title| !title.eq_ignore_ascii_case(verb))
      })
    };
    match target {
      Some(target) => format!("{verb} {target}"),
      None => verb.to_owned(),
    }
  }

  fn is_code_mode_execute(&self, project_root: &Path) -> bool {
    self.kind == ToolKind::Other
      && self.title.trim().eq_ignore_ascii_case("execute")
      && self.location_target(project_root).is_none()
  }

  fn location_target(&self, project_root: &Path) -> Option<String> {
    self.locations.iter().find_map(|path| {
      let display = display_path(path, project_root);
      (!display.is_empty()).then_some(display)
    })
  }

  fn title_target(&self, skip_generic_shell: bool) -> Option<String> {
    let title = self.title.trim();
    if title.is_empty() || (skip_generic_shell && title == "shell") {
      return None;
    }
    Some(title.to_owned())
  }
}

fn truncate_command(command: &str) -> String {
  const MAX_COMMAND_CHARS: usize = 80;
  if command.chars().count() > MAX_COMMAND_CHARS {
    let mut truncated = command.chars().take(MAX_COMMAND_CHARS).collect::<String>();
    truncated.push('…');
    truncated
  } else {
    command.to_owned()
  }
}

fn display_path(path: &Path, project_root: &Path) -> String {
  if !project_root.as_os_str().is_empty()
    && let Ok(relative) = path.strip_prefix(project_root)
  {
    return relative.display().to_string();
  }
  path.display().to_string()
}

/// One entry in the conversation transcript.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TranscriptItem {
  /// A typed or replayed user message.
  User(String),
  /// Plain text streamed by the agent.
  Agent(String),
  /// Reasoning streamed by the agent, with its live streaming state.
  Thought { text: String, streaming: bool },
  /// A muted informational notice.
  Notice(String),
  /// An error message.
  Error(String),
  /// An inline permission request card or its resolved record.
  Permission(PermissionCard),
  /// A compact tool call row.
  ToolCall(ToolCallRow),
  /// A visual break between sessions.
  Divider(String),
}

/// Work the caller must perform after applying an event or answering a card.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EventEffect {
  /// Nothing further is needed.
  None,
  /// Request updated session titles from the agent.
  RefreshSessions,
  /// Send the selected option to the agent for this request.
  SelectPermission {
    request_id: u64,
    option_id: PermissionOptionId,
  },
  /// Cancel the current turn on the agent.
  CancelTurn,
}

/// Retained conversation state for one project view.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Conversation {
  project_root: PathBuf,
  status: SessionStatus,
  items: Vec<TranscriptItem>,
  sessions: Vec<SessionSummary>,
  stop_requested: bool,
}

impl Conversation {
  /// Starts a new conversation that waits for initialization.
  pub fn new(project_root: impl Into<PathBuf>) -> Self {
    Self {
      project_root: project_root.into(),
      ..Self::default()
    }
  }

  /// Represents a project opened without a launchable agent.
  pub fn not_installed(project_root: impl Into<PathBuf>) -> Self {
    Self {
      project_root: project_root.into(),
      status: SessionStatus::NotInstalled,
      ..Self::default()
    }
  }

  /// Current session lifecycle state.
  pub const fn status(&self) -> SessionStatus {
    self.status
  }

  /// Transcript entries in display order.
  pub fn items(&self) -> &[TranscriptItem] {
    &self.items
  }

  /// Most recent project sessions in the order returned by the agent.
  pub fn sessions(&self) -> &[SessionSummary] {
    &self.sessions
  }

  /// Clear the previous transcript before the first replay notification arrives.
  pub fn begin_load(&mut self) {
    self.items.clear();
    self.status = SessionStatus::Loading;
  }

  /// Keep the current transcript until the worker confirms the reset.
  pub fn begin_new_session(&mut self) {
    self.status = SessionStatus::Clearing;
  }

  /// Records a user prompt immediately and marks the turn as running.
  pub fn begin_prompt(&mut self, text: impl Into<String>) {
    self.end_streaming_thought();
    self.items.push(TranscriptItem::User(text.into()));
    self.stop_requested = false;
    self.status = SessionStatus::Working;
  }

  /// Requests cancellation of the running turn. Returns [`EventEffect::CancelTurn`]
  /// once per working turn; repeated calls and calls outside a working turn do nothing.
  pub fn request_stop(&mut self) -> EventEffect {
    if self.status != SessionStatus::Working || self.stop_requested {
      return EventEffect::None;
    }
    self.stop_requested = true;
    EventEffect::CancelTurn
  }

  /// Keeps the transcript and starts a fresh session below a divider.
  pub fn restart(&mut self) {
    self.cancel_pending_permissions();
    self.end_streaming_thought();
    self
      .items
      .push(TranscriptItem::Divider("New session".into()));
    self.stop_requested = false;
    self.status = SessionStatus::Starting;
  }

  /// Records the chosen option on a pending card and returns the effect to
  /// send it to the agent. Unknown or already resolved requests are ignored.
  pub fn answer_permission(
    &mut self,
    request_id: u64,
    option_id: PermissionOptionId,
  ) -> EventEffect {
    let Some(card) = self.items.iter_mut().find_map(|item| match item {
      TranscriptItem::Permission(card)
        if card.request_id == request_id && card.outcome == PermissionOutcome::Pending =>
      {
        Some(card)
      }
      _ => None,
    }) else {
      return EventEffect::None;
    };
    let Some(choice) = card
      .options
      .iter()
      .find(|choice| choice.option_id == option_id)
      .cloned()
    else {
      return EventEffect::None;
    };
    card.diffs.clear();
    card.outcome = PermissionOutcome::Answered {
      option_name: choice.name,
    };
    EventEffect::SelectPermission {
      request_id,
      option_id: choice.option_id,
    }
  }

  fn cancel_pending_permissions(&mut self) {
    for item in &mut self.items {
      if let TranscriptItem::Permission(card) = item
        && card.outcome == PermissionOutcome::Pending
      {
        card.diffs.clear();
        card.outcome = PermissionOutcome::Cancelled;
      }
    }
  }

  fn end_streaming_thought(&mut self) {
    if let Some(TranscriptItem::Thought { streaming, .. }) = self.items.last_mut() {
      *streaming = false;
    }
  }

  fn cancel_running_tool_calls(&mut self) {
    for item in &mut self.items {
      if let TranscriptItem::ToolCall(row) = item
        && row.state == ToolCallState::Running
      {
        row.state = ToolCallState::Cancelled;
      }
    }
  }

  fn tool_call_mut(&mut self, id: &ToolCallId) -> Option<&mut ToolCallRow> {
    self.items.iter_mut().find_map(|item| match item {
      TranscriptItem::ToolCall(row) if &row.id == id => Some(row),
      _ => None,
    })
  }

  fn file_changes(&self, diffs: Vec<FileDiff>) -> Vec<FileChange> {
    diffs
      .into_iter()
      .map(|file| FileChange::new(file, &self.project_root))
      .collect()
  }

  fn tool_call_title(&self, id: &ToolCallId) -> Option<String> {
    self.items.iter().find_map(|item| match item {
      TranscriptItem::ToolCall(row) if &row.id == id => Some(row.label(&self.project_root)),
      _ => None,
    })
  }

  /// Applies one agent event to the transcript and status.
  pub fn apply_event(&mut self, event: AcpEvent) -> EventEffect {
    match event {
      AcpEvent::Initialized { .. } => {
        if self.status == SessionStatus::Starting {
          self.status = SessionStatus::Ready;
        }
        EventEffect::None
      }
      AcpEvent::AgentThoughtChunk(text) => {
        self.append_thought(&text);
        EventEffect::None
      }
      AcpEvent::SessionStarted { .. }
      | AcpEvent::PermissionsCancelled
      | AcpEvent::TurnFailed
      | AcpEvent::LoadFailed => EventEffect::None,
      AcpEvent::SessionCleared => {
        self.items.clear();
        self.status = SessionStatus::Ready;
        EventEffect::RefreshSessions
      }
      AcpEvent::SessionsListed(mut sessions) => {
        sessions.truncate(8);
        self.sessions = sessions;
        EventEffect::None
      }
      AcpEvent::SessionListFailed => {
        self.items.push(TranscriptItem::Notice(
          "Couldn't refresh recent sessions.".into(),
        ));
        EventEffect::None
      }
      AcpEvent::SessionLoaded { .. } => {
        self.end_streaming_thought();
        self.status = SessionStatus::Ready;
        EventEffect::None
      }
      AcpEvent::UserMessageChunk(text) => {
        if let Some(TranscriptItem::User(message)) = self.items.last_mut() {
          message.push_str(&text);
        } else {
          self.end_streaming_thought();
          self.items.push(TranscriptItem::User(text));
        }
        EventEffect::None
      }
      AcpEvent::AgentMessageChunk(text) => {
        self.append_agent_text(&text);
        EventEffect::None
      }
      AcpEvent::ToolCall {
        id,
        title,
        kind,
        status,
        locations,
        command,
        diffs,
      } => {
        let state = ToolCallState::from_status(status);
        let diffs = (!diffs.is_empty()).then(|| self.file_changes(diffs));
        if let Some(row) = self.tool_call_mut(&id) {
          row.title = title;
          row.kind = kind;
          row.locations = locations;
          row.state = state;
          row.command = command;
          if let Some(diffs) = diffs {
            row.diffs = diffs;
          }
        } else {
          self.end_streaming_thought();
          self.items.push(TranscriptItem::ToolCall(ToolCallRow {
            id,
            title,
            kind,
            locations,
            state,
            command,
            diffs: diffs.unwrap_or_default(),
          }));
        }
        EventEffect::None
      }
      AcpEvent::ToolCallUpdate {
        id,
        title,
        kind,
        status,
        locations,
        command,
        diffs,
      } => {
        let diffs = diffs
          .filter(|diffs| !diffs.is_empty())
          .map(|diffs| self.file_changes(diffs));
        if let Some(row) = self.tool_call_mut(&id) {
          if let Some(title) = title {
            row.title = title;
          }
          if let Some(kind) = kind {
            row.kind = kind;
          }
          if let Some(status) = status {
            row.state = ToolCallState::from_status(status);
          }
          if let Some(locations) = locations {
            row.locations = locations;
          }
          if let Some(command) = command {
            row.command = Some(command);
          }
          if let Some(diffs) = diffs {
            row.diffs = diffs;
          }
        }
        EventEffect::None
      }
      AcpEvent::PermissionRequested {
        request_id,
        tool_call_id,
        title,
        options,
        diffs,
      } => {
        let diffs = self.file_changes(diffs);
        let title = self.tool_call_title(&tool_call_id).unwrap_or(title);
        let options = options
          .into_iter()
          .map(|option| PermissionChoice {
            option_id: option.option_id,
            name: option.name,
            is_reject: matches!(
              option.kind,
              PermissionOptionKind::RejectOnce | PermissionOptionKind::RejectAlways
            ),
          })
          .collect();
        self.end_streaming_thought();
        self.items.push(TranscriptItem::Permission(PermissionCard {
          request_id,
          title,
          options,
          diffs,
          outcome: PermissionOutcome::Pending,
        }));
        EventEffect::None
      }
      AcpEvent::TurnEnded { stop_reason } => {
        self.cancel_pending_permissions();
        self.end_streaming_thought();
        if stop_reason == StopReason::Cancelled {
          self.items.push(TranscriptItem::Notice("Stopped".into()));
          self.cancel_running_tool_calls();
        }
        self.status = SessionStatus::Ready;
        self.stop_requested = false;
        EventEffect::RefreshSessions
      }
      AcpEvent::AuthRequired { .. } => {
        self.cancel_pending_permissions();
        self.end_streaming_thought();
        self.status = SessionStatus::AuthRequired;
        self.stop_requested = false;
        EventEffect::None
      }
      AcpEvent::Error(message) => {
        self.cancel_pending_permissions();
        self.end_streaming_thought();
        if self.status == SessionStatus::Loading {
          // The worker kept the previous session. Discard any partial replay.
          self.items.clear();
        }
        self.items.push(TranscriptItem::Error(message));
        if matches!(
          self.status,
          SessionStatus::Working | SessionStatus::Loading | SessionStatus::Clearing
        ) {
          self.status = SessionStatus::Ready;
        }
        self.stop_requested = false;
        EventEffect::None
      }
      AcpEvent::Exited => {
        self.cancel_pending_permissions();
        self.end_streaming_thought();
        // The worker emits `Exited` after reporting `AuthRequired`; the sign-in
        // state, not a stopped process, is what the user must act on.
        if !matches!(
          self.status,
          SessionStatus::AuthRequired | SessionStatus::Exited
        ) {
          self.status = SessionStatus::Exited;
        }
        self.stop_requested = false;
        EventEffect::None
      }
    }
  }

  fn append_agent_text(&mut self, text: &str) {
    if let Some(TranscriptItem::Agent(message)) = self.items.last_mut() {
      message.push_str(text);
      return;
    }
    self.end_streaming_thought();
    self.items.push(TranscriptItem::Agent(text.to_owned()));
  }

  fn append_thought(&mut self, text: &str) {
    let whitespace_only = text.trim().is_empty();
    if let Some(TranscriptItem::Thought {
      text: thought,
      streaming,
    }) = self.items.last_mut()
    {
      if whitespace_only {
        if *streaming {
          thought.push_str(text);
        }
        return;
      }
      thought.push_str(text);
      *streaming = true;
      return;
    }
    if whitespace_only {
      return;
    }
    self.items.push(TranscriptItem::Thought {
      text: text.to_owned(),
      streaming: true,
    });
  }
}

#[cfg(test)]
mod tests {
  use std::path::{Path, PathBuf};

  use plintel_acp::{
    AcpEvent, FileDiff, PermissionOption, PermissionOptionKind, StopReason, ToolCallId,
    ToolCallStatus, ToolKind,
  };
  use plintel_agents::AgentKind;

  use super::{
    Conversation, EventEffect, PermissionCard, PermissionChoice, PermissionOutcome, SessionStatus,
    ToolCallRow, ToolCallState, TranscriptItem,
  };

  const PROJECT_ROOT: &str = "/project";

  fn permission_options() -> Vec<PermissionOption> {
    vec![
      PermissionOption::new("deny", "No", PermissionOptionKind::RejectOnce),
      PermissionOption::new("allow", "Yes", PermissionOptionKind::AllowOnce),
    ]
  }

  fn request_for(id: u64, tool_call_id: &str, title: &str) -> AcpEvent {
    AcpEvent::PermissionRequested {
      request_id: id,
      tool_call_id: ToolCallId::new(tool_call_id),
      title: title.into(),
      options: permission_options(),
      diffs: vec![],
    }
  }

  #[test]
  fn permission_prepares_new_files_and_keeps_external_paths_absolute() {
    use plintel_ui::diff::{DiffContent, DiffLine};

    let mut conversation = Conversation::new(PROJECT_ROOT);
    conversation.apply_event(AcpEvent::PermissionRequested {
      request_id: 7,
      tool_call_id: "edit".into(),
      title: "Write files".into(),
      options: permission_options(),
      diffs: vec![
        FileDiff {
          path: "/project/new.txt".into(),
          old_text: None,
          new_text: "hello\r\n  world ".into(),
        },
        FileDiff {
          path: "/elsewhere/empty.txt".into(),
          old_text: Some(String::new()),
          new_text: "text".into(),
        },
      ],
    });
    let [TranscriptItem::Permission(card)] = conversation.items() else {
      panic!("expected a permission card");
    };
    let [new, edit] = card.diffs.as_slice() else {
      panic!("expected both file previews");
    };
    assert_eq!(new.path, "new.txt");
    assert!(new.is_new);
    assert_eq!(
      *new.content,
      DiffContent::Hunks {
        added: 2,
        removed: 0,
        hunks: vec![vec![
          DiffLine::Added("hello".into()),
          DiffLine::Added("  world ".into())
        ]],
      }
    );
    assert_eq!(edit.path, "/elsewhere/empty.txt");
    assert!(!edit.is_new);
  }

  fn request(id: u64, title: &str) -> AcpEvent {
    request_for(id, "missing", title)
  }

  fn tool_call(
    id: &str,
    title: &str,
    kind: ToolKind,
    status: ToolCallStatus,
    locations: Vec<PathBuf>,
    command: Option<&str>,
  ) -> AcpEvent {
    tool_call_with_diffs(id, title, kind, status, locations, command, Vec::new())
  }

  fn tool_call_with_diffs(
    id: &str,
    title: &str,
    kind: ToolKind,
    status: ToolCallStatus,
    locations: Vec<PathBuf>,
    command: Option<&str>,
    diffs: Vec<FileDiff>,
  ) -> AcpEvent {
    AcpEvent::ToolCall {
      id: ToolCallId::new(id),
      title: title.into(),
      kind,
      status,
      locations,
      command: command.map(str::to_owned),
      diffs,
    }
  }

  fn tool_call_update(
    id: &str,
    title: Option<&str>,
    kind: Option<ToolKind>,
    status: Option<ToolCallStatus>,
    locations: Option<Vec<PathBuf>>,
    command: Option<&str>,
  ) -> AcpEvent {
    tool_call_update_with_diffs(id, title, kind, status, locations, command, None)
  }

  fn tool_call_update_with_diffs(
    id: &str,
    title: Option<&str>,
    kind: Option<ToolKind>,
    status: Option<ToolCallStatus>,
    locations: Option<Vec<PathBuf>>,
    command: Option<&str>,
    diffs: Option<Vec<FileDiff>>,
  ) -> AcpEvent {
    AcpEvent::ToolCallUpdate {
      id: ToolCallId::new(id),
      title: title.map(str::to_owned),
      kind,
      status,
      locations,
      command: command.map(str::to_owned),
      diffs,
    }
  }

  fn initialized() -> AcpEvent {
    AcpEvent::Initialized {
      agent_name: None,
      agent_version: None,
      auth_methods: Vec::new(),
      can_load_sessions: false,
      can_list_sessions: false,
    }
  }

  fn started() -> Conversation {
    let mut conversation = Conversation::new(PROJECT_ROOT);
    let effect = conversation.apply_event(initialized());
    assert_eq!(effect, EventEffect::None);
    assert_eq!(conversation.status(), SessionStatus::Ready);
    conversation
  }

  #[test]
  fn first_prompt_stays_visible_and_working_when_the_session_starts() {
    let mut conversation = started();
    assert!(conversation.items().is_empty());
    conversation.begin_prompt("Hello");
    let effect = conversation.apply_event(AcpEvent::SessionStarted {
      session_id: "session".into(),
    });
    assert_eq!(effect, EventEffect::None);
    assert_eq!(conversation.status(), SessionStatus::Working);
    assert_eq!(
      conversation.items(),
      &[TranscriptItem::User("Hello".into())]
    );
  }

  #[test]
  fn load_clears_the_transcript_and_stays_busy_through_replay() {
    let mut conversation = started();
    conversation.apply_event(AcpEvent::AgentMessageChunk("old".into()));
    conversation.begin_load();
    assert!(conversation.items().is_empty());
    assert_eq!(conversation.status(), SessionStatus::Loading);

    conversation.apply_event(AcpEvent::UserMessageChunk("First".into()));
    conversation.apply_event(AcpEvent::UserMessageChunk(" question".into()));
    conversation.apply_event(AcpEvent::AgentMessageChunk("Answer".into()));
    conversation.apply_event(AcpEvent::UserMessageChunk("Next".into()));
    assert_eq!(conversation.status(), SessionStatus::Loading);
    assert_eq!(conversation.request_stop(), EventEffect::None);
    conversation.apply_event(AcpEvent::SessionLoaded {
      session_id: "saved".into(),
    });
    assert_eq!(conversation.status(), SessionStatus::Ready);
    assert_eq!(
      conversation.items(),
      &[
        TranscriptItem::User("First question".into()),
        TranscriptItem::Agent("Answer".into()),
        TranscriptItem::User("Next".into()),
      ]
    );
  }

  #[test]
  fn failed_load_discards_partial_replay_and_recovers() {
    let mut conversation = started();
    conversation.begin_load();
    conversation.apply_event(AcpEvent::UserMessageChunk("partial".into()));
    conversation.apply_event(AcpEvent::Error("Load failed".into()));
    assert_eq!(conversation.status(), SessionStatus::Ready);
    assert_eq!(
      conversation.items(),
      &[TranscriptItem::Error("Load failed".into())]
    );
  }

  #[test]
  fn new_session_clears_on_success_and_refreshes_recent_sessions() {
    let mut conversation = started();
    conversation.apply_event(AcpEvent::AgentMessageChunk("old".into()));
    conversation.begin_new_session();
    assert_eq!(conversation.status(), SessionStatus::Clearing);
    assert!(!conversation.items().is_empty());
    let effect = conversation.apply_event(AcpEvent::SessionCleared);
    assert_eq!(effect, EventEffect::RefreshSessions);
    assert!(conversation.items().is_empty());
    assert_eq!(conversation.status(), SessionStatus::Ready);
    let page = (0..10)
      .map(|id| plintel_acp::SessionSummary {
        id: id.to_string().into(),
        title: None,
        updated_at: None,
      })
      .collect();
    conversation.apply_event(AcpEvent::SessionsListed(page));
    assert_eq!(conversation.sessions().len(), 8);
    assert_eq!(conversation.sessions()[0].id, "0".into());
    assert_eq!(conversation.sessions()[7].id, "7".into());
  }

  #[test]
  fn failed_new_session_preserves_the_transcript() {
    let mut conversation = started();
    conversation.apply_event(AcpEvent::AgentMessageChunk("Answer".into()));
    conversation.begin_new_session();
    conversation.apply_event(AcpEvent::Error("Failed".into()));
    assert_eq!(conversation.status(), SessionStatus::Ready);
    assert_eq!(
      conversation.items(),
      &[
        TranscriptItem::Agent("Answer".into()),
        TranscriptItem::Error("Failed".into()),
      ]
    );
  }

  #[test]
  fn failed_refresh_does_not_end_an_active_turn() {
    let mut conversation = started();
    conversation.begin_prompt("Work");
    conversation.apply_event(AcpEvent::SessionListFailed);
    assert_eq!(conversation.status(), SessionStatus::Working);
    assert!(matches!(
      conversation.items().last(),
      Some(TranscriptItem::Notice(_))
    ));
  }

  #[test]
  fn chunks_append_to_the_current_agent_message() {
    let mut conversation = started();
    conversation.begin_prompt("Hello");
    assert_eq!(conversation.status(), SessionStatus::Working);

    assert_eq!(
      conversation.apply_event(AcpEvent::AgentMessageChunk("Hel".into())),
      EventEffect::None
    );
    assert_eq!(
      conversation.apply_event(AcpEvent::AgentMessageChunk("lo".into())),
      EventEffect::None
    );

    assert_eq!(
      conversation.items(),
      &[
        TranscriptItem::User("Hello".into()),
        TranscriptItem::Agent("Hello".into()),
      ]
    );
  }

  #[test]
  fn thought_chunks_merge_into_one_thought() {
    let mut conversation = started();
    conversation.begin_prompt("Question");
    conversation.apply_event(AcpEvent::AgentThoughtChunk("Let me ".into()));
    conversation.apply_event(AcpEvent::AgentThoughtChunk("think.".into()));

    assert_eq!(
      conversation.items(),
      &[
        TranscriptItem::User("Question".into()),
        TranscriptItem::Thought {
          text: "Let me think.".into(),
          streaming: true,
        },
      ]
    );
  }

  #[test]
  fn agent_text_after_a_thought_starts_a_new_item_and_ends_streaming() {
    let mut conversation = started();
    conversation.apply_event(AcpEvent::AgentThoughtChunk("Reasoning.".into()));
    conversation.apply_event(AcpEvent::AgentMessageChunk("Answer.".into()));

    assert_eq!(
      conversation.items(),
      &[
        TranscriptItem::Thought {
          text: "Reasoning.".into(),
          streaming: false,
        },
        TranscriptItem::Agent("Answer.".into()),
      ]
    );
  }

  #[test]
  fn tool_call_after_a_thought_starts_a_new_item_and_ends_streaming() {
    let mut conversation = started();
    conversation.apply_event(AcpEvent::AgentThoughtChunk("Inspect first.".into()));
    conversation.apply_event(tool_call(
      "call",
      "Read file",
      ToolKind::Read,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/project/src/main.rs")],
      None,
    ));

    assert_eq!(conversation.items().len(), 2);
    assert_eq!(
      conversation.items()[0],
      TranscriptItem::Thought {
        text: "Inspect first.".into(),
        streaming: false,
      }
    );
    assert!(matches!(
      &conversation.items()[1],
      TranscriptItem::ToolCall(_)
    ));
  }

  #[test]
  fn thought_text_thought_produces_three_items_in_order() {
    let mut conversation = started();
    conversation.apply_event(AcpEvent::AgentThoughtChunk("First".into()));
    conversation.apply_event(AcpEvent::AgentMessageChunk("Middle".into()));
    conversation.apply_event(AcpEvent::AgentThoughtChunk("Last".into()));

    assert_eq!(
      conversation.items(),
      &[
        TranscriptItem::Thought {
          text: "First".into(),
          streaming: false,
        },
        TranscriptItem::Agent("Middle".into()),
        TranscriptItem::Thought {
          text: "Last".into(),
          streaming: true,
        },
      ]
    );
  }

  #[test]
  fn any_turn_end_ends_thought_streaming() {
    for stop_reason in [
      StopReason::EndTurn,
      StopReason::MaxTokens,
      StopReason::MaxTurnRequests,
      StopReason::Refusal,
      StopReason::Cancelled,
    ] {
      let mut conversation = started();
      conversation.begin_prompt("Work");
      conversation.apply_event(AcpEvent::AgentThoughtChunk("Thinking".into()));
      conversation.apply_event(AcpEvent::TurnEnded { stop_reason });

      assert_eq!(
        conversation.items()[1],
        TranscriptItem::Thought {
          text: "Thinking".into(),
          streaming: false,
        }
      );
    }
  }

  #[test]
  fn exit_ends_thought_streaming() {
    let mut conversation = started();
    conversation.begin_prompt("Work");
    conversation.apply_event(AcpEvent::AgentThoughtChunk("Thinking".into()));
    conversation.apply_event(AcpEvent::Exited);

    assert_eq!(
      conversation.items()[1],
      TranscriptItem::Thought {
        text: "Thinking".into(),
        streaming: false,
      }
    );
  }

  #[test]
  fn restart_ends_thought_streaming() {
    let mut conversation = started();
    conversation.begin_prompt("Work");
    conversation.apply_event(AcpEvent::AgentThoughtChunk("Thinking".into()));
    conversation.restart();

    assert_eq!(
      conversation.items()[1],
      TranscriptItem::Thought {
        text: "Thinking".into(),
        streaming: false,
      }
    );
  }

  #[test]
  fn whitespace_only_thought_chunk_creates_nothing() {
    let mut conversation = started();
    conversation.begin_prompt("Hello");
    conversation.apply_event(AcpEvent::AgentThoughtChunk(" \n\t ".into()));

    assert_eq!(
      conversation.items(),
      &[TranscriptItem::User("Hello".into())]
    );
  }

  #[test]
  fn agent_text_does_not_merge_across_tool_calls() {
    let mut conversation = started();
    conversation.apply_event(AcpEvent::AgentMessageChunk("Before.".into()));
    conversation.apply_event(tool_call(
      "call",
      "Read file",
      ToolKind::Read,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/project/src/main.rs")],
      None,
    ));
    conversation.apply_event(AcpEvent::AgentMessageChunk("After.".into()));

    assert_eq!(conversation.items().len(), 3);
    assert!(matches!(&conversation.items()[0], TranscriptItem::Agent(text) if text == "Before."));
    assert!(matches!(
      &conversation.items()[1],
      TranscriptItem::ToolCall(_)
    ));
    assert!(matches!(&conversation.items()[2], TranscriptItem::Agent(text) if text == "After."));
  }

  #[test]
  fn a_new_prompt_starts_a_new_agent_message() {
    let mut conversation = started();
    conversation.begin_prompt("First");
    conversation.apply_event(AcpEvent::AgentMessageChunk("One".into()));
    conversation.apply_event(AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn,
    });

    conversation.begin_prompt("Second");
    conversation.apply_event(AcpEvent::AgentMessageChunk("Two".into()));

    assert_eq!(
      conversation.items(),
      &[
        TranscriptItem::User("First".into()),
        TranscriptItem::Agent("One".into()),
        TranscriptItem::User("Second".into()),
        TranscriptItem::Agent("Two".into()),
      ]
    );
  }

  #[test]
  fn turn_ended_returns_to_ready() {
    let mut conversation = started();
    conversation.begin_prompt("Work");
    assert_eq!(conversation.status(), SessionStatus::Working);

    let effect = conversation.apply_event(AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn,
    });

    assert_eq!(effect, EventEffect::RefreshSessions);
    assert_eq!(conversation.status(), SessionStatus::Ready);
  }

  #[test]
  fn status_labels_and_login_commands_match_the_selected_agent() {
    for (kind, name, command) in [
      (AgentKind::Codex, "Codex", "codex login"),
      (AgentKind::OpenCode, "OpenCode", "opencode auth login"),
      (AgentKind::ClaudeCode, "Claude Code", "claude auth login"),
    ] {
      let agent = Some(kind);
      assert_eq!(
        SessionStatus::Starting.label(agent),
        format!("Starting {name}…")
      );
      assert_eq!(
        SessionStatus::NotInstalled.label(agent),
        format!("{name} isn't installed.")
      );
      assert_eq!(
        SessionStatus::Exited.label(agent),
        format!("{name} stopped.")
      );
      assert_eq!(
        SessionStatus::AuthRequired.label(agent),
        format!(
          "{name} needs you to sign in. Run `{command}` in a terminal, then restart the session."
        )
      );
    }
  }

  #[test]
  fn status_labels_without_an_agent_do_not_suggest_a_login_command() {
    assert_eq!(SessionStatus::Starting.label(None), "Starting No agent…");
    assert_eq!(SessionStatus::Exited.label(None), "No agent stopped.");
    assert_eq!(
      SessionStatus::NotInstalled.label(None),
      "No agent is ready."
    );
    assert_eq!(
      SessionStatus::AuthRequired.label(None),
      "No agent is ready."
    );
  }

  #[test]
  fn auth_required_sets_the_state_and_survives_process_exit() {
    let mut conversation = started();

    let effect = conversation.apply_event(AcpEvent::AuthRequired {
      message: "details from the agent".into(),
    });
    assert_eq!(effect, EventEffect::None);
    assert_eq!(conversation.status(), SessionStatus::AuthRequired);
    assert_eq!(
      conversation.status().label(Some(AgentKind::OpenCode)),
      "OpenCode needs you to sign in. Run `opencode auth login` in a terminal, then restart the session."
    );
    assert!(conversation.status().can_restart());

    conversation.apply_event(AcpEvent::Exited);
    assert_eq!(conversation.status(), SessionStatus::AuthRequired);
  }

  #[test]
  fn error_adds_a_message_and_ends_the_running_turn() {
    let mut conversation = started();
    conversation.begin_prompt("Work");

    let effect = conversation.apply_event(AcpEvent::Error("Something broke".into()));

    assert_eq!(effect, EventEffect::None);
    assert_eq!(conversation.status(), SessionStatus::Ready);
    assert_eq!(
      conversation.items(),
      &[
        TranscriptItem::User("Work".into()),
        TranscriptItem::Error("Something broke".into()),
      ]
    );
  }

  #[test]
  fn exited_sets_the_state_and_message() {
    let mut conversation = started();

    let effect = conversation.apply_event(AcpEvent::Exited);

    assert_eq!(effect, EventEffect::None);
    assert_eq!(conversation.status(), SessionStatus::Exited);
    assert_eq!(
      conversation.status().label(Some(AgentKind::OpenCode)),
      "OpenCode stopped."
    );
    assert!(conversation.status().can_restart());
  }

  #[test]
  fn permission_request_adds_a_pending_card() {
    let mut conversation = started();
    conversation.begin_prompt("Edit a file");

    let effect = conversation.apply_event(request(42, "Write file"));

    assert_eq!(effect, EventEffect::None);
    assert_eq!(conversation.status(), SessionStatus::Working);
    assert_eq!(
      conversation.items(),
      &[
        TranscriptItem::User("Edit a file".into()),
        TranscriptItem::Permission(PermissionCard {
          request_id: 42,
          title: "Write file".into(),
          options: vec![
            PermissionChoice {
              option_id: "deny".into(),
              name: "No".into(),
              is_reject: true,
            },
            PermissionChoice {
              option_id: "allow".into(),
              name: "Yes".into(),
              is_reject: false,
            },
          ],
          diffs: vec![],
          outcome: PermissionOutcome::Pending,
        }),
      ]
    );
  }

  #[test]
  fn answering_records_the_option_and_requests_selection() {
    let mut conversation = started();
    conversation.begin_prompt("Edit a file");
    conversation.apply_event(request(42, "Write file"));

    let effect = conversation.answer_permission(42, "allow".into());

    assert_eq!(
      effect,
      EventEffect::SelectPermission {
        request_id: 42,
        option_id: "allow".into(),
      }
    );
    let TranscriptItem::Permission(card) = &conversation.items()[1] else {
      panic!("expected a permission card");
    };
    assert_eq!(
      card.outcome,
      PermissionOutcome::Answered {
        option_name: "Yes".into(),
      }
    );
    assert_eq!(card.result_line().as_deref(), Some("Write file: Yes"));
    assert_eq!(conversation.status(), SessionStatus::Working);

    assert_eq!(
      conversation.answer_permission(42, "allow".into()),
      EventEffect::None
    );
    conversation.apply_event(AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn,
    });
    let TranscriptItem::Permission(card) = &conversation.items()[1] else {
      panic!("expected a permission card");
    };
    assert_eq!(
      card.outcome,
      PermissionOutcome::Answered {
        option_name: "Yes".into(),
      }
    );
  }

  #[test]
  fn two_permission_requests_stay_ordered() {
    let mut conversation = started();
    conversation.begin_prompt("Batch edits");
    conversation.apply_event(request(1, "First edit"));
    conversation.apply_event(request(2, "Second edit"));

    let cards = conversation
      .items()
      .iter()
      .filter_map(|item| match item {
        TranscriptItem::Permission(card) => {
          Some((card.request_id, card.title.as_str(), card.outcome.clone()))
        }
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(
      cards,
      vec![
        (1, "First edit", PermissionOutcome::Pending),
        (2, "Second edit", PermissionOutcome::Pending),
      ]
    );

    assert_eq!(
      conversation.answer_permission(2, "allow".into()),
      EventEffect::SelectPermission {
        request_id: 2,
        option_id: "allow".into(),
      }
    );
    assert_eq!(
      conversation.answer_permission(1, "deny".into()),
      EventEffect::SelectPermission {
        request_id: 1,
        option_id: "deny".into(),
      }
    );
    let lines = conversation
      .items()
      .iter()
      .filter_map(|item| match item {
        TranscriptItem::Permission(card) => card.result_line(),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(
      lines,
      vec!["First edit: No".to_owned(), "Second edit: Yes".to_owned()]
    );
  }

  #[test]
  fn unknown_permission_requests_are_ignored() {
    let mut conversation = started();
    conversation.begin_prompt("Edit a file");
    conversation.apply_event(request(42, "Write file"));
    let before = conversation.clone();

    assert_eq!(
      conversation.answer_permission(7, "allow".into()),
      EventEffect::None
    );
    assert_eq!(
      conversation.answer_permission(42, "missing".into()),
      EventEffect::None
    );
    assert_eq!(conversation, before);
  }

  #[test]
  fn exiting_with_a_pending_card_cancels_it() {
    let mut conversation = started();
    conversation.begin_prompt("Edit a file");
    conversation.apply_event(request(42, "Write file"));

    assert_eq!(
      conversation.apply_event(AcpEvent::Exited),
      EventEffect::None
    );
    assert_eq!(conversation.status(), SessionStatus::Exited);
    let TranscriptItem::Permission(card) = &conversation.items()[1] else {
      panic!("expected a permission card");
    };
    assert_eq!(card.outcome, PermissionOutcome::Cancelled);
    assert_eq!(card.result_line().as_deref(), Some("Write file: cancelled"));
    assert_eq!(
      conversation.answer_permission(42, "allow".into()),
      EventEffect::None
    );
  }

  #[test]
  fn restarting_with_a_pending_card_cancels_it() {
    let mut conversation = started();
    conversation.begin_prompt("Edit a file");
    conversation.apply_event(request(42, "Write file"));

    conversation.restart();

    assert_eq!(conversation.status(), SessionStatus::Starting);
    let TranscriptItem::Permission(card) = &conversation.items()[1] else {
      panic!("expected a permission card");
    };
    assert_eq!(card.outcome, PermissionOutcome::Cancelled);
    assert_eq!(card.result_line().as_deref(), Some("Write file: cancelled"));
    assert_eq!(
      conversation.answer_permission(42, "allow".into()),
      EventEffect::None
    );
  }

  #[test]
  fn ignored_events_change_nothing() {
    let mut conversation = started();
    conversation.begin_prompt("Hello");
    conversation.apply_event(AcpEvent::AgentMessageChunk("Hi".into()));
    let before = conversation.clone();

    for event in [
      initialized(),
      AcpEvent::AgentThoughtChunk("   ".into()),
      tool_call_update(
        "unknown",
        Some("title"),
        Some(ToolKind::Read),
        Some(ToolCallStatus::Completed),
        Some(vec![PathBuf::from("/project/src/main.rs")]),
        None,
      ),
    ] {
      assert_eq!(conversation.apply_event(event), EventEffect::None);
      assert_eq!(conversation, before);
    }
  }

  #[test]
  fn tool_calls_are_created_and_updated_in_place() {
    let mut conversation = started();
    conversation.begin_prompt("Read a file");

    assert_eq!(
      conversation.apply_event(tool_call(
        "call",
        "Read file",
        ToolKind::Read,
        ToolCallStatus::InProgress,
        vec![PathBuf::from("/project/src/main.rs")],
        None,
      )),
      EventEffect::None
    );
    assert_eq!(
      conversation.apply_event(tool_call_update(
        "call",
        Some("Read main module"),
        Some(ToolKind::Edit),
        Some(ToolCallStatus::Completed),
        Some(vec![PathBuf::from("/project/src/lib.rs")]),
        None,
      )),
      EventEffect::None
    );

    assert_eq!(conversation.items().len(), 2);
    let TranscriptItem::ToolCall(row) = &conversation.items()[1] else {
      panic!("expected a tool call row");
    };
    assert_eq!(row.title, "Read main module");
    assert_eq!(row.kind, ToolKind::Edit);
    assert_eq!(row.state, ToolCallState::Done);
    assert_eq!(row.locations, vec![PathBuf::from("/project/src/lib.rs")]);
    assert_eq!(row.label(Path::new(PROJECT_ROOT)), "Edit src/lib.rs");

    conversation.apply_event(tool_call_update(
      "call",
      None,
      None,
      Some(ToolCallStatus::Failed),
      None,
      None,
    ));
    let TranscriptItem::ToolCall(row) = &conversation.items()[1] else {
      panic!("expected a tool call row");
    };
    assert_eq!(row.title, "Read main module");
    assert_eq!(row.kind, ToolKind::Edit);
    assert_eq!(row.state, ToolCallState::Failed);
    assert_eq!(row.locations, vec![PathBuf::from("/project/src/lib.rs")]);
  }

  #[test]
  fn tool_call_update_sets_row_diffs_and_later_updates_without_content_keep_them() {
    let mut conversation = started();
    conversation.begin_prompt("Edit a file");
    conversation.apply_event(tool_call(
      "edit",
      "Edit file",
      ToolKind::Edit,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/project/src/main.rs")],
      None,
    ));

    conversation.apply_event(tool_call_update_with_diffs(
      "edit",
      None,
      None,
      Some(ToolCallStatus::Completed),
      None,
      None,
      Some(vec![FileDiff {
        path: "/project/src/main.rs".into(),
        old_text: Some("old\n".into()),
        new_text: "new\n".into(),
      }]),
    ));
    let TranscriptItem::ToolCall(row) = &conversation.items()[1] else {
      panic!("expected a tool call row");
    };
    let [diff] = row.diffs.as_slice() else {
      panic!("expected one file change");
    };
    assert_eq!(diff.path, "src/main.rs");
    assert!(!diff.is_new);
    let initial_diff = diff.clone();

    conversation.apply_event(tool_call_update(
      "edit",
      None,
      None,
      Some(ToolCallStatus::Failed),
      None,
      None,
    ));
    let TranscriptItem::ToolCall(row) = &conversation.items()[1] else {
      panic!("expected a tool call row");
    };
    assert_eq!(row.diffs.as_slice(), std::slice::from_ref(&initial_diff));

    conversation.apply_event(tool_call_update_with_diffs(
      "edit",
      None,
      None,
      None,
      None,
      None,
      Some(vec![]),
    ));
    let TranscriptItem::ToolCall(row) = &conversation.items()[1] else {
      panic!("expected a tool call row");
    };
    assert_eq!(row.diffs.as_slice(), std::slice::from_ref(&initial_diff));
  }

  #[test]
  fn non_empty_tool_call_and_update_diffs_replace_earlier_diffs() {
    let mut conversation = started();
    conversation.begin_prompt("Edit files");
    conversation.apply_event(tool_call_with_diffs(
      "edit",
      "Edit files",
      ToolKind::Edit,
      ToolCallStatus::InProgress,
      Vec::new(),
      None,
      vec![FileDiff {
        path: "/project/one.txt".into(),
        old_text: None,
        new_text: "one\n".into(),
      }],
    ));
    let TranscriptItem::ToolCall(row) = &conversation.items()[1] else {
      panic!("expected a tool call row");
    };
    assert_eq!(row.diffs.len(), 1);
    assert_eq!(row.diffs[0].path, "one.txt");

    conversation.apply_event(tool_call_update_with_diffs(
      "edit",
      None,
      None,
      None,
      None,
      None,
      Some(vec![FileDiff {
        path: "/project/two.txt".into(),
        old_text: Some("old\n".into()),
        new_text: "new\n".into(),
      }]),
    ));
    let TranscriptItem::ToolCall(row) = &conversation.items()[1] else {
      panic!("expected a tool call row");
    };
    let [diff] = row.diffs.as_slice() else {
      panic!("expected one replacement file change");
    };
    assert_eq!(diff.path, "two.txt");
    assert!(!diff.is_new);
  }

  #[test]
  fn tool_call_labels_use_project_relative_locations_or_title() {
    let mut conversation = started();
    conversation.begin_prompt("Inspect");

    conversation.apply_event(tool_call(
      "inside",
      "Read file",
      ToolKind::Read,
      ToolCallStatus::InProgress,
      vec![
        PathBuf::from("/project/src/main.rs"),
        PathBuf::from("/project/src/other.rs"),
      ],
      None,
    ));
    conversation.apply_event(tool_call(
      "outside",
      "Read file",
      ToolKind::Edit,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/tmp/pl-scratch/perm-test.txt")],
      None,
    ));
    conversation.apply_event(tool_call(
      "title",
      "run tests",
      ToolKind::Execute,
      ToolCallStatus::InProgress,
      Vec::new(),
      None,
    ));

    let labels = conversation
      .items()
      .iter()
      .filter_map(|item| match item {
        TranscriptItem::ToolCall(row) => Some(row.label(Path::new(PROJECT_ROOT))),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(
      labels,
      vec![
        "Read src/main.rs".to_owned(),
        "Edit /tmp/pl-scratch/perm-test.txt".to_owned(),
        "Run run tests".to_owned(),
      ]
    );
  }

  #[test]
  fn code_mode_execute_rows_show_run_code() {
    let mut conversation = started();
    conversation.begin_prompt("Inspect");

    conversation.apply_event(tool_call(
      "execute",
      "execute",
      ToolKind::Other,
      ToolCallStatus::InProgress,
      Vec::new(),
      None,
    ));
    conversation.apply_event(tool_call(
      "trimmed",
      " Execute ",
      ToolKind::Other,
      ToolCallStatus::InProgress,
      Vec::new(),
      None,
    ));
    conversation.apply_event(tool_call(
      "webfetch",
      "webfetch",
      ToolKind::Other,
      ToolCallStatus::InProgress,
      Vec::new(),
      None,
    ));
    conversation.apply_event(tool_call(
      "located",
      "execute",
      ToolKind::Other,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/project/src/main.rs")],
      None,
    ));

    let labels = conversation
      .items()
      .iter()
      .filter_map(|item| match item {
        TranscriptItem::ToolCall(row) => Some(row.label(Path::new(PROJECT_ROOT))),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(
      labels,
      vec![
        "Run code".to_owned(),
        "Run code".to_owned(),
        "Tool webfetch".to_owned(),
        "Tool src/main.rs".to_owned(),
      ]
    );
  }

  #[test]
  fn shell_labels_use_the_command_and_truncate_long_commands() {
    let long_command = format!("echo {}", "x".repeat(100));
    let mut conversation = started();
    conversation.begin_prompt("Inspect");

    conversation.apply_event(tool_call(
      "command",
      "",
      ToolKind::Execute,
      ToolCallStatus::InProgress,
      Vec::new(),
      Some("cargo test"),
    ));
    conversation.apply_event(tool_call(
      "long",
      "",
      ToolKind::Execute,
      ToolCallStatus::InProgress,
      Vec::new(),
      Some(&long_command),
    ));
    conversation.apply_event(tool_call(
      "located",
      "Run",
      ToolKind::Execute,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/project/script.sh")],
      Some("cargo clippy"),
    ));
    conversation.apply_event(tool_call(
      "fallback",
      "shell",
      ToolKind::Execute,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/project/script.sh")],
      None,
    ));

    let labels = conversation
      .items()
      .iter()
      .filter_map(|item| match item {
        TranscriptItem::ToolCall(row) => Some(row.label(Path::new(PROJECT_ROOT))),
        _ => None,
      })
      .collect::<Vec<_>>();
    let truncated = format!("Run echo {}", "x".repeat(75)) + "…";
    assert_eq!(
      labels,
      vec![
        "Run cargo test".to_owned(),
        truncated,
        "Run cargo clippy".to_owned(),
        "Run script.sh".to_owned(),
      ]
    );
  }

  #[test]
  fn opencode_shell_payload_shows_the_command_after_the_update() {
    let project_root = Path::new("/tmp/pl-scratch");
    let mut conversation = Conversation::new(project_root);
    conversation.begin_prompt("List files");
    assert_eq!(
      conversation.apply_event(tool_call(
        "call",
        "shell",
        ToolKind::Execute,
        ToolCallStatus::InProgress,
        vec![PathBuf::from("/tmp/pl-scratch")],
        None,
      )),
      EventEffect::None
    );
    let TranscriptItem::ToolCall(row) = &conversation.items()[1] else {
      panic!("expected a tool call row");
    };
    assert_eq!(row.label(project_root), "Run");

    assert_eq!(
      conversation.apply_event(tool_call_update(
        "call",
        Some("ls"),
        None,
        None,
        Some(vec![PathBuf::from("/tmp/pl-scratch")]),
        Some("ls"),
      )),
      EventEffect::None
    );
    let TranscriptItem::ToolCall(row) = &conversation.items()[1] else {
      panic!("expected a tool call row");
    };
    assert_eq!(row.label(project_root), "Run ls");
  }

  #[test]
  fn read_and_edit_ignore_the_project_root_location_and_use_title() {
    let project_root = Path::new("/tmp/pl-scratch");
    let mut conversation = Conversation::new(project_root);
    conversation.begin_prompt("Inspect");
    conversation.apply_event(tool_call(
      "read",
      "main.rs",
      ToolKind::Read,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/tmp/pl-scratch")],
      None,
    ));
    conversation.apply_event(tool_call(
      "edit",
      "Update main.rs",
      ToolKind::Edit,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/tmp/pl-scratch")],
      None,
    ));

    let labels = conversation
      .items()
      .iter()
      .filter_map(|item| match item {
        TranscriptItem::ToolCall(row) => Some(row.label(project_root)),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(
      labels,
      vec!["Read main.rs".to_owned(), "Edit Update main.rs".to_owned()]
    );
  }

  #[test]
  fn non_execute_title_matching_the_verb_is_not_repeated() {
    let project_root = Path::new("/tmp/pl-scratch");
    let mut conversation = Conversation::new(project_root);
    conversation.begin_prompt("Inspect");
    conversation.apply_event(tool_call(
      "read",
      "read",
      ToolKind::Read,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/tmp/pl-scratch")],
      None,
    ));
    conversation.apply_event(tool_call(
      "edit",
      " EDIT ",
      ToolKind::Edit,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/tmp/pl-scratch")],
      None,
    ));

    let labels = conversation
      .items()
      .iter()
      .filter_map(|item| match item {
        TranscriptItem::ToolCall(row) => Some(row.label(project_root)),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(labels, vec!["Read".to_owned(), "Edit".to_owned()]);
  }

  #[test]
  fn shell_without_details_uses_only_the_verb_and_has_no_space_before_colon() {
    let mut conversation = started();
    conversation.begin_prompt("Inspect");
    conversation.apply_event(tool_call(
      "shell",
      "",
      ToolKind::Execute,
      ToolCallStatus::InProgress,
      Vec::new(),
      None,
    ));
    conversation.apply_event(AcpEvent::PermissionRequested {
      request_id: 7,
      tool_call_id: ToolCallId::new("shell"),
      title: "Run".into(),
      diffs: vec![],
      options: vec![PermissionOption::new(
        "allow",
        "Allow once",
        PermissionOptionKind::AllowOnce,
      )],
    });

    let TranscriptItem::ToolCall(row) = &conversation.items()[1] else {
      panic!("expected a tool call row");
    };
    assert_eq!(row.label(Path::new(PROJECT_ROOT)), "Run");
    let TranscriptItem::Permission(card) = &conversation.items()[2] else {
      panic!("expected a permission card");
    };
    assert_eq!(card.title, "Run");

    conversation.answer_permission(7, "allow".into());
    let TranscriptItem::Permission(card) = &conversation.items()[2] else {
      panic!("expected a permission card");
    };
    assert_eq!(card.result_line().as_deref(), Some("Run: Allow once"));
  }

  #[test]
  fn tool_kinds_map_to_verbs() {
    for (kind, verb) in [
      (ToolKind::Read, "Read"),
      (ToolKind::Edit, "Edit"),
      (ToolKind::Delete, "Delete"),
      (ToolKind::Move, "Move"),
      (ToolKind::Search, "Search"),
      (ToolKind::Execute, "Run"),
      (ToolKind::Think, "Think"),
      (ToolKind::Fetch, "Fetch"),
      (ToolKind::SwitchMode, "Tool"),
      (ToolKind::Other, "Tool"),
    ] {
      let row = ToolCallRow {
        id: ToolCallId::new("call"),
        title: "file".into(),
        kind,
        locations: Vec::new(),
        state: ToolCallState::Running,
        command: None,
        diffs: Vec::new(),
      };
      assert_eq!(row.verb(), verb);
    }
  }

  #[test]
  fn permission_cards_use_linked_tool_call_title_or_request_title() {
    let mut conversation = started();
    conversation.begin_prompt("Edit a file");
    conversation.apply_event(tool_call(
      "call",
      "Edit file",
      ToolKind::Edit,
      ToolCallStatus::InProgress,
      vec![PathBuf::from("/project/src/main.rs")],
      None,
    ));
    conversation.apply_event(request_for(1, "call", "/tmp/pl-scratch/perm-test.txt"));
    conversation.apply_event(request_for(2, "other", "Write file"));

    let TranscriptItem::Permission(linked) = &conversation.items()[2] else {
      panic!("expected a permission card");
    };
    assert_eq!(linked.title, "Edit src/main.rs");
    let TranscriptItem::Permission(fallback) = &conversation.items()[3] else {
      panic!("expected a permission card");
    };
    assert_eq!(fallback.title, "Write file");

    assert_eq!(
      conversation.answer_permission(1, "allow".into()),
      EventEffect::SelectPermission {
        request_id: 1,
        option_id: "allow".into(),
      }
    );
    let TranscriptItem::Permission(linked) = &conversation.items()[2] else {
      panic!("expected a permission card");
    };
    assert_eq!(
      linked.result_line().as_deref(),
      Some("Edit src/main.rs: Yes")
    );
  }

  #[test]
  fn cancelled_turn_adds_stopped_and_cancels_running_tool_calls() {
    let mut conversation = started();
    conversation.begin_prompt("Work");
    conversation.apply_event(request(1, "Write file"));
    conversation.apply_event(tool_call(
      "running",
      "Run",
      ToolKind::Execute,
      ToolCallStatus::InProgress,
      Vec::new(),
      None,
    ));
    conversation.apply_event(tool_call(
      "done",
      "Read",
      ToolKind::Read,
      ToolCallStatus::Completed,
      Vec::new(),
      None,
    ));

    assert_eq!(
      conversation.apply_event(AcpEvent::TurnEnded {
        stop_reason: StopReason::Cancelled,
      }),
      EventEffect::RefreshSessions
    );
    assert_eq!(conversation.status(), SessionStatus::Ready);
    assert_eq!(
      conversation.items().last(),
      Some(&TranscriptItem::Notice("Stopped".into()))
    );
    let states = conversation
      .items()
      .iter()
      .filter_map(|item| match item {
        TranscriptItem::ToolCall(row) => Some((row.id.to_string(), row.state)),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(
      states,
      vec![
        ("running".to_owned(), ToolCallState::Cancelled),
        ("done".to_owned(), ToolCallState::Done),
      ]
    );
    let TranscriptItem::Permission(card) = &conversation.items()[1] else {
      panic!("expected a permission card");
    };
    assert_eq!(card.outcome, PermissionOutcome::Cancelled);
  }

  #[test]
  fn stop_only_requests_cancel_while_working_once() {
    let mut conversation = started();
    assert_eq!(conversation.request_stop(), EventEffect::None);

    conversation.begin_prompt("Work");
    assert_eq!(conversation.request_stop(), EventEffect::CancelTurn);
    assert_eq!(conversation.request_stop(), EventEffect::None);

    conversation.apply_event(AcpEvent::TurnEnded {
      stop_reason: StopReason::Cancelled,
    });
    assert_eq!(conversation.request_stop(), EventEffect::None);

    conversation.begin_prompt("Again");
    assert_eq!(conversation.request_stop(), EventEffect::CancelTurn);
  }

  #[test]
  fn restart_keeps_the_transcript_and_adds_a_divider() {
    let mut conversation = started();
    conversation.begin_prompt("Hello");
    conversation.apply_event(AcpEvent::AgentMessageChunk("Hi".into()));
    conversation.apply_event(AcpEvent::Exited);

    conversation.restart();

    assert_eq!(conversation.status(), SessionStatus::Starting);
    let effect = conversation.apply_event(initialized());
    assert_eq!(effect, EventEffect::None);
    assert_eq!(conversation.status(), SessionStatus::Ready);
    assert_eq!(
      conversation.items(),
      &[
        TranscriptItem::User("Hello".into()),
        TranscriptItem::Agent("Hi".into()),
        TranscriptItem::Divider("New session".into()),
      ]
    );
  }

  #[test]
  fn not_installed_has_no_restart_action() {
    let conversation = Conversation::not_installed(PROJECT_ROOT);
    assert_eq!(conversation.status(), SessionStatus::NotInstalled);
    assert_eq!(conversation.status().label(None), "No agent is ready.");
    assert!(!conversation.status().can_restart());
  }
}
