use std::collections::HashMap;
use std::io;
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use plintel_core::protocol::{
  ClientFrame, ProtocolError, RequestPayload, ResponsePayload, ServerFrame,
};
use tungstenite::client::{IntoClientRequest, client_with_config};
use tungstenite::http::{HeaderValue, StatusCode, header::AUTHORIZATION};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error, HandshakeError, Message, WebSocket};

use super::{ClientError, HostAddress, PairingToken};

const MESSAGE_LIMIT: usize = 256 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(10);

fn connect_error(error: io::Error) -> ClientError {
  match error.kind() {
    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => ClientError::Timeout,
    kind => ClientError::Connect(kind),
  }
}

fn tcp_connect(address: &HostAddress, timeout: Duration) -> Result<TcpStream, ClientError> {
  let addresses = (address.host.as_str(), address.port)
    .to_socket_addrs()
    .map_err(connect_error)?;
  let start = Instant::now();
  let mut last_error = ClientError::Connect(io::ErrorKind::AddrNotAvailable);
  for addr in addresses {
    let remaining = timeout
      .checked_sub(start.elapsed())
      .ok_or(ClientError::Timeout)?;
    match TcpStream::connect_timeout(&addr, remaining) {
      Ok(stream) => return Ok(stream),
      Err(error) => last_error = connect_error(error),
    }
  }
  Err(last_error)
}

pub(super) fn connect(
  address: HostAddress,
  token: &PairingToken,
  timeout: Duration,
) -> Result<WebSocket<TcpStream>, ClientError> {
  if timeout.is_zero() {
    return Err(ClientError::Timeout);
  }
  let mut request = address
    .url()
    .into_client_request()
    .map_err(|_| ClientError::Handshake)?;
  let mut bearer =
    HeaderValue::from_str(&format!("Bearer {}", token.0)).map_err(|_| ClientError::Unauthorized)?;
  bearer.set_sensitive(true);
  request.headers_mut().insert(AUTHORIZATION, bearer);

  let stream = tcp_connect(&address, timeout)?;
  stream
    .set_read_timeout(Some(timeout))
    .map_err(connect_error)?;
  stream
    .set_write_timeout(Some(timeout))
    .map_err(connect_error)?;
  stream.set_nodelay(true).map_err(connect_error)?;
  let config = WebSocketConfig::default()
    .max_frame_size(Some(MESSAGE_LIMIT))
    .max_message_size(Some(MESSAGE_LIMIT));
  let (socket, _) =
    client_with_config(request, stream, Some(config)).map_err(|error| match error {
      HandshakeError::Failure(Error::Http(response))
        if response.status() == StatusCode::UNAUTHORIZED =>
      {
        ClientError::Unauthorized
      }
      HandshakeError::Failure(Error::Io(error)) => connect_error(error),
      HandshakeError::Interrupted(_) => ClientError::Timeout,
      _ => ClientError::Handshake,
    })?;
  socket
    .get_ref()
    .set_read_timeout(Some(POLL_INTERVAL.min(timeout)))
    .map_err(connect_error)?;
  Ok(socket)
}

type Reply = mpsc::Sender<Result<ResponsePayload, ClientError>>;

pub(super) struct Request {
  pub payload: RequestPayload,
  pub reply: Reply,
  pub deadline: Instant,
}

#[derive(Default)]
struct Pending(HashMap<String, (Instant, Reply)>);

impl Pending {
  fn expire(&mut self) {
    let now = Instant::now();
    self.0.retain(|_, (deadline, reply)| {
      if *deadline <= now {
        let _ = reply.send(Err(ClientError::Timeout));
        return false;
      }
      true
    });
  }

  fn respond(
    &mut self,
    id: &str,
    ok: bool,
    payload: Option<ResponsePayload>,
    error: Option<ProtocolError>,
  ) {
    // Late responses for timed-out requests must never satisfy a newer waiter.
    let Some((_, reply)) = self.0.remove(id) else {
      return;
    };
    let result = match (ok, payload, error) {
      (true, Some(payload), None) => Ok(payload),
      (false, _, Some(ProtocolError { code, message })) => {
        // Never expose a credential echoed by a peer, even in a malformed error.
        let message = if message.contains("plt_") {
          "[redacted]".into()
        } else {
          message
        };
        Err(ClientError::Host { code, message })
      }
      _ => Err(ClientError::InvalidFrame),
    };
    let _ = reply.send(result);
  }
}

fn send(
  socket: &mut WebSocket<TcpStream>,
  pending: &mut Pending,
  id: String,
  request: Request,
) -> Result<(), ()> {
  let Request {
    payload,
    reply,
    deadline,
  } = request;
  if deadline <= Instant::now() {
    let _ = reply.send(Err(ClientError::Timeout));
    return Ok(());
  }
  let frame = ClientFrame::Request {
    id: id.clone(),
    payload,
  };
  let Ok(text) = serde_json::to_string(&frame) else {
    let _ = reply.send(Err(ClientError::InvalidFrame));
    return Ok(());
  };
  if text.len() > MESSAGE_LIMIT {
    let _ = reply.send(Err(ClientError::RequestTooLarge));
    return Ok(());
  }
  socket.send(Message::text(text)).map_err(|_| ())?;
  pending.0.insert(id, (deadline, reply));
  Ok(())
}

/// One owner for both halves of the WebSocket, including automatic control frame replies.
pub(super) fn run(
  mut socket: WebSocket<TcpStream>,
  requests: mpsc::Receiver<Request>,
  events: mpsc::SyncSender<ServerFrame>,
) {
  let mut pending = Pending::default();
  let mut next_id = 1_u64;
  'io: loop {
    pending.expire();
    // Bound each batch so a busy writer cannot starve the read side.
    for _ in 0..16 {
      let request = match requests.try_recv() {
        Ok(request) => request,
        Err(mpsc::TryRecvError::Empty) => break,
        Err(mpsc::TryRecvError::Disconnected) => break 'io,
      };
      if send(&mut socket, &mut pending, next_id.to_string(), request).is_err() {
        break 'io;
      }
      next_id += 1;
    }
    let text = match socket.read() {
      Ok(Message::Text(text)) => text,
      Ok(Message::Ping(_) | Message::Pong(_)) => continue,
      Err(Error::Io(error))
        if matches!(
          error.kind(),
          io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
        ) =>
      {
        continue;
      }
      Ok(Message::Close(_)) => {
        let _ = socket.flush();
        break;
      }
      _ => break,
    };
    match serde_json::from_str(&text) {
      Ok(ServerFrame::Response {
        id,
        ok,
        payload,
        error,
      }) => pending.respond(&id, ok, payload, error),
      Ok(event @ ServerFrame::Event { .. }) => {
        if let Err(mpsc::TrySendError::Full(_)) = events.try_send(event) {
          break;
        }
      }
      Err(_) => break,
    }
  }
  let _ = socket.get_ref().shutdown(Shutdown::Both);
  // Dropping the command queue, pending replies and events wakes every waiter.
}

#[cfg(test)]
mod tests {
  use super::*;
  use plintel_core::protocol::ErrorCode;

  #[test]
  fn responses_are_matched_by_id_even_out_of_order() {
    let mut pending = Pending::default();
    let (a, first) = mpsc::channel();
    let (b, second) = mpsc::channel();
    let deadline = Instant::now() + Duration::from_secs(1);
    pending.0.insert("1".into(), (deadline, a));
    pending.0.insert("2".into(), (deadline, b));
    pending.respond("unknown", true, Some(ResponsePayload::Pong), None);
    pending.respond("2", true, Some(ResponsePayload::Pong), None);
    assert!(first.try_recv().is_err());
    assert_eq!(second.try_recv().unwrap(), Ok(ResponsePayload::Pong));
    pending.respond(
      "1",
      false,
      None,
      Some(ProtocolError {
        code: ErrorCode::InvalidRequest,
        message: "plt_secret".into(),
      }),
    );
    let error = first.try_recv().unwrap().unwrap_err();
    assert!(!format!("{error:?} {error}").contains("plt_secret"));
    assert!(matches!(
      error,
      ClientError::Host {
        code: ErrorCode::InvalidRequest,
        ..
      }
    ));
  }
}
