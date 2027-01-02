//! Real host, saved credentials and stdio worker, all under temporary directories.
#[path = "../../../crates/client/tests/common/mod.rs"]
mod common;

use std::env;
use std::io::{self, BufRead, Write};
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use common::{Host, TIMEOUT};
use futures::{StreamExt, executor::block_on};
use plintel_acp::{AcpConfig, AcpEvent, EventStream, PermissionAnswer, StopReason};
use plintel_agents::AgentKind;
use plintel_app::session_backend::{SessionBackend, SessionTarget};
use plintel_client::{Client, SavedHosts};
use plintel_core::protocol::{
  AgentAdapter, AgentInfo, AgentKind as WireKind, AgentLogin, ErrorCode, RequestPayload,
  ResponsePayload, SessionInfo, SessionState,
};
use serde_json::{Value, json};

fn main() {
  match env::args().nth(1).as_deref() {
    Some("--stdio") => fake_agent(),
    Some("--isolated") => {
      let home = std::path::PathBuf::from(env::args_os().nth(2).unwrap());
      assert_eq!(
        plintel_core::config_dir().unwrap().parent(),
        Some(home.as_path())
      );
      thread::spawn(|| {
        thread::sleep(Duration::from_secs(40));
        eprintln!("Remote session test timed out");
        std::process::exit(1);
      });
      session_lifecycle();
    }
    _ => {
      // Isolate SavedHosts::load without mutating the test process's environment.
      let home = tempfile::tempdir().unwrap();
      let status = Command::new(env::current_exe().unwrap())
        .arg("--isolated")
        .arg(home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("APPDATA", home.path())
        .env("HOME", home.path())
        .status()
        .unwrap();
      assert!(status.success());
      println!("Remote desktop session lifecycle passed");
    }
  }
}

fn send(mut message: Value) {
  message["jsonrpc"] = json!("2.0");
  let mut out = io::stdout().lock();
  serde_json::to_writer(&mut out, &message).unwrap();
  writeln!(out).unwrap();
  out.flush().unwrap();
}

fn chunk(text: &str) {
  send(json!({"method":"session/update","params":{
    "sessionId":"fake","update":{"sessionUpdate":"agent_message_chunk",
      "content":{"type":"text","text":text}}
  }}));
}

fn fake_agent() {
  let mut pending = None;
  for line in io::stdin().lock().lines() {
    let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
    let id = &request["id"];
    match request["method"].as_str() {
      Some("initialize") => {
        send(json!({"id":id,"result":{"protocolVersion":1,"agentCapabilities":{}}}))
      }
      Some("session/new") => send(json!({"id":id,"result":{"sessionId":"fake"}})),
      Some("session/prompt") => {
        pending = Some(id.clone());
        match request["params"]["prompt"][0]["text"].as_str() {
          Some("permission") => {
            chunk("first");
            send(
              json!({"id":91,"method":"session/request_permission","params":{
                "sessionId":"fake","toolCall":{"toolCallId":"edit","title":"Edit file"},
                "options":[{"optionId":"allow","name":"Allow","kind":"allow_once"}]
              }}),
            );
          }
          Some("slow") => chunk("waiting"),
          _ => panic!("unexpected prompt"),
        }
      }
      None => {
        assert!(request["result"]["outcome"]["optionId"] == "allow");
        chunk("second");
        send(json!({"id":pending.take().unwrap(),"result":{"stopReason":"end_turn"}}));
      }
      Some("session/cancel") => {
        send(json!({"id":pending.take().unwrap(),"result":{"stopReason":"cancelled"}}));
      }
      _ => {}
    }
  }
}

fn next(stream: &mut EventStream) -> AcpEvent {
  block_on(stream.next()).expect("remote event stream closed early")
}

fn sessions(observer: &Client) -> Vec<SessionInfo> {
  let ResponsePayload::SessionsActive { sessions } =
    observer.request(RequestPayload::SessionsActive).unwrap()
  else {
    panic!("expected host session snapshots");
  };
  sessions
}

fn wait_for_exit(observer: &Client, id: &str) {
  let start = Instant::now();
  while !sessions(observer)
    .iter()
    .any(|s| s.host_session_id == id && s.status == SessionState::Exited)
  {
    assert!(start.elapsed() < TIMEOUT, "session did not stop");
    thread::sleep(Duration::from_millis(10));
  }
}

fn session_lifecycle() {
  let host = Host::start(|options| {
    options.scanner = Arc::new(|| {
      vec![AgentInfo {
        kind: WireKind::OpenCode,
        name: "OpenCode".into(),
        installed: true,
        version: None,
        adapter: AgentAdapter::NotNeeded,
        login: AgentLogin::Unknown,
        launchable: true,
      }]
    });
    options.launcher = Arc::new(|kind, cwd| {
      assert_eq!(kind, WireKind::OpenCode);
      Ok(AcpConfig {
        program: env::current_exe().map_err(|_| ErrorCode::AgentUnavailable)?,
        args: vec!["--stdio".into()],
        env: Vec::new(),
        cwd,
      })
    });
  });
  let observer = host.connect();
  let mut hosts = SavedHosts::default();
  let url = host.address.url();
  let address = url
    .strip_prefix("ws://")
    .unwrap()
    .strip_suffix("/ws")
    .unwrap();
  hosts.add("Office", address, host.token.clone()).unwrap();
  hosts.save().unwrap();
  let target = SessionTarget::Remote {
    host_id: hosts.hosts()[0].id().into(),
    host_name: "Office".into(),
    preferred_agent: Some(AgentKind::Codex),
  };
  let project = host.dir.path().join("projects");
  let (backend, mut stream) = target.clone().start(project.clone()).unwrap();
  assert!(matches!(next(&mut stream), AcpEvent::Initialized { .. }));
  let first = sessions(&observer).remove(0);
  assert_eq!(first.subscribers, 1);
  assert_eq!(first.agent, WireKind::OpenCode);

  backend.prompt("permission".into()).unwrap();
  assert!(matches!(next(&mut stream), AcpEvent::SessionStarted { .. }));
  assert!(matches!(next(&mut stream), AcpEvent::AgentMessageChunk(s) if s == "first"));
  let AcpEvent::PermissionRequested {
    request_id,
    options,
    ..
  } = next(&mut stream)
  else {
    panic!("expected permission request");
  };
  backend
    .respond_permission(
      request_id,
      PermissionAnswer::Selected(options[0].option_id.clone()),
    )
    .unwrap();
  assert!(matches!(next(&mut stream), AcpEvent::AgentMessageChunk(s) if s == "second"));
  assert!(matches!(
    next(&mut stream),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn
    }
  ));

  backend.prompt("slow".into()).unwrap();
  assert!(matches!(next(&mut stream), AcpEvent::AgentMessageChunk(s) if s == "waiting"));
  backend.cancel().unwrap();
  assert!(matches!(
    next(&mut stream),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::Cancelled
    }
  ));

  drop(backend);
  assert!(block_on(stream.next()).is_none());
  let detached = sessions(&observer).remove(0);
  assert_eq!(detached.host_session_id, first.host_session_id);
  assert_eq!(detached.subscribers, 0);
  assert_eq!(detached.status, SessionState::Ready);
  observer
    .request(RequestPayload::SessionStop {
      host_session_id: first.host_session_id.clone(),
    })
    .unwrap();
  wait_for_exit(&observer, &first.host_session_id);

  // Starting again creates a fresh session. Exercise the desktop's explicit stop too.
  let (backend, mut stream) = target.start(project).unwrap();
  assert!(matches!(next(&mut stream), AcpEvent::Initialized { .. }));
  let second = sessions(&observer)
    .into_iter()
    .find(|s| s.host_session_id != first.host_session_id)
    .unwrap();
  let SessionBackend::Remote(remote) = &backend else {
    panic!("expected remote backend")
  };
  remote.stop().unwrap();
  assert!(matches!(next(&mut stream), AcpEvent::Exited));
  assert!(block_on(stream.next()).is_none());
  wait_for_exit(&observer, &second.host_session_id);
}
