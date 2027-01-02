//! Blocking project operations. Only creation is restricted to the projects directory.

use std::env;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use plintel_core::protocol::{ErrorCode, ProjectInfo, ResponsePayload};
use plintel_core::recent_projects::RecentProjects;

use super::Host;

pub(super) fn prepare_dir(configured: Option<PathBuf>) -> io::Result<PathBuf> {
  let dir = configured
    .or_else(|| {
      ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(env::var_os)
        .find(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join("projects"))
    })
    .ok_or_else(|| {
      io::Error::new(
        ErrorKind::NotFound,
        "No home directory, specify --projects-dir",
      )
    })?;
  if !dir.is_absolute() {
    return Err(io::Error::new(
      ErrorKind::InvalidInput,
      "Projects directory must be absolute",
    ));
  }
  fs::create_dir_all(&dir).map_err(|err| {
    io::Error::new(
      err.kind(),
      format!("Cannot create projects directory {}: {err}", dir.display()),
    )
  })?;
  Ok(dir)
}

fn valid_name(name: &str) -> bool {
  (1..=64).contains(&name.len())
    && name.as_bytes()[0].is_ascii_alphanumeric()
    && name
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    && !name.ends_with('.')
    && !(cfg!(windows) && windows_reserved(name))
}

fn windows_reserved(name: &str) -> bool {
  let stem = name
    .split('.')
    .next()
    .unwrap_or_default()
    .to_ascii_uppercase();
  matches!(
    stem.as_bytes(),
    b"CON"
      | b"PRN"
      | b"AUX"
      | b"NUL"
      | [b'C', b'O', b'M', b'1'..=b'9']
      | [b'L', b'P', b'T', b'1'..=b'9']
  )
}

fn info(path: &Path) -> ProjectInfo {
  ProjectInfo {
    name: path
      .file_name()
      .unwrap_or(path.as_os_str())
      .to_string_lossy()
      .into_owned(),
    path: path.display().to_string(),
  }
}

fn open_error(err: io::Error) -> ErrorCode {
  match err.kind() {
    ErrorKind::NotFound => ErrorCode::NotFound,
    ErrorKind::NotADirectory => ErrorCode::NotADirectory,
    ErrorKind::InvalidInput => ErrorCode::InvalidPath,
    _ => ErrorCode::Internal,
  }
}

pub(super) fn project_dir(path: &Path) -> Result<PathBuf, ErrorCode> {
  if !path.is_absolute() {
    return Err(ErrorCode::InvalidPath);
  }
  let path = path.canonicalize().map_err(open_error)?;
  if !path.metadata().map_err(open_error)?.is_dir() {
    return Err(ErrorCode::NotADirectory);
  }
  Ok(path)
}

impl Host {
  pub(super) fn list_projects(&self) -> Result<ResponsePayload, ErrorCode> {
    let recent = RecentProjects::load_in(&self.dir).map_err(|_| ErrorCode::Internal)?;
    Ok(ResponsePayload::ProjectsList {
      projects_dir: self.projects_dir.display().to_string(),
      projects: recent.paths().iter().map(|path| info(path)).collect(),
    })
  }

  pub(super) fn open_project(&self, path: &Path) -> Result<ResponsePayload, ErrorCode> {
    let path = project_dir(path)?;
    Ok(ResponsePayload::ProjectOpened {
      project: self.remember(path)?,
    })
  }

  pub(super) fn create_project(&self, name: &str) -> Result<ResponsePayload, ErrorCode> {
    if !valid_name(name) {
      return Err(ErrorCode::InvalidName);
    }
    let path = self.projects_dir.join(name);
    fs::create_dir(&path).map_err(|err| match err.kind() {
      ErrorKind::AlreadyExists => ErrorCode::AlreadyExists,
      _ => ErrorCode::Internal,
    })?;
    let path = path.canonicalize().map_err(|_| ErrorCode::Internal)?;
    Ok(ResponsePayload::ProjectCreated {
      project: self.remember(path)?,
    })
  }

  fn remember(&self, path: PathBuf) -> Result<ProjectInfo, ErrorCode> {
    let project = info(&path);
    // Readers see atomic snapshots. Writers must serialize the entire read-modify-write.
    let _guard = self.recent_lock.lock().map_err(|_| ErrorCode::Internal)?;
    let mut recent = RecentProjects::load_in(&self.dir).map_err(|_| ErrorCode::Internal)?;
    recent.add(path).map_err(|_| ErrorCode::InvalidPath)?;
    recent.save_in(&self.dir).map_err(|_| ErrorCode::Internal)?;
    Ok(project)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn accepts_only_single_portable_names() {
    for name in ["A", "0", "app-1.2_3", "a..b", &"z".repeat(64)] {
      assert!(valid_name(name), "{name}");
    }
    for name in [
      "",
      ".",
      "..",
      ".hidden",
      "a/b",
      r"a\b",
      "a b",
      "name.",
      "-x",
      "_x",
      &"x".repeat(65),
      "café",
    ] {
      assert!(!valid_name(name), "{name}");
    }
  }

  #[test]
  fn windows_device_names_include_extensions() {
    for name in [
      "CON",
      "prn.txt",
      "AuX",
      "Nul.txt.log",
      "COM1",
      "com9.exe",
      "lpt1",
      "LPT9.md",
    ] {
      assert!(windows_reserved(name));
      assert_eq!(valid_name(name), !cfg!(windows));
    }
    for name in ["COM0", "COM10", "LPT0", "AUX1", "x.con"] {
      assert!(!windows_reserved(name));
    }
  }
}
