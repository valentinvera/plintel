use std::fmt;

use plintel_client::ClientError;
use plintel_core::protocol::ErrorCode;

use crate::MobileErrorCode;

#[derive(Eq, PartialEq, uniffi::Error)]
pub enum MobileError {
  InvalidAddress {
    reason: String,
  },
  Unauthorized,
  Connect {
    message: String,
  },
  Handshake,
  ProtocolMismatch,
  InvalidFrame,
  RequestTooLarge,
  Timeout,
  Disconnected,
  Conflict {
    message: String,
  },
  Host {
    code: MobileErrorCode,
    message: String,
  },
  NoActiveSession,
  AlreadyClosed,
}

// Never forward a credential echoed in an untrusted host message to Kotlin.
pub(crate) fn redact(message: String) -> String {
  if message.contains("plt_") {
    "[redacted]".into()
  } else {
    message
  }
}

impl From<ClientError> for MobileError {
  fn from(error: ClientError) -> Self {
    match error {
      ClientError::InvalidAddress(reason) => Self::InvalidAddress {
        reason: redact(reason.into()),
      },
      ClientError::Unauthorized
      | ClientError::Host {
        code: ErrorCode::Unauthenticated,
        ..
      } => Self::Unauthorized,
      ClientError::Connect(kind) => Self::Connect {
        message: kind.to_string(),
      },
      ClientError::Handshake => Self::Handshake,
      ClientError::ProtocolMismatch => Self::ProtocolMismatch,
      ClientError::InvalidFrame => Self::InvalidFrame,
      ClientError::RequestTooLarge => Self::RequestTooLarge,
      ClientError::Timeout => Self::Timeout,
      ClientError::Disconnected => Self::Disconnected,
      ClientError::Host {
        code: ErrorCode::Conflict,
        message,
      } => Self::Conflict {
        message: redact(message),
      },
      ClientError::Host { code, message } => Self::Host {
        code: code.into(),
        message: redact(message),
      },
    }
  }
}

impl fmt::Debug for MobileError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    fmt::Display::fmt(self, f)
  }
}

impl fmt::Display for MobileError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let message = match self {
      Self::InvalidAddress { reason } => reason,
      Self::Unauthorized => "Invalid pairing token",
      Self::Connect { message } | Self::Conflict { message } | Self::Host { message, .. } => {
        message
      }
      Self::Handshake => "WebSocket handshake failed",
      Self::ProtocolMismatch => "Incompatible host protocol version",
      Self::InvalidFrame => "Invalid protocol frame",
      Self::RequestTooLarge => "Request exceeds the host limit",
      Self::Timeout => "Operation timed out",
      Self::Disconnected => "Host disconnected",
      Self::NoActiveSession => "No active session",
      Self::AlreadyClosed => "Client already closed",
    };
    f.write_str(if message.contains("plt_") {
      "[redacted]"
    } else {
      message
    })
  }
}

impl std::error::Error for MobileError {}
