//! Convert ACP types to stable v1 wire values.

use std::path::PathBuf;

use plintel_acp::{AcpEvent, FileDiff, PermissionOptionKind, StopReason, ToolCallStatus, ToolKind};
use plintel_core::protocol::{EventPayload, PermissionOptionInfo, WireFileDiff};

fn kind_name(kind: ToolKind) -> String {
  match kind {
    ToolKind::Read => "read",
    ToolKind::Edit => "edit",
    ToolKind::Delete => "delete",
    ToolKind::Move => "move",
    ToolKind::Search => "search",
    ToolKind::Execute => "execute",
    ToolKind::Think => "think",
    ToolKind::Fetch => "fetch",
    ToolKind::SwitchMode => "switch_mode",
    ToolKind::Other => "other",
    _ => "other",
  }
  .into()
}

fn status_name(status: ToolCallStatus) -> String {
  match status {
    ToolCallStatus::Pending => "pending",
    ToolCallStatus::InProgress => "in_progress",
    ToolCallStatus::Completed => "completed",
    ToolCallStatus::Failed => "failed",
    _ => "unknown",
  }
  .into()
}

fn reason_name(reason: StopReason) -> String {
  match reason {
    StopReason::EndTurn => "end_turn",
    StopReason::MaxTokens => "max_tokens",
    StopReason::MaxTurnRequests => "max_turn_requests",
    StopReason::Refusal => "refusal",
    StopReason::Cancelled => "cancelled",
    _ => "unknown",
  }
  .into()
}

fn paths(locations: Vec<PathBuf>) -> Vec<String> {
  locations
    .into_iter()
    .map(|path| path.display().to_string())
    .collect()
}

fn file_diffs(diffs: Vec<FileDiff>) -> Vec<WireFileDiff> {
  diffs
    .into_iter()
    .map(|diff| WireFileDiff {
      path: diff.path.display().to_string(),
      old_text: diff.old_text,
      new_text: diff.new_text,
    })
    .collect()
}

pub(super) fn convert(event: AcpEvent) -> Option<EventPayload> {
  Some(match event {
    AcpEvent::Initialized {
      agent_name,
      agent_version,
      can_load_sessions,
      can_list_sessions,
      ..
    } => EventPayload::Initialized {
      agent_name,
      agent_version,
      can_load_sessions,
      can_list_sessions,
    },
    AcpEvent::SessionStarted { session_id } => EventPayload::SessionStarted {
      session_id: session_id.to_string(),
    },
    AcpEvent::UserMessageChunk(text) => EventPayload::UserMessageChunk { text },
    AcpEvent::AgentMessageChunk(text) => EventPayload::AgentMessageChunk { text },
    AcpEvent::AgentThoughtChunk(text) => EventPayload::AgentThoughtChunk { text },
    AcpEvent::ToolCall {
      id,
      title,
      kind,
      status,
      locations,
      command,
      diffs,
    } => EventPayload::ToolCall {
      id: id.to_string(),
      title,
      kind: kind_name(kind),
      status: status_name(status),
      locations: paths(locations),
      command,
      diffs: file_diffs(diffs),
    },
    AcpEvent::ToolCallUpdate {
      id,
      title,
      kind,
      status,
      locations,
      command,
      diffs,
    } => EventPayload::ToolCallUpdate {
      id: id.to_string(),
      title,
      kind: kind.map(kind_name),
      status: status.map(status_name),
      locations: locations.map(paths),
      command,
      diffs: diffs.map(file_diffs),
    },
    AcpEvent::TurnEnded { stop_reason } => EventPayload::TurnEnded {
      stop_reason: reason_name(stop_reason),
    },
    AcpEvent::AuthRequired { message } => EventPayload::AuthRequired { message },
    AcpEvent::Error(message) => EventPayload::Error { message },
    AcpEvent::PermissionRequested {
      request_id,
      tool_call_id,
      title,
      options,
      diffs,
    } => EventPayload::PermissionRequested {
      request_id,
      tool_call_id: tool_call_id.to_string(),
      title,
      options: options
        .into_iter()
        .map(|option| PermissionOptionInfo {
          option_id: option.option_id.to_string(),
          name: option.name,
          kind: match option.kind {
            PermissionOptionKind::AllowOnce => "allow_once",
            PermissionOptionKind::AllowAlways => "allow_always",
            PermissionOptionKind::RejectOnce => "reject_once",
            PermissionOptionKind::RejectAlways => "reject_always",
            _ => "unknown",
          }
          .into(),
        })
        .collect(),
      diffs: file_diffs(diffs),
    },
    AcpEvent::SessionLoaded { session_id } => EventPayload::SessionLoaded {
      session_id: session_id.to_string(),
    },
    AcpEvent::Exited
    | AcpEvent::TurnFailed
    | AcpEvent::LoadFailed
    | AcpEvent::PermissionsCancelled
    | AcpEvent::SessionsListed(_)
    | AcpEvent::SessionCleared
    | AcpEvent::SessionListFailed => return None,
  })
}
