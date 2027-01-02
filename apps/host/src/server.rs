//! HTTP health endpoint and authenticated version 1 WebSocket service.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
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
  ClientFrame, ErrorCode, PROTOCOL_VERSION, ProtocolError, RequestPayload, ResponsePayload,
  ServerFrame,
};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::watch;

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

struct Host {
  dir: PathBuf,
  id: String,
  name: String,
  started: Instant,
  shutdown: watch::Receiver<()>,
}

/// Serve an already bound socket until shutdown is requested.
pub async fn serve(
  listener: TcpListener,
  dir: PathBuf,
  shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
  let (stop, stopping) = watch::channel(());
  let host = tokio::task::spawn_blocking(move || {
    let config = config::load_or_create(&dir)?;
    Ok::<_, io::Error>(Host {
      dir,
      id: config.host_id,
      name: config.host_name,
      started: Instant::now(),
      shutdown: stopping,
    })
  })
  .await??;

  let app = Router::new()
    .route("/health", get(health))
    .route("/ws", get(upgrade))
    .with_state(Arc::new(host));

  // Upgraded sockets run independently of Axum's HTTP shutdown.
  let signal = stop.clone();
  axum::serve(listener, app)
    .with_graceful_shutdown(async move {
      shutdown.await;
      signal.send_replace(());
    })
    .await?;
  let _ = tokio::time::timeout(Duration::from_secs(2), stop.closed()).await;
  Ok(())
}

async fn health(State(host): State<Arc<Host>>) -> Json<Health> {
  Json(Health {
    ok: true,
    host_id: host.id.clone(),
    host_name: host.name.clone(),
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
  let authorized = tokio::task::spawn_blocking(move || {
    config::read(&config_host.dir)
      .is_ok_and(|config| config.host_id == config_host.id && auth::verify(&digest, &config.tokens))
  })
  .await;
  if !matches!(authorized, Ok(true)) {
    return StatusCode::UNAUTHORIZED.into_response();
  }

  match upgrade {
    Ok(ws) => ws
      .max_message_size(64 * 1024)
      .on_upgrade(move |socket| connection(socket, host)),
    Err(err) => err.into_response(),
  }
}

async fn connection(mut socket: WebSocket, host: Arc<Host>) {
  let mut shutdown = host.shutdown.clone();
  loop {
    let message = tokio::select! {
      _ = shutdown.changed() => {
        let _ = socket.send(Message::Close(None)).await;
        return;
      }
      message = socket.recv() => message,
    };
    let response = match message {
      Some(Ok(Message::Text(text))) => respond(&text, &host),
      Some(Ok(Message::Binary(_))) => invalid_request(String::new()),
      Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
      Some(Ok(Message::Close(_))) => {
        // Tungstenite queues the close reply when reading the frame.
        let _ = socket.flush().await;
        return;
      }
      Some(Err(_)) | None => return,
    };
    let Ok(json) = serde_json::to_string(&response) else {
      return;
    };
    if socket.send(Message::Text(json.into())).await.is_err() {
      return;
    }
  }
}

fn respond(text: &str, host: &Host) -> ServerFrame {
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
  let payload = match payload {
    RequestPayload::Hello {
      protocol_version, ..
    } if protocol_version != PROTOCOL_VERSION => {
      return failure(
        id,
        ErrorCode::UnsupportedProtocolVersion,
        "Unsupported protocol version",
      );
    }
    RequestPayload::Hello { .. } => ResponsePayload::Welcome {
      protocol_version: PROTOCOL_VERSION,
      host_id: host.id.clone(),
      host_name: host.name.clone(),
      host_version: env!("CARGO_PKG_VERSION").into(),
    },
    RequestPayload::Ping => ResponsePayload::Pong,
  };
  ServerFrame::Response {
    id,
    ok: true,
    payload: Some(payload),
    error: None,
  }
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
