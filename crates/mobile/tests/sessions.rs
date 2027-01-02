//! Real in-process host with a stdio fake agent, exercising the UniFFI core's
//! synchronous mobile API end to end.
//!
//! `harness = false`: the binary doubles as the fake ACP agent (`--stdio`).

use std::env;
use std::io::{self, BufRead, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use plintel_acp::AcpConfig;
use plintel_core::protocol::{AgentAdapter, AgentInfo, AgentKind, AgentLogin, ErrorCode};
use plintel_host::{config, serve_for_test, server::ServerOptions};
use plintel_mobile::{
  HostNotificationListener, HostWatcher, MobileAgentKind, MobileClient, MobileConnectionState,
  MobileError, MobileEvent, MobileEventListener, MobileNotificationEvent as Notification,
  MobilePermissionStatus, MobileSessionState, MobileTranscriptItem, MobileTranscriptSnapshot,
  probe_host,
};
use serde_json::{Value, json};
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT_MS: u64 = 5000;

fn main() {
  if env::args().nth(1).as_deref() == Some("--stdio") {
    fake_agent();
    return;
  }
  browse();
  streaming();
  permission_race();
  host_watcher();
  watcher_reconnect();
  reconnect();
  reattach();
  saved_sessions();
  println!("Mobile core integration tests passed");
}

// --- Fake ACP agent (run as the host's launched agent process) ---

fn send(mut message: Value) {
  message["jsonrpc"] = json!("2.0");
  let mut out = io::stdout().lock();
  serde_json::to_writer(&mut out, &message).unwrap();
  writeln!(out).unwrap();
  out.flush().unwrap();
}

fn chunk(session: &str, kind: &str, text: &str) {
  send(json!({"method":"session/update","params":{
    "sessionId":session,"update":{"sessionUpdate":kind,
      "content":{"type":"text","text":text}}
  }}));
}

fn permission_request() {
  send(
    json!({"id":91,"method":"session/request_permission","params":{
      "sessionId":"fake","toolCall":{"toolCallId":"edit","title":"Edit file"},
      "options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},
        {"optionId":"deny","name":"Deny","kind":"reject_once"}]
    }}),
  );
}

fn fake_agent() {
  let mut pending: Option<Value> = None;
  for line in io::stdin().lock().lines() {
    let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
    let id = request["id"].clone();
    match request["method"].as_str() {
      Some("initialize") => {
        send(
          json!({"id":id,"result":{"protocolVersion":1,"agentCapabilities":{
            "loadSession":true,"sessionCapabilities":{"list":{}}
          }}}),
        );
      }
      Some("session/list") => {
        send(json!({"id":id,"result":{"sessions":[{
          "sessionId":"saved","cwd":request["params"]["cwd"],
          "title":"Review","updatedAt":"2026-12-31T01:02:03.000Z"
        }]}}));
      }
      Some("session/load") => {
        if request["params"]["sessionId"] == "saved" {
          chunk("saved", "user_message_chunk", "question");
          chunk("saved", "agent_message_chunk", "answer");
          send(json!({"id":id,"result":{}}));
        } else {
          send(json!({"id":id,"error":{"code":-32602,"message":"load failed"}}));
        }
      }
      Some("session/new") => send(json!({"id":id,"result":{"sessionId":"fake"}})),
      Some("session/prompt") => {
        pending = Some(id.clone());
        match request["params"]["prompt"][0]["text"].as_str() {
          Some("stream") => {
            chunk("fake", "agent_thought_chunk", "Let me ");
            chunk("fake", "agent_thought_chunk", "think.");
            chunk("fake", "agent_message_chunk", "Hello ");
            chunk("fake", "agent_message_chunk", "world.");
            send(
              json!({"method":"session/update","params":{"sessionId":"fake","update":{
                "sessionUpdate":"tool_call","toolCallId":"edit","title":"Edit file",
                "kind":"edit","status":"in_progress","locations":[{"path":"src/a.rs"}]
              }}}),
            );
            send(
              json!({"method":"session/update","params":{"sessionId":"fake","update":{
                "sessionUpdate":"tool_call_update","toolCallId":"edit","status":"completed",
                "rawInput":{"command":"ls"},
                "content":[{"type":"diff","path":"src/a.rs","oldText":"old","newText":"new"}]
              }}}),
            );
            send(json!({"id":id,"result":{"stopReason":"end_turn"}}));
          }
          Some("permission") => {
            chunk("fake", "agent_message_chunk", "first");
            permission_request();
          }
          _ => {}
        }
      }
      None => {
        // The answer to our `session/request_permission`.
        assert!(request["result"]["outcome"]["optionId"] == "allow");
        chunk("fake", "agent_message_chunk", "second");
        send(json!({"id":pending.take().unwrap(),"result":{"stopReason":"end_turn"}}));
      }
      Some("session/cancel") => {
        send(json!({"id":pending.take().unwrap(),"result":{"stopReason":"cancelled"}}));
      }
      _ => {}
    }
  }
}

// --- Test harness ---

struct Host {
  dir: TempDir,
  address: String,
  token: String,
  shutdown: Option<oneshot::Sender<()>>,
  task: Option<thread::JoinHandle<io::Result<()>>>,
}

impl Host {
  fn start(configure: impl FnOnce(&mut ServerOptions)) -> Self {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_owned();
    let token = config::pair(&root.join("config"), None, Some("Test host")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let mut options = ServerOptions {
      scanner: Arc::new(Vec::new),
      ..ServerOptions::default()
    };
    configure(&mut options);
    let (shutdown, signal) = oneshot::channel();
    let task = thread::spawn(move || {
      serve_for_test(listener, root, options, async move {
        let _ = signal.await;
      })
    });
    Self {
      dir,
      address,
      token,
      shutdown: Some(shutdown),
      task: Some(task),
    }
  }

  fn project(&self) -> PathBuf {
    self.dir.path().join("projects")
  }

  fn shutdown(&mut self) {
    self.shutdown.take();
  }
}

impl Drop for Host {
  fn drop(&mut self) {
    self.shutdown();
    if let Some(task) = self.task.take() {
      task.join().unwrap().unwrap();
    }
  }
}

fn configure(options: &mut ServerOptions) {
  options.scanner = Arc::new(|| {
    vec![AgentInfo {
      kind: AgentKind::OpenCode,
      name: "OpenCode".into(),
      installed: true,
      version: None,
      adapter: AgentAdapter::NotNeeded,
      login: AgentLogin::Unknown,
      launchable: true,
    }]
  });
  options.launcher = Arc::new(|kind, cwd| {
    assert_eq!(kind, AgentKind::OpenCode);
    Ok(AcpConfig {
      program: env::current_exe().map_err(|_| ErrorCode::AgentUnavailable)?,
      args: vec!["--stdio".into()],
      env: Vec::new(),
      cwd,
    })
  });
}

struct Listener {
  tx: mpsc::Sender<MobileEvent>,
}

impl MobileEventListener for Listener {
  fn on_event(&self, event: MobileEvent) {
    let _ = self.tx.send(event);
  }
}

fn connect(host: &Host) -> (Arc<MobileClient>, mpsc::Receiver<MobileEvent>) {
  let (tx, rx) = mpsc::channel();
  let client = MobileClient::connect(
    host.address.clone(),
    host.token.clone(),
    CONNECT_TIMEOUT_MS,
    Box::new(Listener { tx }),
  )
  .unwrap();
  (client, rx)
}

fn wait_snapshot(
  rx: &mpsc::Receiver<MobileEvent>,
  predicate: impl Fn(&MobileTranscriptSnapshot) -> bool,
) -> MobileTranscriptSnapshot {
  let start = Instant::now();
  loop {
    assert!(
      start.elapsed() < TIMEOUT,
      "timed out waiting for transcript"
    );
    match rx.recv_timeout(Duration::from_millis(100)) {
      Ok(MobileEvent::TranscriptUpdated { snapshot }) => {
        if predicate(&snapshot) {
          return snapshot;
        }
      }
      Ok(_) => {}
      Err(_) => {}
    }
  }
}

fn wait_connection(
  rx: &mpsc::Receiver<MobileEvent>,
  predicate: impl Fn(&MobileConnectionState) -> bool,
) {
  let start = Instant::now();
  loop {
    assert!(
      start.elapsed() < TIMEOUT,
      "timed out waiting for connection state"
    );
    match rx.recv_timeout(Duration::from_millis(100)) {
      Ok(MobileEvent::ConnectionChanged { state }) => {
        if predicate(&state) {
          return;
        }
      }
      Ok(_) => {}
      Err(_) => {}
    }
  }
}

fn pending_request(snapshot: &MobileTranscriptSnapshot) -> Option<u64> {
  snapshot.items.iter().find_map(|item| match item {
    MobileTranscriptItem::Permission {
      request_id,
      status: MobilePermissionStatus::Pending,
      ..
    } => Some(*request_id),
    _ => None,
  })
}

fn has_agent_text(snapshot: &MobileTranscriptSnapshot, text: &str) -> bool {
  snapshot.items.iter().any(|item| {
    matches!(
      item,
      MobileTranscriptItem::AgentMessage { text: body, .. } if body == text
    )
  })
}

fn same_path(actual: &str, expected: &Path) {
  assert_eq!(
    Path::new(actual).canonicalize().unwrap(),
    expected.canonicalize().unwrap()
  );
}

// --- Tests ---

fn browse() {
  let host = Host::start(configure);
  let probed = probe_host(host.address.clone(), host.token.clone(), CONNECT_TIMEOUT_MS).unwrap();
  assert_eq!(probed.protocol_version, 1);
  assert_eq!(probed.host_name, "Test host");
  assert!(!probed.os.is_empty());
  assert!(!probed.host_id.is_empty());

  let (client, _rx) = connect(&host);
  let info = client.host_info().unwrap();
  assert_eq!(info, probed);
  same_path(&info.projects_dir, &host.project());

  assert!(client.list_projects().unwrap().projects.is_empty());
  let created = client.create_project("demo".into()).unwrap();
  assert_eq!(created.name, "demo");
  same_path(&created.path, &host.project().join("demo"));

  let opened = client.open_project(created.path.clone()).unwrap();
  assert_eq!(opened.name, "demo");

  let projects = client.list_projects().unwrap();
  assert!(projects.projects.iter().any(|p| p.name == "demo"));

  let agents = client.list_agents().unwrap();
  assert_eq!(agents.len(), 1);
  assert_eq!(agents[0].name, "OpenCode");
  assert!(agents[0].launchable);

  assert!(client.active_sessions().unwrap().is_empty());
  client.disconnect();
  assert_eq!(client.host_info(), Err(MobileError::AlreadyClosed));
}

fn streaming() {
  let host = Host::start(configure);
  let (client, rx) = connect(&host);
  let session = client
    .start_session(
      host.project().display().to_string(),
      MobileAgentKind::OpenCode,
    )
    .unwrap();
  assert!(!session.host_session_id.is_empty());

  client.send_prompt("stream".into()).unwrap();

  let snapshot = wait_snapshot(&rx, |s| {
    has_agent_text(s, "Hello world.")
      && s.items.iter().any(|i| {
        matches!(
          i,
          MobileTranscriptItem::ToolCall { status, command, diffs, .. }
            if status == "completed" && command.as_deref() == Some("ls") && diffs.len() == 1
        )
      })
      && s.status == MobileSessionState::Ready
  });
  assert!(has_agent_text(&snapshot, "Hello world."));
  assert!(snapshot.items.iter().any(|i| matches!(
    i,
    MobileTranscriptItem::AgentThought { text, .. } if text == "Let me think."
  )));

  client.stop_session().unwrap();
  let start = Instant::now();
  while client
    .active_sessions()
    .unwrap()
    .iter()
    .all(|s| s.status != MobileSessionState::Exited)
  {
    assert!(start.elapsed() < TIMEOUT, "session did not exit");
    thread::sleep(Duration::from_millis(10));
  }
  client.disconnect();
}

fn permission_race() {
  let host = Host::start(configure);
  let (a, a_rx) = connect(&host);
  let (b, b_rx) = connect(&host);

  let session = a
    .start_session(
      host.project().display().to_string(),
      MobileAgentKind::OpenCode,
    )
    .unwrap();
  b.reattach_session(session.host_session_id.clone()).unwrap();

  a.send_prompt("permission".into()).unwrap();

  let a_snap = wait_snapshot(&a_rx, |s| pending_request(s).is_some());
  wait_snapshot(&b_rx, |s| pending_request(s).is_some());
  let request_id = pending_request(&a_snap).unwrap();

  a.respond_permission(request_id, Some("allow".into()))
    .unwrap();
  let result = b.respond_permission(request_id, Some("deny".into()));
  assert!(matches!(result, Err(MobileError::Conflict { .. })));

  wait_snapshot(&a_rx, |s| {
    matches!(
      s.items.iter().find(|i| matches!(i, MobileTranscriptItem::Permission { request_id: id, .. } if *id == request_id)),
      Some(MobileTranscriptItem::Permission { status: MobilePermissionStatus::Answered { option_name }, .. })
        if option_name == "Allow"
    )
  });
  wait_snapshot(&b_rx, |s| {
    matches!(
      s.items.iter().find(|i| matches!(i, MobileTranscriptItem::Permission { request_id: id, .. } if *id == request_id)),
      Some(MobileTranscriptItem::Permission { status: MobilePermissionStatus::AnsweredElsewhere { option_name: Some(name) }, .. })
        if name == "Allow"
    )
  });

  a.disconnect();
  b.disconnect();
}

struct Notifications(mpsc::Sender<Notification>);

impl HostNotificationListener for Notifications {
  fn on_notification_event(&self, event: Notification) {
    let _ = self.0.send(event);
  }
}

fn watch(address: String, host: &Host) -> (Arc<HostWatcher>, mpsc::Receiver<Notification>) {
  let (tx, rx) = mpsc::channel();
  let watcher = HostWatcher::connect(
    address,
    host.token.clone(),
    1200,
    Box::new(Notifications(tx)),
  )
  .unwrap();
  (watcher, rx)
}

fn host_watcher() {
  let host = Host::start(configure);
  let project = host.project().display().to_string();
  let (client, rx) = connect(&host);
  let first = client
    .start_session(project.clone(), MobileAgentKind::OpenCode)
    .unwrap();
  client.send_prompt("permission".into()).unwrap();
  wait_snapshot(&rx, |s| pending_request(s) == Some(0));
  let (watcher, events) = watch(host.address.clone(), &host);
  let next = || events.recv_timeout(TIMEOUT).unwrap();
  let Notification::Connected {
    pending_permissions,
  } = next()
  else {
    panic!("missing initial snapshot");
  };
  assert_eq!(watcher.pending_permissions(), pending_permissions);
  assert_eq!(pending_permissions.len(), 1);
  assert_eq!(
    pending_permissions[0].host_session_id,
    first.host_session_id
  );
  assert_eq!(pending_permissions[0].title, "Edit file");
  assert_eq!(pending_permissions[0].options[0].option_id, "allow");

  // Attaching to another session detaches the first socket. Both agents
  // assign request 0, so deduplication must include the session id.
  let second = client
    .start_session(project, MobileAgentKind::OpenCode)
    .unwrap();
  client.send_prompt("permission".into()).unwrap();
  let Notification::PermissionRequested { permission } = next() else {
    panic!("missing live permission");
  };
  assert_eq!(permission.host_session_id, second.host_session_id);
  assert_eq!(permission.request_id, 0);
  assert_eq!(watcher.pending_permissions().len(), 2);

  watcher
    .respond_permission(first.host_session_id.clone(), 0, Some("allow".into()))
    .unwrap();
  assert!(matches!(next(), Notification::PermissionResolved {
    host_session_id, request_id: 0, option_id: Some(option), cancelled: false, ..
  } if host_session_id == first.host_session_id && option == "allow"));
  assert!(
    matches!(next(), Notification::TurnFinished { host_session_id, stop_reason, .. }
    if host_session_id == first.host_session_id && stop_reason == "end_turn")
  );
  assert_eq!(watcher.pending_permissions(), vec![permission]);

  client.respond_permission(0, Some("allow".into())).unwrap();
  assert!(matches!(
    watcher.respond_permission(second.host_session_id.clone(), 0, None),
    Err(MobileError::Conflict { .. })
  ));
  assert!(
    matches!(next(), Notification::PermissionResolved { host_session_id, .. }
    if host_session_id == second.host_session_id)
  );
  assert!(matches!(next(), Notification::TurnFinished { .. }));
  assert!(watcher.pending_permissions().is_empty());
  client.disconnect();
  assert_eq!(watcher.connection_state(), MobileConnectionState::Connected);
  watcher.disconnect();
  watcher.disconnect();
  assert!(matches!(
    watcher.connection_state(),
    MobileConnectionState::Disconnected { .. }
  ));
  assert_eq!(
    watcher.respond_permission(second.host_session_id, 0, None),
    Err(MobileError::AlreadyClosed)
  );
  assert!(matches!(
    events.try_recv(),
    Err(mpsc::TryRecvError::Disconnected)
  ));
}

fn watcher_reconnect() {
  let host = Host::start(configure);
  let mut relay = Relay::start(host.address.parse().unwrap());
  let (watcher, events) = watch(relay.address(), &host);
  let next = || events.recv_timeout(TIMEOUT).unwrap();
  let (client, rx) = connect(&host);
  client
    .start_session(
      host.project().display().to_string(),
      MobileAgentKind::OpenCode,
    )
    .unwrap();
  assert_eq!(
    next(),
    Notification::Connected {
      pending_permissions: vec![]
    }
  );
  client.send_prompt("permission".into()).unwrap();
  assert!(matches!(next(), Notification::PermissionRequested { .. }));
  wait_snapshot(&rx, |s| pending_request(s) == Some(0));
  let changed = |state| assert_eq!(next(), Notification::ConnectionChanged { state });
  relay.cut();
  changed(MobileConnectionState::Reconnecting { attempt: 1 });
  // Leave the relay down for one failed handshake, then restore the
  // connection while the original permission is still outstanding.
  changed(MobileConnectionState::Reconnecting { attempt: 2 });
  relay.resume();
  changed(MobileConnectionState::Connected);
  assert_eq!(watcher.pending_permissions().len(), 1);
  relay.cut();
  changed(MobileConnectionState::Reconnecting { attempt: 1 });
  client.respond_permission(0, Some("allow".into())).unwrap();
  wait_snapshot(&rx, |s| {
    has_agent_text(s, "second") && s.status == MobileSessionState::Ready
  });
  client.send_prompt("permission".into()).unwrap();
  wait_snapshot(&rx, |s| pending_request(s) == Some(1));
  relay.resume();
  changed(MobileConnectionState::Connected);
  assert!(matches!(
    next(),
    Notification::PermissionResolved { request_id: 0, .. }
  ));
  assert!(matches!(next(), Notification::TurnFinished { .. }));
  let Notification::PermissionRequested { permission } = next() else {
    panic!("expected a new request during replay");
  };
  assert_eq!(permission.request_id, 1);
  assert_eq!(watcher.pending_permissions(), vec![permission]);

  relay.cut();
  changed(MobileConnectionState::Reconnecting { attempt: 1 });
  relay.resume();
  watcher
    .respond_permission(
      client.transcript_snapshot().unwrap().host_session_id,
      1,
      Some("allow".into()),
    )
    .unwrap();
  changed(MobileConnectionState::Connected);
  assert!(matches!(
    next(),
    Notification::PermissionResolved { request_id: 1, .. }
  ));
  assert!(matches!(next(), Notification::TurnFinished { .. }));
  assert!(watcher.pending_permissions().is_empty());

  relay.cut();
  changed(MobileConnectionState::Reconnecting { attempt: 1 });
  let (done, finished) = mpsc::channel();
  thread::spawn(move || {
    watcher.disconnect();
    done.send(()).unwrap();
  });
  finished.recv_timeout(Duration::from_secs(2)).unwrap();
  assert!(matches!(
    events.try_recv(),
    Err(mpsc::TryRecvError::Disconnected)
  ));
}

fn reconnect() {
  let host = Host::start(configure);
  let destination: SocketAddr = host.address.parse().unwrap();
  let mut relay = Relay::start(destination);
  let relay_addr = relay.address();

  let (tx, rx) = mpsc::channel();
  let client = MobileClient::connect(
    relay_addr.clone(),
    host.token.clone(),
    CONNECT_TIMEOUT_MS,
    Box::new(Listener { tx }),
  )
  .unwrap();
  client
    .start_session(
      host.project().display().to_string(),
      MobileAgentKind::OpenCode,
    )
    .unwrap();
  client.send_prompt("stream".into()).unwrap();

  wait_snapshot(&rx, |s| {
    has_agent_text(s, "Hello world.") && s.status == MobileSessionState::Ready
  });

  relay.cut();
  wait_connection(&rx, |s| {
    matches!(s, MobileConnectionState::Reconnecting { .. })
  });
  relay.resume();
  wait_connection(&rx, |s| matches!(s, MobileConnectionState::Connected));

  let snapshot = client.transcript_snapshot().unwrap();
  assert_eq!(
    snapshot
      .items
      .iter()
      .filter(
        |i| matches!(i, MobileTranscriptItem::AgentMessage { text, .. } if text == "Hello world.")
      )
      .count(),
    1
  );

  client.send_prompt("stream".into()).unwrap();
  wait_snapshot(&rx, |s| {
    s.items
      .iter()
      .filter(
        |i| matches!(i, MobileTranscriptItem::AgentMessage { text, .. } if text == "Hello world."),
      )
      .count()
      >= 2
  });
  client.disconnect();
}

fn reattach() {
  let host = Host::start(configure);
  let (a, a_rx) = connect(&host);

  let session = a
    .start_session(
      host.project().display().to_string(),
      MobileAgentKind::OpenCode,
    )
    .unwrap();
  a.send_prompt("permission".into()).unwrap();
  let a_snap = wait_snapshot(&a_rx, |s| pending_request(s).is_some());
  let request_id = pending_request(&a_snap).unwrap();
  a.detach_session();

  let active = a.active_sessions().unwrap();
  assert!(
    active
      .iter()
      .any(|s| s.host_session_id == session.host_session_id && s.subscribers == 0)
  );

  let (b, b_rx) = connect(&host);
  b.reattach_session(session.host_session_id.clone()).unwrap();

  let replay = wait_snapshot(&b_rx, |s| {
    has_agent_text(s, "first") && pending_request(s) == Some(request_id)
  });
  assert!(replay.items.iter().any(|i| matches!(
    i,
    MobileTranscriptItem::Permission { request_id: id, status: MobilePermissionStatus::Pending, .. } if *id == request_id
  )));

  b.respond_permission(request_id, Some("allow".into()))
    .unwrap();
  wait_snapshot(&b_rx, |s| {
    has_agent_text(s, "second")
      && matches!(
        s.items.iter().find(|i| matches!(i, MobileTranscriptItem::Permission { request_id: id, .. } if *id == request_id)),
        Some(MobileTranscriptItem::Permission { status: MobilePermissionStatus::Answered { .. }, .. })
      )
  });

  a.disconnect();
  b.disconnect();
}

fn saved_sessions() {
  let host = Host::start(configure);
  let (client, rx) = connect(&host);
  let project = host.project().display().to_string();

  let saved = client
    .list_saved_sessions(project.clone(), MobileAgentKind::OpenCode)
    .unwrap();
  assert_eq!(saved.len(), 1);
  assert_eq!(saved[0].session_id, "saved");
  assert_eq!(saved[0].title.as_deref(), Some("Review"));

  let session = client
    .load_session(project, MobileAgentKind::OpenCode, "saved".into())
    .unwrap();
  assert_eq!(session.session_id.as_deref(), Some("saved"));

  wait_snapshot(&rx, |s| has_agent_text(s, "answer"));
  let snapshot = client.transcript_snapshot().unwrap();
  assert!(snapshot.items.iter().any(|i| matches!(
    i,
    MobileTranscriptItem::UserMessage { text, .. } if text == "question"
  )));
  assert!(has_agent_text(&snapshot, "answer"));
  client.disconnect();
}

// --- TCP relay for reconnect scenarios ---

struct Relay {
  listener: TcpListener,
  destination: SocketAddr,
  stop: Option<mpsc::Sender<()>>,
  task: Option<thread::JoinHandle<()>>,
}

impl Relay {
  fn start(destination: SocketAddr) -> Self {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut relay = Self {
      listener,
      destination,
      stop: None,
      task: None,
    };
    relay.resume();
    relay
  }

  fn address(&self) -> String {
    self.listener.local_addr().unwrap().to_string()
  }

  fn resume(&mut self) {
    let listener = self.listener.try_clone().unwrap();
    let destination = self.destination;
    let (stop, signal) = mpsc::channel();
    let task = thread::spawn(move || run_relay(listener, destination, signal));
    self.stop = Some(stop);
    self.task = Some(task);
  }

  fn cut(&mut self) {
    if let Some(stop) = self.stop.take() {
      let _ = stop.send(());
    }
    if let Some(task) = self.task.take() {
      let _ = task.join();
    }
  }
}

impl Drop for Relay {
  fn drop(&mut self) {
    self.cut();
  }
}

fn run_relay(listener: TcpListener, destination: SocketAddr, done: mpsc::Receiver<()>) {
  listener.set_nonblocking(true).unwrap();
  let mut forwards = Vec::new();
  loop {
    match listener.accept() {
      Ok((client, _)) => {
        if let Ok(host) = TcpStream::connect(destination) {
          client.set_nonblocking(false).unwrap();
          host.set_nonblocking(false).unwrap();
          let (stop, signal) = mpsc::channel();
          forwards.push((
            stop,
            thread::spawn(move || {
              thread::scope(|scope| {
                scope.spawn(|| {
                  let _ = io::copy(&mut &client, &mut &host);
                });
                scope.spawn(|| {
                  let _ = io::copy(&mut &host, &mut &client);
                });
                let _ = signal.recv();
                let _ = client.shutdown(Shutdown::Both);
                let _ = host.shutdown(Shutdown::Both);
              });
            }),
          ));
        }
      }
      Err(ref error) if error.kind() == io::ErrorKind::WouldBlock => {
        if done.try_recv().is_ok() {
          break;
        }
        thread::sleep(Duration::from_millis(5));
      }
      Err(_) => break,
    }
  }
  for (stop, handle) in forwards {
    let _ = stop.send(());
    let _ = handle.join();
  }
}
