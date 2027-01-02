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
    ] {
      let wire = json!({"kind": "request", "id": "1", "payload": payload});
      let frame: ClientFrame = serde_json::from_value(wire.clone()).unwrap();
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
