use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use plintel_core::protocol::{AgentAdapter, AgentInfo, AgentKind, AgentLogin};
use plintel_host::{config, server, status};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{Error, Message, client::IntoClientRequest, http::Request};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct TempDir(PathBuf);

impl TempDir {
  fn new() -> Self {
    let path = std::env::temp_dir().join(format!("plintel-host-{}", getrandom::u64().unwrap()));
    fs::create_dir(&path).unwrap();
    Self(path)
  }
}

impl Drop for TempDir {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.0);
  }
}

struct TestHost {
  address: SocketAddr,
  dir: TempDir,
  projects: PathBuf,
  shutdown: oneshot::Sender<()>,
  task: JoinHandle<std::io::Result<()>>,
}

impl TestHost {
  async fn start() -> Self {
    Self::with_scanner(fake_agents).await
  }

  async fn with_scanner(scanner: impl Fn() -> Vec<AgentInfo> + Send + Sync + 'static) -> Self {
    let dir = TempDir::new();
    let projects = dir.0.join("home/projects");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown, signal) = oneshot::channel();
    let task = tokio::spawn(server::serve_with_scanner(
      listener,
      dir.0.clone(),
      Some(projects.clone()),
      Arc::new(scanner),
      async move {
        let _ = signal.await;
      },
    ));
    Self {
      address,
      dir,
      projects,
      shutdown,
      task,
    }
  }

  async fn stop(self) {
    self.shutdown.send(()).unwrap();
    timeout(Duration::from_secs(5), self.task)
      .await
      .unwrap()
      .unwrap()
      .unwrap();
  }

  fn command(dir: &TempDir) -> Command {
    let home = dir.0.join("home");
    fs::create_dir_all(&home).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_plintel-host"));
    command.env("HOME", &home).env("USERPROFILE", &home);
    command
  }

  async fn connect(&self) -> Socket {
    let token = self.pair();
    connect_async(self.request("", Some(&token)))
      .await
      .unwrap()
      .0
  }

  fn pair(&self) -> String {
    self.pair_named(None)
  }

  fn pair_named(&self, name: Option<&str>) -> String {
    let mut command = Self::command(&self.dir);
    command
      .args(["pair", "--label", "desktop", "--config-dir"])
      .arg(&self.dir.0);
    if let Some(name) = name {
      command.args(["--name", name]);
    }
    let output = command.output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1);
    let token = stdout.trim().to_owned();
    assert!(token.starts_with("plt_"));
    let note = String::from_utf8(output.stderr).unwrap();
    assert!(note.contains("only once") && !note.contains(&token));
    token
  }

  fn request(&self, query: &str, token: Option<&str>) -> Request<()> {
    let mut request = format!("ws://{}/ws{query}", self.address)
      .into_client_request()
      .unwrap();
    if let Some(token) = token {
      request
        .headers_mut()
        .insert("Authorization", format!("Bearer {token}").parse().unwrap());
    }
    request
  }
}

async fn next_message(socket: &mut Socket) -> Message {
  timeout(Duration::from_secs(5), socket.next())
    .await
    .unwrap()
    .unwrap()
    .unwrap()
}

async fn exchange(socket: &mut Socket, text: &str) -> Value {
  socket.send(Message::Text(text.into())).await.unwrap();
  let Message::Text(reply) = next_message(socket).await else {
    panic!("Expected a text frame");
  };
  serde_json::from_str(&reply).unwrap()
}

#[test]
fn pair_uses_the_platform_config_directory_by_default() {
  let dir = TempDir::new();
  #[cfg(windows)]
  let (variable, folder) = ("APPDATA", "Plintel");
  #[cfg(not(windows))]
  let (variable, folder) = ("XDG_CONFIG_HOME", "plintel");
  let output = TestHost::command(&dir)
    .arg("pair")
    .env(variable, &dir.0)
    .env_remove("HOSTNAME")
    .env("COMPUTERNAME", "test-host")
    .output()
    .unwrap();
  assert!(output.status.success());
  let bytes = fs::read(dir.0.join(folder).join("host.json")).unwrap();
  let config: Value = serde_json::from_slice(&bytes).unwrap();
  #[cfg(target_os = "linux")]
  let expected = ["/proc/sys/kernel/hostname", "/etc/hostname"]
    .into_iter()
    .filter_map(|file| fs::read_to_string(file).ok())
    .find(|name| !name.trim().is_empty())
    .unwrap_or_else(|| "test-host".into());
  #[cfg(not(target_os = "linux"))]
  let expected = "test-host";
  assert_eq!(config["host_name"], expected.trim());
  assert_eq!(config["host_name_custom"], false);
}

#[tokio::test]
async fn health_is_public_and_matches_the_persisted_host() {
  let host = TestHost::start().await;
  let mut stream = TcpStream::connect(host.address).await.unwrap();
  stream
    .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
    .await
    .unwrap();
  let mut response = String::new();
  stream.read_to_string(&mut response).await.unwrap();
  let (headers, body) = response.split_once("\r\n\r\n").unwrap();
  assert!(headers.starts_with("HTTP/1.1 200 "));
  let health: Value = serde_json::from_str(body).unwrap();
  let config: Value =
    serde_json::from_slice(&fs::read(host.dir.0.join("host.json")).unwrap()).unwrap();
  assert_eq!(health["ok"], true);
  assert_eq!(health["host_id"], config["host_id"]);
  assert_eq!(health["host_name"], config["host_name"]);
  assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));
  assert_eq!(health["protocol_version"], 1);
  assert!(health["uptime_secs"].is_u64());
  assert!(health.get("tokens").is_none());
  host.stop().await;
}

#[tokio::test]
async fn missing_wrong_and_query_only_tokens_are_rejected_before_upgrade() {
  let host = TestHost::start().await;
  let token = host.pair();
  let wrong = format!("plt_{}", "A".repeat(43));
  for request in [
    host.request("", None),
    host.request("", Some(&wrong)),
    host.request(&format!("?token={token}"), None),
  ] {
    let Err(Error::Http(response)) = connect_async(request).await else {
      panic!("Expected HTTP rejection before upgrade");
    };
    assert_eq!(response.status(), 401);
  }
  host.stop().await;
}

#[tokio::test]
async fn live_pairing_and_v1_requests_work_on_one_connection() {
  let host = TestHost::start().await;
  let health = status::status(host.address).await.unwrap();
  let token = host.pair();
  let disk = fs::read_to_string(host.dir.0.join("host.json")).unwrap();
  assert!(!disk.contains(&token));
  let config: Value = serde_json::from_str(&disk).unwrap();
  assert_eq!(config["tokens"][0]["label"], "desktop");
  assert_eq!(config["tokens"][0]["sha256"].as_str().unwrap().len(), 64);

  let (mut socket, response) = connect_async(host.request("", Some(&token))).await.unwrap();
  assert_eq!(response.status(), 101);
  let hello = |version| {
    json!({"kind":"request","id":"h","payload":{
      "method":"hello","protocol_version":version,"client_name":"desktop"
    }})
    .to_string()
  };
  let welcome = exchange(&mut socket, &hello(1)).await;
  assert_eq!(
    welcome,
    json!({"kind":"response","id":"h","ok":true,"payload":{
      "type":"welcome","protocol_version":1,"host_id":health.host_id,
      "host_name":health.host_name,"host_version":health.version
    }})
  );
  let unsupported = exchange(&mut socket, &hello(99)).await;
  assert_eq!(unsupported["id"], "h");
  assert_eq!(unsupported["ok"], false);
  assert_eq!(unsupported["error"]["code"], "unsupported_protocol_version");
  assert!(unsupported.get("payload").is_none());

  for (text, id) in [
    ("{", ""),
    (
      r#"{"id":"bad","kind":"request","payload":{"method":"unknown"}}"#,
      "bad",
    ),
  ] {
    let error = exchange(&mut socket, text).await;
    assert_eq!(error["id"], id);
    assert_eq!(error["error"]["code"], "invalid_request");
  }
  socket.send(Message::Ping(vec![1, 2].into())).await.unwrap();
  assert_eq!(
    next_message(&mut socket).await,
    Message::Pong(vec![1, 2].into())
  );
  socket.send(Message::Pong(vec![3].into())).await.unwrap();
  let pong = exchange(
    &mut socket,
    r#"{"kind":"request","id":"p","payload":{"method":"ping"}}"#,
  )
  .await;
  assert_eq!(
    pong,
    json!({"kind":"response","id":"p","ok":true,"payload":{"type":"pong"}})
  );
  socket.close(None).await.unwrap();
  assert!(matches!(next_message(&mut socket).await, Message::Close(_)));
  host.stop().await;
}

#[tokio::test]
async fn shutdown_closes_active_sockets() {
  let host = TestHost::start().await;
  let token = host.pair();
  let (mut socket, _) = connect_async(host.request("", Some(&token))).await.unwrap();
  host.stop().await;
  assert!(matches!(next_message(&mut socket).await, Message::Close(_)));
}

#[tokio::test]
async fn status_parses_health_over_tcp() {
  let host = TestHost::start().await;
  let info = status::status(host.address).await.unwrap();
  assert!(info.ok);
  assert_eq!(info.host_id.len(), 32);
  assert!(!info.host_name.is_empty());
  assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
  assert_eq!(info.protocol_version, 1);
  host.stop().await;
}

async fn request(socket: &mut Socket, payload: Value) -> Value {
  let frame = json!({"kind":"request", "id":"q", "payload":payload});
  let reply = exchange(socket, &frame.to_string()).await;
  assert_eq!(reply["kind"], "response");
  assert_eq!(reply["id"], "q");
  reply
}

async fn success(socket: &mut Socket, payload: Value) -> Value {
  let reply = request(socket, payload).await;
  assert_eq!(reply["ok"], true);
  assert!(reply.get("error").is_none());
  reply["payload"].clone()
}

async fn error(socket: &mut Socket, payload: Value, code: &str) {
  let reply = request(socket, payload).await;
  assert_eq!(reply["ok"], false);
  assert!(reply.get("payload").is_none());
  assert_eq!(reply["error"]["code"], code);
  assert!(reply["error"]["message"].is_string());
}

#[tokio::test]
async fn pair_name_updates_health_welcome_and_host_info_on_a_live_host() {
  let host = TestHost::start().await;
  let mut socket = host.connect().await;
  host.pair_named(Some("  Studio  "));
  let health = status::status(host.address).await.unwrap();
  assert_eq!(health.host_name, "Studio");
  let hello = json!({"method":"hello", "protocol_version":1, "client_name":"test"});
  let welcome = success(&mut socket, hello).await;
  assert_eq!(welcome["type"], "welcome");
  assert_eq!(welcome["host_name"], "Studio");
  let info = success(&mut socket, json!({"method":"host_info"})).await;
  assert_eq!(
    info,
    json!({
      "type":"host_info", "protocol_version":1, "host_id":health.host_id, "host_name":"Studio",
      "host_version":env!("CARGO_PKG_VERSION"), "os":std::env::consts::OS, "projects_dir":host.projects
    })
  );
  host.stop().await;
}

#[tokio::test]
async fn create_and_open_save_canonical_recents_in_host_config() {
  let host = TestHost::start().await;
  let mut socket = host.connect().await;
  let list = json!({"method":"projects_list"});
  assert_eq!(
    success(&mut socket, list.clone()).await,
    json!({"type":"projects_list","projects_dir":host.projects,"projects":[]})
  );

  let outside = host.dir.0.join("existing");
  fs::create_dir(&outside).unwrap();
  let open = json!({"method":"projects_open","path":outside.join(".")});
  let existing = json!({"path":outside.canonicalize().unwrap(),"name":"existing"});
  assert_eq!(
    success(&mut socket, open.clone()).await,
    json!({"type":"project_opened","project":existing})
  );

  let create = json!({"method":"projects_create","name":"new-1"});
  let created = success(&mut socket, create.clone()).await;
  let path = host.projects.join("new-1");
  assert!(path.is_dir());
  let new = json!({"path":path.canonicalize().unwrap(),"name":"new-1"});
  assert_eq!(created, json!({"type":"project_created","project":new}));
  let history = host.dir.0.join("recent-projects");
  let contents = fs::read_to_string(&history).unwrap();
  assert_eq!(
    contents,
    format!(
      "{}\n{}\n",
      path.canonicalize().unwrap().display(),
      outside.canonicalize().unwrap().display()
    )
  );
  assert_eq!(
    success(&mut socket, list.clone()).await,
    json!({"type":"projects_list","projects_dir":host.projects,"projects":[new,existing]})
  );

  success(&mut socket, open).await;
  error(&mut socket, create, "already_exists").await;
  assert_eq!(
    success(&mut socket, list).await["projects"],
    json!([existing, new])
  );
  host.stop().await;
}

#[tokio::test]
async fn invalid_names_collisions_and_unavailable_paths_leave_no_history() {
  let host = TestHost::start().await;
  let mut socket = host.connect().await;
  let outside = host.projects.parent().unwrap().join("escape");
  for name in [
    "",
    ".",
    "..",
    ".hidden",
    "../escape",
    "a/b",
    r"a\b",
    "a b",
    "name.",
    &"x".repeat(65),
    "ñ",
    outside.to_str().unwrap(),
  ] {
    error(
      &mut socket,
      json!({"method":"projects_create","name":name}),
      "invalid_name",
    )
    .await;
  }
  assert!(!outside.exists());
  assert_eq!(fs::read_dir(&host.projects).unwrap().count(), 0);
  let file = host.projects.join("file");
  fs::write(&file, "keep").unwrap();
  error(
    &mut socket,
    json!({"method":"projects_create","name":"file"}),
    "already_exists",
  )
  .await;
  assert_eq!(fs::read_to_string(&file).unwrap(), "keep");
  for (path, code) in [
    (PathBuf::from("relative"), "invalid_path"),
    (host.projects.join("gone"), "not_found"),
    (file, "not_a_directory"),
  ] {
    error(
      &mut socket,
      json!({"method":"projects_open","path":path}),
      code,
    )
    .await;
  }
  assert!(!host.dir.0.join("recent-projects").exists());
  host.stop().await;
}

#[tokio::test]
async fn simultaneous_clients_keep_both_updates() {
  let host = TestHost::start().await;
  let mut a = host.connect().await;
  let mut b = host.connect().await;
  let (first, second) = tokio::join!(
    success(&mut a, json!({"method":"projects_create","name":"a"})),
    success(&mut b, json!({"method":"projects_create","name":"b"}))
  );
  let list = success(&mut a, json!({"method":"projects_list"})).await;
  let projects = list["projects"].as_array().unwrap();
  assert_eq!(projects.len(), 2);
  assert!(projects.contains(&first["project"]) && projects.contains(&second["project"]));
  host.stop().await;
}

fn fake_agents() -> Vec<AgentInfo> {
  vec![
    AgentInfo {
      kind: AgentKind::Codex,
      name: "Codex".into(),
      installed: true,
      version: Some("1.2.3".into()),
      adapter: AgentAdapter::Installed,
      login: AgentLogin::SignedIn,
      launchable: true,
    },
    AgentInfo {
      kind: AgentKind::OpenCode,
      name: "OpenCode".into(),
      installed: true,
      version: None,
      adapter: AgentAdapter::NotNeeded,
      login: AgentLogin::SignedOut,
      launchable: true,
    },
    AgentInfo {
      kind: AgentKind::ClaudeCode,
      name: "Claude Code".into(),
      installed: false,
      version: None,
      adapter: AgentAdapter::Missing,
      login: AgentLogin::Unknown,
      launchable: false,
    },
  ]
}

#[tokio::test]
async fn agents_list_runs_the_injected_scanner_off_the_runtime_thread() {
  let runtime = std::thread::current().id();
  let host = TestHost::with_scanner(move || {
    assert_ne!(std::thread::current().id(), runtime);
    fake_agents()
  })
  .await;
  let mut socket = host.connect().await;
  let payload = success(&mut socket, json!({"method":"agents_list"})).await;
  assert_eq!(
    payload,
    json!({"type":"agents_list", "agents":[
      {"kind":"codex","name":"Codex","installed":true,"version":"1.2.3","adapter":"installed","login":"signed_in","launchable":true},
      {"kind":"opencode","name":"OpenCode","installed":true,"version":null,"adapter":"not_needed","login":"signed_out","launchable":true},
      {"kind":"claude_code","name":"Claude Code","installed":false,"version":null,"adapter":"missing","login":"unknown","launchable":false}
    ]})
  );
  host.stop().await;
}

#[tokio::test]
async fn scanner_join_failure_and_io_failures_are_generic() {
  let host = TestHost::with_scanner(|| panic!("test scanner failed")).await;
  let mut socket = host.connect().await;
  fs::create_dir(host.dir.0.join("recent-projects")).unwrap();
  fs::write(host.dir.0.join("host.json"), "invalid").unwrap();
  for method in ["agents_list", "projects_list", "host_info"] {
    let reply = request(&mut socket, json!({"method":method})).await;
    assert_eq!(
      reply["error"],
      json!({"code":"internal","message":"Internal host error"})
    );
  }
  assert_eq!(
    success(&mut socket, json!({"method":"ping"})).await["type"],
    "pong"
  );
  host.stop().await;
}

#[test]
fn serve_creates_only_the_selected_projects_directory() {
  for selected in ["flag", "config", "home", "profile"] {
    let dir = TempDir::new();
    let home = dir.0.join("home/projects");
    let config = dir.0.join("configured/projects");
    let flag = dir.0.join("override/projects");
    let mut command = TestHost::command(&dir);
    command
      .args(["serve", "--port", "0", "--config-dir"])
      .arg(&dir.0);
    if selected == "profile" {
      command.env_remove("HOME");
    }
    if matches!(selected, "flag" | "config") {
      let snapshot = json!({"host_id":"id","host_name":"test","tokens":[],"projects_dir":config});
      fs::write(dir.0.join("host.json"), snapshot.to_string()).unwrap();
    }
    let expected = match selected {
      "flag" => {
        command.arg("--projects-dir").arg(&flag);
        &flag
      }
      "config" => &config,
      _ => &home,
    };
    let mut child = command.spawn().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !expected.is_dir() && std::time::Instant::now() < deadline {
      if child.try_wait().unwrap().is_some() {
        panic!("Host exited during startup with {selected}");
      }
      std::thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    for path in [&flag, &config, &home] {
      assert_eq!(path.is_dir(), path == expected, "{selected}: {path:?}");
    }
  }
}

#[test]
fn serve_rejects_relative_or_unusable_projects_directories() {
  let dir = TempDir::new();
  let file = dir.0.join("file");
  fs::write(&file, "keep").unwrap();
  for path in [PathBuf::from("relative"), file] {
    let output = TestHost::command(&dir)
      .args(["serve", "--port", "0", "--config-dir"])
      .arg(&dir.0)
      .arg("--projects-dir")
      .arg(path)
      .output()
      .unwrap();
    assert!(!output.status.success());
    assert!(
      String::from_utf8(output.stderr)
        .unwrap()
        .to_lowercase()
        .contains("projects directory")
    );
  }
}

async fn connect_to(address: SocketAddr, token: &str) -> Socket {
  let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
  request
    .headers_mut()
    .insert("Authorization", format!("Bearer {token}").parse().unwrap());
  connect_async(request).await.unwrap().0
}

/// Bind two listeners up front, then run the shared server with the extra
/// channel already closed, so no late listeners are expected.
async fn start_shared(
  dir: &TempDir,
  listeners: Vec<TcpListener>,
) -> (
  Vec<SocketAddr>,
  oneshot::Sender<()>,
  JoinHandle<std::io::Result<()>>,
) {
  let (tx, rx) = mpsc::channel::<TcpListener>(1);
  drop(tx);
  let addresses = listeners
    .iter()
    .map(|listener| listener.local_addr().unwrap())
    .collect();
  let projects = dir.0.join("projects");
  let (shutdown, signal) = oneshot::channel();
  let task = tokio::spawn(server::serve_with_extra_listeners(
    listeners,
    rx,
    dir.0.clone(),
    Some(projects),
    server::ServerOptions {
      scanner: Arc::new(fake_agents),
      ..server::ServerOptions::default()
    },
    async move {
      let _ = signal.await;
    },
  ));
  (addresses, shutdown, task)
}

#[tokio::test]
async fn two_listeners_share_one_session_manager_and_shut_down_together() {
  let dir = TempDir::new();
  let token = config::pair(&dir.0, None, Some("Multi")).unwrap();
  let a = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let b = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let (addresses, shutdown, task) = start_shared(&dir, vec![a, b]).await;

  // Both listeners answer /health with the same shared host.
  let health_a = status::status(addresses[0]).await.unwrap();
  let health_b = status::status(addresses[1]).await.unwrap();
  assert!(health_a.ok && health_b.ok);
  assert_eq!(health_a.host_id, health_b.host_id);
  assert_eq!(health_a.host_name, "Multi");
  assert_eq!(health_b.host_name, "Multi");

  // A project created through listener A is immediately visible through B.
  let mut sock_a = connect_to(addresses[0], &token).await;
  let created = success(
    &mut sock_a,
    json!({"method":"projects_create","name":"shared"}),
  )
  .await;
  let mut sock_b = connect_to(addresses[1], &token).await;
  let list = success(&mut sock_b, json!({"method":"projects_list"})).await;
  let projects = list["projects"].as_array().unwrap();
  assert_eq!(projects.len(), 1);
  assert_eq!(projects[0]["path"], created["project"]["path"]);

  // Graceful shutdown closes both listeners.
  shutdown.send(()).unwrap();
  timeout(Duration::from_secs(5), task)
    .await
    .unwrap()
    .unwrap()
    .unwrap();
  assert!(TcpStream::connect(addresses[0]).await.is_err());
  assert!(TcpStream::connect(addresses[1]).await.is_err());
}

#[tokio::test]
async fn late_listener_attaches_and_shares_state() {
  let dir = TempDir::new();
  let token = config::pair(&dir.0, None, None).unwrap();
  let a = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let addr_a = a.local_addr().unwrap();

  let (tx, rx) = mpsc::channel::<TcpListener>(1);
  let projects = dir.0.join("projects");
  let (shutdown, signal) = oneshot::channel();
  let task = tokio::spawn(server::serve_with_extra_listeners(
    vec![a],
    rx,
    dir.0.clone(),
    Some(projects),
    server::ServerOptions {
      scanner: Arc::new(fake_agents),
      ..server::ServerOptions::default()
    },
    async move {
      let _ = signal.await;
    },
  ));

  // The second listener arrives after the server is already running, the way
  // Tailscale does when it comes up late.
  tokio::time::sleep(Duration::from_millis(50)).await;
  let b = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let addr_b = b.local_addr().unwrap();
  tx.send(b).await.unwrap();

  // Wait until the late listener actually serves /health.
  let deadline = std::time::Instant::now() + Duration::from_secs(10);
  let health_b = loop {
    match status::status(addr_b).await {
      Ok(health) => break health,
      Err(_) => {
        assert!(
          std::time::Instant::now() < deadline,
          "late listener never answered /health"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
      }
    }
  };
  let health_a = status::status(addr_a).await.unwrap();
  assert!(health_a.ok && health_b.ok);
  assert_eq!(health_a.host_id, health_b.host_id);

  // State is shared: a project created through A is visible through B.
  let mut sock_a = connect_to(addr_a, &token).await;
  let created = success(
    &mut sock_a,
    json!({"method":"projects_create","name":"late"}),
  )
  .await;
  let mut sock_b = connect_to(addr_b, &token).await;
  let list = success(&mut sock_b, json!({"method":"projects_list"})).await;
  let projects = list["projects"].as_array().unwrap();
  assert_eq!(projects.len(), 1);
  assert_eq!(projects[0]["path"], created["project"]["path"]);

  shutdown.send(()).unwrap();
  timeout(Duration::from_secs(5), task)
    .await
    .unwrap()
    .unwrap()
    .unwrap();
  assert!(TcpStream::connect(addr_a).await.is_err());
  assert!(TcpStream::connect(addr_b).await.is_err());
}
