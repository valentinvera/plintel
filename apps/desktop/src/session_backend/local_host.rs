//! Blocking Unix host discovery and pairing. Called only by launch and reconnect workers.

use std::env;
use std::ffi::OsStr;
use std::fs::{self, File, Permissions};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use plintel_agents::AgentKind;
use plintel_client::{Client, ClientError, PairingToken};
use plintel_core::protocol::{ErrorCode, ResponsePayload};
use serde_json::Value;
use tempfile::NamedTempFile;

use super::EventStream;
use super::remote::{HostEndpoint, RemoteSession};

const BINARY: &str = "plintel-host";
const TOKEN: &str = "local-host-token";
const PROBE_TIMEOUT: Duration = Duration::from_millis(400);

pub(super) fn direct_acp() -> bool {
  opted_out(env::var("PLINTEL_DIRECT_ACP").ok().as_deref())
}

fn opted_out(value: Option<&str>) -> bool {
  value.is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true"))
}

fn port(value: Option<&str>) -> u16 {
  value
    .and_then(|s| s.parse().ok())
    .filter(|&p| p != 0)
    .unwrap_or(7420)
}

// Keep launch failures safe for tracing, including errors returned by the remote worker.
pub(super) fn start(
  project: &Path,
  agent: AgentKind,
  reattach: bool,
) -> Result<(RemoteSession, EventStream), &'static str> {
  let project = project
    .canonicalize()
    .map_err(|_| "couldn't resolve project")?
    .into_os_string()
    .into_string()
    .map_err(|_| "invalid project path")?;
  let host = LocalHost {
    binary: binary().map_err(|_| "couldn't locate or prepare plintel-host")?,
    dir: plintel_core::config_dir().map_err(|_| "missing config directory")?,
    socket: SocketAddr::from((
      Ipv4Addr::LOCALHOST,
      port(env::var("PLINTEL_HOST_PORT").ok().as_deref()),
    )),
  };
  host.ensure_running()?;
  RemoteSession::start(HostEndpoint::Local(host), project, Some(agent), reattach)
    .map_err(|_| "couldn't establish a local host session")
}

fn discover(exe: Option<&Path>, path: Option<&OsStr>) -> Option<PathBuf> {
  let sibling = exe.and_then(Path::parent).map(|dir| dir.join(BINARY));
  sibling
    .into_iter()
    .chain(
      path
        .into_iter()
        .flat_map(env::split_paths)
        .map(|dir| dir.join(BINARY)),
    )
    .find(|file| {
      file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

fn binary() -> io::Result<PathBuf> {
  let exe = env::current_exe().ok();
  let source = discover(exe.as_deref(), env::var_os("PATH").as_deref())
    .ok_or(io::ErrorKind::NotFound)?
    .canonicalize()?;
  // With only APPIMAGE available, conservatively preserve a bundled sibling.
  let app_dir = env::var_os("APPDIR")
    .filter(|s| !s.is_empty())
    .map(PathBuf::from)
    .or_else(|| env::var_os("APPIMAGE").and_then(|_| exe?.parent().map(Path::to_owned)));
  if let Some(mount) = app_dir
    && source.starts_with(mount.canonicalize()?)
  {
    let data = env::var_os("XDG_DATA_HOME")
      .map(PathBuf::from)
      .filter(|p| p.is_absolute())
      .or_else(|| env::home_dir().map(|home| home.join(".local/share")))
      .ok_or(io::ErrorKind::NotFound)?;
    return durable_copy(&source, &data);
  }
  Ok(source)
}

fn durable_copy(source: &Path, data: &Path) -> io::Result<PathBuf> {
  let dir = data.join("plintel/bin");
  fs::create_dir_all(&dir)?;
  let dest = dir.join(BINARY);
  let mut input = File::open(source)?;
  let metadata = input.metadata()?;
  let modified = metadata.modified()?;
  if let Ok(existing) = dest.symlink_metadata()
    && existing.is_file()
    && existing.permissions().mode() & 0o7777 == 0o755
    && existing.len() == metadata.len()
    && existing.modified()? == modified
  {
    return Ok(dest);
  }
  let mut temp = NamedTempFile::new_in(dir)?;
  io::copy(&mut input, &mut temp)?;
  temp
    .as_file()
    .set_permissions(Permissions::from_mode(0o755))?;
  temp.as_file().set_modified(modified)?;
  temp.persist(&dest)?;
  Ok(dest)
}

fn health_id(response: &str) -> io::Result<String> {
  let invalid = io::ErrorKind::InvalidData;
  let (headers, body) = response.split_once("\r\n\r\n").ok_or(invalid)?;
  if !headers.starts_with("HTTP/1.1 200 ") {
    return Err(invalid.into());
  }
  let json: Value = serde_json::from_str(body).map_err(|_| invalid)?;
  if json["ok"] != true {
    return Err(invalid.into());
  }
  json["host_id"]
    .as_str()
    .filter(|id| !id.trim().is_empty())
    .map(str::to_owned)
    .ok_or(invalid.into())
}

fn probe(socket: SocketAddr) -> io::Result<String> {
  let deadline = Instant::now() + PROBE_TIMEOUT;
  let mut stream = TcpStream::connect_timeout(&socket, PROBE_TIMEOUT)?;
  stream.set_write_timeout(Some(PROBE_TIMEOUT))?;
  write!(
    stream,
    "GET /health HTTP/1.1\r\nHost: {socket}\r\nConnection: close\r\n\r\n"
  )?;
  let mut response = Vec::new();
  let mut buffer = [0; 4096];
  loop {
    let remaining = deadline
      .checked_duration_since(Instant::now())
      .ok_or(io::ErrorKind::TimedOut)?;
    stream.set_read_timeout(Some(remaining))?;
    let count = stream.read(&mut buffer)?;
    if count == 0 {
      break;
    }
    if response.len() + count > 64 * 1024 {
      return Err(io::ErrorKind::InvalidData.into());
    }
    response.extend_from_slice(&buffer[..count]);
  }
  health_id(std::str::from_utf8(&response).map_err(|_| io::ErrorKind::InvalidData)?)
}

fn owned(dir: &Path, id: &str) -> bool {
  let Ok(bytes) = fs::read(dir.join("host.json")) else {
    return false;
  };
  serde_json::from_slice::<Value>(&bytes)
    .is_ok_and(|json| !id.is_empty() && json["host_id"].as_str() == Some(id))
}

fn load_token(dir: &Path) -> Option<PairingToken> {
  fs::read_to_string(dir.join(TOKEN))
    .ok()?
    .trim()
    .parse()
    .ok()
}

fn save_token(dir: &Path, text: &str) -> io::Result<()> {
  let mut temp = NamedTempFile::new_in(dir)?;
  temp
    .as_file()
    .set_permissions(Permissions::from_mode(0o600))?;
  temp.write_all(text.as_bytes())?;
  temp.as_file().sync_all()?;
  temp.persist(dir.join(TOKEN))?;
  Ok(())
}

pub(super) struct LocalHost {
  binary: PathBuf,
  dir: PathBuf,
  socket: SocketAddr,
}

impl LocalHost {
  fn ensure_running(&self) -> Result<(), &'static str> {
    match probe(self.socket) {
      Ok(id) => return self.check_owner(&id),
      Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {}
      Err(_) => return Err("local host port failed health check"),
    }
    let mut child = Command::new(&self.binary)
      .args(["serve", "--bind", "127.0.0.1", "--port"])
      .arg(self.socket.port().to_string())
      .args(["--also-tailscale", "--config-dir"])
      .arg(&self.dir)
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .process_group(0)
      .spawn()
      .map_err(|_| "couldn't spawn plintel-host")?;
    // Reap the daemon if it exits while this desktop is still alive.
    thread::Builder::new()
      .name("plintel-host-wait".into())
      .spawn(move || {
        let _ = child.wait();
      })
      .map_err(|_| "couldn't start host waiter")?;

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
      thread::sleep(Duration::from_millis(100));
      if let Ok(id) = probe(self.socket) {
        return self.check_owner(&id);
      }
    }
    Err("local host startup timed out")
  }

  fn check_owner(&self, id: &str) -> Result<(), &'static str> {
    owned(&self.dir, id)
      .then_some(())
      .ok_or("local host identity mismatch")
  }

  fn pair(&self) -> Result<PairingToken, ClientError> {
    let output = Command::new(&self.binary)
      .args(["pair", "--label", "desktop", "--config-dir"])
      .arg(&self.dir)
      .stdin(Stdio::null())
      .stderr(Stdio::null())
      .output()
      .map_err(|_| ClientError::Unauthorized)?;
    if !output.status.success() {
      return Err(ClientError::Unauthorized);
    }
    let text = std::str::from_utf8(&output.stdout)
      .map_err(|_| ClientError::Unauthorized)?
      .trim();
    let token = text.parse()?;
    save_token(&self.dir, text).map_err(|_| ClientError::Unauthorized)?;
    Ok(token)
  }

  pub(super) fn connect(&self) -> Result<Client, ClientError> {
    // Re-read both identity and credentials on reconnect. Never send the bearer
    // to a new listener just because the previous listener was ours.
    let id = probe(self.socket).map_err(|e| ClientError::Connect(e.kind()))?;
    self
      .check_owner(&id)
      .map_err(|_| ClientError::Unauthorized)?;
    let token = match load_token(&self.dir) {
      Some(token) => token,
      None => self.pair()?,
    };
    match self.authenticate(token, &id) {
      Err(
        ClientError::Unauthorized
        | ClientError::Host {
          code: ErrorCode::Unauthenticated,
          ..
        },
      ) => {
        let current = probe(self.socket).map_err(|e| ClientError::Connect(e.kind()))?;
        if current != id || !owned(&self.dir, &current) {
          return Err(ClientError::Unauthorized);
        }
        self.authenticate(self.pair()?, &id)
      }
      result => result,
    }
  }

  fn authenticate(&self, token: PairingToken, id: &str) -> Result<Client, ClientError> {
    let client = Client::connect_named(
      self.socket.to_string().parse()?,
      token,
      Duration::from_secs(15),
      "plintel-desktop",
    )?;
    if !matches!(client.welcome(), ResponsePayload::Welcome { host_id, .. } if host_id == id) {
      return Err(ClientError::InvalidFrame);
    }
    Ok(client)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::os::unix::fs::MetadataExt;
  use tempfile::tempdir;

  #[test]
  fn opt_out_and_port_overrides() {
    for value in ["1", "TRUE", "true", "TrUe"] {
      assert!(opted_out(Some(value)));
    }
    for value in [None, Some("0"), Some("false"), Some("yes")] {
      assert!(!opted_out(value));
    }
    for value in [None, Some("0"), Some("65536"), Some("bad")] {
      assert_eq!(port(value), 7420);
    }
    assert_eq!(port(Some("65535")), 65535);
  }

  #[test]
  fn executable_sibling_wins_over_path() {
    let dir = tempdir().unwrap();
    let exe = dir.path().join("plintel");
    let sibling = dir.path().join(BINARY);
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let other = bin.join(BINARY);
    let find = || discover(Some(&exe), Some(bin.as_os_str()));
    assert_eq!(find(), None);
    fs::write(&other, []).unwrap();
    fs::set_permissions(&other, Permissions::from_mode(0o755)).unwrap();
    fs::write(&sibling, []).unwrap();
    fs::set_permissions(&sibling, Permissions::from_mode(0o644)).unwrap();
    assert_eq!(find(), Some(other));
    fs::set_permissions(&sibling, Permissions::from_mode(0o755)).unwrap();
    assert_eq!(find(), Some(sibling));
  }

  #[test]
  fn appimage_copy_survives_unmount_and_refreshes_atomically() {
    let mount = tempdir().unwrap();
    let data = tempdir().unwrap();
    let source = mount.path().join(BINARY);
    fs::write(&source, "original").unwrap();
    let dest = durable_copy(&source, data.path()).unwrap();
    assert_eq!(dest, data.path().join("plintel/bin/plintel-host"));
    let original = dest.metadata().unwrap();
    assert_eq!(original.mode() & 0o777, 0o755);
    durable_copy(&source, data.path()).unwrap();
    assert_eq!(dest.metadata().unwrap().ino(), original.ino());
    fs::write(&source, "updated").unwrap();
    durable_copy(&source, data.path()).unwrap();
    drop(mount);
    assert_ne!(dest.metadata().unwrap().ino(), original.ino());
    assert_eq!(fs::read(dest).unwrap(), b"updated");
  }

  #[test]
  fn token_is_private_and_separate_from_saved_hosts() {
    let dir = tempdir().unwrap();
    let dir = dir.path();
    let token = dir.join(TOKEN);
    fs::write(dir.join("hosts.json"), "untouched").unwrap();
    assert!(load_token(dir).is_none());
    fs::write(&token, "invalid").unwrap();
    assert!(load_token(dir).is_none());
    save_token(dir, "plt_first").unwrap();
    save_token(dir, "plt_replaced").unwrap();
    assert!(load_token(dir).is_some());
    assert!(fs::read_to_string(&token).unwrap() == "plt_replaced");
    assert_eq!(token.metadata().unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::read(dir.join("hosts.json")).unwrap(), b"untouched");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
  }

  #[test]
  fn only_healthy_owned_hosts_are_reused() {
    let dir = tempdir().unwrap();
    let response = |body: &str| format!("HTTP/1.1 200 OK\r\n\r\n{body}");
    for body in [
      "bad json",
      r#"{"ok":true}"#,
      r#"{"ok":false,"host_id":"mine"}"#,
      r#"{"ok":true,"host_id":""}"#,
    ] {
      assert!(health_id(&response(body)).is_err());
    }
    let healthy = response(r#"{"ok":true,"host_id":"mine","protocol_version":1}"#);
    assert!(health_id(&healthy.replace("200", "503")).is_err());
    let id = health_id(&healthy).unwrap();
    assert!(!owned(dir.path(), &id));
    let config = dir.path().join("host.json");
    fs::write(&config, r#"{"host_id":"another"}"#).unwrap();
    assert!(!owned(dir.path(), &id));
    fs::write(config, r#"{"host_id":"mine"}"#).unwrap();
    assert!(owned(dir.path(), &id));
  }
}
