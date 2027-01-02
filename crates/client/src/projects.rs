//! One-shot project operations for a remote host. Each call connects, sends a
//! single request and closes the connection, mirroring [`crate::hosts::probe`].

use std::time::Duration;

use plintel_core::protocol::{ErrorCode, RequestPayload, ResponsePayload};

use super::{Client, ClientError, HostAddress, PairingToken};

/// Connects, runs a single request and closes the connection.
pub fn request_once(
  address: HostAddress,
  token: PairingToken,
  timeout: Duration,
  payload: RequestPayload,
) -> Result<ResponsePayload, ClientError> {
  let client = Client::connect(address, token, timeout)?;
  let response = client.request(payload);
  client.close();
  response
}

/// Lists the host's recent projects, most recent first.
pub fn projects_list(
  address: HostAddress,
  token: PairingToken,
  timeout: Duration,
) -> Result<ResponsePayload, ClientError> {
  request_once(address, token, timeout, RequestPayload::ProjectsList)
}

/// Opens an existing project by its absolute path on the host.
pub fn projects_open(
  address: HostAddress,
  token: PairingToken,
  timeout: Duration,
  path: &str,
) -> Result<ResponsePayload, ClientError> {
  request_once(
    address,
    token,
    timeout,
    RequestPayload::ProjectsOpen {
      path: path.to_owned(),
    },
  )
}

/// Creates a project by name under the host's projects directory.
pub fn projects_create(
  address: HostAddress,
  token: PairingToken,
  timeout: Duration,
  name: &str,
) -> Result<ResponsePayload, ClientError> {
  request_once(
    address,
    token,
    timeout,
    RequestPayload::ProjectsCreate {
      name: name.to_owned(),
    },
  )
}

/// Whether `path` looks like an absolute path on a POSIX or Windows host.
/// Used to reject obviously relative input locally, before contacting a host.
pub fn is_absolute_path(path: &str) -> bool {
  if path.starts_with('/') {
    return true; // POSIX absolute
  }
  if path.starts_with("\\\\") {
    return true; // Windows UNC
  }
  let bytes = path.as_bytes();
  bytes.len() >= 3
    && bytes[0].is_ascii_alphabetic()
    && bytes[1] == b':'
    && (bytes[2] == b'\\' || bytes[2] == b'/') // Windows drive
}

/// A short, token-free reason for a failed project operation, for inline UI
/// errors. Unknown host errors and every connection failure reuse
/// [`crate::hosts::failure_message`].
pub fn project_error_message(error: &ClientError) -> &'static str {
  match error {
    ClientError::Host { code, .. } => match code {
      ErrorCode::AlreadyExists => "A project with this name already exists.",
      ErrorCode::InvalidName => "Enter a valid project name.",
      ErrorCode::InvalidPath => "Enter an absolute path to a folder on this host.",
      ErrorCode::NotFound => "That folder doesn't exist on this host.",
      ErrorCode::NotADirectory => "That path isn't a folder.",
      _ => super::failure_message(error),
    },
    _ => super::failure_message(error),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::io;

  fn host(code: ErrorCode) -> ClientError {
    ClientError::Host {
      code,
      message: "the host's own detail".into(),
    }
  }

  #[test]
  fn maps_each_project_error_code_to_a_stable_inline_message() {
    for (error, expected) in [
      (
        host(ErrorCode::AlreadyExists),
        "A project with this name already exists.",
      ),
      (host(ErrorCode::InvalidName), "Enter a valid project name."),
      (
        host(ErrorCode::InvalidPath),
        "Enter an absolute path to a folder on this host.",
      ),
      (
        host(ErrorCode::NotFound),
        "That folder doesn't exist on this host.",
      ),
      (host(ErrorCode::NotADirectory), "That path isn't a folder."),
    ] {
      assert_eq!(project_error_message(&error), expected);
    }
  }

  #[test]
  fn messages_never_leak_the_token_or_host_details() {
    for error in [
      host(ErrorCode::AlreadyExists),
      host(ErrorCode::Internal),
      ClientError::Unauthorized,
      ClientError::Timeout,
      ClientError::Connect(io::ErrorKind::ConnectionRefused),
      ClientError::Handshake,
      ClientError::Disconnected,
    ] {
      let message = project_error_message(&error);
      assert!(!message.contains("plt_"), "{message}");
      assert!(!message.contains("detail"), "{message}");
      assert!(!message.is_empty());
    }
  }

  #[test]
  fn recognizes_absolute_paths_on_either_platform() {
    for path in [
      "/",
      "/projects/app",
      "C:\\work\\app",
      "C:/work/app",
      "\\\\server\\share\\app",
    ] {
      assert!(is_absolute_path(path), "{path}");
    }
    for path in [
      "",
      "app",
      "relative/app",
      ".",
      "..",
      "C:",
      "C:app",
      "\\app",
      "app/relative",
    ] {
      assert!(!is_absolute_path(path), "{path}");
    }
  }
}
