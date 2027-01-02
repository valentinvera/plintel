use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use super::ClientError;

const DEFAULT_PORT: u16 = 7420;
const INVALID_HOST: ClientError = ClientError::InvalidAddress(
  "expected a hostname, IPv4 address or bracketed IPv6 address, without a scheme or path",
);
const INVALID_PORT: ClientError = ClientError::InvalidAddress("expected a port from 1 to 65535");

/// A bare host and optional port. The default port is 7420.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostAddress {
  pub(super) host: String,
  pub(super) port: u16,
}

impl FromStr for HostAddress {
  type Err = ClientError;

  fn from_str(input: &str) -> Result<Self, Self::Err> {
    // A bare authority only: reject schemes, userinfo, paths, queries and fragments.
    if input.contains("://")
      || input.contains('/')
      || input.contains('?')
      || input.contains('#')
      || input.contains('@')
    {
      return Err(INVALID_HOST);
    }

    let (host, port) = if let Some(literal) = input.strip_prefix('[') {
      let (ip, rest) = literal.split_once(']').ok_or(INVALID_HOST)?;
      if !rest.is_empty() && !rest.starts_with(':') {
        return Err(INVALID_HOST);
      }
      let ip = ip.parse::<Ipv6Addr>().map_err(|_| INVALID_HOST)?;
      (ip.to_string(), rest)
    } else {
      let (host, rest) = input.split_at(input.find(':').unwrap_or(input.len()));
      if !valid_host(host) || rest.matches(':').count() > 1 {
        return Err(INVALID_HOST);
      }
      (host.to_owned(), rest)
    };

    let port = if port.is_empty() {
      DEFAULT_PORT
    } else {
      port
        .strip_prefix(':')
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|&p| p != 0)
        .ok_or(INVALID_PORT)?
    };
    Ok(Self { host, port })
  }
}

fn valid_host(host: &str) -> bool {
  if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
    return host.parse::<Ipv4Addr>().is_ok();
  }
  let name = host.strip_suffix('.').unwrap_or(host);
  name.len() <= 253
    && name.split('.').all(|label| {
      (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
          .bytes()
          .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

impl HostAddress {
  /// The cleartext endpoint for use inside a trusted network such as Tailscale.
  pub fn url(&self) -> String {
    let port = self.port;
    if self.host.contains(':') {
      format!("ws://[{}]:{port}/ws", self.host)
    } else {
      format!("ws://{}:{port}/ws", self.host)
    }
  }
}

/// A bearer credential. The host performs full base64 validation and authentication.
#[derive(Clone)]
pub struct PairingToken(pub(super) String);

impl FromStr for PairingToken {
  type Err = ClientError;

  fn from_str(input: &str) -> Result<Self, Self::Err> {
    if !input.strip_prefix("plt_").is_some_and(|s| !s.is_empty()) {
      return Err(ClientError::Unauthorized);
    }
    Ok(Self(input.to_owned()))
  }
}

impl fmt::Debug for PairingToken {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("PairingToken([redacted])")
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn builds_host_endpoint() {
    for (input, authority) in [
      ("host", "host:7420"),
      ("dev-box.tail.net:88", "dev-box.tail.net:88"),
      ("127.0.0.1", "127.0.0.1:7420"),
      ("100.64.0.2:65535", "100.64.0.2:65535"),
      ("[::1]", "[::1]:7420"),
      ("[2001:db8::1]:1", "[2001:db8::1]:1"),
    ] {
      let address = input.parse::<HostAddress>().unwrap();
      assert_eq!(address.url(), format!("ws://{authority}/ws"));
    }
  }

  #[test]
  fn rejects_ambiguous_addresses() {
    for input in [
      "",
      ":80",
      "ws://box",
      "wss://box",
      "user@box",
      "box:80/ws",
      "box/path",
      "box?query",
      "box#fragment",
      " box",
      "a b",
      "box:",
      "box:0",
      "box:65536",
      "box:+42",
      "box:-1",
      "box:a",
      "box:1:2",
      "::1",
      "[host]",
      "[::1",
      "[::1]x",
      "[::1]:",
      "300.0.0.1",
      "a..b",
    ] {
      assert!(input.parse::<HostAddress>().is_err(), "{input}");
    }
  }

  #[test]
  fn scheme_userinfo_and_path_are_rejected_as_host_errors() {
    for input in [
      "ws://box",
      "wss://box",
      "user@box",
      "box/path",
      "box:80/ws",
      "box?query",
      "box#fragment",
    ] {
      assert_eq!(input.parse::<HostAddress>(), Err(INVALID_HOST), "{input}");
    }
  }

  #[test]
  fn token_debug_is_redacted() {
    let token = "plt_secret".parse::<PairingToken>().unwrap();
    assert_eq!(format!("{token:?}"), "PairingToken([redacted])");
    for invalid in ["", "plt_", "other"] {
      assert!(matches!(
        invalid.parse::<PairingToken>(),
        Err(ClientError::Unauthorized)
      ));
    }
  }
}
