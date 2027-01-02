//! Blocking host configuration operations.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::auth::{self, StoredToken};

#[derive(Deserialize, Serialize)]
pub(crate) struct HostConfig {
  pub host_id: String,
  pub host_name: String,
  #[serde(default)]
  pub host_name_custom: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub projects_dir: Option<PathBuf>,
  pub tokens: Vec<StoredToken>,
}

const FALLBACK_NAME: &str = "plintel-host";

fn detect_host_name() -> String {
  fn trimmed(value: String) -> Option<String> {
    let name = value.trim();
    (!name.is_empty()).then(|| name.to_owned())
  }

  #[cfg(target_os = "linux")]
  for file in ["/proc/sys/kernel/hostname", "/etc/hostname"] {
    if let Some(name) = fs::read_to_string(file).ok().and_then(trimmed) {
      return name;
    }
  }
  #[cfg(windows)]
  if let Some(name) = env::var("COMPUTERNAME").ok().and_then(trimmed) {
    return name;
  }
  ["HOSTNAME", "COMPUTERNAME"]
    .into_iter()
    .find_map(|key| env::var(key).ok().and_then(trimmed))
    .unwrap_or_else(|| FALLBACK_NAME.into())
}

fn invalid_config(_: serde_json::Error) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, "Invalid host.json")
}

pub(crate) fn read(dir: &Path) -> io::Result<HostConfig> {
  let bytes = fs::read(dir.join("host.json"))?;
  serde_json::from_slice(&bytes).map_err(invalid_config)
}

// Called under host.lock. The flag tells startup to persist the new snapshot.
fn refreshed(dir: &Path) -> io::Result<(HostConfig, bool)> {
  let detected = detect_host_name();
  let bytes = match fs::read(dir.join("host.json")) {
    Ok(bytes) => bytes,
    Err(err) if err.kind() == io::ErrorKind::NotFound => {
      return Ok((
        HostConfig {
          host_id: auth::random_id()?,
          host_name: detected,
          host_name_custom: false,
          projects_dir: None,
          tokens: Vec::new(),
        },
        true,
      ));
    }
    Err(err) => return Err(err),
  };
  // An absent flag in a legacy snapshot differs from an explicit false.
  let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(invalid_config)?;
  let legacy = value.get("host_name_custom").is_none();
  let mut config: HostConfig = serde_json::from_value(value).map_err(invalid_config)?;
  if legacy {
    config.host_name_custom = config.host_name != FALLBACK_NAME && config.host_name != detected;
  }
  let changed = !config.host_name_custom && config.host_name != detected;
  if changed {
    config.host_name = detected;
  }
  Ok((config, legacy || changed))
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
  let (config, changed) = refreshed(dir)?;
  #[cfg(unix)]
  let changed =
    changed || fs::metadata(dir.join("host.json"))?.permissions().mode() & 0o777 != 0o600;
  if changed {
    save(dir, &config)?;
  }
  Ok(config)
}

fn validate_name(name: &str) -> io::Result<&str> {
  let trimmed = name.trim();
  if trimmed.is_empty() || trimmed.chars().count() > 64 || name.chars().any(char::is_control) {
    return Err(io::Error::new(
      io::ErrorKind::InvalidInput,
      "Host name must be 1 to 64 characters without control characters",
    ));
  }
  Ok(trimmed)
}

/// Add a pairing and return its secret only after the new config is on disk.
pub fn pair(dir: &Path, label: Option<String>, name: Option<&str>) -> io::Result<String> {
  let name = name.map(validate_name).transpose()?;
  let _guard = lock(dir)?;
  let (mut config, _) = refreshed(dir)?;
  if let Some(name) = name {
    config.host_name = name.into();
    config.host_name_custom = true;
  }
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

  #[test]
  fn detected_name_is_non_empty_and_trimmed() {
    let name = detect_host_name();
    assert!(!name.is_empty());
    assert_eq!(name, name.trim());
  }

  #[test]
  fn legacy_names_are_migrated_once_and_automatic_names_refresh() {
    let dir = env::temp_dir().join(auth::random_id().unwrap());
    fs::create_dir(&dir).unwrap();
    let path = dir.join("host.json");
    let detected = detect_host_name();
    let custom = format!("{detected}-custom");
    for (name, is_custom) in [
      (FALLBACK_NAME, false),
      (detected.as_str(), false),
      (&custom, true),
    ] {
      let legacy = serde_json::json!({"host_id":"id","host_name":name,"tokens":[]});
      fs::write(&path, legacy.to_string()).unwrap();
      load_or_create(&dir).unwrap();
      let saved = read(&dir).unwrap();
      assert_eq!(saved.host_name_custom, is_custom);
      assert_eq!(
        saved.host_name,
        if is_custom { &custom } else { &detected }.as_str()
      );
      let value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
      assert_eq!(value["host_name_custom"], is_custom);
    }
    let mut config = read(&dir).unwrap();
    config.host_name_custom = false;
    save(&dir, &config).unwrap();
    load_or_create(&dir).unwrap();
    assert_eq!(read(&dir).unwrap().host_name, detected);
    save(&dir, &config).unwrap();
    pair(&dir, None, None).unwrap();
    assert_eq!(read(&dir).unwrap().host_name, detected);
    fs::remove_dir_all(dir).unwrap();
  }

  #[test]
  fn custom_name_survives_startup_and_pairing() {
    let dir = env::temp_dir().join(auth::random_id().unwrap());
    for invalid in ["", "   ", "x\ny", "x\t", &"y".repeat(65)] {
      assert!(pair(&dir, None, Some(invalid)).is_err());
    }
    let name = "á".repeat(64);
    pair(&dir, None, Some(&format!(" {name} "))).unwrap();
    pair(&dir, None, None).unwrap();
    let config = load_or_create(&dir).unwrap();
    assert!(config.host_name_custom);
    assert_eq!(config.host_name, name);
    assert_eq!(config.tokens.len(), 2);
    fs::remove_dir_all(dir).unwrap();
  }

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
    pair(&dir, None, None).unwrap();
    pair(&dir, None, None).unwrap();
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
    assert!(pair(&dir, None, None).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "invalid");
    fs::remove_dir_all(dir).unwrap();
  }
}
