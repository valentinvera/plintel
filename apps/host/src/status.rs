//! Minimal HTTP/1.1 client for the host's JSON health response.

use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::server::Health;

pub async fn status(address: SocketAddr) -> io::Result<Health> {
  tokio::time::timeout(Duration::from_secs(5), request(address))
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Health check timed out"))?
}

async fn request(address: SocketAddr) -> io::Result<Health> {
  let mut stream = TcpStream::connect(address).await?;
  let request = format!("GET /health HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
  stream.write_all(request.as_bytes()).await?;

  const MAX_BYTES: u64 = 64 * 1024;
  let mut response = String::new();
  let size = stream
    .take(MAX_BYTES + 1)
    .read_to_string(&mut response)
    .await?;
  let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid /health response");
  if size as u64 > MAX_BYTES {
    return Err(invalid());
  }
  let (headers, body) = response.split_once("\r\n\r\n").ok_or_else(invalid)?;
  if !headers.starts_with("HTTP/1.1 200 ") {
    return Err(io::Error::other("Host did not return HTTP 200 for /health"));
  }
  let health: Health = serde_json::from_str(body).map_err(|_| invalid())?;
  if !health.ok {
    return Err(io::Error::other("Host reported unhealthy status"));
  }
  Ok(health)
}
