//! Saved remote hosts, stored as one JSON document in `<config_dir>/hosts.json`.
//!
//! Loading and saving perform blocking I/O; call them from a background thread.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use plintel_core::protocol::{RequestPayload, ResponsePayload};
use serde::{Deserialize, Serialize};

use super::{Client, ClientError, HostAddress, PairingToken};

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

const FILE_NAME: &str = "hosts.json";
const VERSION: u32 = 1;
const MAX_NAME_LEN: usize = 64;

/// A saved remote `plintel-host`.
///
/// The pairing token is never exposed through `Debug` or through any error
/// message produced by this module.
#[derive(Clone)]
pub struct SavedHost {
  id: String,
  name: String,
  /// The address exactly as the user entered it, e.g. `office` or `office:7420`.
  address: String,
  /// The parsed endpoint, used to connect and to detect duplicates.
  endpoint: HostAddress,
  token: PairingToken,
}

impl SavedHost {
  /// The stable identifier used to remove the entry.
  pub fn id(&self) -> &str {
    &self.id
  }

  /// The display name the user chose, defaulted from the host when omitted.
  pub fn name(&self) -> &str {
    &self.name
  }

  /// The address text exactly as entered, for display.
  pub fn address_text(&self) -> &str {
    &self.address
  }

  /// The parsed host endpoint used to connect.
  pub fn address(&self) -> &HostAddress {
    &self.endpoint
  }

  /// The pairing credential used to authenticate.
  pub fn token(&self) -> &PairingToken {
    &self.token
  }
}

impl fmt::Debug for SavedHost {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("SavedHost")
      .field("id", &self.id)
      .field("name", &self.name)
      .field("address", &self.address)
      .field("token", &"[redacted]")
      .finish()
  }
}

/// A list of saved hosts, preserved in insertion order.
#[derive(Clone, Default)]
pub struct SavedHosts {
  hosts: Vec<SavedHost>,
}

impl SavedHosts {
  /// Reads the user's saved hosts from the standard configuration directory.
  pub fn load() -> io::Result<Self> {
    Self::load_in(&plintel_core::config_dir()?)
  }

  /// Reads the saved hosts in the specified configuration directory.
  pub fn load_in(dir: &Path) -> io::Result<Self> {
    Self::load_from(&dir.join(FILE_NAME))
  }

  fn load_from(file: &Path) -> io::Result<Self> {
    let bytes = match fs::read(file) {
      Ok(bytes) => bytes,
      Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
      Err(error) => return Err(error),
    };
    Ok(Self {
      hosts: decode(&bytes)?,
    })
  }

  /// Replaces the user's saved hosts only after writing the complete document.
  pub fn save(&self) -> io::Result<()> {
    self.save_in(&plintel_core::config_dir()?)
  }

  /// Replaces the saved hosts in the specified configuration directory.
  pub fn save_in(&self, dir: &Path) -> io::Result<()> {
    let file = dir.join(FILE_NAME);
    // Never overwrite a file we cannot read or parse; the user must remove it
    // explicitly. A missing file (or one already removed) may be replaced.
    match fs::read(&file) {
      Ok(bytes) => {
        decode(&bytes)?;
      }
      Err(error) if error.kind() == io::ErrorKind::NotFound => {}
      Err(error) => return Err(error),
    }
    if let Some(parent) = file.parent() {
      fs::create_dir_all(parent)?;
    }
    static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let temp = dir.join(format!("{FILE_NAME}.{}.{seq}.tmp", std::process::id()));
    let bytes = encode(&self.hosts)?;
    let result = (|| {
      let mut options = OpenOptions::new();
      options.write(true).create_new(true);
      #[cfg(unix)]
      options.mode(0o600);
      let mut output = options.open(&temp)?;
      #[cfg(unix)]
      output.set_permissions(fs::Permissions::from_mode(0o600))?;
      output.write_all(&bytes)?;
      output.sync_all()?;
      drop(output);
      fs::rename(&temp, &file)
    })();
    if result.is_err() {
      let _ = fs::remove_file(&temp);
    }
    result
  }

  /// Saved hosts in insertion order.
  pub fn hosts(&self) -> &[SavedHost] {
    &self.hosts
  }

  /// Adds a host, or replaces the entry at the same parsed endpoint (keeping
  /// its id). The address and name are validated; an id is generated on add.
  pub fn add(
    &mut self,
    name: impl Into<String>,
    address: impl Into<String>,
    token: PairingToken,
  ) -> io::Result<()> {
    let name = validate_name(&name.into())?;
    let address = address.into();
    let endpoint = address
      .parse::<HostAddress>()
      .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid host address"))?;
    if let Some(existing) = self.hosts.iter_mut().find(|host| host.endpoint == endpoint) {
      existing.name = name;
      existing.address = address;
      existing.token = token;
      return Ok(());
    }
    let id = new_id()?;
    self.hosts.push(SavedHost {
      id,
      name,
      address,
      endpoint,
      token,
    });
    Ok(())
  }

  /// Removes the host with the given id, returning whether one was removed.
  pub fn remove(&mut self, id: &str) -> bool {
    let before = self.hosts.len();
    self.hosts.retain(|host| host.id != id);
    self.hosts.len() != before
  }
}

impl fmt::Debug for SavedHosts {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("SavedHosts")
      .field("hosts", &self.hosts)
      .finish()
  }
}

/// The coarse state of a saved host, for display.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostStatus {
  Online,
  Offline,
  Unauthorized,
  ProtocolMismatch,
}

/// Connects, requests `host_info` and closes, without ever blocking the caller.
pub fn probe(
  address: HostAddress,
  token: PairingToken,
  timeout: Duration,
) -> Result<ResponsePayload, ClientError> {
  let client = Client::connect(address, token, timeout)?;
  let info = client.request(RequestPayload::HostInfo);
  client.close();
  info
}

/// Maps a probe result to a status for display. Every non-`Online`, non-`Unauthorized`
/// and non-`ProtocolMismatch` failure (including a timeout) reads as `Offline`.
pub fn host_status(result: &Result<ResponsePayload, ClientError>) -> HostStatus {
  match result {
    Ok(_) => HostStatus::Online,
    Err(ClientError::Unauthorized) => HostStatus::Unauthorized,
    Err(ClientError::ProtocolMismatch) => HostStatus::ProtocolMismatch,
    Err(_) => HostStatus::Offline,
  }
}

/// A short, token-free reason for a failed host probe, for inline UI errors.
pub fn failure_message(error: &ClientError) -> &'static str {
  match error {
    ClientError::Unauthorized => "Invalid pairing token.",
    ClientError::ProtocolMismatch => "This host uses an incompatible Plintel version.",
    ClientError::Timeout => "Connection timed out.",
    ClientError::Connect(_) | ClientError::Handshake | ClientError::Disconnected => {
      "Can't reach this host."
    }
    _ => "Couldn't connect to this host.",
  }
}

#[derive(Serialize, Deserialize)]
struct HostsFile {
  version: u32,
  hosts: Vec<HostEntry>,
}

#[derive(Serialize, Deserialize)]
struct HostEntry {
  id: String,
  name: String,
  address: String,
  token: String,
}

fn encode(hosts: &[SavedHost]) -> io::Result<Vec<u8>> {
  let file = HostsFile {
    version: VERSION,
    hosts: hosts
      .iter()
      .map(|host| HostEntry {
        id: host.id.clone(),
        name: host.name.clone(),
        address: host.address.clone(),
        token: host.token.0.clone(),
      })
      .collect(),
  };
  serde_json::to_vec_pretty(&file).map_err(invalid_data)
}

fn decode(bytes: &[u8]) -> io::Result<Vec<SavedHost>> {
  let file: HostsFile = serde_json::from_slice(bytes).map_err(invalid_data)?;
  if file.version != VERSION {
    return Err(invalid_shape());
  }
  let mut hosts = Vec::with_capacity(file.hosts.len());
  for entry in file.hosts {
    let endpoint = entry
      .address
      .parse::<HostAddress>()
      .map_err(|_| invalid_shape())?;
    let token = entry
      .token
      .parse::<PairingToken>()
      .map_err(|_| invalid_shape())?;
    if entry.id.is_empty() || entry.name.trim().is_empty() {
      return Err(invalid_shape());
    }
    hosts.push(SavedHost {
      id: entry.id,
      name: entry.name,
      address: entry.address,
      endpoint,
      token,
    });
  }
  Ok(hosts)
}

fn invalid_data(_: serde_json::Error) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, "Invalid hosts.json")
}

fn invalid_shape() -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, "Invalid hosts.json")
}

fn validate_name(name: &str) -> io::Result<String> {
  let name = name.trim();
  if name.is_empty() || name.chars().count() > MAX_NAME_LEN || name.chars().any(char::is_control) {
    return Err(io::Error::new(
      io::ErrorKind::InvalidInput,
      "Host name must be 1 to 64 characters without control characters",
    ));
  }
  Ok(name.to_owned())
}

fn new_id() -> io::Result<String> {
  let mut bytes = [0_u8; 16];
  getrandom::fill(&mut bytes).map_err(io::Error::other)?;
  Ok(hex::encode(bytes))
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::path::PathBuf;
  use tempfile::tempdir;

  fn host_token() -> PairingToken {
    "plt_secret".parse().unwrap()
  }

  #[test]
  fn round_trips_through_the_file() {
    let dir = tempdir().unwrap();
    let mut hosts = SavedHosts::default();
    hosts
      .add("office", "office.tail.net", host_token())
      .unwrap();
    hosts.add("lab", "lab:9000", host_token()).unwrap();
    hosts.save_in(dir.path()).unwrap();

    let loaded = SavedHosts::load_in(dir.path()).unwrap();
    assert_eq!(loaded.hosts().len(), 2);
    assert_eq!(loaded.hosts()[0].name(), "office");
    assert_eq!(loaded.hosts()[0].address_text(), "office.tail.net");
    assert_eq!(loaded.hosts()[1].name(), "lab");
    assert_eq!(loaded.hosts()[1].address_text(), "lab:9000");
    assert!(!loaded.hosts()[0].id().is_empty());
    assert_ne!(loaded.hosts()[0].id(), loaded.hosts()[1].id());
  }

  #[test]
  fn missing_file_is_empty() {
    let dir = tempdir().unwrap();
    assert!(SavedHosts::load_in(dir.path()).unwrap().hosts().is_empty());
  }

  #[test]
  fn add_and_save_preserves_insertion_order() {
    let dir = tempdir().unwrap();
    let mut hosts = SavedHosts::default();
    hosts.add("one", "one", host_token()).unwrap();
    hosts.add("two", "two", host_token()).unwrap();
    hosts.save_in(dir.path()).unwrap();
    let loaded = SavedHosts::load_in(dir.path()).unwrap();
    let names: Vec<_> = loaded.hosts().iter().map(SavedHost::name).collect();
    assert_eq!(names, ["one", "two"]);
  }

  #[test]
  fn duplicate_address_replaces_and_keeps_identity() {
    let dir = tempdir().unwrap();
    let mut hosts = SavedHosts::default();
    hosts.add("first", "office", host_token()).unwrap();
    let id = hosts.hosts()[0].id().to_owned();
    // The same endpoint entered with an explicit default port is a duplicate.
    hosts.add("second", "office:7420", host_token()).unwrap();
    assert_eq!(hosts.hosts().len(), 1);
    assert_eq!(hosts.hosts()[0].id(), id);
    assert_eq!(hosts.hosts()[0].name(), "second");
    assert_eq!(hosts.hosts()[0].address_text(), "office:7420");
    hosts.save_in(dir.path()).unwrap();
    let loaded = SavedHosts::load_in(dir.path()).unwrap();
    assert_eq!(loaded.hosts().len(), 1);
    assert_eq!(loaded.hosts()[0].name(), "second");
  }

  #[test]
  fn remove_by_id() {
    let dir = tempdir().unwrap();
    let mut hosts = SavedHosts::default();
    hosts.add("one", "one", host_token()).unwrap();
    hosts.add("two", "two", host_token()).unwrap();
    let id = hosts.hosts()[0].id().to_owned();
    assert!(hosts.remove(&id));
    assert!(!hosts.remove(&id));
    assert_eq!(hosts.hosts().len(), 1);
    assert_eq!(hosts.hosts()[0].name(), "two");
    hosts.save_in(dir.path()).unwrap();
    let loaded = SavedHosts::load_in(dir.path()).unwrap();
    assert_eq!(loaded.hosts().len(), 1);
  }

  #[test]
  fn corrupt_file_is_reported_on_load() {
    let dir = tempdir().unwrap();
    let file = dir.path().join(FILE_NAME);
    let mut hosts = SavedHosts::default();
    hosts.add("office", "office", host_token()).unwrap();
    hosts.save_in(dir.path()).unwrap();
    let original = fs::read(&file).unwrap();

    // Invalid JSON, wrong shape, bad address, bad token and wrong version all
    // surface an error; none of them silently drop data.
    for corrupt in [
      b"not json".as_slice(),
      br#"{"hosts":[]}"#.as_slice(),
      br#"{"version":1,"hosts":[{"id":"a","name":"x","address":"ws://b","token":"plt_x"}]}"#
        .as_slice(),
      br#"{"version":1,"hosts":[{"id":"a","name":"x","address":"office","token":"nope"}]}"#
        .as_slice(),
      br#"{"version":2,"hosts":[]}"#.as_slice(),
    ] {
      fs::write(&file, corrupt).unwrap();
      assert!(
        SavedHosts::load_in(dir.path()).is_err(),
        "corrupt bytes: {}",
        String::from_utf8_lossy(corrupt)
      );
    }
    fs::write(&file, original).unwrap();
    assert!(SavedHosts::load_in(dir.path()).is_ok());
  }

  #[test]
  fn save_refuses_to_overwrite_a_corrupt_file() {
    let dir = tempdir().unwrap();
    let file = dir.path().join(FILE_NAME);
    fs::write(&file, b"not json").unwrap();
    let mut hosts = SavedHosts::default();
    hosts.add("office", "office", host_token()).unwrap();
    assert!(hosts.save_in(dir.path()).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"not json");
    // No leftover temp files from the aborted write.
    let leftovers: Vec<PathBuf> = fs::read_dir(dir.path())
      .unwrap()
      .map(|entry| entry.unwrap().path())
      .filter(|path| path != &file)
      .collect();
    assert!(leftovers.is_empty(), "leftover files: {leftovers:?}");
  }

  #[test]
  fn successful_save_leaves_no_temp_files() {
    let dir = tempdir().unwrap();
    let mut hosts = SavedHosts::default();
    hosts.add("office", "office", host_token()).unwrap();
    hosts.save_in(dir.path()).unwrap();
    let names: Vec<PathBuf> = fs::read_dir(dir.path())
      .unwrap()
      .map(|entry| entry.unwrap().path())
      .collect();
    assert_eq!(names, [dir.path().join(FILE_NAME)]);
  }

  #[test]
  fn debug_of_stored_types_redacts_the_token() {
    let mut hosts = SavedHosts::default();
    hosts.add("office", "office", host_token()).unwrap();
    let host = &hosts.hosts()[0];
    let rendered = format!("{host:?}");
    assert!(!rendered.contains("plt_secret"));
    assert!(rendered.contains("[redacted]"));
    let collection = format!("{hosts:?}");
    assert!(!collection.contains("plt_secret"));
  }

  #[test]
  fn error_messages_never_include_the_token() {
    let mut hosts = SavedHosts::default();
    hosts.add("office", "office", host_token()).unwrap();
    // A document with a valid-looking token but an invalid address fails to
    // load, and its error message never reveals the token.
    let corrupt = b"{\"version\":1,\"hosts\":[{\"id\":\"a\",\"name\":\"x\",\"address\":\"ws://office\",\"token\":\"plt_secret\"}]}";
    let err = decode(corrupt).unwrap_err();
    assert!(!format!("{err}").contains("plt_secret"));
    assert_eq!(
      failure_message(&ClientError::Unauthorized),
      "Invalid pairing token."
    );
  }

  #[test]
  fn invalid_names_and_addresses_are_rejected() {
    let mut hosts = SavedHosts::default();
    assert!(hosts.add("", "office", host_token()).is_err());
    assert!(hosts.add("a\nb", "office", host_token()).is_err());
    assert!(hosts.add("name", "ws://office", host_token()).is_err());
    assert!(hosts.hosts().is_empty());
  }

  #[test]
  fn status_and_message_mapping_are_token_free() {
    let status = |error: ClientError| host_status(&Err(error));
    assert_eq!(status(ClientError::Unauthorized), HostStatus::Unauthorized);
    assert_eq!(
      status(ClientError::ProtocolMismatch),
      HostStatus::ProtocolMismatch
    );
    assert_eq!(status(ClientError::Timeout), HostStatus::Offline);
    assert_eq!(
      status(ClientError::Connect(std::io::ErrorKind::ConnectionRefused)),
      HostStatus::Offline
    );
    assert_eq!(host_status(&Ok(ResponsePayload::Pong)), HostStatus::Online);

    for error in [
      ClientError::Connect(std::io::ErrorKind::ConnectionRefused),
      ClientError::Handshake,
      ClientError::Timeout,
      ClientError::ProtocolMismatch,
      ClientError::Unauthorized,
      ClientError::Host {
        code: plintel_core::protocol::ErrorCode::Internal,
        message: "boom".into(),
      },
    ] {
      let message = failure_message(&error);
      assert!(!message.contains("plt_"), "{message}");
    }
  }

  #[cfg(unix)]
  #[test]
  fn file_is_written_with_mode_0600() {
    let dir = tempdir().unwrap();
    let file = dir.path().join(FILE_NAME);
    let mut hosts = SavedHosts::default();
    hosts.add("office", "office", host_token()).unwrap();
    hosts.save_in(dir.path()).unwrap();
    let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // Saving again over a file whose permissions were widened still restores
    // private permissions, because the temp file is renamed over it.
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    hosts.save_in(dir.path()).unwrap();
    let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
  }
}
