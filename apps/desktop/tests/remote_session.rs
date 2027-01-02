//! Real host, saved credentials and stdio worker, all under temporary directories.
#[path = "../../../crates/client/tests/common/mod.rs"]
mod common;

use std::env;
use std::io::{self, BufRead, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use common::{Host, TIMEOUT};
use futures::{StreamExt, channel::oneshot, executor::block_on};
use plintel_acp::{AcpConfig, AcpEvent, PermissionAnswer, StopReason};
use plintel_agents::AgentKind;
use plintel_app::session_backend::{BackendEvent, EventStream, SessionBackend, SessionTarget};
use plintel_client::{Client, PairingToken, SavedHosts};
use plintel_core::protocol::{
  AgentAdapter, AgentInfo, AgentKind as WireKind, AgentLogin, ErrorCode, PermissionOutcome,
  RequestPayload, ResponsePayload, SessionInfo, SessionState,
};
use plintel_host::{config, serve_for_test, server::ServerOptions};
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
      reconnect_scenarios();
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
          Some(prompt @ ("permission" | "gap")) => {
            if prompt == "gap" {
              chunk("evicted");
            }
            chunk("first");
            send(
              json!({"id":91,"method":"session/request_permission","params":{
                "sessionId":"fake","toolCall":{"toolCallId":"edit","title":"Edit file"},
                "options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},
                  {"optionId":"deny","name":"Deny","kind":"reject_once"}]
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

fn next_event(stream: &mut EventStream) -> BackendEvent {
  block_on(stream.next()).expect("remote event stream closed early")
}

fn next(stream: &mut EventStream) -> AcpEvent {
  let BackendEvent::Acp(event) = next_event(stream) else {
    panic!("expected ACP event")
  };
  event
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

fn configure(options: &mut ServerOptions) {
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
}

fn save_target(address: &str, token: PairingToken) -> SessionTarget {
  let mut hosts = SavedHosts::default();
  hosts.add("Office", address, token).unwrap();
  hosts.save().unwrap();
  SessionTarget::Remote {
    host_id: hosts.hosts()[0].id().into(),
    host_name: "Office".into(),
    preferred_agent: Some(AgentKind::Codex),
  }
}

fn session_lifecycle() {
  let host = Host::start(configure);
  let observer = host.connect();
  let url = host.address.url();
  let address = url
    .strip_prefix("ws://")
    .unwrap()
    .strip_suffix("/ws")
    .unwrap();
  let target = save_target(address, host.token.clone());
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
  assert!(
    matches!(next_event(&mut stream), BackendEvent::PermissionResolved {
    request_id: id, outcome: PermissionOutcome::Selected, option_id: Some(option)
  } if id == request_id && option == "allow")
  );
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

  permission_race(&observer, &first.host_session_id, &backend, &mut stream);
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

fn permission_race(
  observer: &Client,
  id: &str,
  backend: &SessionBackend,
  stream: &mut EventStream,
) {
  backend.prompt("permission".into()).unwrap();
  assert!(matches!(next(stream), AcpEvent::AgentMessageChunk(s) if s == "first"));
  let AcpEvent::PermissionRequested { request_id, .. } = next(stream) else {
    panic!("expected permission request");
  };
  let ResponsePayload::SessionSubscribed {
    pending_permissions,
    ..
  } = observer.subscribe(id, None).unwrap()
  else {
    panic!("expected subscription");
  };
  assert_eq!(pending_permissions[0].request_id, request_id);
  observer
    .request(RequestPayload::SessionRespondPermission {
      host_session_id: id.into(),
      request_id,
      option: Some("allow".into()),
    })
    .unwrap();
  backend
    .respond_permission(request_id, PermissionAnswer::Selected("deny".into()))
    .unwrap();

  // The command reply can race any part of the ordered broadcast.
  let mut conflict = false;
  let mut resolved = false;
  let mut ended = false;
  for _ in 0..4 {
    match next_event(stream) {
      BackendEvent::PermissionConflict { request_id: other } if other == request_id => {
        conflict = true
      }
      BackendEvent::PermissionResolved {
        request_id: other,
        outcome: PermissionOutcome::Selected,
        option_id: Some(option),
      } if other == request_id && option == "allow" => resolved = true,
      BackendEvent::Acp(AcpEvent::AgentMessageChunk(s)) if s == "second" => {}
      BackendEvent::Acp(AcpEvent::TurnEnded {
        stop_reason: StopReason::EndTurn,
      }) => ended = true,
      _ => panic!("unexpected event during permission race"),
    }
  }
  assert!(conflict && resolved && ended);
  observer
    .request(RequestPayload::SessionUnsubscribe {
      host_session_id: id.into(),
    })
    .unwrap();
}

// Forward a single real connection. Closing it before host shutdown mimics a
// network outage, preventing the graceful shutdown's final Exited broadcast.
fn forward(listener: &TcpListener, destination: SocketAddr) -> impl FnOnce() + use<> {
  let listener = listener.try_clone().unwrap();
  let (stop, signal) = std::sync::mpsc::channel();
  let relay = thread::spawn(move || {
    let (desktop, _) = listener.accept().unwrap();
    let host = TcpStream::connect(destination).unwrap();
    thread::scope(|scope| {
      scope.spawn(|| {
        let _ = io::copy(&mut &desktop, &mut &host);
      });
      scope.spawn(|| {
        let _ = io::copy(&mut &host, &mut &desktop);
      });
      let _ = signal.recv();
      let _ = desktop.shutdown(Shutdown::Both);
      let _ = host.shutdown(Shutdown::Both);
    });
  });
  move || {
    stop.send(()).unwrap();
    relay.join().unwrap();
  }
}

// Keep the listener bound across restarts so no other process can take its port.
fn serve(listener: &TcpListener, root: &Path) -> impl FnOnce() + use<> {
  let listener = listener.try_clone().unwrap();
  let root = root.to_owned();
  let mut options = ServerOptions::default();
  configure(&mut options);
  options.replay.max_events = 2;
  let (stop, signal) = oneshot::channel();
  let task = thread::spawn(move || {
    serve_for_test(listener, root, options, async move {
      let _ = signal.await;
    })
  });
  move || {
    stop.send(()).unwrap();
    task.join().unwrap().unwrap();
  }
}

fn reconnect_scenarios() {
  let root = tempfile::tempdir().unwrap();
  let project = root.path().join("projects");
  let token: PairingToken = config::pair(&root.path().join("config"), None, Some("Office"))
    .unwrap()
    .parse()
    .unwrap();
  let host = TcpListener::bind("127.0.0.1:0").unwrap();
  let address = host.local_addr().unwrap();
  let shutdown = serve(&host, root.path());
  let observer =
    Client::connect(address.to_string().parse().unwrap(), token.clone(), TIMEOUT).unwrap();
  let relay = TcpListener::bind("127.0.0.1:0").unwrap();
  let target = save_target(&relay.local_addr().unwrap().to_string(), token);

  let cut = forward(&relay, address);
  let (backend, mut stream) = target.clone().start(project.clone()).unwrap();
  assert!(matches!(next(&mut stream), AcpEvent::Initialized { .. }));
  backend.prompt("slow".into()).unwrap();
  assert!(matches!(next(&mut stream), AcpEvent::SessionStarted { .. }));
  assert!(matches!(next(&mut stream), AcpEvent::AgentMessageChunk(s) if s == "waiting"));
  let session = sessions(&observer).remove(0);
  cut();
  assert_eq!(next_event(&mut stream), BackendEvent::Reconnecting);
  assert!(backend.prompt("slow".into()).is_err());
  observer
    .request(RequestPayload::SessionCancel {
      host_session_id: session.host_session_id.clone(),
    })
    .unwrap();

  // One new event and one overlapping retained chunk. Starting at zero would
  // produce a gap, and replaying the chunk would violate this exact order.
  let cut = forward(&relay, address);
  assert_eq!(next_event(&mut stream), BackendEvent::Reconnected);
  assert!(matches!(
    next(&mut stream),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::Cancelled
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

  cut();
  assert_eq!(next_event(&mut stream), BackendEvent::Reconnecting);
  // Three events while offline exceed this host's two-event replay window.
  observer
    .request(RequestPayload::SessionPrompt {
      host_session_id: session.host_session_id,
      text: "gap".into(),
    })
    .unwrap();
  let start = Instant::now();
  while sessions(&observer)[0].pending_permissions != 1 {
    assert!(start.elapsed() < TIMEOUT, "permission never reached host");
    thread::sleep(Duration::from_millis(10));
  }
  let cut = forward(&relay, address);
  assert_eq!(next_event(&mut stream), BackendEvent::Reconnected);
  let BackendEvent::PermissionStillPending { request_id } = next_event(&mut stream) else {
    panic!("missing host confirmation");
  };
  let BackendEvent::ReplayGap {
    pending_permissions,
  } = next_event(&mut stream)
  else {
    panic!("missing gap marker");
  };
  assert_eq!(pending_permissions.len(), 1);
  assert_eq!(pending_permissions[0].request_id, request_id);
  assert!(matches!(next(&mut stream), AcpEvent::AgentMessageChunk(s) if s == "first"));
  assert!(
    matches!(next(&mut stream), AcpEvent::PermissionRequested { request_id: id, .. } if id == request_id)
  );
  backend
    .respond_permission(request_id, PermissionAnswer::Selected("allow".into()))
    .unwrap();
  assert!(
    matches!(next_event(&mut stream), BackendEvent::PermissionResolved { request_id: id, .. } if id == request_id)
  );
  assert!(matches!(next(&mut stream), AcpEvent::AgentMessageChunk(s) if s == "second"));
  assert!(matches!(next(&mut stream), AcpEvent::TurnEnded { .. }));

  cut();
  assert_eq!(next_event(&mut stream), BackendEvent::Reconnecting);
  drop(observer);
  shutdown();
  let shutdown = serve(&host, root.path());
  let cut = forward(&relay, address);
  assert_eq!(next_event(&mut stream), BackendEvent::SessionEndedOnHost);
  assert!(block_on(stream.next()).is_none());
  cut();
  drop(backend);

  // Restart opens a fresh session. The session worker owns the stream's only
  // sender, so EOF proves it stopped without waiting for the one-second retry.
  let cut = forward(&relay, address);
  let (backend, mut stream) = target.start(project).unwrap();
  assert!(matches!(next(&mut stream), AcpEvent::Initialized { .. }));
  cut();
  assert_eq!(next_event(&mut stream), BackendEvent::Reconnecting);
  let start = Instant::now();
  drop(backend);
  assert!(block_on(stream.next()).is_none());
  assert!(start.elapsed() < Duration::from_millis(500));
  shutdown();
}
