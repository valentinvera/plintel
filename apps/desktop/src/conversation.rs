//! Conversation transcript and session status, independent of the desktop UI.
//!
//! The view owns the ACP client and transport; this module owns what changed
//! and what the user should see.

use plintel_acp::{AcpEvent, PermissionOptionId, PermissionOptionKind};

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
  pub outcome: PermissionOutcome,
}

impl PermissionCard {
  /// The muted one-line record for a resolved card, or `None` while pending.
  pub fn result_line(&self) -> Option<String> {
    match &self.outcome {
      PermissionOutcome::Pending => None,
      PermissionOutcome::Answered { option_name } => Some(format!("{}: {option_name}", self.title)),
      PermissionOutcome::Cancelled => Some(format!("{}: cancelled", self.title)),
    }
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
  /// An inline permission request card or its resolved record.
  Permission(PermissionCard),
  /// A visual break between sessions.
  Divider(String),
}

/// Work the caller must perform after applying an event or answering a card.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EventEffect {
  /// Nothing further is needed.
  None,
  /// Send the selected option to the agent for this request.
  SelectPermission {
    request_id: u64,
    option_id: PermissionOptionId,
  },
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
    self.cancel_pending_permissions();
    self
      .items
      .push(TranscriptItem::Divider("New session".into()));
    self.active_agent = None;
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
        card.outcome = PermissionOutcome::Cancelled;
      }
    }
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
        request_id,
        title,
        options,
      } => {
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
        self.items.push(TranscriptItem::Permission(PermissionCard {
          request_id,
          title,
          options,
          outcome: PermissionOutcome::Pending,
        }));
        EventEffect::None
      }
      AcpEvent::TurnEnded { .. } => {
        self.cancel_pending_permissions();
        self.status = SessionStatus::Ready;
        self.active_agent = None;
        EventEffect::None
      }
      AcpEvent::AuthRequired { .. } => {
        self.cancel_pending_permissions();
        self.status = SessionStatus::AuthRequired;
        self.active_agent = None;
        EventEffect::None
      }
      AcpEvent::Error(message) => {
        self.cancel_pending_permissions();
        self.items.push(TranscriptItem::Error(message));
        if self.status == SessionStatus::Working {
          self.status = SessionStatus::Ready;
        }
        EventEffect::None
      }
      AcpEvent::Exited => {
        self.cancel_pending_permissions();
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
  use plintel_acp::{
    AcpEvent, PermissionOption, PermissionOptionKind, StopReason, ToolCallId, ToolCallStatus,
  };

  use super::{
    AUTH_REQUIRED_MESSAGE, Conversation, EventEffect, PermissionCard, PermissionChoice,
    PermissionOutcome, SessionStatus, TranscriptItem,
  };

  fn permission_options() -> Vec<PermissionOption> {
    vec![
      PermissionOption::new("deny", "No", PermissionOptionKind::RejectOnce),
      PermissionOption::new("allow", "Yes", PermissionOptionKind::AllowOnce),
    ]
  }

  fn request(id: u64, title: &str) -> AcpEvent {
    AcpEvent::PermissionRequested {
      request_id: id,
      title: title.into(),
      options: permission_options(),
    }
  }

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
