//! Version 1 JSON frames exchanged over the host WebSocket.

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClientFrame {
  Request { id: String, payload: RequestPayload },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum RequestPayload {
  Hello {
    protocol_version: u32,
    client_name: String,
  },
  Ping,
  HostInfo,
  ProjectsList,
  ProjectsOpen {
    path: String,
  },
  ProjectsCreate {
    name: String,
  },
  AgentsList,
  SessionStart {
    project: String,
    agent: AgentKind,
  },
  SessionsActive,
  NotificationsSubscribe {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after_seq: Option<u64>,
  },
  NotificationsUnsubscribe,
  SessionSubscribe {
    host_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after_seq: Option<u64>,
  },
  SessionUnsubscribe {
    host_session_id: String,
  },
  SessionPrompt {
    host_session_id: String,
    text: String,
  },
  SessionRespondPermission {
    host_session_id: String,
    request_id: u64,
    option: Option<String>,
  },
  SessionListSaved {
    project: String,
    agent: AgentKind,
  },
  SessionLoad {
    project: String,
    agent: AgentKind,
    session_id: String,
  },
  SessionCancel {
    host_session_id: String,
  },
  SessionStop {
    host_session_id: String,
  },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServerFrame {
  Response {
    id: String,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    payload: Option<ResponsePayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<ProtocolError>,
  },
  Event {
    #[serde(skip_serializing_if = "Option::is_none")]
    host_session_id: Option<String>,
    seq: u64,
    payload: EventPayload,
  },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventPayload {
  Heartbeat,
  Notification {
    notification: HostNotification,
  },
  Initialized {
    agent_name: Option<String>,
    agent_version: Option<String>,
    can_load_sessions: bool,
    can_list_sessions: bool,
  },
  SessionStarted {
    session_id: String,
  },
  SessionLoaded {
    session_id: String,
  },
  PermissionRequested {
    request_id: u64,
    tool_call_id: String,
    title: String,
    options: Vec<PermissionOptionInfo>,
    diffs: Vec<WireFileDiff>,
  },
  PermissionResolved {
    request_id: u64,
    outcome: PermissionOutcome,
    option_id: Option<String>,
  },
  UserMessageChunk {
    text: String,
  },
  AgentMessageChunk {
    text: String,
  },
  AgentThoughtChunk {
    text: String,
  },
  ToolCall {
    id: String,
    title: String,
    kind: String,
    status: String,
    locations: Vec<String>,
    command: Option<String>,
    diffs: Vec<WireFileDiff>,
  },
  ToolCallUpdate {
    id: String,
    title: Option<String>,
    kind: Option<String>,
    status: Option<String>,
    locations: Option<Vec<String>>,
    command: Option<String>,
    diffs: Option<Vec<WireFileDiff>>,
  },
  TurnEnded {
    stop_reason: String,
  },
  AuthRequired {
    message: String,
  },
  Error {
    message: String,
  },
  Exited {
    reason: ExitReason,
  },
  ReplayGap {
    requested_after_seq: u64,
    earliest_available_seq: u64,
    latest_seq: u64,
  },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResponsePayload {
  Welcome {
    protocol_version: u32,
    host_id: String,
    host_name: String,
    host_version: String,
  },
  Pong,
  HostInfo {
    protocol_version: u32,
    host_id: String,
    host_name: String,
    host_version: String,
    os: String,
    projects_dir: String,
  },
  ProjectsList {
    projects_dir: String,
    projects: Vec<ProjectInfo>,
  },
  ProjectOpened {
    project: ProjectInfo,
  },
  ProjectCreated {
    project: ProjectInfo,
  },
  AgentsList {
    agents: Vec<AgentInfo>,
  },
  SessionStarted {
    session: SessionInfo,
  },
  SessionsActive {
    sessions: Vec<SessionInfo>,
  },
  NotificationsSubscribed {
    last_seq: u64,
    /// Authoritative across all sessions through last_seq.
    pending_permissions: Vec<NotificationPermission>,
  },
  NotificationsUnsubscribed,
  SessionSubscribed {
    host_session_id: String,
    last_seq: u64,
    /// Authoritative through last_seq even when replay has a gap.
    pending_permissions: Vec<PendingPermission>,
  },
  SavedSessions {
    sessions: Vec<SavedSession>,
  },
  SessionUnsubscribed {
    host_session_id: String,
  },
  SessionAccepted {
    host_session_id: String,
  },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
  Starting,
  Loading,
  Ready,
  Running,
  Exited,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionInfo {
  pub host_session_id: String,
  pub project: String,
  pub agent: AgentKind,
  pub status: SessionState,
  pub last_seq: u64,
  pub subscribers: usize,
  pub session_id: Option<String>,
  pub pending_permissions: usize,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PermissionOptionInfo {
  pub option_id: String,
  pub name: String,
  pub kind: String,
}

/// Compact permission for a host watcher. Diffs remain on the session stream.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NotificationPermission {
  pub host_session_id: String,
  pub project: String,
  pub agent: AgentKind,
  pub request_id: u64,
  pub title: String,
  pub options: Vec<PermissionOptionInfo>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum HostNotification {
  PermissionRequested(NotificationPermission),
  PermissionResolved {
    host_session_id: String,
    project: String,
    agent: AgentKind,
    request_id: u64,
    outcome: PermissionOutcome,
    option_id: Option<String>,
  },
  TurnFinished {
    host_session_id: String,
    project: String,
    agent: AgentKind,
    stop_reason: String,
  },
  TurnFailed {
    host_session_id: String,
    project: String,
    agent: AgentKind,
    message: String,
  },
  SessionExited {
    host_session_id: String,
    project: String,
    agent: AgentKind,
    reason: ExitReason,
  },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PendingPermission {
  pub request_id: u64,
  pub tool_call_id: String,
  pub title: String,
  pub options: Vec<PermissionOptionInfo>,
  pub diffs: Vec<WireFileDiff>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SavedSession {
  pub session_id: String,
  pub title: Option<String>,
  pub updated_at: Option<String>,
  pub host_session_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionOutcome {
  Selected,
  Cancelled,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitReason {
  Stopped,
  Idle,
  Shutdown,
  AgentExited,
  LoadFailed,
  Error,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WireFileDiff {
  pub path: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub old_text: Option<String>,
  pub new_text: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProjectInfo {
  pub path: String,
  pub name: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentInfo {
  pub kind: AgentKind,
  pub name: String,
  pub installed: bool,
  pub version: Option<String>,
  pub adapter: AgentAdapter,
  pub login: AgentLogin,
  pub launchable: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
  Codex,
  #[serde(rename = "opencode")]
  OpenCode,
  ClaudeCode,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAdapter {
  NotNeeded,
  Missing,
  Installed,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentLogin {
  SignedIn,
  SignedOut,
  Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProtocolError {
  pub code: ErrorCode,
  pub message: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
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

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn client_requests_round_trip() {
    for payload in [
      json!({"method": "hello", "protocol_version": 1, "client_name": "desktop"}),
      json!({"method": "ping"}),
      json!({"method": "host_info"}),
      json!({"method": "projects_list"}),
      json!({"method": "projects_open", "path": "/projects/app"}),
      json!({"method": "projects_create", "name": "app"}),
      json!({"method": "agents_list"}),
      json!({"method":"session_start","project":"/app","agent":"opencode"}),
      json!({"method":"sessions_active"}),
      json!({"method":"notifications_subscribe"}),
      json!({"method":"notifications_subscribe","after_seq":3}),
      json!({"method":"notifications_unsubscribe"}),
      json!({"method":"session_subscribe","host_session_id":"s"}),
      json!({"method":"session_subscribe","host_session_id":"s","after_seq":3}),
      json!({"method":"session_unsubscribe","host_session_id":"s"}),
      json!({"method":"session_prompt","host_session_id":"s","text":"hello"}),
      json!({"method":"session_list_saved","project":"/app","agent":"opencode"}),
      json!({"method":"session_load","project":"/app","agent":"codex","session_id":"acp"}),
      json!({"method":"session_respond_permission","host_session_id":"s","request_id":0,"option":"a"}),
      json!({"method":"session_respond_permission","host_session_id":"s","request_id":1,"option":null}),
      json!({"method":"session_cancel","host_session_id":"s"}),
      json!({"method":"session_stop","host_session_id":"s"}),
    ] {
      let wire = json!({"kind": "request", "id": "1", "payload": payload});
      let frame: ClientFrame = serde_json::from_value(wire.clone()).unwrap();
      assert_eq!(serde_json::to_value(frame).unwrap(), wire);
    }
  }

  #[test]
  fn host_projects_and_agents_round_trip() {
    let project = json!({"path": "/projects/app", "name": "app"});
    for payload in [
      json!({"type": "host_info", "protocol_version": 1, "host_id": "a",
        "host_name": "office", "host_version": "0.1.0", "os": "linux",
        "projects_dir": "/projects"}),
      json!({"type": "projects_list", "projects_dir": "/projects", "projects": [project]}),
      json!({"type": "project_opened", "project": project}),
      json!({"type": "project_created", "project": project}),
      json!({"type": "agents_list", "agents": [
        {"kind": "codex", "name": "Codex", "installed": true, "version": "1.2.3",
          "adapter": "installed", "login": "signed_in", "launchable": true},
        {"kind": "opencode", "name": "OpenCode", "installed": true, "version": null,
          "adapter": "not_needed", "login": "signed_out", "launchable": true},
        {"kind": "claude_code", "name": "Claude Code", "installed": false, "version": null,
          "adapter": "missing", "login": "unknown", "launchable": false}
      ]}),
    ] {
      let wire = json!({"kind": "response", "id": "1", "ok": true, "payload": payload});
      let frame: ServerFrame = serde_json::from_value(wire.clone()).unwrap();
      assert_eq!(serde_json::to_value(frame).unwrap(), wire);
    }
  }

  #[test]
  fn project_and_session_errors_round_trip() {
    for code in [
      "not_found",
      "not_a_directory",
      "already_exists",
      "invalid_name",
      "invalid_path",
      "agent_unavailable",
      "session_closed",
      "conflict",
      "unsupported",
      "timeout",
    ] {
      let wire = json!({"kind": "response", "id": "1", "ok": false,
        "error": {"code": code, "message": "Request failed"}});
      let frame: ServerFrame = serde_json::from_value(wire.clone()).unwrap();
      assert_eq!(serde_json::to_value(frame).unwrap(), wire);
    }
  }

  #[test]
  fn server_responses_and_events_round_trip() {
    for wire in [
      json!({"kind": "response", "id": "1", "ok": true, "payload": {
        "type": "welcome", "protocol_version": 1, "host_id": "a",
        "host_name": "office", "host_version": "0.1.0"
      }}),
      json!({"kind": "response", "id": "2", "ok": true, "payload": {"type": "pong"}}),
      json!({"kind": "response", "id": "3", "ok": false, "error": {
        "code": "unsupported_protocol_version", "message": "Unsupported version"
      }}),
      json!({"kind": "event", "seq": 1, "payload": {"type": "heartbeat"}}),
      json!({"kind": "event", "host_session_id": "s", "seq": 2, "payload": {"type": "heartbeat"}}),
    ] {
      let frame: ServerFrame = serde_json::from_value(wire.clone()).unwrap();
      assert_eq!(serde_json::to_value(frame).unwrap(), wire);
    }
  }

  #[test]
  fn session_responses_round_trip() {
    let sessions = ["starting", "loading", "ready", "running", "exited"].map(|status| {
      json!({
        "host_session_id":"s","project":"/app","agent":"codex","status":status,
        "last_seq":3,"subscribers":2,"session_id":null,"pending_permissions":1
      })
    });
    for payload in [
      json!({"type":"session_started","session":sessions[0]}),
      json!({"type":"sessions_active","sessions":sessions}),
      json!({"type":"session_subscribed","host_session_id":"s","last_seq":3,
        "pending_permissions":[permission()]}),
      json!({"type":"saved_sessions","sessions":[{"session_id":"acp","title":null,
        "updated_at":null,"host_session_id":"s"}]}),
      json!({"type":"session_unsubscribed","host_session_id":"s"}),
      json!({"type":"session_accepted","host_session_id":"s"}),
    ] {
      let wire = json!({"kind":"response","id":"1","ok":true,"payload":payload});
      let frame: ServerFrame = serde_json::from_value(wire.clone()).unwrap();
      assert_eq!(serde_json::to_value(frame).unwrap(), wire);
    }
  }

  fn permission() -> serde_json::Value {
    json!({"request_id":0,"tool_call_id":"t","title":"Edit",
      "options":[{"option_id":"a","name":"Yes","kind":"allow_once"}],
      "diffs":[{"path":"a","new_text":"new"}]})
  }

  #[test]
  fn omitted_option_declines() {
    let request =
      json!({"method":"session_respond_permission","host_session_id":"s","request_id":0});
    assert!(matches!(
      serde_json::from_value(request),
      Ok(RequestPayload::SessionRespondPermission { option: None, .. })
    ));
  }

  #[test]
  fn session_events_round_trip() {
    let mut requested = permission();
    requested["type"] = json!("permission_requested");
    for payload in [
      requested,
      json!({"type":"permission_resolved","request_id":0,"outcome":"selected","option_id":"a"}),
      json!({"type":"permission_resolved","request_id":1,"outcome":"cancelled","option_id":null}),
      json!({"type":"session_loaded","session_id":"acp"}),
      json!({"type":"initialized","agent_name":"agent","agent_version":null,
        "can_load_sessions":true,"can_list_sessions":false}),
      json!({"type":"session_started","session_id":"acp"}),
      json!({"type":"user_message_chunk","text":"question"}),
      json!({"type":"agent_message_chunk","text":"answer"}),
      json!({"type":"agent_thought_chunk","text":"thought"}),
      json!({"type":"tool_call","id":"t","title":"Edit","kind":"edit","status":"in_progress",
        "locations":["a"],"command":null,"diffs":[{"path":"a","new_text":"new"}]}),
      json!({"type":"tool_call_update","id":"t","title":null,"kind":null,"status":"completed",
        "locations":null,"command":"ls","diffs":[{"path":"a","old_text":"old","new_text":"new"}]}),
      json!({"type":"turn_ended","stop_reason":"end_turn"}),
      json!({"type":"auth_required","message":"login"}),
      json!({"type":"error","message":"failed"}),
      json!({"type":"exited","reason":"stopped"}),
      json!({"type":"exited","reason":"idle"}),
      json!({"type":"exited","reason":"shutdown"}),
      json!({"type":"exited","reason":"agent_exited"}),
      json!({"type":"exited","reason":"load_failed"}),
      json!({"type":"replay_gap","requested_after_seq":1,"earliest_available_seq":4,"latest_seq":8}),
    ] {
      let wire = json!({"kind":"event","host_session_id":"s","seq":4,"payload":payload});
      let frame: ServerFrame = serde_json::from_value(wire.clone()).unwrap();
      assert_eq!(serde_json::to_value(frame).unwrap(), wire);
    }
  }
}
