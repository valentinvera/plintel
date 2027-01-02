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
  server::{self, ReplayLimits},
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
      streaming_and_fanout().await;
      reconnect().await;
      overflow().await;
      oversized().await;
      errors_and_cleanup().await;
      session_cap().await;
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
  lock.try_lock().unwrap();
  let mut pending = None;
  for line in io::stdin().lock().lines() {
    let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
    let id = &request["id"];
    match request["method"].as_str().unwrap() {
      "initialize" => send(json!({"id":id,"result":{"protocolVersion":1,
        "agentCapabilities":{},"agentInfo":{"name":"Fake","version":"1.0"}}})),
      "session/new" => send(json!({"id":id,"result":{"sessionId":"fake"}})),
      "session/cancel" => {
        send(json!({"id":pending.take().unwrap(),"result":{"stopReason":"cancelled"}}))
      }
      "session/prompt" => {
        let text = request["params"]["prompt"][0]["text"].as_str().unwrap();
        if text == "slow" {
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
    let dir = TempDir(env::temp_dir().join(format!("host-sessions-{}", getrandom::u64().unwrap())));
    fs::create_dir(&dir.0).unwrap();
    let token = config::pair(&dir.0, None, None).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let (shutdown, signal) = oneshot::channel();
    let task = tokio::spawn(server::serve_with_deps(
      listener,
      dir.0.clone(),
      Some(dir.0.join("projects")),
      Arc::new(Vec::new),
      Arc::new(launch),
      limits,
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

  async fn request(&mut self, payload: Value) -> Value {
    let frame = json!({"kind":"request","id":"1","payload":payload});
    self
      .0
      .send(Message::Text(frame.to_string().into()))
      .await
      .unwrap();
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
