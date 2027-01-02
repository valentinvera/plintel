//! Live smoke client. Use --listen before the URL to follow a turn.

use std::env;

use futures::{SinkExt, StreamExt};
use plintel_core::protocol::{
  ClientFrame, EventPayload, PROTOCOL_VERSION, RequestPayload, ServerFrame,
};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), &'static str> {
  let mut args = env::args().skip(1);
  let usage = "Usage: ws_client [--listen] URL [JSON ...]";
  let first = args.next().ok_or(usage)?;
  let listen = first == "--listen";
  let url = if listen {
    args.next().ok_or(usage)?
  } else {
    first
  };
  let token = env::var("PLINTEL_TOKEN")
    .ok()
    .filter(|s| !s.is_empty())
    .ok_or("Missing PLINTEL_TOKEN")?;
  let mut request = url.into_client_request().map_err(|_| "Invalid URL")?;
  let mut header =
    HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| "Invalid token")?;
  header.set_sensitive(true);
  request.headers_mut().insert("Authorization", header);
  let (mut socket, _) = connect_async(request)
    .await
    .map_err(|_| "WebSocket connection failed")?;

  let defaults = [
    RequestPayload::Hello {
      protocol_version: PROTOCOL_VERSION,
      client_name: "ws_client".into(),
    },
    RequestPayload::HostInfo,
    RequestPayload::ProjectsList,
    RequestPayload::AgentsList,
  ];
  let count = if listen { 1 } else { defaults.len() };
  let frames = defaults
    .into_iter()
    .take(count)
    .enumerate()
    .map(|(index, payload)| {
      serde_json::to_string(&ClientFrame::Request {
        id: (index + 1).to_string(),
        payload,
      })
      .map_err(|_| "Cannot encode request")
    });
  for frame in frames.chain(args.map(Ok)) {
    socket
      .send(Message::Text(frame?.into()))
      .await
      .map_err(|_| "Cannot send request")?;
    if listen {
      continue;
    }
    loop {
      match socket.next().await {
        Some(Ok(Message::Text(reply))) => {
          if !matches!(serde_json::from_str(&reply), Ok(ServerFrame::Event { .. })) {
            println!("{}", reply.replace(&token, "[redacted]"));
            break;
          }
        }
        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
        _ => return Err("Expected a text reply"),
      }
    }
  }
  if listen {
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
      let message = tokio::select! {
        _ = &mut interrupt => break,
        message = socket.next() => message,
      };
      match message {
        Some(Ok(Message::Text(reply))) => {
          println!("{}", reply.replace(&token, "[redacted]"));
          if matches!(
            serde_json::from_str(&reply),
            Ok(ServerFrame::Event {
              payload: EventPayload::TurnEnded { .. } | EventPayload::Exited,
              ..
            })
          ) {
            break;
          }
        }
        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
        Some(Ok(Message::Close(_))) | None => return Ok(()),
        _ => return Err("Expected a text frame"),
      }
    }
  }
  socket
    .close(None)
    .await
    .map_err(|_| "Cannot close connection")
}
