//! Translate the host's v1 wire values back to the conversation's ACP vocabulary.

use std::path::PathBuf;

use plintel_acp::{
  AcpEvent, FileDiff, PermissionOption, PermissionOptionKind, StopReason, ToolCallStatus, ToolKind,
};
use plintel_client::{Progress, SessionCursor};
use plintel_core::protocol::{EventPayload, PendingPermission, ServerFrame, WireFileDiff};

use super::BackendEvent;

fn tool_kind(kind: &str) -> ToolKind {
  match kind {
    "read" => ToolKind::Read,
    "edit" => ToolKind::Edit,
    "delete" => ToolKind::Delete,
    "move" => ToolKind::Move,
    "search" => ToolKind::Search,
    "execute" => ToolKind::Execute,
    "think" => ToolKind::Think,
    "fetch" => ToolKind::Fetch,
    "switch_mode" => ToolKind::SwitchMode,
    _ => ToolKind::Other,
  }
}

fn tool_status(status: &str) -> ToolCallStatus {
  match status {
    "completed" => ToolCallStatus::Completed,
    "failed" => ToolCallStatus::Failed,
    "in_progress" => ToolCallStatus::InProgress,
    _ => ToolCallStatus::Pending,
  }
}

fn paths(locations: Vec<String>) -> Vec<PathBuf> {
  locations.into_iter().map(PathBuf::from).collect()
}

fn file_diffs(diffs: Vec<WireFileDiff>) -> Vec<FileDiff> {
  diffs
    .into_iter()
    .map(|diff| FileDiff {
      path: diff.path.into(),
      old_text: diff.old_text,
      new_text: diff.new_text,
    })
    .collect()
}

pub(crate) fn permission_request(request: PendingPermission) -> AcpEvent {
  let PendingPermission {
    request_id,
    tool_call_id,
    title,
    options,
    diffs,
  } = request;
  let options = options
    .into_iter()
    .filter_map(|option| {
      let kind = match option.kind.as_str() {
        "allow_once" => PermissionOptionKind::AllowOnce,
        "allow_always" => PermissionOptionKind::AllowAlways,
        "reject_once" => PermissionOptionKind::RejectOnce,
        "reject_always" => PermissionOptionKind::RejectAlways,
        // Never offer an option whose authorization scope we don't understand.
        _ => return None,
      };
      Some(PermissionOption::new(option.option_id, option.name, kind))
    })
    .collect();
  AcpEvent::PermissionRequested {
    request_id,
    tool_call_id: tool_call_id.into(),
    title,
    options,
    diffs: file_diffs(diffs),
  }
}

/// Record even session-scoped heartbeats, which can occupy a sequence number.
/// An unmarked hole requires resubscribing from the last contiguous position.
pub(super) fn convert(
  frame: ServerFrame,
  id: &str,
  cursor: &mut SessionCursor,
  pending: &mut Vec<PendingPermission>,
) -> Result<Option<BackendEvent>, MissingHistory> {
  if !matches!(&frame, ServerFrame::Event { host_session_id: Some(session), .. } if session == id) {
    return Ok(None);
  }
  let progress = cursor.record(&frame);
  let ServerFrame::Event { payload, .. } = frame else {
    return Ok(None);
  };
  match (progress, payload) {
    (Progress::Duplicate | Progress::Untracked, _) | (_, EventPayload::Heartbeat) => Ok(None),
    (
      Progress::Gap { .. },
      EventPayload::ReplayGap {
        earliest_available_seq,
        ..
      },
    ) => {
      // The gap marker and the first retained frame share the same sequence.
      cursor.reset(id, earliest_available_seq.saturating_sub(1));
      Ok(Some(BackendEvent::ReplayGap {
        pending_permissions: std::mem::take(pending),
      }))
    }
    (Progress::Gap { .. }, _) => Err(MissingHistory),
    (
      Progress::Applied,
      EventPayload::PermissionResolved {
        request_id,
        outcome,
        option_id,
      },
    ) => Ok(Some(BackendEvent::PermissionResolved {
      request_id,
      outcome,
      option_id,
    })),
    (Progress::Applied, EventPayload::Exited { reason }) => {
      Ok(Some(BackendEvent::RemoteExited(reason)))
    }
    (Progress::Applied, payload) => Ok(convert_acp(payload).map(BackendEvent::Acp)),
  }
}

#[derive(Debug)]
pub(super) struct MissingHistory;

fn convert_acp(payload: EventPayload) -> Option<AcpEvent> {
  Some(match payload {
    EventPayload::Initialized {
      agent_name,
      agent_version,
      can_load_sessions,
      can_list_sessions,
    } => AcpEvent::Initialized {
      agent_name,
      agent_version,
      auth_methods: Vec::new(),
      can_load_sessions,
      can_list_sessions,
    },
    EventPayload::SessionStarted { session_id } => AcpEvent::SessionStarted {
      session_id: session_id.into(),
    },
    EventPayload::SessionLoaded { session_id } => AcpEvent::SessionLoaded {
      session_id: session_id.into(),
    },
    EventPayload::UserMessageChunk { text } => AcpEvent::UserMessageChunk(text),
    EventPayload::AgentMessageChunk { text } => AcpEvent::AgentMessageChunk(text),
    EventPayload::AgentThoughtChunk { text } => AcpEvent::AgentThoughtChunk(text),
    EventPayload::ToolCall {
      id,
      title,
      kind,
      status,
      locations,
      command,
      diffs,
    } => AcpEvent::ToolCall {
      id: id.into(),
      title,
      kind: tool_kind(&kind),
      status: tool_status(&status),
      locations: paths(locations),
      command,
      diffs: file_diffs(diffs),
    },
    EventPayload::ToolCallUpdate {
      id,
      title,
      kind,
      status,
      locations,
      command,
      diffs,
    } => AcpEvent::ToolCallUpdate {
      id: id.into(),
      title,
      kind: kind.as_deref().map(tool_kind),
      status: status.as_deref().map(tool_status),
      locations: locations.map(paths),
      command,
      diffs: diffs.map(file_diffs),
    },
    EventPayload::PermissionRequested {
      request_id,
      tool_call_id,
      title,
      options,
      diffs,
    } => permission_request(PendingPermission {
      request_id,
      tool_call_id,
      title,
      options,
      diffs,
    }),
    EventPayload::TurnEnded { stop_reason } => AcpEvent::TurnEnded {
      stop_reason: match stop_reason.as_str() {
        "max_tokens" => StopReason::MaxTokens,
        "max_turn_requests" => StopReason::MaxTurnRequests,
        "refusal" => StopReason::Refusal,
        "cancelled" => StopReason::Cancelled,
        _ => StopReason::EndTurn,
      },
    },
    EventPayload::AuthRequired { message } => AcpEvent::AuthRequired { message },
    EventPayload::Error { message } => AcpEvent::Error(message),
    EventPayload::Exited { .. }
    | EventPayload::Heartbeat
    | EventPayload::Notification { .. }
    | EventPayload::PermissionResolved { .. }
    | EventPayload::ReplayGap { .. } => return None,
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use plintel_core::protocol::{ExitReason, PermissionOptionInfo, PermissionOutcome};

  fn wire_diff() -> WireFileDiff {
    WireFileDiff {
      path: "/project/file".into(),
      old_text: Some("before".into()),
      new_text: "after".into(),
    }
  }

  fn diff() -> FileDiff {
    FileDiff {
      path: "/project/file".into(),
      old_text: Some("before".into()),
      new_text: "after".into(),
    }
  }

  #[test]
  fn initialization_forwards_remote_history_capabilities() {
    for (can_load_sessions, can_list_sessions) in
      [(true, false), (false, true), (true, true), (false, false)]
    {
      assert_eq!(
        convert_acp(EventPayload::Initialized {
          agent_name: Some("Agent".into()),
          agent_version: Some("1.2".into()),
          can_load_sessions,
          can_list_sessions,
        }),
        Some(AcpEvent::Initialized {
          agent_name: Some("Agent".into()),
          agent_version: Some("1.2".into()),
          auth_methods: vec![],
          can_load_sessions,
          can_list_sessions,
        })
      );
    }
    assert_eq!(
      convert_acp(EventPayload::SessionStarted {
        session_id: "agent-id".into()
      }),
      Some(AcpEvent::SessionStarted {
        session_id: "agent-id".into()
      })
    );
  }

  #[test]
  fn preserves_chunk_types_and_errors() {
    for (payload, event) in [
      (
        EventPayload::UserMessageChunk {
          text: "question".into(),
        },
        AcpEvent::UserMessageChunk("question".into()),
      ),
      (
        EventPayload::AgentThoughtChunk {
          text: "thought".into(),
        },
        AcpEvent::AgentThoughtChunk("thought".into()),
      ),
      (
        EventPayload::AgentMessageChunk {
          text: "answer".into(),
        },
        AcpEvent::AgentMessageChunk("answer".into()),
      ),
      (
        EventPayload::AuthRequired {
          message: "sign in".into(),
        },
        AcpEvent::AuthRequired {
          message: "sign in".into(),
        },
      ),
      (
        EventPayload::Error {
          message: "failed".into(),
        },
        AcpEvent::Error("failed".into()),
      ),
    ] {
      assert_eq!(convert_acp(payload), Some(event));
    }
  }

  #[test]
  fn preserves_tool_fields_and_optional_update_diffs() {
    assert_eq!(
      convert_acp(EventPayload::ToolCall {
        id: "call".into(),
        title: "Write".into(),
        kind: "edit".into(),
        status: "in_progress".into(),
        locations: vec!["file".into()],
        command: None,
        diffs: vec![wire_diff()],
      }),
      Some(AcpEvent::ToolCall {
        id: "call".into(),
        title: "Write".into(),
        kind: ToolKind::Edit,
        status: ToolCallStatus::InProgress,
        locations: vec!["file".into()],
        command: None,
        diffs: vec![diff()],
      })
    );
    assert_eq!(
      convert_acp(EventPayload::ToolCallUpdate {
        id: "call".into(),
        title: None,
        kind: Some("execute".into()),
        status: Some("completed".into()),
        locations: Some(vec!["other".into()]),
        command: Some("test".into()),
        diffs: Some(vec![WireFileDiff {
          old_text: None,
          ..wire_diff()
        }]),
      }),
      Some(AcpEvent::ToolCallUpdate {
        id: "call".into(),
        title: None,
        kind: Some(ToolKind::Execute),
        status: Some(ToolCallStatus::Completed),
        locations: Some(vec!["other".into()]),
        command: Some("test".into()),
        diffs: Some(vec![FileDiff {
          old_text: None,
          ..diff()
        }]),
      })
    );
    assert_eq!(
      convert_acp(EventPayload::ToolCallUpdate {
        id: "call".into(),
        title: Some("Failed".into()),
        kind: None,
        status: Some("failed".into()),
        locations: None,
        command: None,
        diffs: None,
      }),
      Some(AcpEvent::ToolCallUpdate {
        id: "call".into(),
        title: Some("Failed".into()),
        kind: None,
        status: Some(ToolCallStatus::Failed),
        locations: None,
        command: None,
        diffs: None,
      })
    );
  }

  #[test]
  fn maps_permission_ids_choices_and_file_changes() {
    let kinds = [
      ("allow_once", PermissionOptionKind::AllowOnce),
      ("allow_always", PermissionOptionKind::AllowAlways),
      ("reject_once", PermissionOptionKind::RejectOnce),
      ("reject_always", PermissionOptionKind::RejectAlways),
    ];
    let options = kinds
      .iter()
      .map(|(kind, _)| PermissionOptionInfo {
        option_id: format!("choice-{kind}"),
        name: "Choice".into(),
        kind: (*kind).into(),
      })
      .collect();
    assert_eq!(
      convert_acp(EventPayload::PermissionRequested {
        request_id: 17,
        tool_call_id: "write".into(),
        title: "Write file".into(),
        options,
        diffs: vec![wire_diff()],
      }),
      Some(AcpEvent::PermissionRequested {
        request_id: 17,
        tool_call_id: "write".into(),
        title: "Write file".into(),
        options: kinds
          .into_iter()
          .map(|(name, kind)| PermissionOption::new(format!("choice-{name}"), "Choice", kind))
          .collect(),
        diffs: vec![diff()],
      })
    );
  }

  #[test]
  fn maps_all_stop_and_exit_reasons() {
    for (wire, stop_reason) in [
      ("end_turn", StopReason::EndTurn),
      ("max_tokens", StopReason::MaxTokens),
      ("max_turn_requests", StopReason::MaxTurnRequests),
      ("refusal", StopReason::Refusal),
      ("cancelled", StopReason::Cancelled),
    ] {
      assert_eq!(
        convert_acp(EventPayload::TurnEnded {
          stop_reason: wire.into()
        }),
        Some(AcpEvent::TurnEnded { stop_reason })
      );
    }
    for reason in [
      ExitReason::Stopped,
      ExitReason::Idle,
      ExitReason::Shutdown,
      ExitReason::AgentExited,
      ExitReason::LoadFailed,
    ] {
      assert_eq!(
        convert(
          ServerFrame::Event {
            host_session_id: Some("s".into()),
            seq: 1,
            payload: EventPayload::Exited { reason },
          },
          "s",
          &mut SessionCursor::default(),
          &mut vec![]
        )
        .unwrap(),
        Some(BackendEvent::RemoteExited(reason))
      );
    }
  }

  #[test]
  fn cursor_filters_duplicates_and_tracks_only_session_heartbeats() {
    let mut cursor = SessionCursor::default();
    let mut map = |session: Option<&str>, seq, payload| {
      convert(
        ServerFrame::Event {
          host_session_id: session.map(str::to_owned),
          seq,
          payload,
        },
        "s",
        &mut cursor,
        &mut vec![],
      )
      .unwrap()
    };
    assert_eq!(map(None, 90, EventPayload::Heartbeat), None);
    assert_eq!(map(Some("s"), 1, EventPayload::Heartbeat), None);
    let chunk = EventPayload::AgentMessageChunk { text: "one".into() };
    assert_eq!(
      map(Some("s"), 2, chunk.clone()),
      Some(BackendEvent::Acp(AcpEvent::AgentMessageChunk("one".into())))
    );
    assert_eq!(map(Some("s"), 2, chunk), None);
    assert_eq!(
      map(
        Some("s"),
        3,
        EventPayload::SessionLoaded {
          session_id: "saved".into()
        }
      ),
      Some(BackendEvent::Acp(AcpEvent::SessionLoaded {
        session_id: "saved".into()
      }))
    );
    assert_eq!(
      map(
        Some("previous"),
        4,
        EventPayload::Exited {
          reason: ExitReason::Idle
        }
      ),
      None
    );
    assert_eq!(cursor.after_seq("s"), Some(3));
  }

  #[test]
  fn gap_supplies_snapshot_and_preserves_first_retained_resolution() {
    let mut cursor = SessionCursor::default();
    cursor.reset("s", 1);
    let mut pending = vec![PendingPermission {
      request_id: 2,
      tool_call_id: "write".into(),
      title: "Write file".into(),
      options: vec![],
      diffs: vec![wire_diff()],
    }];
    let frame = |payload| ServerFrame::Event {
      host_session_id: Some("s".into()),
      seq: 7,
      payload,
    };
    let gap = frame(EventPayload::ReplayGap {
      requested_after_seq: 1,
      earliest_available_seq: 7,
      latest_seq: 9,
    });
    let expected = BackendEvent::ReplayGap {
      pending_permissions: pending.clone(),
    };
    assert_eq!(
      convert(gap, "s", &mut cursor, &mut pending).unwrap(),
      Some(expected)
    );
    assert_eq!(cursor.after_seq("s"), Some(6));
    let resolved = frame(EventPayload::PermissionResolved {
      request_id: 1,
      outcome: PermissionOutcome::Selected,
      option_id: Some("ok".into()),
    });
    assert_eq!(
      convert(resolved, "s", &mut cursor, &mut pending).unwrap(),
      Some(BackendEvent::PermissionResolved {
        request_id: 1,
        outcome: PermissionOutcome::Selected,
        option_id: Some("ok".into()),
      })
    );
    assert_eq!(cursor.after_seq("s"), Some(7));
  }
}
