use plintel_core::protocol::{EventPayload as Payload, PendingPermission, PermissionOutcome};

use crate::{
  MobileConnectionState, MobileEvent, MobileExitReason, MobilePermissionStatus as Permission,
  MobileSessionInfo, MobileSessionState as State, MobileTranscriptItem as Item,
  MobileTranscriptSnapshot, error::redact,
};

pub(crate) struct Transcript {
  pub snapshot: MobileTranscriptSnapshot,
  previous_chunk: bool,
}

impl Permission {
  fn unresolved(&self) -> bool {
    matches!(self, Self::Pending | Self::Sending)
  }
}

impl Transcript {
  pub fn new(session: &MobileSessionInfo) -> Self {
    Self {
      snapshot: MobileTranscriptSnapshot {
        host_session_id: session.host_session_id.clone(),
        session_id: session.session_id.clone(),
        status: session.status,
        connection: MobileConnectionState::Connected,
        items: Vec::new(),
        pending_permission_count: 0,
        exit_reason: None,
      },
      previous_chunk: false,
    }
  }

  pub fn begin_prompt(&mut self, text: String) {
    self.previous_chunk = false;
    self.apply(Payload::UserMessageChunk { text });
    self.previous_chunk = false;
  }

  pub fn apply(&mut self, payload: Payload) -> Option<MobileEvent> {
    let merge = self.previous_chunk;
    self.previous_chunk = matches!(
      payload,
      Payload::UserMessageChunk { .. }
        | Payload::AgentMessageChunk { .. }
        | Payload::AgentThoughtChunk { .. }
    );
    let snapshot = &mut self.snapshot;
    if self.previous_chunk
      || matches!(
        payload,
        Payload::ToolCall { .. }
          | Payload::ToolCallUpdate { .. }
          | Payload::PermissionRequested { .. }
      )
    {
      snapshot.status = State::Running;
    }
    let items = &mut snapshot.items;
    let id = items.len() as u64;
    match payload {
      Payload::Heartbeat | Payload::Notification { .. } => {}
      Payload::Initialized { .. } => {
        if snapshot.status == State::Starting {
          snapshot.status = State::Ready;
        }
      }
      Payload::SessionStarted { session_id } => snapshot.session_id = Some(session_id),
      Payload::SessionLoaded { session_id } => {
        snapshot.session_id = Some(session_id);
        snapshot.status = State::Ready;
      }
      Payload::UserMessageChunk { text } => {
        if merge && let Some(Item::UserMessage { text: last, .. }) = items.last_mut() {
          last.push_str(&text);
        } else {
          items.push(Item::UserMessage { id, text });
        }
      }
      Payload::AgentMessageChunk { text } => {
        if merge && let Some(Item::AgentMessage { text: last, .. }) = items.last_mut() {
          last.push_str(&text);
        } else {
          items.push(Item::AgentMessage { id, text });
        }
      }
      Payload::AgentThoughtChunk { text } => {
        if merge && let Some(Item::AgentThought { text: last, .. }) = items.last_mut() {
          last.push_str(&text);
        } else {
          items.push(Item::AgentThought { id, text });
        }
      }
      Payload::ToolCall {
        id,
        title,
        kind,
        status,
        locations,
        command,
        diffs,
      } => {
        let index = self.tool_index(&id);
        self.snapshot.items[index] = Item::ToolCall {
          id,
          title,
          kind,
          status,
          locations,
          command,
          diffs: convert(diffs),
        };
      }
      Payload::ToolCallUpdate {
        id,
        title,
        kind,
        status,
        locations,
        command,
        diffs,
      } => {
        let index = self.tool_index(&id);
        if let Item::ToolCall {
          title: old_title,
          kind: old_kind,
          status: old_status,
          locations: old_locations,
          command: old_command,
          diffs: old_diffs,
          ..
        } = &mut self.snapshot.items[index]
        {
          if let Some(title) = title {
            *old_title = title;
          }
          if let Some(kind) = kind {
            *old_kind = kind;
          }
          if let Some(status) = status {
            *old_status = status;
          }
          if let Some(locations) = locations {
            *old_locations = locations;
          }
          if command.is_some() {
            *old_command = command;
          }
          if let Some(diffs) = diffs {
            *old_diffs = convert(diffs);
          }
        }
      }
      Payload::PermissionRequested {
        request_id,
        tool_call_id,
        title,
        options,
        diffs,
      } => {
        self.upsert(PendingPermission {
          request_id,
          tool_call_id,
          title,
          options,
          diffs,
        });
      }
      Payload::PermissionResolved {
        request_id,
        outcome,
        option_id,
      } => {
        if let Some(Item::Permission {
          options,
          status,
          diffs,
          ..
        }) = self.permission(request_id)
        {
          *status = match outcome {
            PermissionOutcome::Cancelled => Permission::Cancelled,
            PermissionOutcome::Selected => {
              let option_name = option_id
                .map(|id| {
                  options
                    .iter()
                    .find(|o| o.option_id == id)
                    .map(|o| o.name.clone())
                    .unwrap_or(id)
                })
                .unwrap_or_default();
              if matches!(status, Permission::AnsweredElsewhere { .. }) {
                Permission::AnsweredElsewhere {
                  option_name: Some(option_name),
                }
              } else {
                Permission::Answered { option_name }
              }
            }
          };
          diffs.clear();
          self.count_pending();
        }
      }
      Payload::ReplayGap {
        requested_after_seq,
        earliest_available_seq,
        latest_seq,
      } => {
        items.push(Item::Notice {
          id,
          text: "Earlier events were skipped because the host no longer retains them.".into(),
        });
        return Some(MobileEvent::ReplayGap {
          host_session_id: snapshot.host_session_id.clone(),
          requested_after_seq,
          earliest_available_seq,
          latest_seq,
        });
      }
      Payload::AuthRequired { message } | Payload::Error { message } => {
        let message = redact(message);
        items.push(Item::Error {
          id,
          message: message.clone(),
        });
        if snapshot.status != State::Exited {
          snapshot.status = State::Ready;
        }
        return Some(MobileEvent::Error { message });
      }
      Payload::TurnEnded { .. } => {
        if snapshot.status != State::Exited {
          snapshot.status = State::Ready;
        }
      }
      Payload::Exited { reason } => return Some(self.exit(reason.into())),
    }
    None
  }

  pub fn exit(&mut self, reason: MobileExitReason) -> MobileEvent {
    self.snapshot.status = State::Exited;
    self.snapshot.exit_reason = Some(reason);
    self.reconcile(Vec::new());
    MobileEvent::SessionExited {
      host_session_id: self.snapshot.host_session_id.clone(),
      reason,
    }
  }

  fn tool_index(&mut self, id: &str) -> usize {
    let items = &mut self.snapshot.items;
    if let Some(index) = items
      .iter()
      .position(|item| matches!(item, Item::ToolCall { id: key, .. } if key == id))
    {
      return index;
    }
    items.push(Item::ToolCall {
      id: id.into(),
      title: id.into(),
      kind: "other".into(),
      status: "pending".into(),
      locations: Vec::new(),
      command: None,
      diffs: Vec::new(),
    });
    items.len() - 1
  }

  fn permission(&mut self, id: u64) -> Option<&mut Item> {
    self
      .snapshot
      .items
      .iter_mut()
      .find(|item| matches!(item, Item::Permission { request_id, .. } if *request_id == id))
  }

  fn upsert(&mut self, request: PendingPermission) {
    let existing = self.permission(request.request_id);
    let status = if matches!(
      existing,
      Some(Item::Permission {
        status: Permission::Sending,
        ..
      })
    ) {
      Permission::Sending
    } else {
      Permission::Pending
    };
    let item = Item::Permission {
      request_id: request.request_id,
      tool_call_id: request.tool_call_id,
      title: request.title,
      options: convert(request.options),
      diffs: convert(request.diffs),
      status,
    };
    if let Some(existing) = existing {
      *existing = item;
    } else {
      self.snapshot.items.push(item);
    }
    self.count_pending();
  }

  fn count_pending(&mut self) {
    self.snapshot.pending_permission_count = self
      .snapshot
      .items
      .iter()
      .filter(|item| matches!(item, Item::Permission { status, .. } if status.unresolved()))
      .count() as u64;
  }

  pub fn reconcile(&mut self, pending: Vec<PendingPermission>) {
    for item in &mut self.snapshot.items {
      if let Item::Permission {
        request_id,
        status,
        diffs,
        ..
      } = item
        && status.unresolved()
        && !pending.iter().any(|p| p.request_id == *request_id)
      {
        *status = Permission::Cancelled;
        diffs.clear();
      }
    }
    self.count_pending();
    for permission in pending {
      self.upsert(permission);
    }
  }

  pub fn sending(&mut self, id: u64, sending: bool) {
    if let Some(Item::Permission { status, .. }) = self.permission(id)
      && status.unresolved()
    {
      *status = if sending {
        Permission::Sending
      } else {
        Permission::Pending
      };
    }
  }

  pub fn conflict(&mut self, id: u64) -> MobileEvent {
    if let Some(Item::Permission { status, diffs, .. }) = self.permission(id) {
      let option_name = match status {
        Permission::Answered { option_name } => Some(option_name.clone()),
        Permission::AnsweredElsewhere { option_name } => option_name.clone(),
        _ => None,
      };
      *status = Permission::AnsweredElsewhere { option_name };
      diffs.clear();
      self.count_pending();
    }
    MobileEvent::PermissionConflict {
      host_session_id: self.snapshot.host_session_id.clone(),
      request_id: id,
    }
  }
}

pub(crate) fn convert<T, U: From<T>>(values: Vec<T>) -> Vec<U> {
  values.into_iter().map(Into::into).collect()
}

#[cfg(test)]
mod tests {
  use plintel_core::protocol::{ExitReason, PermissionOptionInfo, WireFileDiff};

  use crate::MobileFileDiff;

  use super::*;

  fn session() -> MobileSessionInfo {
    MobileSessionInfo {
      host_session_id: "s".into(),
      project: "/p".into(),
      agent: crate::MobileAgentKind::OpenCode,
      status: State::Starting,
      last_seq: 0,
      subscribers: 1,
      session_id: None,
      pending_permissions: 0,
    }
  }

  fn transcript() -> Transcript {
    Transcript::new(&session())
  }

  fn options() -> Vec<PermissionOptionInfo> {
    vec![PermissionOptionInfo {
      option_id: "allow".into(),
      name: "Allow".into(),
      kind: "allow_once".into(),
    }]
  }

  fn diff() -> WireFileDiff {
    WireFileDiff {
      path: "a".into(),
      old_text: Some("old".into()),
      new_text: "new".into(),
    }
  }

  fn request(id: u64, diffs: Vec<WireFileDiff>) -> Payload {
    Payload::PermissionRequested {
      request_id: id,
      tool_call_id: "edit".into(),
      title: "Write file".into(),
      options: options(),
      diffs,
    }
  }

  #[test]
  fn chunks_merge_only_with_same_kind() {
    let mut t = transcript();
    t.apply(Payload::UserMessageChunk { text: "Hel".into() });
    t.apply(Payload::UserMessageChunk { text: "lo".into() });
    t.apply(Payload::AgentMessageChunk { text: "Wor".into() });
    t.apply(Payload::AgentMessageChunk { text: "ld".into() });
    t.apply(Payload::AgentThoughtChunk {
      text: "Think".into(),
    });
    t.apply(Payload::AgentThoughtChunk { text: "ing".into() });
    assert_eq!(
      t.snapshot.items,
      vec![
        Item::UserMessage {
          id: 0,
          text: "Hello".into()
        },
        Item::AgentMessage {
          id: 1,
          text: "World".into()
        },
        Item::AgentThought {
          id: 2,
          text: "Thinking".into()
        },
      ]
    );
  }

  #[test]
  fn tool_call_inserts_then_merges_partial_updates() {
    let mut t = transcript();
    t.apply(Payload::ToolCall {
      id: "edit".into(),
      title: "Edit file".into(),
      kind: "edit".into(),
      status: "in_progress".into(),
      locations: vec!["a".into()],
      command: None,
      diffs: vec![],
    });
    t.apply(Payload::ToolCallUpdate {
      id: "edit".into(),
      title: None,
      kind: None,
      status: Some("completed".into()),
      locations: None,
      command: Some("ls".into()),
      diffs: Some(vec![diff()]),
    });
    let Item::ToolCall {
      id,
      title,
      kind,
      status,
      locations,
      command,
      diffs,
    } = &t.snapshot.items[0]
    else {
      panic!("expected a tool call");
    };
    assert_eq!(id, "edit");
    assert_eq!(title, "Edit file");
    assert_eq!(kind, "edit");
    assert_eq!(status, "completed");
    assert_eq!(locations, &vec!["a".to_string()]);
    assert_eq!(command, &Some("ls".to_string()));
    assert_eq!(
      diffs,
      &vec![MobileFileDiff {
        path: "a".into(),
        old_text: Some("old".into()),
        new_text: "new".into(),
      }]
    );
  }

  #[test]
  fn unseen_tool_call_update_inserts_a_fallback() {
    let mut t = transcript();
    t.apply(Payload::ToolCallUpdate {
      id: "call".into(),
      title: Some("Later".into()),
      kind: Some("execute".into()),
      status: Some("completed".into()),
      locations: None,
      command: None,
      diffs: None,
    });
    assert!(matches!(
      &t.snapshot.items[0],
      Item::ToolCall {
        id,
        status,
        ..
      } if id == "call" && status == "completed"
    ));
  }

  #[test]
  fn permission_lifecycle_moves_through_sending_to_answered() {
    let mut t = transcript();
    t.apply(request(7, vec![diff()]));
    assert!(matches!(
      &t.snapshot.items[0],
      Item::Permission {
        request_id: 7,
        status: Permission::Pending,
        diffs,
        ..
      } if diffs.len() == 1
    ));
    assert_eq!(t.snapshot.pending_permission_count, 1);

    t.sending(7, true);
    assert!(matches!(
      &t.snapshot.items[0],
      Item::Permission {
        status: Permission::Sending,
        ..
      }
    ));

    t.apply(Payload::PermissionResolved {
      request_id: 7,
      outcome: PermissionOutcome::Selected,
      option_id: Some("allow".into()),
    });
    assert!(matches!(
      &t.snapshot.items[0],
      Item::Permission {
        status: Permission::Answered { option_name },
        diffs,
        ..
      } if option_name.as_str() == "Allow" && diffs.is_empty()
    ));
    assert_eq!(t.snapshot.pending_permission_count, 0);
  }

  #[test]
  fn conflict_records_winning_choice_either_order() {
    // Conflict arrives before the host broadcasts the resolution.
    let mut t = transcript();
    t.apply(request(7, vec![]));
    t.sending(7, true);
    let event = t.conflict(7);
    assert!(matches!(
      event,
      MobileEvent::PermissionConflict { request_id: 7, .. }
    ));
    assert!(matches!(
      &t.snapshot.items[0],
      Item::Permission {
        status: Permission::AnsweredElsewhere { option_name: None },
        ..
      }
    ));
    t.apply(Payload::PermissionResolved {
      request_id: 7,
      outcome: PermissionOutcome::Selected,
      option_id: Some("allow".into()),
    });
    assert!(matches!(
      &t.snapshot.items[0],
      Item::Permission {
        status: Permission::AnsweredElsewhere {
          option_name: Some(name)
        },
        ..
      } if name.as_str() == "Allow"
    ));

    // Resolution broadcasts first, then the conflict response returns.
    let mut t = transcript();
    t.apply(request(7, vec![]));
    t.apply(Payload::PermissionResolved {
      request_id: 7,
      outcome: PermissionOutcome::Selected,
      option_id: Some("allow".into()),
    });
    t.conflict(7);
    assert!(matches!(
      &t.snapshot.items[0],
      Item::Permission {
        status: Permission::AnsweredElsewhere {
          option_name: Some(name)
        },
        ..
      } if name.as_str() == "Allow"
    ));
  }

  #[test]
  fn cancelled_outcome_clears_diffs() {
    let mut t = transcript();
    t.apply(request(7, vec![diff()]));
    t.apply(Payload::PermissionResolved {
      request_id: 7,
      outcome: PermissionOutcome::Cancelled,
      option_id: None,
    });
    assert!(matches!(
      &t.snapshot.items[0],
      Item::Permission {
        status: Permission::Cancelled,
        diffs,
        ..
      } if diffs.is_empty()
    ));
  }

  #[test]
  fn replay_gap_adds_notice_and_reconciles_snapshot() {
    let mut t = transcript();
    t.apply(request(1, vec![]));
    t.apply(request(2, vec![]));
    let event = t.apply(Payload::ReplayGap {
      requested_after_seq: 0,
      earliest_available_seq: 5,
      latest_seq: 9,
    });
    assert!(matches!(event, Some(MobileEvent::ReplayGap { .. })));
    assert!(
      t.snapshot
        .items
        .iter()
        .any(|item| matches!(item, Item::Notice { .. }))
    );

    t.reconcile(vec![PendingPermission {
      request_id: 1,
      tool_call_id: "edit".into(),
      title: "Write file".into(),
      options: options(),
      diffs: vec![],
    }]);
    assert!(matches!(
      &t.snapshot.items[0],
      Item::Permission {
        request_id: 1,
        status: Permission::Pending,
        ..
      }
    ));
    assert!(matches!(
      &t.snapshot.items[1],
      Item::Permission {
        request_id: 2,
        status: Permission::Cancelled,
        ..
      }
    ));
    assert_eq!(t.snapshot.pending_permission_count, 1);
  }

  #[test]
  fn reconcile_cancels_stale_sending_requests() {
    let mut t = transcript();
    t.apply(request(1, vec![]));
    t.sending(1, true);
    t.reconcile(Vec::new());
    assert!(matches!(
      &t.snapshot.items[0],
      Item::Permission {
        status: Permission::Cancelled,
        ..
      }
    ));
    assert_eq!(t.snapshot.pending_permission_count, 0);
  }

  #[test]
  fn exit_cancels_pending_and_sets_state() {
    let mut t = transcript();
    t.apply(request(1, vec![diff()]));
    let event = t.apply(Payload::Exited {
      reason: ExitReason::Stopped,
    });
    assert!(matches!(
      event,
      Some(MobileEvent::SessionExited {
        reason: MobileExitReason::Stopped,
        ..
      })
    ));
    assert_eq!(t.snapshot.status, State::Exited);
    assert_eq!(t.snapshot.exit_reason, Some(MobileExitReason::Stopped));
    assert!(matches!(
      &t.snapshot.items[0],
      Item::Permission {
        status: Permission::Cancelled,
        ..
      }
    ));
    assert_eq!(t.snapshot.pending_permission_count, 0);
  }

  #[test]
  fn turn_ended_returns_to_ready_but_not_after_exit() {
    let mut t = transcript();
    t.apply(Payload::TurnEnded {
      stop_reason: "end_turn".into(),
    });
    assert_eq!(t.snapshot.status, State::Ready);
    t.exit(MobileExitReason::Stopped);
    t.apply(Payload::TurnEnded {
      stop_reason: "end_turn".into(),
    });
    assert_eq!(t.snapshot.status, State::Exited);
  }
}
