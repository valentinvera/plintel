//! Resolve a literal address or the local Tailscale IPv4 address before binding.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::Command;

pub const DEFAULT_BIND: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 7420;

/// An explicit port in the address takes precedence over the separate port option.
pub fn resolve(bind: &str, port: u16, allow_all_interfaces: bool) -> io::Result<SocketAddr> {
  let address = if bind == "tailscale" {
    SocketAddr::new(tailscale_ip()?.into(), port)
  } else if let Ok(ip) = bind.parse::<IpAddr>() {
    SocketAddr::new(ip, port)
  } else {
    bind.parse::<SocketAddr>().map_err(|_| {
      io::Error::new(
        io::ErrorKind::InvalidInput,
        "Expected an IP, IP:port, or tailscale",
      )
    })?
  };

  if address.ip().to_canonical().is_unspecified() && !allow_all_interfaces {
    return Err(io::Error::new(
      io::ErrorKind::InvalidInput,
      "Binding all interfaces requires --allow-all-interfaces",
    ));
  }
  Ok(address)
}

/// Resolve the local Tailscale IPv4 address from `tailscale ip -4`.
///
/// This runs a blocking subprocess, so call it from `spawn_blocking` when used
/// inside an async context.
pub fn tailscale_ip() -> io::Result<Ipv4Addr> {
  let output = Command::new("tailscale")
    .args(["ip", "-4"])
    .output()
    .map_err(|err| io::Error::new(err.kind(), format!("Cannot run tailscale ip -4: {err}")))?;
  if output.status.success()
    && let Some(ip) = first_tailscale_ip(&String::from_utf8_lossy(&output.stdout))
  {
    return Ok(ip);
  }
  Err(io::Error::new(
    io::ErrorKind::AddrNotAvailable,
    "No Tailscale IPv4 address available. Check that Tailscale is connected.",
  ))
}

fn first_tailscale_ip(output: &str) -> Option<Ipv4Addr> {
  output
    .split_whitespace()
    .filter_map(|word| word.parse::<Ipv4Addr>().ok())
    .find(|ip| matches!(ip.octets(), [100, 64..=127, _, _]))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn wildcard_requires_opt_in() {
    for bind in ["0.0.0.0", "0.0.0.0:81", "::", "[::]:81", "::ffff:0.0.0.0"] {
      assert!(resolve(bind, DEFAULT_PORT, false).is_err());
      assert!(resolve(bind, DEFAULT_PORT, true).is_ok());
    }
  }

  #[test]
  fn parses_ip_and_explicit_port() {
    assert_eq!(
      resolve(DEFAULT_BIND, DEFAULT_PORT, false)
        .unwrap()
        .to_string(),
      "127.0.0.1:7420"
    );
    assert_eq!(resolve("::1", 81, false).unwrap().to_string(), "[::1]:81");
    assert_eq!(resolve("[::1]:82", 81, false).unwrap().port(), 82);
    assert!(resolve("localhost:80", 81, false).is_err());
  }

  #[test]
  fn takes_first_address_inside_shared_range() {
    assert_eq!(
      first_tailscale_ip("100.63.255.255\n100.128.0.0\n192.0.2.1"),
      None
    );
    assert_eq!(
      first_tailscale_ip("bad\r\n100.64.0.0\r\n100.127.255.255"),
      Some(Ipv4Addr::new(100, 64, 0, 0))
    );
    assert_eq!(
      first_tailscale_ip("100.127.255.255"),
      Some(Ipv4Addr::new(100, 127, 255, 255))
    );
  }
}
