//! Blocking Plintel host protocol v1 client. Call from a background thread.
//!
//! Share a [`Client`] between threads with [`std::sync::Arc`]. Take its event
//! receiver once, and keep a [`SessionCursor`] across explicit reconnects.

mod address;
mod cursor;
pub mod hosts;
pub mod projects;
mod transport;

use std::fmt;
use std::io;
use std::net::{Shutdown, TcpStream};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

pub use address::{HostAddress, PairingToken};
pub use cursor::{Progress, SessionCursor};
pub use hosts::{HostStatus, SavedHost, SavedHosts, failure_message, host_status, probe};
use plintel_core::protocol::{
  ErrorCode, PROTOCOL_VERSION, RequestPayload, ResponsePayload, ServerFrame,
};
pub use projects::{
  is_absolute_path, project_error_message, projects_create, projects_list, projects_open,
  request_once,
};

#[derive(Debug, Eq, PartialEq)]
pub enum ClientError {
  InvalidAddress(&'static str),
  Unauthorized,
  Connect(io::ErrorKind),
  Handshake,
  ProtocolMismatch,
  InvalidFrame,
  RequestTooLarge,
  Host { code: ErrorCode, message: String },
  Timeout,
  Disconnected,
}

impl fmt::Display for ClientError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(match self {
      Self::InvalidAddress(reason) => reason,
      Self::Unauthorized => "missing or invalid pairing token",
      Self::Connect(kind) => return write!(f, "connection failed ({kind})"),
      Self::Handshake => "WebSocket handshake failed",
      Self::ProtocolMismatch => "incompatible host protocol version",
      Self::InvalidFrame => "invalid protocol frame",
      Self::RequestTooLarge => "request exceeds the 256 KiB host limit",
      Self::Host { code, message } => return write!(f, "{message} ({code:?})"),
      Self::Timeout => "operation timed out",
      Self::Disconnected => "host disconnected",
    })
  }
}

impl std::error::Error for ClientError {}

impl From<mpsc::RecvTimeoutError> for ClientError {
  fn from(error: mpsc::RecvTimeoutError) -> Self {
    match error {
      mpsc::RecvTimeoutError::Timeout => Self::Timeout,
      mpsc::RecvTimeoutError::Disconnected => Self::Disconnected,
    }
  }
}

/// Delivers only events, in wire order. Buffered events precede `Disconnected`.
pub struct EventReceiver(mpsc::Receiver<ServerFrame>);

impl EventReceiver {
  pub fn recv(&self) -> Result<ServerFrame, ClientError> {
    self.0.recv().map_err(|_| ClientError::Disconnected)
  }

  pub fn recv_timeout(&self, timeout: Duration) -> Result<ServerFrame, ClientError> {
    Ok(self.0.recv_timeout(timeout)?)
  }
}

/// A single authenticated host connection. No automatic retries or reconnects.
pub struct Client {
  welcome: ResponsePayload,
  timeout: Duration,
  requests: mpsc::Sender<transport::Request>,
  events: Mutex<Option<EventReceiver>>,
  worker: Mutex<Option<(TcpStream, thread::JoinHandle<()>)>>,
}

impl Client {
  /// Connect as `plintel-client`. Use [`Self::connect_named`] to identify the calling app.
  pub fn connect(
    address: HostAddress,
    token: PairingToken,
    timeout: Duration,
  ) -> Result<Self, ClientError> {
    Self::connect_named(address, token, timeout, "plintel-client")
  }

  /// Authenticate, send hello and verify welcome. The timeout also applies to each request.
  pub fn connect_named(
    address: HostAddress,
    token: PairingToken,
    timeout: Duration,
    client_name: &str,
  ) -> Result<Self, ClientError> {
    let socket = transport::connect(address, &token, timeout)?;
    let stream = socket
      .get_ref()
      .try_clone()
      .map_err(|e| ClientError::Connect(e.kind()))?;
    let (requests, incoming) = mpsc::channel();
    // Fit a full default host replay (2,000 events) plus live traffic.
    let (outgoing, events) = mpsc::sync_channel(4096);
    let worker = thread::Builder::new()
      .name("plintel-client".into())
      .spawn(move || transport::run(socket, incoming, outgoing))
      .map_err(|e| ClientError::Connect(e.kind()))?;

    let hello = RequestPayload::Hello {
      protocol_version: PROTOCOL_VERSION,
      client_name: client_name.to_owned(),
    };
    let welcome = check_welcome(send_request(&requests, hello, timeout))?;
    Ok(Self {
      welcome,
      timeout,
      requests,
      events: Mutex::new(Some(EventReceiver(events))),
      worker: Mutex::new(Some((stream, worker))),
    })
  }

  pub fn welcome(&self) -> &ResponsePayload {
    &self.welcome
  }

  /// Await this request's response. A timeout does not cancel work already sent to the host.
  pub fn request(&self, payload: RequestPayload) -> Result<ResponsePayload, ClientError> {
    send_request(&self.requests, payload, self.timeout)
  }

  /// The returned snapshot of pending permissions is authoritative through `last_seq`.
  /// Replayed events through that position are transcript history.
  pub fn subscribe(
    &self,
    host_session_id: &str,
    after_seq: Option<u64>,
  ) -> Result<ResponsePayload, ClientError> {
    self.request(RequestPayload::SessionSubscribe {
      host_session_id: host_session_id.to_owned(),
      after_seq,
    })
  }

  /// Omit the cursor for a fresh snapshot and live notifications only.
  pub fn subscribe_notifications(
    &self,
    after_seq: Option<u64>,
  ) -> Result<ResponsePayload, ClientError> {
    self.request(RequestPayload::NotificationsSubscribe { after_seq })
  }

  pub fn unsubscribe_notifications(&self) -> Result<(), ClientError> {
    match self.request(RequestPayload::NotificationsUnsubscribe)? {
      ResponsePayload::NotificationsUnsubscribed => Ok(()),
      _ => Err(ClientError::InvalidFrame),
    }
  }

  /// Take the sole event receiver. If the event queue fills, reconnect and resume.
  pub fn events(&self) -> Option<EventReceiver> {
    self.events.lock().ok()?.take()
  }

  /// Interrupt socket I/O and unblock all waiters. Safe to call repeatedly.
  pub fn close(&self) {
    let mut worker = self.worker.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((stream, thread)) = worker.take() {
      let _ = stream.shutdown(Shutdown::Both);
      let _ = thread.join();
    }
  }
}

impl Drop for Client {
  fn drop(&mut self) {
    self.close();
  }
}

fn send_request(
  requests: &mpsc::Sender<transport::Request>,
  payload: RequestPayload,
  timeout: Duration,
) -> Result<ResponsePayload, ClientError> {
  let (reply, response) = mpsc::channel();
  let deadline = Instant::now()
    .checked_add(timeout)
    .ok_or(ClientError::Timeout)?;
  requests
    .send(transport::Request {
      payload,
      reply,
      deadline,
    })
    .map_err(|_| ClientError::Disconnected)?;
  response.recv_timeout(deadline.saturating_duration_since(Instant::now()))?
}

fn check_welcome(
  response: Result<ResponsePayload, ClientError>,
) -> Result<ResponsePayload, ClientError> {
  match response {
    Ok(
      welcome @ ResponsePayload::Welcome {
        protocol_version: PROTOCOL_VERSION,
        ..
      },
    ) => Ok(welcome),
    Ok(ResponsePayload::Welcome { .. })
    | Err(ClientError::Host {
      code: ErrorCode::UnsupportedProtocolVersion,
      ..
    }) => Err(ClientError::ProtocolMismatch),
    Ok(_) => Err(ClientError::InvalidFrame),
    Err(error) => Err(error),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn handshake_rejects_unsupported_protocol_and_wrong_response() {
    let rejected = ClientError::Host {
      code: ErrorCode::UnsupportedProtocolVersion,
      message: String::new(),
    };
    assert_eq!(
      check_welcome(Err(rejected)),
      Err(ClientError::ProtocolMismatch)
    );
    let incompatible = ResponsePayload::Welcome {
      protocol_version: PROTOCOL_VERSION + 1,
      host_id: String::new(),
      host_name: String::new(),
      host_version: String::new(),
    };
    assert_eq!(
      check_welcome(Ok(incompatible)),
      Err(ClientError::ProtocolMismatch)
    );
    assert_eq!(
      check_welcome(Ok(ResponsePayload::Pong)),
      Err(ClientError::InvalidFrame)
    );
  }
}
