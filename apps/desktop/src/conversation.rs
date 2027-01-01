//! Conversation transcript and session status, independent of the desktop UI.
//!
//! The view owns the ACP client and transport; this module owns what changed
//! and what the user should see.

use plintel_acp::AcpEvent;

/// Guidance shown when the agent requires authentication.
pub const AUTH_REQUIRED_MESSAGE: &str = "OpenCode needs you to sign in. Run `opencode auth login` in a terminal, then restart the session.";

/// Lifecycle state of the agent session currently shown by the view.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SessionStatus {
  /// The agent process is launching and creating a session.
  #[default]
  Starting,
  /// The session is open and accepts a prompt.
  Ready,
  /// A prompt is being answered.
  Working,
  /// No OpenCode executable was detected.
  NotInstalled,
  /// OpenCode asked for credentials and cannot continue.
  AuthRequired,
  /// The agent process exited.
  Exited,
}

impl SessionStatus {
  /// Interface copy for this status.
  pub const fn label(self) -> &'static str {
    match self {
      Self::Starting => "Starting OpenCode…",
      Self::Ready => "Ready",
      Self::Working => "Working…",
      Self::NotInstalled => "OpenCode isn't installed.",
      Self::AuthRequired => AUTH_REQUIRED_MESSAGE,
      Self::Exited => "OpenCode stopped.",
    }
  }

  /// Whether a fresh session can be started from this status.
  pub const fn can_restart(self) -> bool {
    matches!(self, Self::AuthRequired | Self::Exited)
  }
}

/// One entry in the conversation transcript.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TranscriptItem {
  /// A message typed by the user.
  User(String),
  /// Plain text streamed by the agent.
  Agent(String),
  /// A muted informational notice.
  Notice(String),
  /// An error message.
  Error(String),
  /// A visual break between sessions.
  Divider(String),
}

/// Work the caller must perform after applying an event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventEffect {
  /// Nothing further is needed.
  None,
  /// Decline this permission request immediately.
  DeclinePermission(u64),
}

/// Retained conversation state for one project view.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Conversation {
  status: SessionStatus,
  items: Vec<TranscriptItem>,
  active_agent: Option<usize>,
}

impl Conversation {
  /// Starts a new conversation that waits for its first session.
  pub fn new() -> Self {
    Self::default()
  }

  /// Represents a project opened without an installed OpenCode executable.
  pub fn not_installed() -> Self {
    Self {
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

  /// Records a user prompt immediately and marks the turn as running.
  pub fn begin_prompt(&mut self, text: impl Into<String>) {
    self.items.push(TranscriptItem::User(text.into()));
    self.active_agent = None;
    self.status = SessionStatus::Working;
  }

  /// Keeps the transcript and starts a fresh session below a divider.
  pub fn restart(&mut self) {
    self
      .items
      .push(TranscriptItem::Divider("New session".into()));
    self.active_agent = None;
    self.status = SessionStatus::Starting;
  }

  /// Applies one agent event to the transcript and status.
  pub fn apply_event(&mut self, event: AcpEvent) -> EventEffect {
    match event {
      AcpEvent::Initialized { .. }
      | AcpEvent::AgentThoughtChunk(_)
      | AcpEvent::ToolCall { .. }
      | AcpEvent::ToolCallUpdate { .. } => EventEffect::None,
      AcpEvent::SessionStarted { .. } => {
        if self.status == SessionStatus::Starting {
          self.status = SessionStatus::Ready;
        }
        EventEffect::None
      }
      AcpEvent::AgentMessageChunk(text) => {
        self.append_agent_text(&text);
        EventEffect::None
      }
      AcpEvent::PermissionRequested {
        request_id, title, ..
      } => {
        self.items.push(TranscriptItem::Notice(format!(
          "OpenCode asked for permission: {title}. Declined; permission prompts come in a later version."
        )));
        EventEffect::DeclinePermission(request_id)
      }
      AcpEvent::TurnEnded { .. } => {
        self.status = SessionStatus::Ready;
        self.active_agent = None;
        EventEffect::None
      }
      AcpEvent::AuthRequired { .. } => {
        self.status = SessionStatus::AuthRequired;
        self.active_agent = None;
        EventEffect::None
      }
      AcpEvent::Error(message) => {
        self.items.push(TranscriptItem::Error(message));
        if self.status == SessionStatus::Working {
          self.status = SessionStatus::Ready;
        }
        EventEffect::None
      }
      AcpEvent::Exited => {
        // The worker emits `Exited` after reporting `AuthRequired`; the sign-in
        // state, not a stopped process, is what the user must act on.
        if !matches!(
          self.status,
          SessionStatus::AuthRequired | SessionStatus::Exited
        ) {
          self.status = SessionStatus::Exited;
        }
        self.active_agent = None;
        EventEffect::None
      }
    }
  }

  fn append_agent_text(&mut self, text: &str) {
    if let Some(index) = self.active_agent
      && let Some(TranscriptItem::Agent(message)) = self.items.get_mut(index)
    {
      message.push_str(text);
      return;
    }
    let index = self.items.len();
    self.items.push(TranscriptItem::Agent(text.to_owned()));
    self.active_agent = Some(index);
  }
}

#[cfg(test)]
mod tests {
  use plintel_acp::{AcpEvent, StopReason, ToolCallId, ToolCallStatus};

  use super::{AUTH_REQUIRED_MESSAGE, Conversation, EventEffect, SessionStatus, TranscriptItem};

  fn started() -> Conversation {
    let mut conversation = Conversation::new();
    let effect = conversation.apply_event(AcpEvent::SessionStarted {
      session_id: "session".into(),
    });
    assert_eq!(effect, EventEffect::None);
    assert_eq!(conversation.status(), SessionStatus::Ready);
    conversation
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

    assert_eq!(effect, EventEffect::None);
    assert_eq!(conversation.status(), SessionStatus::Ready);
  }

  #[test]
  fn auth_required_sets_the_state_and_survives_process_exit() {
    let mut conversation = started();

    let effect = conversation.apply_event(AcpEvent::AuthRequired {
      message: "details from the agent".into(),
    });
    assert_eq!(effect, EventEffect::None);
    assert_eq!(conversation.status(), SessionStatus::AuthRequired);
    assert_eq!(conversation.status().label(), AUTH_REQUIRED_MESSAGE);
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
    assert_eq!(conversation.status().label(), "OpenCode stopped.");
    assert!(conversation.status().can_restart());
  }

  #[test]
  fn permission_request_adds_a_notice_and_declines() {
    let mut conversation = started();
    conversation.begin_prompt("Run a command");
    conversation.apply_event(AcpEvent::AgentMessageChunk("Before ".into()));

    let effect = conversation.apply_event(AcpEvent::PermissionRequested {
      request_id: 42,
      title: "Run ls".into(),
      options: Vec::new(),
    });

    assert_eq!(effect, EventEffect::DeclinePermission(42));
    assert_eq!(
      conversation.items(),
      &[
        TranscriptItem::User("Run a command".into()),
        TranscriptItem::Agent("Before ".into()),
        TranscriptItem::Notice(
          "OpenCode asked for permission: Run ls. Declined; permission prompts come in a later version."
            .into()
        ),
      ]
    );

    conversation.apply_event(AcpEvent::AgentMessageChunk("after".into()));
    assert_eq!(
      conversation.items()[1],
      TranscriptItem::Agent("Before after".into())
    );
  }

  #[test]
  fn ignored_events_change_nothing() {
    let mut conversation = started();
    conversation.begin_prompt("Hello");
    conversation.apply_event(AcpEvent::AgentMessageChunk("Hi".into()));
    let before = conversation.clone();

    for event in [
      AcpEvent::Initialized {
        agent_name: None,
        agent_version: None,
        auth_methods: Vec::new(),
      },
      AcpEvent::AgentThoughtChunk("thinking".into()),
      AcpEvent::ToolCall {
        id: ToolCallId::new("call"),
        title: "Read file".into(),
        status: ToolCallStatus::InProgress,
      },
      AcpEvent::ToolCallUpdate {
        id: ToolCallId::new("call"),
        status: Some(ToolCallStatus::Completed),
      },
    ] {
      assert_eq!(conversation.apply_event(event), EventEffect::None);
      assert_eq!(conversation, before);
    }
  }

  #[test]
  fn restart_keeps_the_transcript_and_adds_a_divider() {
    let mut conversation = started();
    conversation.begin_prompt("Hello");
    conversation.apply_event(AcpEvent::AgentMessageChunk("Hi".into()));
    conversation.apply_event(AcpEvent::Exited);

    conversation.restart();

    assert_eq!(conversation.status(), SessionStatus::Starting);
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
    let conversation = Conversation::not_installed();
    assert_eq!(conversation.status(), SessionStatus::NotInstalled);
    assert_eq!(conversation.status().label(), "OpenCode isn't installed.");
    assert!(!conversation.status().can_restart());
  }
}
