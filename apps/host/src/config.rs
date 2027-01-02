//! Blocking host configuration operations.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::auth::{self, StoredToken};

#[derive(Deserialize, Serialize)]
pub(crate) struct HostConfig {
  pub host_id: String,
  pub host_name: String,
  pub tokens: Vec<StoredToken>,
}

impl HostConfig {
  fn new() -> io::Result<Self> {
    let host_name = ["HOSTNAME", "COMPUTERNAME"]
      .into_iter()
      .filter_map(|name| env::var(name).ok())
      .find(|name| !name.trim().is_empty())
      .unwrap_or_else(|| "plintel-host".into());
    Ok(Self {
      host_id: auth::random_id()?,
      host_name,
      tokens: Vec::new(),
    })
  }
}

pub(crate) fn read(dir: &Path) -> io::Result<HostConfig> {
  let bytes = fs::read(dir.join("host.json"))?;
  serde_json::from_slice(&bytes)
    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid host.json"))
}

// Lock a stable file because each save replaces the host.json inode.
fn lock(dir: &Path) -> io::Result<File> {
  fs::create_dir_all(dir)?;
  let lock = OpenOptions::new()
    .create(true)
    .truncate(false)
    .read(true)
    .write(true)
    .open(dir.join("host.lock"))?;
  lock.lock()?;
  Ok(lock)
}

pub(crate) fn load_or_create(dir: &Path) -> io::Result<HostConfig> {
  let _guard = lock(dir)?;
  match read(dir) {
    Ok(config) => {
      #[cfg(unix)]
      if fs::metadata(dir.join("host.json"))?.permissions().mode() & 0o777 != 0o600 {
        save(dir, &config)?;
      }
      Ok(config)
    }
    Err(err) if err.kind() == io::ErrorKind::NotFound => {
      let config = HostConfig::new()?;
      save(dir, &config)?;
      Ok(config)
    }
    Err(err) => Err(err),
  }
}

/// Add a pairing and return its secret only after the new config is on disk.
pub fn pair(dir: &Path, label: Option<String>) -> io::Result<String> {
  let _guard = lock(dir)?;
  let mut config = match read(dir) {
    Err(err) if err.kind() == io::ErrorKind::NotFound => HostConfig::new()?,
    result => result?,
  };
  let (token, stored) = auth::generate(label)?;
  config.tokens.push(stored);
  save(dir, &config)?;
  Ok(token)
}

fn save(dir: &Path, config: &HostConfig) -> io::Result<()> {
  let temp = dir.join(format!("host-{}.tmp", auth::random_id()?));
  let mut options = OpenOptions::new();
  options.write(true).create_new(true);
  #[cfg(unix)]
  options.mode(0o600);
  let mut file = options.open(&temp)?;
  let result = (|| {
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(&serde_json::to_vec_pretty(config)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temp, dir.join("host.json"))
  })();
  if result.is_err() {
    let _ = fs::remove_file(temp);
  }
  result
}

#[cfg(test)]
mod tests {
  use super::*;

  #[cfg(unix)]
  #[test]
  fn startup_restores_private_permissions() {
    let dir = env::temp_dir().join(auth::random_id().unwrap());
    let initial = load_or_create(&dir).unwrap();
    let path = dir.join("host.json");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(load_or_create(&dir).unwrap().host_id, initial.host_id);
    assert_eq!(
      fs::metadata(path).unwrap().permissions().mode() & 0o777,
      0o600
    );
    fs::remove_dir_all(dir).unwrap();
  }

  #[test]
  fn pairing_preserves_identity_and_prior_tokens() {
    let dir = env::temp_dir().join(auth::random_id().unwrap());
    let initial = load_or_create(&dir).unwrap();
    assert_eq!(hex::decode(&initial.host_id).unwrap().len(), 16);
    pair(&dir, None).unwrap();
    pair(&dir, None).unwrap();
    let config = read(&dir).unwrap();
    assert_eq!(config.host_id, initial.host_id);
    assert_eq!(config.tokens.len(), 2);
    let path = dir.join("host.json");
    #[cfg(unix)]
    assert_eq!(
      fs::metadata(&path).unwrap().permissions().mode() & 0o777,
      0o600
    );
    fs::write(&path, "invalid").unwrap();
    assert!(pair(&dir, None).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "invalid");
    fs::remove_dir_all(dir).unwrap();
  }
}
