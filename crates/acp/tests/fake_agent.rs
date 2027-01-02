#[path = "fake_agent/agent.rs"]
mod agent;

use std::{
  env,
  fs::{self, File},
  path::PathBuf,
  process::{self, Command},
  thread,
  time::{Duration, SystemTime},
};

use futures::{StreamExt, executor::block_on};
use plintel_acp::{
  AcpClient, AcpConfig, AcpError, AcpEvent, EventStream, FileDiff, PermissionAnswer,
  SessionSummary, StopReason, ToolCallStatus, ToolKind,
};

const MARKER: &str = "PLINTEL_FAKE_ACP_AGENT";

fn main() {
  if env::var_os(MARKER).is_none() {
    // Set the marker only on our subprocess tree. Rust 2024 forbids safe
    // mutation of the current process environment.
    let status = Command::new(env::current_exe().unwrap())
      .env(
        MARKER,
        SystemTime::now()
          .duration_since(SystemTime::UNIX_EPOCH)
          .unwrap()
          .as_nanos()
          .to_string(),
      )
      .arg("--parent")
      .status()
      .unwrap();
    assert!(status.success(), "ACP integration tests failed ({status})");
  } else if env::args().nth(1).as_deref() == Some("--parent") {
    thread::spawn(|| {
      thread::sleep(Duration::from_secs(30));
      eprintln!("Timed out waiting for the ACP test peer");
      process::exit(1);
    });
    let lock = File::create_new(lock_path()).unwrap();
    run_tests(&lock);
    drop(lock);
    fs::remove_file(lock_path()).unwrap();
  } else {
    agent::run();
  }
}

fn lock_path() -> PathBuf {
  env::temp_dir().join(format!("plintel-acp-{}.lock", env::var(MARKER).unwrap()))
}

fn config() -> AcpConfig {
  AcpConfig {
    program: env::current_exe().unwrap(),
    args: vec!["--stdio".into()],
    env: Vec::new(),
    cwd: env::temp_dir(),
  }
}

fn config_with_env() -> AcpConfig {
  let mut config = config();
  config
    .env
    .push(("PLINTEL_TEST_ENV".into(), "from-config".into()));
  config
}

fn next(events: &mut EventStream) -> AcpEvent {
  block_on(events.next()).expect("event stream ended early")
}

fn start(prompt: &str) -> (AcpClient, EventStream) {
  start_with(config(), prompt)
}

fn start_with(config: AcpConfig, prompt: &str) -> (AcpClient, EventStream) {
  let (client, mut events) = ready(config);
  client.prompt(prompt).unwrap();
  assert_started(&mut events, "session");
  (client, events)
}

fn assert_started(events: &mut EventStream, id: &'static str) {
  assert_eq!(
    next(events),
    AcpEvent::SessionStarted {
      session_id: id.into()
    }
  );
}

fn ready(config: AcpConfig) -> (AcpClient, EventStream) {
  let history = config.args.iter().any(|arg| arg == "--history");
  let (client, mut events) = AcpClient::start(config).unwrap();
  let init = next(&mut events);
  let AcpEvent::Initialized {
    agent_name,
    agent_version,
    auth_methods,
    can_load_sessions,
    can_list_sessions,
  } = init
  else {
    panic!("expected Initialized, got {init:?}");
  };
  assert_eq!(can_load_sessions, history);
  assert_eq!(can_list_sessions, history);
  assert_eq!(agent_name.as_deref(), Some("Fake"));
  assert_eq!(agent_version.as_deref(), Some("1.0"));
  assert_eq!(auth_methods[0].name(), "Log in");
  (client, events)
}

fn assert_exited(events: &mut EventStream, lock: &File) {
  assert_eq!(next(events), AcpEvent::Exited);
  assert_eq!(block_on(events.next()), None);
  lock
    .try_lock()
    .expect("agent is still holding its process lock");
  lock.unlock().unwrap();
}

fn permission(events: &mut EventStream) -> u64 {
  let event = next(events);
  let AcpEvent::PermissionRequested {
    request_id,
    tool_call_id,
    title,
    options,
    diffs,
  } = event
  else {
    panic!("expected PermissionRequested, got {event:?}");
  };
  assert_eq!(tool_call_id, "tool".into());
  assert_eq!(title, "Write file");
  assert!(diffs.is_empty());
  assert_eq!(options[1].option_id, "allow".into());
  request_id
}

fn session_history(lock: &File) {
  let mut config = config();
  config.args.push("--history".into());
  let (client, mut events) = ready(config);
  let page = AcpEvent::SessionsListed(vec![
    SessionSummary {
      id: "saved".into(),
      title: Some("Review".into()),
      updated_at: Some("2026-12-31T01:02:03.000Z".into()),
    },
    SessionSummary {
      id: "older".into(),
      title: None,
      updated_at: None,
    },
  ]);
  assert_eq!(next(&mut events), page);
  client.list_sessions().unwrap();
  assert_eq!(next(&mut events), page);

  client.load_session("saved".into()).unwrap();
  assert_eq!(
    next(&mut events),
    AcpEvent::UserMessageChunk("first ".into())
  );
  assert_eq!(
    next(&mut events),
    AcpEvent::UserMessageChunk("question".into())
  );
  assert_eq!(
    next(&mut events),
    AcpEvent::AgentMessageChunk("answer".into())
  );
  assert_eq!(
    next(&mut events),
    AcpEvent::SessionLoaded {
      session_id: "saved".into()
    }
  );
  client.prompt("continue").unwrap();
  assert_eq!(
    next(&mut events),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn
    }
  );

  client.new_session().unwrap();
  assert_eq!(next(&mut events), AcpEvent::SessionCleared);
  // The next wire request must be this refresh, even after New session.
  client.list_sessions().unwrap();
  assert_eq!(next(&mut events), page);
  client.prompt("first").unwrap();
  assert_started(&mut events, "fresh");
  assert_eq!(
    next(&mut events),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn
    }
  );
  client.load_session("missing".into()).unwrap();
  assert_eq!(next(&mut events), AcpEvent::LoadFailed);
  assert!(matches!(next(&mut events), AcpEvent::Error(_)));
  client.prompt("continue").unwrap();
  assert_eq!(
    next(&mut events),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn
    }
  );
  client.shutdown();
  assert_exited(&mut events, lock);
}

fn unsupported_history(lock: &File) {
  let (client, mut events) = ready(config());
  client.list_sessions().unwrap();
  client.load_session("saved".into()).unwrap();
  assert!(matches!(next(&mut events), AcpEvent::Error(message) if message.contains("support")));
  client.prompt("continue").unwrap();
  assert_started(&mut events, "session");
  assert_eq!(
    next(&mut events),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn
    }
  );
  client.shutdown();
  assert_exited(&mut events, lock);
}

fn retry_session_creation(lock: &File) {
  let mut config = config();
  config.args.push("--fail-first-new".into());
  let (client, mut events) = ready(config);
  client.prompt("first").unwrap();
  assert_eq!(next(&mut events), AcpEvent::TurnFailed);
  assert!(matches!(next(&mut events), AcpEvent::Error(_)));
  client.prompt("continue").unwrap();
  assert_started(&mut events, "session");
  assert_eq!(
    next(&mut events),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn
    }
  );
  client.shutdown();
  assert_exited(&mut events, lock);
}

fn cancel_session_creation(lock: &File) {
  let mut config = config();
  config.args.push("--hold-new".into());
  let (client, mut events) = ready(config);
  client.prompt("first").unwrap();
  client.new_session().unwrap();
  assert!(matches!(next(&mut events), AcpEvent::Error(message) if message.contains("busy")));
  client.prompt("second").unwrap();
  assert!(matches!(next(&mut events), AcpEvent::Error(message) if message.contains("in progress")));
  client.cancel().unwrap();
  assert_eq!(next(&mut events), AcpEvent::PermissionsCancelled);
  assert_eq!(
    next(&mut events),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::Cancelled
    }
  );
  client.new_session().unwrap();
  assert_eq!(next(&mut events), AcpEvent::SessionCleared);
  client.shutdown();
  assert_exited(&mut events, lock);
}

fn full_turn(lock: &File) {
  let (client, mut events) = start("full");
  assert_eq!(
    next(&mut events),
    AcpEvent::UserMessageChunk("user text".into())
  );
  assert_eq!(
    next(&mut events),
    AcpEvent::AgentThoughtChunk("thinking".into())
  );
  assert_eq!(
    next(&mut events),
    AcpEvent::AgentMessageChunk("hello ".into())
  );
  assert_eq!(
    next(&mut events),
    AcpEvent::ToolCall {
      id: "tool".into(),
      title: "List".into(),
      kind: ToolKind::Search,
      status: ToolCallStatus::InProgress,
      locations: vec![
        PathBuf::from("/workspace/src"),
        PathBuf::from("/workspace/Cargo.toml")
      ],
      command: Some("ls -la".into()),
      diffs: vec![FileDiff {
        path: "/workspace/new.txt".into(),
        old_text: None,
        new_text: "created\n".into(),
      }],
    }
  );
  assert_eq!(
    next(&mut events),
    AcpEvent::ToolCallUpdate {
      id: "tool".into(),
      title: None,
      kind: None,
      status: None,
      locations: None,
      command: None,
      diffs: None,
    }
  );
  assert_eq!(
    next(&mut events),
    AcpEvent::ToolCallUpdate {
      id: "tool".into(),
      title: Some("List files".into()),
      kind: Some(ToolKind::Read),
      status: Some(ToolCallStatus::Completed),
      locations: Some(vec![PathBuf::from("/workspace/src/main.rs")]),
      command: Some("cat Cargo.toml".into()),
      diffs: Some(vec![FileDiff {
        path: "/workspace/src/main.rs".into(),
        old_text: Some("old\n".into()),
        new_text: "new\n".into(),
      }]),
    }
  );
  assert_eq!(
    next(&mut events),
    AcpEvent::AgentMessageChunk("world".into())
  );
  assert_eq!(
    next(&mut events),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn
    }
  );
  client.shutdown();
  assert_exited(&mut events, lock);
}

fn deferred_permission(lock: &File) {
  let (client, mut events) = start("permission");
  let id = permission(&mut events);
  assert_eq!(
    next(&mut events),
    AcpEvent::AgentMessageChunk("still running".into())
  );
  client
    .respond_permission(id, PermissionAnswer::Selected("allow".into()))
    .unwrap();
  assert_eq!(
    next(&mut events),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn
    }
  );
  client.shutdown();
  assert_exited(&mut events, lock);
}

fn cancel_pending(lock: &File) {
  let (client, mut events) = start("cancel");
  assert_ne!(permission(&mut events), permission(&mut events));
  client.cancel().unwrap();
  assert_eq!(next(&mut events), AcpEvent::PermissionsCancelled);
  assert_eq!(
    next(&mut events),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::Cancelled
    }
  );
  client.shutdown();
  assert_exited(&mut events, lock);
}

fn drop_pending(lock: &File) {
  let (client, mut events) = start("drop");
  assert_ne!(permission(&mut events), permission(&mut events));
  drop(client);
  assert_exited(&mut events, lock);
}

fn auth_required(lock: &File) {
  let (client, mut events) = start("auth");
  assert_eq!(next(&mut events), AcpEvent::TurnFailed);
  assert_eq!(
    next(&mut events),
    AcpEvent::AuthRequired {
      message: "Log in first".into()
    }
  );
  client.shutdown();
  assert_exited(&mut events, lock);
}

fn environment_reaches_agent(lock: &File) {
  let (client, mut events) = start_with(config_with_env(), "env");
  assert_eq!(
    next(&mut events),
    AcpEvent::AgentMessageChunk("from-config".into())
  );
  assert_eq!(
    next(&mut events),
    AcpEvent::TurnEnded {
      stop_reason: StopReason::EndTurn
    }
  );
  client.shutdown();
  assert_exited(&mut events, lock);
}

fn exit_mid_prompt(lock: &File) {
  let (client, mut events) = start("exit");
  assert_eq!(
    next(&mut events),
    AcpEvent::AgentMessageChunk("partial".into())
  );
  let id = permission(&mut events);
  client
    .respond_permission(id, PermissionAnswer::Cancelled)
    .unwrap();
  assert_eq!(next(&mut events), AcpEvent::PermissionsCancelled);
  assert!(
    matches!(next(&mut events), AcpEvent::Error(message) if !message.contains("private diagnostic"))
  );
  assert_exited(&mut events, lock);
  assert!(matches!(client.prompt("late"), Err(AcpError::Closed)));
}

fn run_tests(lock: &File) {
  let mut missing = config();
  missing.program = lock_path().join("missing-executable");
  assert!(matches!(
    AcpClient::start(missing),
    Err(AcpError::LaunchFailed)
  ));
  let mut relative = config();
  relative.cwd = ".".into();
  assert!(matches!(
    AcpClient::start(relative),
    Err(AcpError::RelativeCwd)
  ));
  println!("invalid configurations ... ok");

  session_history(lock);
  println!("list, replay, continue and start fresh ... ok");
  unsupported_history(lock);
  println!("unsupported session history ... ok");
  retry_session_creation(lock);
  println!("retry after failed session creation ... ok");
  cancel_session_creation(lock);
  println!("busy and stop during session creation ... ok");
  full_turn(lock);
  println!("full turn ... ok");
  deferred_permission(lock);
  println!("updates during permission request ... ok");
  cancel_pending(lock);
  println!("cancel pending requests ... ok");
  drop_pending(lock);
  println!("drop with pending requests ... ok");
  auth_required(lock);
  println!("authentication required ... ok");
  environment_reaches_agent(lock);
  println!("environment reaches child ... ok");
  exit_mid_prompt(lock);
  println!("exit mid-prompt ... ok");
}
