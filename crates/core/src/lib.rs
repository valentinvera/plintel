//! Shared headless functionality for Plintel apps.

pub mod agent_launch;
pub mod protocol;
pub mod recent_projects;

use std::{env, io, path::PathBuf};

/// Resolve the per-user Plintel configuration directory.
pub fn config_dir() -> io::Result<PathBuf> {
  #[cfg(windows)]
  let directory = env::var_os("APPDATA")
    .map(PathBuf::from)
    .filter(|path| path.is_absolute())
    .map(|path| path.join("Plintel"));

  #[cfg(not(windows))]
  let directory = env::var_os("XDG_CONFIG_HOME")
    .map(PathBuf::from)
    .filter(|path| path.is_absolute())
    .or_else(|| env::home_dir().map(|home| home.join(".config")))
    .map(|path| path.join("plintel"));

  directory.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No configuration directory"))
}
