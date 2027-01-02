//! Exercise real stdio workers and authenticated WebSockets on both host platforms.

use std::env;
use std::fs::{self, File};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use plintel_acp::AcpConfig;
use plintel_core::protocol::{AgentKind, ErrorCode};
use plintel_host::{
  config,
  server::{self, ReplayLimits, ServerOptions},
};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const LOCK: &str = "PLINTEL_FAKE_AGENT_LOCK";

fn main() {
  if env::args().nth(1).as_deref() == Some("--stdio") {
    fake_agent();
    return;
  }
  std::thread::spawn(|| {
    std::thread::sleep(Duration::from_secs(30));
    eprintln!("Host session tests timed out");
    std::process::exit(1);
  });
  tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()
    .unwrap()
    .block_on(async {
      tokio::join!(history_timeouts(), async {
        streaming_and_fanout().await;
        reconnect().await;
        overflow().await;
        oversized().await;
        errors_and_cleanup().await;
        session_cap().await;
        notifications().await;
        permissions().await;
        permission_cleanup().await;
        saved_sessions().await;
        listing_limits_and_shutdown().await;
        idle_reaping().await;
      });
    });
  println!("Host session tests passed");
}

fn send(mut message: Value) {
  message["jsonrpc"] = json!("2.0");
  println!("{message}");
  io::stdout().flush().unwrap();
}

fn update(update: Value) {
  send(json!({"method":"session/update","params":{"sessionId":"fake","update":update}}));
}

fn chunk(text: &str) {
  update(json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}));
}

fn fake_agent() {
  let path = PathBuf::from(env::var_os(LOCK).unwrap());
  let lock = File::create_new(&path).unwrap();
  lock.lock().unwrap();
  let history = env::args().any(|arg| arg == "--history");
  let caps = if history {
    json!({"loadSession":true,"sessionCapabilities":{"list":{}}})
  } else {
    json!({})
  };
  let mut pending = None;
  let mut permission = None;
  let mut loaded = false;
  for line in io::stdin().lock().lines() {
    let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
    let id = &request["id"];
    if request["method"].is_null() {
      let outcome = &request["result"]["outcome"];
      let cancelled = outcome["outcome"] == "cancelled";
      if permission.is_none() {
        continue;
      }
      chunk(if cancelled {
        "cancelled"
      } else {
        outcome["optionId"].as_str().unwrap()
      });
      let reason = if cancelled { "cancelled" } else { "end_turn" };
      send(json!({"id":permission.take().unwrap(),"result":{"stopReason":reason}}));
      continue;
    }
    match request["method"].as_str().unwrap() {
      "initialize" => send(json!({"id":id,"result":{"protocolVersion":1,
        "agentCapabilities":caps,"agentInfo":{"name":"Fake","version":"1.0"}}})),
      "session/list" if history => {
        let cwd = &request["params"]["cwd"];
        if path.parent().unwrap().join("hold-list").exists() {
          continue;
        }
        if path.parent().unwrap().join("fail-list").exists() {
          send(json!({"id":id,"error":{"code":-32603,"message":"failed"}}));
          continue;
        }
        let mut sessions = vec![
          json!({"sessionId":"saved","cwd":cwd,"title":"Review","updatedAt":"2026-12-31T01:02:03.000Z"}),
        ];
        sessions.extend((1..10).map(|n| json!({"sessionId":n.to_string(),"cwd":cwd})));
        send(json!({"id":id,"result":{"sessions":sessions,"nextCursor":"more"}}));
      }
      "session/load" if history => {
        let session = &request["params"]["sessionId"];
        if session == "hold" {
          continue;
        }
        if session != "saved" {
          let code = if session == "auth" { -32000 } else { -32602 };
          send(json!({"id":id,"error":{"code":code,"message":"load failed"}}));
          continue;
        }
        loaded = true;
        for (kind, text) in [
          ("user_message_chunk", "question"),
          ("agent_message_chunk", "answer"),
        ] {
          send(
            json!({"method":"session/update","params":{"sessionId":session,
            "update":{"sessionUpdate":kind,"content":{"type":"text","text":text}}}}),
          );
        }
        send(json!({"id":id,"result":{}}));
      }
      "session/new" => send(json!({"id":id,"result":{"sessionId":"fake"}})),
      "session/cancel" => {
        if let Some(turn) = pending.take() {
          send(json!({"id":turn,"result":{"stopReason":"cancelled"}}));
        }
      }
      "session/prompt" => {
        let text = request["params"]["prompt"][0]["text"].as_str().unwrap();
        if text == "exit" {
          return;
        } else if loaded {
          assert_eq!(request["params"]["sessionId"], "saved");
          send(
            json!({"method":"session/update","params":{"sessionId":"saved",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"continued"}}}}),
          );
        } else if text == "permission" || text == "fail-permission" {
          permission = Some(id.clone());
          send(
            json!({"id":91,"method":"session/request_permission","params":{
            "sessionId":"fake","toolCall":{"toolCallId":"write","title":"Write file",
              "content":[{"type":"diff","path":"a","newText":"new"}]},
            "options":[{"optionId":"deny","name":"No","kind":"reject_once"},
              {"optionId":"allow","name":"Yes","kind":"allow_once"}]}}),
          );
          if text == "fail-permission" {
            send(json!({"id":id,"error":{"code":-32603,"message":"failed"}}));
            permission = None;
          }
          continue;
        } else if text == "fail" || text == "auth" {
          let code = if text == "auth" { -32000 } else { -32603 };
          send(json!({"id":id,"error":{"code":code,"message":"failed"}}));
          continue;
        } else if text == "slow" {
          pending = Some(id.clone());
          chunk("waiting");
          continue;
        } else if let Some(count) = text.strip_prefix("burst:") {
          for i in 0..count.parse::<usize>().unwrap() {
            chunk(&i.to_string());
          }
        } else if text == "resume" {
          chunk("first");
          // Only continue once the test has observed the socket disconnect.
          while !path.with_extension("resume").exists() {
            std::thread::sleep(Duration::from_millis(5));
          }
          chunk("second");
          chunk("third");
        } else if text == "large" {
          chunk(&"x".repeat(2048));
        } else {
          update(
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking"}}),
          );
          update(
            json!({"sessionUpdate":"tool_call","toolCallId":"t","kind":"edit",
            "status":"in_progress","title":"Write","locations":[{"path":"a"}],
            "content":[{"type":"diff","path":"a","newText":"new"}]}),
          );
          update(json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"completed"}));
          for word in ["one", "two", "three"] {
            chunk(word);
          }
        }
        send(json!({"id":id,"result":{"stopReason":"end_turn"}}));
      }
      _ => panic!("unexpected ACP method"),
    }
  }
}

struct TempDir(PathBuf);

impl Drop for TempDir {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.0);
  }
}

struct Host {
  dir: TempDir,
  url: String,
  token: String,
  shutdown: oneshot::Sender<()>,
  task: JoinHandle<io::Result<()>>,
}

fn launch(agent: AgentKind, cwd: PathBuf) -> Result<AcpConfig, ErrorCode> {
  if agent != AgentKind::OpenCode {
    return Err(ErrorCode::AgentUnavailable);
  }
  Ok(AcpConfig {
    program: env::current_exe().unwrap(),
    args: vec!["--stdio".into()],
    env: vec![(LOCK.into(), cwd.join("agent.lock").display().to_string())],
    cwd,
  })
}

impl Host {
  async fn start(limits: ReplayLimits) -> Self {
    Self::configured(ServerOptions {
      replay: limits,
      launcher: Arc::new(launch),
      ..ServerOptions::default()
    })
    .await
  }

  async fn configured(options: ServerOptions) -> Self {
    let dir = TempDir(env::temp_dir().join(format!("host-sessions-{}", getrandom::u64().unwrap())));
    fs::create_dir(&dir.0).unwrap();
    let token = config::pair(&dir.0, None, None).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let (shutdown, signal) = oneshot::channel();
    let task = tokio::spawn(server::serve_with_options(
      listener,
      dir.0.clone(),
      Some(dir.0.join("projects")),
      options,
      async move {
        let _ = signal.await;
      },
    ));
    Self {
      dir,
      url,
      token,
      shutdown,
      task,
    }
  }

  async fn connect(&self) -> Client {
    let mut request = self.url.as_str().into_client_request().unwrap();
    request.headers_mut().insert(
      "Authorization",
      format!("Bearer {}", self.token).parse().unwrap(),
    );
    Client(connect_async(request).await.unwrap().0)
  }

  fn project(&self) -> &Path {
    &self.dir.0
  }

  async fn stop(self) {
    self.shutdown.send(()).unwrap();
    self.task.await.unwrap().unwrap();
  }
}

struct Client(WebSocketStream<MaybeTlsStream<TcpStream>>);

impl Client {
  async fn next(&mut self) -> Value {
    let Message::Text(text) = self.0.next().await.unwrap().unwrap() else {
      panic!("expected text")
    };
    serde_json::from_str(&text).unwrap()
  }

  async fn send(&mut self, payload: Value) {
    let frame = json!({"kind":"request","id":"1","payload":payload});
    self
      .0
      .send(Message::Text(frame.to_string().into()))
      .await
      .unwrap();
  }

  async fn request(&mut self, payload: Value) -> Value {
    self.send(payload).await;
    let reply = self.next().await;
    assert_eq!(reply["kind"], "response");
    assert_eq!(reply["id"], "1");
    reply
  }

  async fn ok(&mut self, payload: Value) -> Value {
    let mut reply = self.request(payload).await;
    assert_eq!(reply["ok"], true);
    reply["payload"].take()
  }

  async fn error(&mut self, payload: Value, expected: &str) {
    let reply = self.request(payload).await;
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["error"]["code"], expected);
  }

  async fn start(&mut self, project: &Path) -> String {
    let result = self
      .ok(json!({"method":"session_start","project":project,"agent":"opencode"}))
      .await;
    assert_eq!(result["type"], "session_started");
    let session = &result["session"];
    assert_eq!(session["project"], json!(project.canonicalize().unwrap()));
    assert_eq!(session["status"], "starting");
    assert_eq!(session["last_seq"], 0);
    session["host_session_id"].as_str().unwrap().to_owned()
  }

  async fn active(&mut self) -> Value {
    let mut response = self.ok(json!({"method":"sessions_active"})).await;
    assert_eq!(response["type"], "sessions_active");
    response["sessions"].take()
  }

  async fn subscribe(&mut self, id: &str, after: Option<u64>) -> u64 {
    let mut payload = json!({"method":"session_subscribe","host_session_id":id});
    if let Some(seq) = after {
      payload["after_seq"] = json!(seq);
    }
    let response = self.ok(payload).await;
    assert_eq!(response["type"], "session_subscribed");
    assert_eq!(response["host_session_id"], id);
    response["last_seq"].as_u64().unwrap()
  }

  async fn event(&mut self, id: &str, seq: u64, kind: &str) -> Value {
    let mut frame = self.next().await;
    assert_eq!(frame["kind"], "event");
    assert_eq!(frame["host_session_id"], id);
    assert_eq!(frame["seq"], seq);
    assert_eq!(frame["payload"]["type"], kind);
    frame["payload"].take()
  }

  async fn notification(&mut self, id: &str, seq: u64, kind: &str) -> Value {
    let mut frame = self.next().await;
    assert_eq!(frame["kind"], "event");
    assert!(frame.get("host_session_id").is_none());
    assert_eq!(frame["seq"], seq);
    assert_eq!(frame["payload"]["type"], "notification");
    let event = frame["payload"]["notification"].take();
    assert_eq!(event["host_session_id"], id);
    assert_eq!(event["agent"], "opencode");
    assert_eq!(event["event"], kind);
    event
  }

  async fn begin(&mut self, project: &Path) -> String {
    let id = self.start(project).await;
    self.subscribe(&id, None).await;
    self.event(&id, 1, "initialized").await;
    id
  }

  async fn prompt(&mut self, id: &str, text: &str) {
    let response = self
      .ok(json!({"method":"session_prompt","host_session_id":id,"text":text}))
      .await;
    assert_eq!(
      response,
      json!({"type":"session_accepted","host_session_id":id})
    );
  }
}

async fn streaming_and_fanout() {
  let host = Host::start(ReplayLimits::default()).await;
  let mut first = host.connect().await;
  let id = first.start(host.project()).await;
  let sessions = first.active().await;
  assert_eq!(sessions[0]["host_session_id"], id);
  assert_eq!(sessions[0]["subscribers"], 0);
  first.subscribe(&id, None).await;
  assert_eq!(
    first.event(&id, 1, "initialized").await["agent_name"],
    "Fake"
  );
  let mut second = host.connect().await;
  assert_eq!(second.subscribe(&id, Some(1)).await, 1);
  assert_eq!(first.active().await[0]["subscribers"], 2);
  first.prompt(&id, &"x".repeat(70_000)).await;
  for client in [&mut first, &mut second] {
    assert_eq!(
      client.event(&id, 2, "session_started").await["session_id"],
      "fake"
    );
    client.event(&id, 3, "agent_thought_chunk").await;
    let tool = client.event(&id, 4, "tool_call").await;
    assert_eq!(tool["kind"], "edit");
    assert_eq!(tool["status"], "in_progress");
    assert_eq!(tool["diffs"], json!([{"path":"a","new_text":"new"}]));
    let update = client.event(&id, 5, "tool_call_update").await;
    assert_eq!(update["status"], "completed");
    for seq in 6..=8 {
      client.event(&id, seq, "agent_message_chunk").await;
    }
    assert_eq!(
      client.event(&id, 9, "turn_ended").await["stop_reason"],
      "end_turn"
    );
  }
  let ack = second
    .ok(json!({"method":"session_unsubscribe","host_session_id":id}))
    .await;
  assert_eq!(ack["type"], "session_unsubscribed");
  assert_eq!(first.active().await[0]["subscribers"], 1);
  first.prompt(&id, "slow").await;
  first.event(&id, 10, "agent_message_chunk").await;
  assert_eq!(second.active().await[0]["status"], "running");
  let ack = first
    .ok(json!({"method":"session_cancel","host_session_id":id}))
    .await;
  assert_eq!(ack["type"], "session_accepted");
  assert_eq!(
    first.event(&id, 11, "turn_ended").await["stop_reason"],
    "cancelled"
  );
  assert_eq!(second.active().await[0]["status"], "ready");
  host.stop().await;
}

async fn reconnect() {
  let host = Host::start(ReplayLimits::default()).await;
  let mut client = host.connect().await;
  let id = client.begin(host.project()).await;
  client.prompt(&id, "resume").await;
  client.event(&id, 2, "session_started").await;
  client.event(&id, 3, "agent_message_chunk").await;
  client.0.close(None).await.unwrap();
  drop(client);

  let mut resumed = host.connect().await;
  while resumed.active().await[0]["subscribers"] != 0 {
    tokio::time::sleep(Duration::from_millis(5)).await;
  }
  fs::write(host.project().join("agent.resume"), []).unwrap();
  while resumed.active().await[0]["last_seq"] != 6 {
    tokio::time::sleep(Duration::from_millis(5)).await;
  }
  assert_eq!(resumed.subscribe(&id, Some(3)).await, 6);
  assert_eq!(
    resumed.event(&id, 4, "agent_message_chunk").await["text"],
    "second"
  );
  assert_eq!(
    resumed.event(&id, 5, "agent_message_chunk").await["text"],
    "third"
  );
  resumed.event(&id, 6, "turn_ended").await;
  assert_eq!(resumed.subscribe(&id, Some(6)).await, 6);
  assert_eq!(resumed.active().await[0]["subscribers"], 1);
  host.stop().await;
}

async fn overflow() {
  let host = Host::start(ReplayLimits {
    max_events: 5,
    ..ReplayLimits::default()
  })
  .await;
  let mut client = host.connect().await;
  let id = client.begin(host.project()).await;
  client.prompt(&id, "burst:20").await;
  client.event(&id, 2, "session_started").await;
  for seq in 3..=22 {
    client.event(&id, seq, "agent_message_chunk").await;
  }
  client.event(&id, 23, "turn_ended").await;
  let mut resumed = host.connect().await;
  assert_eq!(resumed.subscribe(&id, Some(1)).await, 23);
  assert_eq!(
    resumed.event(&id, 19, "replay_gap").await,
    json!({
      "type":"replay_gap","requested_after_seq":1,"earliest_available_seq":19,"latest_seq":23
    })
  );
  for seq in 19..=22 {
    let chunk = resumed.event(&id, seq, "agent_message_chunk").await;
    assert_eq!(chunk["text"], (seq - 3).to_string());
  }
  resumed.event(&id, 23, "turn_ended").await;
  assert_eq!(resumed.subscribe(&id, Some(18)).await, 23);
  resumed.event(&id, 19, "agent_message_chunk").await;
  host.stop().await;
}

async fn oversized() {
  let host = Host::start(ReplayLimits {
    max_bytes: 512,
    ..ReplayLimits::default()
  })
  .await;
  let mut client = host.connect().await;
  let id = client.begin(host.project()).await;
  client.prompt(&id, "large").await;
  client.event(&id, 2, "session_started").await;
  let event = client.event(&id, 3, "agent_message_chunk").await;
  assert_eq!(event["text"].as_str().unwrap().len(), 2048);
  client.event(&id, 4, "turn_ended").await;
  assert_eq!(client.subscribe(&id, Some(2)).await, 4);
  assert_eq!(
    client.event(&id, 4, "replay_gap").await["earliest_available_seq"],
    4
  );
  client.event(&id, 4, "turn_ended").await;
  host.stop().await;
}

fn held_lock(project: &Path) -> File {
  let lock = File::options()
    .write(true)
    .open(project.join("agent.lock"))
    .unwrap();
  assert!(matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)));
  lock
}

async fn errors_and_cleanup() {
  let host = Host::start(ReplayLimits::default()).await;
  let mut client = host.connect().await;
  let project = host.project();
  for (path, code) in [
    (PathBuf::from("relative"), "invalid_path"),
    (project.join("missing"), "not_found"),
    (project.join("host.json"), "not_a_directory"),
  ] {
    client
      .error(
        json!({"method":"session_start","project":path,"agent":"opencode"}),
        code,
      )
      .await;
  }
  client
    .error(
      json!({"method":"session_start","project":project,"agent":"codex"}),
      "agent_unavailable",
    )
    .await;
  for method in [
    "session_prompt",
    "session_cancel",
    "session_stop",
    "session_subscribe",
    "session_unsubscribe",
  ] {
    client
      .error(
        json!({"method":method,"host_session_id":"missing","text":"hello"}),
        "not_found",
      )
      .await;
  }
  let id = client.begin(project).await;
  let lock = held_lock(project);
  let ack = client
    .ok(json!({"method":"session_stop","host_session_id":id}))
    .await;
  assert_eq!(ack["type"], "session_accepted");
  client.event(&id, 2, "exited").await;
  lock.try_lock().expect("session_stop left an agent alive");
  drop(lock);
  assert_eq!(client.active().await[0]["status"], "exited");
  client
    .error(
      json!({"method":"session_prompt","host_session_id":id,"text":"hello"}),
      "session_closed",
    )
    .await;
  client
    .error(
      json!({"method":"session_cancel","host_session_id":id}),
      "session_closed",
    )
    .await;

  let other = project.join("projects");
  let running = client.begin(&other).await;
  client.prompt(&running, "slow").await;
  client.event(&running, 2, "session_started").await;
  client.event(&running, 3, "agent_message_chunk").await;
  let lock = held_lock(&other);
  host.stop().await;
  lock.try_lock().expect("host shutdown left an agent alive");
}

async fn session_cap() {
  let host = Host::start(ReplayLimits::default()).await;
  let mut client = host.connect().await;
  let mut ids = Vec::new();
  for i in 0..8 {
    let path = host.project().join(i.to_string());
    fs::create_dir(&path).unwrap();
    ids.push(client.begin(&path).await);
  }
  let active = client.active().await;
  for (index, id) in ids.iter().enumerate() {
    assert_eq!(active[index]["host_session_id"], *id);
  }
  client
    .error(
      json!({"method":"session_start","project":host.project(),"agent":"opencode"}),
      "conflict",
    )
    .await;
  client
    .ok(json!({"method":"session_stop","host_session_id":ids[0]}))
    .await;
  client.event(&ids[0], 2, "exited").await;
  client.begin(host.project()).await;
  host.stop().await;
}

fn answer(id: &str, request: u64, option: Option<&str>) -> Value {
  json!({"method":"session_respond_permission","host_session_id":id,"request_id":request,"option":option})
}

async fn notifications() {
  let host = Host::start(ReplayLimits::default()).await;
  let mut owner = host.connect().await;
  let mut watcher = host.connect().await;
  let subscribe = json!({"method":"notifications_subscribe"});
  assert_eq!(
    watcher.ok(subscribe.clone()).await,
    json!({"type":"notifications_subscribed","last_seq":0,"pending_permissions":[]})
  );
  let id = owner.begin(host.project()).await;
  owner.prompt(&id, "permission").await;
  owner.event(&id, 2, "session_started").await;
  let request = owner.event(&id, 3, "permission_requested").await;
  let mut compact = watcher.notification(&id, 1, "permission_requested").await;
  assert_eq!(
    compact["project"],
    json!(host.project().canonicalize().unwrap())
  );
  assert_eq!(compact["title"], "Write file");
  assert_eq!(compact["request_id"], 0);
  assert_eq!(compact["options"], request["options"]);
  assert!(compact.get("diffs").is_none());
  assert!(compact.get("tool_call_id").is_none());
  compact.as_object_mut().unwrap().remove("event");
  let mut late = host.connect().await;
  assert_eq!(
    late.ok(subscribe.clone()).await,
    json!({"type":"notifications_subscribed","last_seq":1,"pending_permissions":[compact]})
  );
  assert_eq!(late.active().await[0]["subscribers"], 1);
  drop(late);

  watcher.ok(answer(&id, 0, Some("allow"))).await;
  let resolved = watcher.notification(&id, 2, "permission_resolved").await;
  assert_eq!(resolved["outcome"], "selected");
  assert_eq!(resolved["option_id"], "allow");
  assert_eq!(
    watcher.notification(&id, 3, "turn_finished").await["stop_reason"],
    "end_turn"
  );
  watcher.error(answer(&id, 0, None), "conflict").await;
  owner.event(&id, 4, "permission_resolved").await;
  owner.event(&id, 5, "agent_message_chunk").await;
  owner.event(&id, 6, "turn_ended").await;

  owner.prompt(&id, "fail-permission").await;
  watcher.notification(&id, 4, "permission_requested").await;
  let cancelled = watcher.notification(&id, 5, "permission_resolved").await;
  assert_eq!(cancelled["request_id"], 1);
  assert_eq!(cancelled["outcome"], "cancelled");
  let failed = watcher.notification(&id, 6, "turn_failed").await;
  assert!(failed["message"].as_str().unwrap().contains("-32603"));
  owner.event(&id, 7, "permission_requested").await;
  owner.event(&id, 8, "permission_resolved").await;
  owner.event(&id, 9, "error").await;

  assert_eq!(
    watcher
      .ok(json!({"method":"notifications_unsubscribe"}))
      .await["type"],
    "notifications_unsubscribed"
  );
  owner.prompt(&id, "fail").await;
  owner.event(&id, 10, "error").await;
  owner.prompt(&id, "auth").await;
  owner.event(&id, 11, "auth_required").await;
  assert_eq!(watcher.ok(json!({"method":"ping"})).await["type"], "pong");
  let replay = watcher
    .ok(json!({"method":"notifications_subscribe","after_seq":6}))
    .await;
  assert_eq!(replay["last_seq"], 8);
  assert_eq!(replay["pending_permissions"], json!([]));
  watcher.notification(&id, 7, "turn_failed").await;
  watcher.notification(&id, 8, "turn_failed").await;
  owner.prompt(&id, "exit").await;
  let exit = watcher.notification(&id, 9, "session_exited").await;
  assert!(matches!(
    exit["reason"].as_str(),
    Some("agent_exited" | "error")
  ));

  let mut other = host.connect().await;
  let stopped = other.begin(&host.project().join("projects")).await;
  other
    .ok(json!({"method":"session_stop","host_session_id":stopped}))
    .await;
  assert_eq!(
    other.event(&stopped, 2, "exited").await["reason"],
    "stopped"
  );
  assert_eq!(watcher.ok(subscribe).await["last_seq"], 9);
  host.stop().await;
}

async fn permissions() {
  let host = Host::start(ReplayLimits {
    max_bytes: 300,
    ..ReplayLimits::default()
  })
  .await;
  let mut first = host.connect().await;
  let mut second = host.connect().await;
  let mut other = host.connect().await;
  let id = first.begin(host.project()).await;
  second.subscribe(&id, Some(1)).await;
  first.prompt(&id, "permission").await;
  first.event(&id, 2, "session_started").await;
  second.event(&id, 2, "session_started").await;
  let mut request = first.event(&id, 3, "permission_requested").await;
  assert_eq!(second.event(&id, 3, "permission_requested").await, request);
  assert_eq!(request["request_id"], 0);
  assert_eq!(
    request["options"],
    json!([
    {"option_id":"deny","name":"No","kind":"reject_once"},
    {"option_id":"allow","name":"Yes","kind":"allow_once"}])
  );
  assert_eq!(request["diffs"], json!([{"path":"a","new_text":"new"}]));
  other.error(answer("missing", 0, None), "not_found").await;
  other.error(answer(&id, 1, None), "not_found").await;
  other
    .error(answer(&id, 0, Some("always")), "invalid_request")
    .await;
  other
    .error(
      json!({"method":"session_prompt","host_session_id":id,"text":"busy"}),
      "conflict",
    )
    .await;
  let active = other.active().await;
  assert_eq!(active[0]["pending_permissions"], 1);
  assert_eq!(active[0]["session_id"], "fake");
  request.as_object_mut().unwrap().remove("type");
  let mut late = host.connect().await;
  let snapshot = late
    .ok(json!({"method":"session_subscribe","host_session_id":id,"after_seq":0}))
    .await;
  assert_eq!(snapshot["pending_permissions"], json!([request]));
  assert_eq!(snapshot["last_seq"], 3);
  late.event(&id, 4, "replay_gap").await;

  // Race two independent paired sockets, one with no subscription.
  let mut rival = host.connect().await;
  let (one, two) = tokio::join!(
    other.request(answer(&id, 0, Some("allow"))),
    rival.request(answer(&id, 0, Some("deny")))
  );
  let (ok, err, selected) = if one["ok"] == true {
    (one, two, "allow")
  } else {
    (two, one, "deny")
  };
  assert_eq!(ok["payload"]["type"], "session_accepted");
  assert_eq!(err["error"]["code"], "conflict");
  assert_eq!(err["error"]["message"], "Permission already resolved");
  for peer in [&mut first, &mut second, &mut late] {
    assert_eq!(
      peer.event(&id, 4, "permission_resolved").await,
      json!({"type":"permission_resolved","request_id":0,"outcome":"selected","option_id":selected})
    );
    assert_eq!(
      peer.event(&id, 5, "agent_message_chunk").await["text"],
      selected
    );
    peer.event(&id, 6, "turn_ended").await;
  }
  first.prompt(&id, "permission").await;
  first.event(&id, 7, "permission_requested").await;
  other.ok(answer(&id, 1, None)).await;
  assert_eq!(
    first.event(&id, 8, "permission_resolved").await,
    json!({"type":"permission_resolved","request_id":1,"outcome":"cancelled","option_id":null})
  );
  assert_eq!(
    first.event(&id, 9, "agent_message_chunk").await["text"],
    "cancelled"
  );
  first.event(&id, 10, "turn_ended").await;
  assert_eq!(other.active().await[0]["pending_permissions"], 0);
  host.stop().await;
}

async fn permission_cleanup() {
  for action in [
    "session_cancel",
    "session_stop",
    "shutdown",
    "fail-permission",
  ] {
    let host = Host::start(ReplayLimits::default()).await;
    let mut peer = host.connect().await;
    let id = peer.begin(host.project()).await;
    let text = if action == "fail-permission" {
      action
    } else {
      "permission"
    };
    peer.prompt(&id, text).await;
    peer.event(&id, 2, "session_started").await;
    peer.event(&id, 3, "permission_requested").await;
    if action == "shutdown" {
      let lock = held_lock(host.project());
      host.stop().await;
      assert_eq!(
        peer.event(&id, 4, "permission_resolved").await["outcome"],
        "cancelled"
      );
      assert_eq!(peer.event(&id, 5, "exited").await["reason"], "shutdown");
      lock.try_lock().unwrap();
      continue;
    }
    if action != "fail-permission" {
      let mut other = host.connect().await;
      let snapshot = other
        .ok(json!({"method":"session_subscribe","host_session_id":id,"after_seq":3}))
        .await;
      assert_eq!(snapshot["pending_permissions"][0]["request_id"], 0);
      peer.ok(json!({"method":action,"host_session_id":id})).await;
    }
    assert_eq!(
      peer.event(&id, 4, "permission_resolved").await["outcome"],
      "cancelled"
    );
    match action {
      "session_cancel" => {
        assert_eq!(
          peer.event(&id, 5, "agent_message_chunk").await["text"],
          "cancelled"
        );
        assert_eq!(
          peer.event(&id, 6, "turn_ended").await["stop_reason"],
          "cancelled"
        );
        peer.error(answer(&id, 0, None), "conflict").await;
      }
      "session_stop" => {
        assert_eq!(peer.event(&id, 5, "exited").await["reason"], "stopped");
        peer.error(answer(&id, 0, None), "session_closed").await;
      }
      _ => {
        peer.event(&id, 5, "error").await;
        assert_eq!(peer.active().await[0]["status"], "ready");
      }
    }
    host.stop().await;
  }
}

fn history_options(max_sessions: usize, idle_timeout: Duration) -> ServerOptions {
  ServerOptions {
    max_sessions,
    idle_timeout,
    launcher: Arc::new(|agent, cwd| {
      let mut config = launch(AgentKind::OpenCode, cwd)?;
      if agent == AgentKind::OpenCode {
        config.args.push("--history".into());
      }
      let path = config
        .cwd
        .join(format!("fake-{}.lock", getrandom::u64().unwrap()));
      config.env = vec![(LOCK.into(), path.display().to_string())];
      Ok(config)
    }),
    ..ServerOptions::default()
  }
}

fn agent_locks(host: &Host) -> Vec<File> {
  fs::read_dir(host.project())
    .unwrap()
    .map(Result::unwrap)
    .filter(|file| file.file_name().to_string_lossy().starts_with("fake-"))
    .map(|file| File::options().write(true).open(file.path()).unwrap())
    .collect()
}

fn running_agents(host: &Host) -> usize {
  agent_locks(host)
    .into_iter()
    .filter(|file| match file.try_lock() {
      Ok(()) => {
        file.unlock().unwrap();
        false
      }
      Err(fs::TryLockError::WouldBlock) => true,
      Err(_) => panic!("cannot check fake agent lock"),
    })
    .count()
}

async fn saved_sessions() {
  let host = Host::configured(history_options(1, Duration::ZERO)).await;
  let mut client = host.connect().await;
  let mut second = host.connect().await;
  let project = host.project();
  let list = json!({"method":"session_list_saved","project":project,"agent":"opencode"});
  let load =
    json!({"method":"session_load","project":project,"agent":"opencode","session_id":"saved"});
  for mut request in [list.clone(), load.clone()] {
    request["agent"] = json!("codex");
    client.error(request.clone(), "unsupported").await;
    assert_eq!(running_agents(&host), 0);
    request["project"] = json!("relative");
    client.error(request, "invalid_path").await;
  }
  for (id, code) in [
    ("", "invalid_request"),
    ("missing", "internal"),
    ("auth", "agent_unavailable"),
  ] {
    let mut failed = load.clone();
    failed["session_id"] = json!(id);
    client.error(failed, code).await;
    assert_eq!(running_agents(&host), 0);
    assert_eq!(client.active().await, json!([]));
  }
  let page = client.ok(list.clone()).await;
  assert_eq!(page["type"], "saved_sessions");
  assert_eq!(page["sessions"].as_array().unwrap().len(), 10);
  assert_eq!(
    page["sessions"][0],
    json!({"session_id":"saved","title":"Review",
    "updated_at":"2026-12-31T01:02:03.000Z","host_session_id":null})
  );
  assert_eq!(running_agents(&host), 0);
  let before = agent_locks(&host).len();
  let mut alias = load.clone();
  alias["project"] = json!(project.join("projects").join(".."));
  let (first, again) = tokio::join!(client.ok(load.clone()), second.ok(alias));
  assert_eq!(first, again);
  assert_eq!(agent_locks(&host).len(), before + 1);
  assert_eq!(first["session"]["status"], "ready");
  assert_eq!(first["session"]["session_id"], "saved");
  let id = first["session"]["host_session_id"].as_str().unwrap();
  assert_eq!(client.ok(load.clone()).await, first);
  assert_eq!(
    client.ok(list.clone()).await["sessions"][0]["host_session_id"],
    id
  );
  assert_eq!(running_agents(&host), 1);
  let mut capped = load;
  capped["session_id"] = json!("other");
  client.error(capped, "conflict").await;
  client
    .error(
      json!({"method":"session_start","project":project,"agent":"opencode"}),
      "conflict",
    )
    .await;
  let mut replay = Vec::new();
  for peer in [&mut client, &mut second] {
    assert_eq!(peer.subscribe(id, Some(0)).await, 4);
    let init = peer.event(id, 1, "initialized").await;
    assert_eq!(init["can_load_sessions"], true);
    assert_eq!(init["can_list_sessions"], true);
    replay.push([
      init,
      peer.event(id, 2, "user_message_chunk").await,
      peer.event(id, 3, "agent_message_chunk").await,
      peer.event(id, 4, "session_loaded").await,
    ]);
  }
  assert_eq!(replay[0], replay[1]);
  assert_eq!(replay[0][1]["text"], "question");
  assert_eq!(replay[0][2]["text"], "answer");
  assert_eq!(replay[0][3]["session_id"], "saved");
  client.prompt(id, "continue").await;
  assert_eq!(
    client.event(id, 5, "agent_message_chunk").await["text"],
    "continued"
  );
  client.event(id, 6, "turn_ended").await;
  fs::write(project.join("fail-list"), []).unwrap();
  client.error(list, "internal").await;
  assert_eq!(running_agents(&host), 1);
  let locks = agent_locks(&host);
  host.stop().await;
  for file in locks {
    file.try_lock().unwrap();
  }
}

async fn listing_limits_and_shutdown() {
  let host = Host::configured(history_options(1, Duration::ZERO)).await;
  let mut first = host.connect().await;
  let mut second = host.connect().await;
  let mut third = host.connect().await;
  let mut loading = host.connect().await;
  fs::write(host.project().join("hold-list"), []).unwrap();
  let list = json!({"method":"session_list_saved","project":host.project(),"agent":"opencode"});
  first.send(list.clone()).await;
  second.send(list.clone()).await;
  loading.send(json!({"method":"session_load","project":host.project(),"agent":"opencode","session_id":"hold"})).await;
  while running_agents(&host) != 3 {
    tokio::time::sleep(Duration::from_millis(10)).await;
  }
  drop(loading);
  third.error(list, "conflict").await;
  let locks = agent_locks(&host);
  host.stop().await;
  for file in locks {
    file.try_lock().unwrap();
  }
}

async fn idle_reaping() {
  let idle = Duration::from_millis(300);
  let host = Host::configured(history_options(1, idle)).await;
  let mut client = host.connect().await;
  let mut observer = host.connect().await;
  let id = client.begin(host.project()).await;
  tokio::time::sleep(idle * 2).await;
  assert_eq!(observer.active().await[0]["status"], "ready");
  client.prompt(&id, "slow").await;
  client.event(&id, 2, "session_started").await;
  client.event(&id, 3, "agent_message_chunk").await;
  client
    .ok(json!({"method":"session_unsubscribe","host_session_id":id}))
    .await;
  tokio::time::sleep(idle * 2).await;
  assert_eq!(observer.active().await[0]["status"], "running");
  client
    .error(
      json!({"method":"session_prompt","host_session_id":id,"text":"busy"}),
      "conflict",
    )
    .await;
  client
    .ok(json!({"method":"session_cancel","host_session_id":id}))
    .await;
  client.subscribe(&id, Some(3)).await;
  client.event(&id, 4, "turn_ended").await;
  client.prompt(&id, "permission").await;
  client.event(&id, 5, "permission_requested").await;
  drop(client);
  tokio::time::sleep(idle * 2).await;
  let snapshot = observer.active().await;
  assert_eq!(snapshot[0]["subscribers"], 0);
  assert_eq!(snapshot[0]["pending_permissions"], 1);
  observer.ok(answer(&id, 0, None)).await;
  tokio::time::sleep(idle / 2).await;
  assert_eq!(observer.active().await[0]["status"], "ready");
  observer.subscribe(&id, Some(8)).await;
  for (seq, text, kind) in [(9, "auth", "auth_required"), (10, "fail", "error")] {
    observer.prompt(&id, text).await;
    observer.event(&id, seq, kind).await;
    assert_eq!(observer.active().await[0]["status"], "ready");
  }
  tokio::time::sleep(idle * 2).await;
  let mut watcher = host.connect().await;
  let subscribe = json!({"method":"notifications_subscribe"});
  let checkpoint = watcher.ok(subscribe.clone()).await;
  observer
    .ok(json!({"method":"session_unsubscribe","host_session_id":id}))
    .await;
  tokio::time::sleep(idle / 2).await;
  assert_eq!(observer.active().await[0]["status"], "ready");
  tokio::time::sleep(idle * 2).await;
  let sessions = observer.active().await;
  assert_eq!(sessions[0]["status"], "exited");
  assert_eq!(sessions[0]["subscribers"], 0);
  assert_eq!(running_agents(&host), 0);
  observer.subscribe(&id, Some(10)).await;
  assert_eq!(observer.event(&id, 11, "exited").await["reason"], "idle");
  assert_eq!(watcher.active().await[0]["subscribers"], 1);
  assert_eq!(watcher.ok(subscribe).await, checkpoint);
  observer.begin(host.project()).await;
  host.stop().await;

  let host = Host::configured(history_options(1, Duration::ZERO)).await;
  let mut client = host.connect().await;
  client.start(host.project()).await;
  tokio::time::sleep(idle * 2).await;
  assert_eq!(client.active().await[0]["status"], "ready");
  host.stop().await;
}

async fn history_timeouts() {
  let host = Host::configured(history_options(1, Duration::ZERO)).await;
  fs::write(host.project().join("hold-list"), []).unwrap();
  let mut listing = host.connect().await;
  let mut loading = host.connect().await;
  let list = json!({"method":"session_list_saved","project":host.project(),"agent":"opencode"});
  let load = json!({"method":"session_load","project":host.project(),"agent":"opencode","session_id":"hold"});
  tokio::join!(
    listing.error(list, "timeout"),
    loading.error(load, "timeout")
  );
  assert_eq!(agent_locks(&host).len(), 2);
  assert_eq!(running_agents(&host), 0);
  assert_eq!(loading.active().await, json!([]));
  let id = loading.begin(host.project()).await;
  loading.prompt(&id, "exit").await;
  loading.event(&id, 2, "session_started").await;
  let mut event = loading.next().await;
  if event["payload"]["type"] == "error" {
    event = loading.next().await;
  }
  assert_eq!(
    event["payload"],
    json!({"type":"exited","reason":"agent_exited"})
  );
  host.stop().await;
}
