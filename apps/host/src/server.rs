//! HTTP health endpoint and authenticated version 1 WebSocket service.

mod agents;
mod projects;
mod sessions;

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::ws::{
  Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection,
};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures::SinkExt;
use plintel_core::protocol::{
  AgentInfo, ClientFrame, ErrorCode, PROTOCOL_VERSION, ProtocolError, RequestPayload,
  ResponsePayload, ServerFrame,
};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio::task::spawn_blocking;

use sessions::{Command, ConnectionSubs, SessionManager};
pub use sessions::{Launcher, ReplayLimits};

use crate::{auth, config};

#[derive(Debug, Deserialize, Serialize)]
pub struct Health {
  pub ok: bool,
  pub host_id: String,
  pub host_name: String,
  pub version: String,
  pub protocol_version: u32,
  pub uptime_secs: u64,
}

pub type Scanner = Arc<dyn Fn() -> Vec<AgentInfo> + Send + Sync>;

struct Host {
  projects_dir: PathBuf,
  recent_lock: Mutex<()>,
  scanner: Scanner,
  sessions: Arc<SessionManager>,
  dir: PathBuf,
  id: String,
  name: String,
  started: Instant,
  shutdown: watch::Receiver<bool>,
}

impl Host {
  // Pairing can rename a running host, even on an existing connection.
  fn current_name(&self) -> Result<String, ErrorCode> {
    match config::read(&self.dir) {
      Ok(config) if config.host_id == self.id => Ok(config.host_name),
      _ => Err(ErrorCode::Internal),
    }
  }
}

/// Serve an already bound socket until shutdown is requested.
pub async fn serve(
  listener: TcpListener,
  dir: PathBuf,
  projects_dir: Option<PathBuf>,
  shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
  serve_with_scanner(
    listener,
    dir,
    projects_dir,
    Arc::new(agents::scan),
    shutdown,
  )
  .await
}

/// Serve with an injected blocking agent scanner.
pub async fn serve_with_scanner(
  listener: TcpListener,
  dir: PathBuf,
  projects_dir: Option<PathBuf>,
  scanner: Scanner,
  shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
  serve_with_deps(
    listener,
    dir,
    projects_dir,
    scanner,
    Arc::new(sessions::launch),
    ReplayLimits::default(),
    shutdown,
  )
  .await
}

/// Serve with injectable detection, ACP launch configuration and replay limits.
pub async fn serve_with_deps(
  listener: TcpListener,
  dir: PathBuf,
  projects_dir: Option<PathBuf>,
  scanner: Scanner,
  launcher: Launcher,
  limits: ReplayLimits,
  shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
  serve_with_options(
    listener,
    dir,
    projects_dir,
    ServerOptions {
      scanner,
      launcher,
      replay: limits,
      ..ServerOptions::default()
    },
    shutdown,
  )
  .await
}

/// Host dependencies and limits. A zero idle timeout disables reaping.
pub struct ServerOptions {
  pub scanner: Scanner,
  pub launcher: Launcher,
  pub replay: ReplayLimits,
  pub idle_timeout: Duration,
  pub max_sessions: usize,
}

impl Default for ServerOptions {
  fn default() -> Self {
    Self {
      scanner: Arc::new(agents::scan),
      launcher: Arc::new(sessions::launch),
      replay: ReplayLimits::default(),
      idle_timeout: Duration::from_secs(30 * 60),
      max_sessions: 8,
    }
  }
}

/// Serve with configurable session limits and injectable blocking operations.
pub async fn serve_with_options(
  listener: TcpListener,
  dir: PathBuf,
  projects_dir: Option<PathBuf>,
  options: ServerOptions,
  shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
  serve_many(vec![listener], None, dir, projects_dir, options, shutdown).await
}

/// Serve several bound sockets and any additional listeners that arrive on
/// `extra`, all sharing one router, one session manager and one shutdown signal.
pub async fn serve_with_extra_listeners(
  listeners: Vec<TcpListener>,
  extra: mpsc::Receiver<TcpListener>,
  dir: PathBuf,
  projects_dir: Option<PathBuf>,
  options: ServerOptions,
  shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
  serve_many(listeners, Some(extra), dir, projects_dir, options, shutdown).await
}

/// Core serve loop shared by `serve_with_options` and `serve_with_extra_listeners`.
///
/// `listeners` are bound up front. `extra`, when present, feeds listeners that
/// arrive after startup (for example once Tailscale is up) and are attached to
/// the same router and session manager. Every listener observes the same
/// graceful-shutdown signal, so shutting the host down closes them all.
async fn serve_many(
  listeners: Vec<TcpListener>,
  extra: Option<mpsc::Receiver<TcpListener>>,
  dir: PathBuf,
  projects_dir: Option<PathBuf>,
  options: ServerOptions,
  shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
  if !(1..=tokio::sync::Semaphore::MAX_PERMITS).contains(&options.max_sessions) {
    return Err(io::Error::new(
      io::ErrorKind::InvalidInput,
      "Invalid session limit",
    ));
  }
  let scanner = options.scanner;
  let (stop, stopping) = watch::channel(false);
  let sessions = Arc::new(SessionManager::new(
    options.launcher,
    options.replay,
    options.max_sessions,
  ));
  let host = spawn_blocking(move || {
    let config = config::load_or_create(&dir)?;
    let projects_dir = projects::prepare_dir(projects_dir.or(config.projects_dir))?;
    Ok::<_, io::Error>(Host {
      projects_dir,
      recent_lock: Mutex::new(()),
      scanner,
      sessions,
      dir,
      id: config.host_id,
      name: config.host_name,
      started: Instant::now(),
      shutdown: stopping,
    })
  })
  .await??;

  let sessions = Arc::clone(&host.sessions);
  sessions.start_reaper(options.idle_timeout);
  let app = Router::new()
    .route("/health", get(health))
    .route("/ws", get(upgrade))
    .with_state(Arc::new(host));

  let mut servers = tokio::task::JoinSet::new();
  for listener in listeners {
    servers.spawn(serve_listener(listener, app.clone(), stop.clone()));
  }

  // Attach late-arriving listeners (for example Tailscale coming up) in the
  // background, stopping as soon as shutdown is requested.
  let attach = extra.map(|incoming| {
    let app = app.clone();
    let stop = stop.clone();
    tokio::spawn(attach_listeners(incoming, app, stop))
  });

  // Wait for the external shutdown signal, then drain sessions and stop all
  // listeners from accepting.
  shutdown.await;
  sessions.shutdown_all().await;
  stop.send_replace(true);

  // No new listeners will be attached after this point; await them all.
  if let Some(attach) = attach {
    let _ = attach.await;
  }
  let mut result = Ok(());
  while let Some(joined) = servers.join_next().await {
    result = first_error(result, joined);
  }
  result
}

/// Serve one listener with graceful shutdown driven by the shared `stop` watch.
///
/// Checking the current value first means a listener attached after shutdown
/// was signalled closes immediately instead of waiting for a change that never
/// comes.
fn serve_listener(
  listener: TcpListener,
  app: Router,
  stop: watch::Sender<bool>,
) -> impl Future<Output = io::Result<()>> + Send + 'static {
  let mut http_stop = stop.subscribe();
  async move {
    axum::serve(listener, app)
      .with_graceful_shutdown(async move {
        while !*http_stop.borrow() {
          if http_stop.changed().await.is_err() {
            break;
          }
        }
      })
      .await
  }
}

/// Attach listeners arriving on `incoming` until the channel closes or the
/// shared shutdown signal fires, then await each attached listener.
async fn attach_listeners(
  mut incoming: mpsc::Receiver<TcpListener>,
  app: Router,
  stop: watch::Sender<bool>,
) {
  let mut late = tokio::task::JoinSet::new();
  let mut stopping = stop.subscribe();
  loop {
    tokio::select! {
      changed = stopping.changed() => {
        if changed.is_err() || *stopping.borrow() {
          break;
        }
      }
      received = incoming.recv() => {
        let Some(listener) = received else { break };
        late.spawn(serve_listener(listener, app.clone(), stop.clone()));
      }
    }
  }
  while late.join_next().await.is_some() {}
}

/// Keep the first error seen while draining the serve tasks.
fn first_error(
  current: io::Result<()>,
  joined: Result<io::Result<()>, tokio::task::JoinError>,
) -> io::Result<()> {
  match joined {
    Ok(Ok(())) => current,
    Ok(Err(err)) => current.and(Err(err)),
    Err(err) => current.and(Err(io::Error::other(err))),
  }
}

async fn health(State(host): State<Arc<Host>>) -> Json<Health> {
  let snapshot = Arc::clone(&host);
  let host_name = match spawn_blocking(move || snapshot.current_name()).await {
    Ok(Ok(name)) => name,
    _ => host.name.clone(),
  };
  Json(Health {
    ok: true,
    host_id: host.id.clone(),
    host_name,
    version: env!("CARGO_PKG_VERSION").into(),
    protocol_version: PROTOCOL_VERSION,
    uptime_secs: host.started.elapsed().as_secs(),
  })
}

async fn upgrade(
  State(host): State<Arc<Host>>,
  headers: HeaderMap,
  upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
  let Some(digest) = auth::bearer_digest(&headers) else {
    return StatusCode::UNAUTHORIZED.into_response();
  };

  // Re-read the atomic snapshot so newly paired clients can connect immediately.
  let config_host = Arc::clone(&host);
  let authorized = spawn_blocking(move || {
    config::read(&config_host.dir)
      .is_ok_and(|config| config.host_id == config_host.id && auth::verify(&digest, &config.tokens))
  })
  .await;
  if !matches!(authorized, Ok(true)) {
    return StatusCode::UNAUTHORIZED.into_response();
  }

  match upgrade {
    Ok(ws) => ws
      .max_message_size(256 * 1024)
      .on_upgrade(move |socket| connection(socket, host)),
    Err(err) => err.into_response(),
  }
}

async fn connection(mut socket: WebSocket, host: Arc<Host>) {
  let mut shutdown = host.shutdown.clone();
  let (events, mut event_rx) = mpsc::channel(256);
  let (overflow, mut lagged) = mpsc::channel(1);
  let mut subs = ConnectionSubs::new(events, overflow);

  // Shutdown and backpressure must also interrupt a blocked replay or socket write.
  tokio::select! {
    _ = shutdown.changed() => {
      // Flush final permission resolutions and exit events to responsive peers.
      let _ = tokio::time::timeout(Duration::from_millis(500), async {
        while let Ok((id, frame)) = event_rx.try_recv() {
          if subs.current(id, &frame) && send_frame(&mut socket, &frame).await.is_err() {
            break;
          }
        }
        if let Some(receiver) = &mut subs.notifications {
          while let Ok(frame) = receiver.try_recv() {
            if send_frame(&mut socket, &frame).await.is_err() {
              break;
            }
          }
        }
      }).await;
    }
    _ = lagged.recv() => {}
    _ = multiplex(&mut socket, &host, &mut subs, &mut event_rx) => return,
  }
  drop(subs);
  let _ = tokio::time::timeout(Duration::from_secs(1), socket.send(Message::Close(None))).await;
}

async fn multiplex(
  socket: &mut WebSocket,
  host: &Arc<Host>,
  subs: &mut ConnectionSubs,
  event_rx: &mut mpsc::Receiver<sessions::LiveEvent>,
) {
  loop {
    let message = tokio::select! {
      notification = subs.next_notification() => {
        // A lagging watcher must reconnect to reconcile its snapshot and cursor.
        let Ok(frame) = notification else { return };
        if send_frame(socket, &frame).await.is_err() {
          return;
        }
        continue;
      }
      Some((id, frame)) = event_rx.recv() => {
        if subs.current(id, &frame) && send_frame(socket, &frame).await.is_err() {
          return;
        }
        continue;
      }
      message = socket.recv() => message,
    };
    let response = match message {
      Some(Ok(Message::Text(text))) => respond(&text, host, subs).await,
      Some(Ok(Message::Binary(_))) => invalid_request(String::new()),
      Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
      Some(Ok(Message::Close(_))) => {
        // Tungstenite queues the close reply when reading the frame.
        let _ = socket.flush().await;
        return;
      }
      Some(Err(_)) | None => return,
    };
    if send_frame(socket, &response).await.is_err() {
      return;
    }
    for frame in subs.replay.drain(..) {
      if send_frame(socket, &frame).await.is_err() {
        return;
      }
    }
  }
}

async fn send_frame(socket: &mut WebSocket, frame: &ServerFrame) -> Result<(), ()> {
  let json = serde_json::to_string(frame).map_err(|_| ())?;
  socket
    .send(Message::Text(json.into()))
    .await
    .map_err(|_| ())
}

async fn respond(text: &str, host: &Arc<Host>, subs: &mut ConnectionSubs) -> ServerFrame {
  let Ok(ClientFrame::Request { id, payload }) = serde_json::from_str(text) else {
    #[derive(Deserialize)]
    struct RequestId {
      id: String,
    }
    let id = serde_json::from_str::<RequestId>(text)
      .map(|request| request.id)
      .unwrap_or_default();
    return invalid_request(id);
  };
  let payload = match handle(Arc::clone(host), payload, subs).await {
    Ok(payload) => payload,
    Err(code) => return request_error(id, code),
  };
  ServerFrame::Response {
    id,
    ok: true,
    payload: Some(payload),
    error: None,
  }
}

async fn handle(
  host: Arc<Host>,
  payload: RequestPayload,
  subs: &mut ConnectionSubs,
) -> Result<ResponsePayload, RequestError> {
  let task = match payload {
    RequestPayload::SessionStart { project, agent } => {
      return host.sessions.start(project, agent).await;
    }
    RequestPayload::SessionLoad {
      project,
      agent,
      session_id,
    } => {
      return host.sessions.load(project, agent, session_id).await;
    }
    RequestPayload::SessionListSaved { project, agent } => {
      return host.sessions.list_saved(project, agent).await;
    }
    RequestPayload::SessionRespondPermission {
      host_session_id,
      request_id,
      option,
    } => {
      return host
        .sessions
        .command(host_session_id, Command::Respond(request_id, option));
    }
    RequestPayload::SessionsActive => return Ok(host.sessions.active()),
    RequestPayload::NotificationsSubscribe { after_seq } => {
      return Ok(subs.subscribe_notifications(&host.sessions, after_seq));
    }
    RequestPayload::NotificationsUnsubscribe => {
      subs.notifications = None;
      return Ok(ResponsePayload::NotificationsUnsubscribed);
    }
    RequestPayload::SessionSubscribe {
      host_session_id,
      after_seq,
    } => return Ok(subs.subscribe(&host.sessions, host_session_id, after_seq)?),
    RequestPayload::SessionUnsubscribe { host_session_id } => {
      return Ok(subs.unsubscribe(&host.sessions, host_session_id)?);
    }
    RequestPayload::SessionPrompt {
      host_session_id,
      text,
    } => {
      return host
        .sessions
        .command(host_session_id, Command::Prompt(text));
    }
    RequestPayload::SessionCancel { host_session_id } => {
      return host.sessions.command(host_session_id, Command::Cancel);
    }
    RequestPayload::SessionStop { host_session_id } => {
      return host.sessions.command(host_session_id, Command::Stop);
    }
    RequestPayload::Ping => return Ok(ResponsePayload::Pong),
    RequestPayload::Hello {
      protocol_version, ..
    } if protocol_version != PROTOCOL_VERSION => {
      return Err(ErrorCode::UnsupportedProtocolVersion.into());
    }
    RequestPayload::Hello { .. } => spawn_blocking(move || {
      Ok(ResponsePayload::Welcome {
        protocol_version: PROTOCOL_VERSION,
        host_id: host.id.clone(),
        host_name: host.current_name()?,
        host_version: env!("CARGO_PKG_VERSION").into(),
      })
    }),
    RequestPayload::HostInfo => spawn_blocking(move || {
      Ok(ResponsePayload::HostInfo {
        protocol_version: PROTOCOL_VERSION,
        host_id: host.id.clone(),
        host_name: host.current_name()?,
        host_version: env!("CARGO_PKG_VERSION").into(),
        os: std::env::consts::OS.into(),
        projects_dir: host.projects_dir.display().to_string(),
      })
    }),
    RequestPayload::ProjectsList => spawn_blocking(move || host.list_projects()),
    RequestPayload::ProjectsOpen { path } => {
      spawn_blocking(move || host.open_project(path.as_ref()))
    }
    RequestPayload::ProjectsCreate { name } => spawn_blocking(move || host.create_project(&name)),
    RequestPayload::AgentsList => spawn_blocking(move || {
      Ok(ResponsePayload::AgentsList {
        agents: (host.scanner)(),
      })
    }),
  };
  Ok(task.await.map_err(|_| ErrorCode::Internal)??)
}

#[derive(Clone, Copy)]
struct RequestError {
  code: ErrorCode,
  message: Option<&'static str>,
}

impl From<ErrorCode> for RequestError {
  fn from(code: ErrorCode) -> Self {
    Self {
      code,
      message: None,
    }
  }
}

impl RequestError {
  fn conflict(message: &'static str) -> Self {
    Self {
      code: ErrorCode::Conflict,
      message: Some(message),
    }
  }
}

fn request_error(id: String, error: RequestError) -> ServerFrame {
  let code = error.code;
  let message = error.message.unwrap_or(match code {
    ErrorCode::Unsupported => "Agent does not support this operation",
    ErrorCode::Timeout => "Agent operation timed out",
    ErrorCode::InvalidRequest => "Invalid request",
    ErrorCode::UnsupportedProtocolVersion => "Unsupported protocol version",
    ErrorCode::NotFound => "Project, session or permission not found",
    ErrorCode::AgentUnavailable => "Agent unavailable",
    ErrorCode::SessionClosed => "Session closed",
    ErrorCode::Conflict => "Request conflicts with session state",
    ErrorCode::NotADirectory => "Project is not a directory",
    ErrorCode::AlreadyExists => "Project already exists",
    ErrorCode::InvalidName => "Invalid project name",
    ErrorCode::InvalidPath => "Invalid project path",
    _ => "Internal host error",
  });
  failure(id, code, message)
}

fn invalid_request(id: String) -> ServerFrame {
  failure(id, ErrorCode::InvalidRequest, "Invalid request")
}

fn failure(id: String, code: ErrorCode, message: &str) -> ServerFrame {
  ServerFrame::Response {
    id,
    ok: false,
    payload: None,
    error: Some(ProtocolError {
      code,
      message: message.into(),
    }),
  }
}
