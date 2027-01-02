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
  fn project_errors_round_trip() {
    for code in [
      "not_found",
      "not_a_directory",
      "already_exists",
      "invalid_name",
      "invalid_path",
    ] {
      let wire = json!({"kind": "response", "id": "1", "ok": false,
        "error": {"code": code, "message": "Project error"}});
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
}
