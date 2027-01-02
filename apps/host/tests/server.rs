use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use plintel_host::{server, status};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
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
  shutdown: oneshot::Sender<()>,
  task: JoinHandle<std::io::Result<()>>,
}

impl TestHost {
  async fn start() -> Self {
    let dir = TempDir::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown, signal) = oneshot::channel();
    let task = tokio::spawn(server::serve(listener, dir.0.clone(), async move {
      let _ = signal.await;
    }));
    Self {
      address,
      dir,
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

  fn pair(&self) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_plintel-host"))
      .args(["pair", "--label", "desktop", "--config-dir"])
      .arg(&self.dir.0)
      .output()
      .unwrap();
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
  let output = Command::new(env!("CARGO_BIN_EXE_plintel-host"))
    .arg("pair")
    .env(variable, &dir.0)
    .env_remove("HOSTNAME")
    .env("COMPUTERNAME", "test-host")
    .output()
    .unwrap();
  assert!(output.status.success());
  let bytes = fs::read(dir.0.join(folder).join("host.json")).unwrap();
  let config: Value = serde_json::from_slice(&bytes).unwrap();
  assert_eq!(config["host_name"], "test-host");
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
