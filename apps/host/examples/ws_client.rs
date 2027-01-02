//! Live smoke client. Pass the WebSocket URL followed by optional JSON request frames.

use std::env;

use futures::{SinkExt, StreamExt};
use plintel_core::protocol::{ClientFrame, PROTOCOL_VERSION, RequestPayload};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), &'static str> {
  let mut args = env::args().skip(1);
  let url = args.next().ok_or("Usage: ws_client URL [JSON ...]")?;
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
  let frames = defaults.into_iter().enumerate().map(|(index, payload)| {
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
    loop {
      match socket.next().await {
        Some(Ok(Message::Text(reply))) => {
          println!("{}", reply.replace(&token, "[redacted]"));
          break;
        }
        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
        _ => return Err("Expected a text reply"),
      }
    }
  }
  socket
    .close(None)
    .await
    .map_err(|_| "Cannot close connection")
}
