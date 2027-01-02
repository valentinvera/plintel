mod common;

use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use common::{Host, TIMEOUT};
use plintel_acp::AcpConfig;
use plintel_client::{Client, ClientError, EventReceiver, Progress, SessionCursor};
use plintel_core::protocol::{
  AgentKind, ErrorCode, EventPayload, RequestPayload, ResponsePayload, ServerFrame,
};
use serde_json::{Value, json};

fn main() {
  if env::args().nth(1).as_deref() == Some("--stdio") {
    fake_agent();
    return;
  }
  reconnect_and_replay();
  println!("Client session reconnect and replay passed");
}

fn send(message: Value) {
  let mut out = io::stdout().lock();
  serde_json::to_writer(&mut out, &message).unwrap();
  writeln!(out).unwrap();
  out.flush().unwrap();
}

fn fake_agent() {
  let resume = PathBuf::from(env::args_os().nth(2).unwrap());
  for line in io::stdin().lock().lines() {
    let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
    let result = match request["method"].as_str() {
      Some("initialize") => json!({"protocolVersion":1,"agentCapabilities":{}}),
      Some("session/new") => json!({"sessionId":"fake"}),
      Some("session/prompt") => {
        for chunk in ["first", "second", "third"] {
          send(json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":"fake", "update":{"sessionUpdate":"agent_message_chunk",
            "content":{"type":"text","text":chunk}}
          }}));
          if chunk == "first" {
            wait_until(|| resume.exists());
          }
        }
        json!({"stopReason":"end_turn"})
      }
      _ => continue,
    };
    send(json!({"jsonrpc":"2.0","id":request["id"],"result":result}));
  }
}

fn wait_until(mut ready: impl FnMut() -> bool) {
  let start = Instant::now();
  while !ready() {
    assert!(
      start.elapsed() < TIMEOUT,
      "session did not reach expected state"
    );
    thread::sleep(Duration::from_millis(10));
  }
}

fn active(client: &Client) -> (usize, u64) {
  let ResponsePayload::SessionsActive { sessions } =
    client.request(RequestPayload::SessionsActive).unwrap()
  else {
    panic!("expected active sessions");
  };
  assert_eq!(sessions.len(), 1);
  (sessions[0].subscribers, sessions[0].last_seq)
}

fn next(
  events: &EventReceiver,
  cursor: &mut SessionCursor,
  id: &str,
  expected: u64,
) -> EventPayload {
  let frame = events.recv_timeout(TIMEOUT).unwrap();
  assert_eq!(cursor.record(&frame), Progress::Applied);
  let ServerFrame::Event {
    host_session_id: Some(session),
    seq,
    payload,
  } = frame
  else {
    panic!("expected a session event");
  };
  assert_eq!(session, id);
  assert_eq!(seq, expected);
  payload
}

fn reconnect_and_replay() {
  let host = Host::start(|options| {
    options.launcher = Arc::new(|_, cwd| {
      Ok(AcpConfig {
        program: env::current_exe().map_err(|_| ErrorCode::AgentUnavailable)?,
        args: vec!["--stdio".into(), cwd.join("resume").display().to_string()],
        env: Vec::new(),
        cwd,
      })
    });
  });
  let client = host.connect();
  let events = client.events().unwrap();
  let mut cursor = SessionCursor::default();
  let project = host.dir.path().join("projects");
  let ResponsePayload::SessionStarted { session } = client
    .request(RequestPayload::SessionStart {
      project: project.display().to_string(),
      agent: AgentKind::OpenCode,
    })
    .unwrap()
  else {
    panic!("expected started session");
  };
  let id = &session.host_session_id;
  assert!(matches!(
    client.subscribe(id, None),
    Ok(ResponsePayload::SessionSubscribed { .. })
  ));
  assert!(matches!(
    next(&events, &mut cursor, id, 1),
    EventPayload::Initialized { .. }
  ));
  client
    .request(RequestPayload::SessionPrompt {
      host_session_id: id.clone(),
      text: "test".into(),
    })
    .unwrap();
  assert!(matches!(
    next(&events, &mut cursor, id, 2),
    EventPayload::SessionStarted { .. }
  ));
  assert!(
    matches!(next(&events, &mut cursor, id, 3), EventPayload::AgentMessageChunk { text } if text == "first")
  );
  client.close();
  assert!(matches!(
    events.recv_timeout(TIMEOUT),
    Err(ClientError::Disconnected)
  ));

  let resumed = host.connect();
  let events = resumed.events().unwrap();
  wait_until(|| active(&resumed) == (0, 3));
  fs::write(project.join("resume"), []).unwrap();
  wait_until(|| active(&resumed) == (0, 6));
  assert_eq!(cursor.after_seq(id), Some(3));
  assert!(matches!(resumed.subscribe(id, cursor.after_seq(id)),
    Ok(ResponsePayload::SessionSubscribed { last_seq: 6, pending_permissions, .. }) if pending_permissions.is_empty()));
  for (seq, expected) in [(4, "second"), (5, "third")] {
    assert!(
      matches!(next(&events, &mut cursor, id, seq), EventPayload::AgentMessageChunk { text } if text == expected)
    );
  }
  assert!(matches!(
    next(&events, &mut cursor, id, 6),
    EventPayload::TurnEnded { .. }
  ));
  assert!(matches!(
    resumed.subscribe_notifications(Some(0)),
    Ok(ResponsePayload::NotificationsSubscribed { last_seq: 1, .. })
  ));
  let notification = events.recv_timeout(TIMEOUT).unwrap();
  assert_eq!(cursor.record(&notification), Progress::Untracked);
  assert_eq!(cursor.after_seq(id), Some(6));
  resumed.unsubscribe_notifications().unwrap();
  resumed.subscribe(id, cursor.after_seq(id)).unwrap();
  assert_eq!(
    resumed.request(RequestPayload::Ping),
    Ok(ResponsePayload::Pong)
  );
  assert!(matches!(
    events.recv_timeout(Duration::from_millis(50)),
    Err(ClientError::Timeout)
  ));
}
