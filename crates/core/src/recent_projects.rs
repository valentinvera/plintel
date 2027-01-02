//! A most-recent-first list of project folders, stored as one absolute path per line.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const LIMIT: usize = 10;

/// Up to ten distinct project folders. Loading and saving perform blocking I/O.
#[derive(Clone, Default)]
pub struct RecentProjects {
  paths: Vec<PathBuf>,
}

impl RecentProjects {
  /// Reads the user's history, skipping invalid entries and unavailable folders.
  pub fn load() -> io::Result<Self> {
    Self::load_in(&crate::config_dir()?)
  }

  /// Reads the history in the specified configuration directory.
  pub fn load_in(dir: &Path) -> io::Result<Self> {
    Self::load_from(&dir.join("recent-projects"))
  }

  fn load_from(file: &Path) -> io::Result<Self> {
    let contents = match fs::read_to_string(file) {
      Ok(contents) => contents,
      Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
      Err(error) => return Err(error),
    };
    let mut paths = Vec::new();
    for line in contents.lines() {
      let path = PathBuf::from(line);
      if path.is_absolute() && !line.contains('\r') && !paths.contains(&path) && path.is_dir() {
        paths.push(path);
        if paths.len() == LIMIT {
          break;
        }
      }
    }
    Ok(Self { paths })
  }

  /// Returns folders in most-recent-first order.
  pub fn paths(&self) -> &[PathBuf] {
    &self.paths
  }

  /// Moves a folder to the front if its absolute path fits on one UTF-8 line.
  pub fn add(&mut self, path: PathBuf) -> io::Result<()> {
    if !path.is_absolute() || path.to_str().is_none_or(|s| s.contains(['\r', '\n'])) {
      return Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "Invalid project path",
      ));
    }
    self.paths.retain(|entry| *entry != path);
    self.paths.insert(0, path);
    self.paths.truncate(LIMIT);
    Ok(())
  }

  /// Replaces the user's history only after writing the complete list.
  pub fn save(&self) -> io::Result<()> {
    self.save_in(&crate::config_dir()?)
  }

  /// Replaces the history in the specified configuration directory.
  pub fn save_in(&self, dir: &Path) -> io::Result<()> {
    self.save_to(&dir.join("recent-projects"))
  }

  fn save_to(&self, file: &Path) -> io::Result<()> {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = file.parent() {
      fs::create_dir_all(parent)?;
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let temp = file.with_extension(format!("{}-{id}.tmp", std::process::id()));
    let mut output = File::create_new(&temp)?;
    let result = (|| {
      for path in &self.paths {
        writeln!(output, "{}", path.display())?;
      }
      drop(output);
      fs::rename(&temp, file)
    })();
    if result.is_err() {
      let _ = fs::remove_file(temp);
    }
    result
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::env;

  struct TempDir(PathBuf);

  impl TempDir {
    fn new() -> Self {
      static NEXT_ID: AtomicU64 = AtomicU64::new(0);
      let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
      let path = env::temp_dir().join(format!("plintel-recents-{}-{id}", std::process::id()));
      fs::create_dir(&path).unwrap();
      Self(path)
    }

    fn folder(&self, name: &str) -> PathBuf {
      let path = self.0.join(name);
      fs::create_dir(&path).unwrap();
      path
    }

    fn file(&self) -> PathBuf {
      self.0.join("plintel/recent-projects")
    }
  }

  impl Drop for TempDir {
    fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
    }
  }

  #[test]
  fn histories_are_isolated_by_config_directory() {
    let dir = TempDir::new();
    let config = dir.0.join("plintel");
    let project = dir.folder("project");
    let mut recent = RecentProjects::load_in(&config).unwrap();
    recent.add(project.clone()).unwrap();
    recent.save_in(&config).unwrap();
    assert!(dir.file().is_file());
    assert_eq!(
      RecentProjects::load_in(&config).unwrap().paths(),
      &[project]
    );
    assert!(RecentProjects::load_in(&dir.0).unwrap().paths().is_empty());
  }

  #[test]
  fn missing_file_is_empty() {
    let dir = TempDir::new();
    assert!(
      RecentProjects::load_from(&dir.file())
        .unwrap()
        .paths()
        .is_empty()
    );
  }

  #[test]
  fn add_and_save_round_trip() {
    let dir = TempDir::new();
    let project = dir.folder("my project");
    let mut recent = RecentProjects::default();
    recent.add(project.clone()).unwrap();
    recent.save_to(&dir.file()).unwrap();
    assert_eq!(
      fs::read_to_string(dir.file()).unwrap(),
      format!("{}\n", project.display())
    );
    assert_eq!(
      RecentProjects::load_from(&dir.file()).unwrap().paths(),
      &[project]
    );
  }

  #[test]
  fn reopening_moves_project_to_top_without_duplicates() {
    let dir = TempDir::new();
    let first = dir.folder("first");
    let second = dir.folder("second");
    let mut recent = RecentProjects::default();
    recent.add(first.clone()).unwrap();
    recent.add(second.clone()).unwrap();
    recent.save_to(&dir.file()).unwrap();
    recent.add(first.clone()).unwrap();
    recent.save_to(&dir.file()).unwrap();
    assert_eq!(
      RecentProjects::load_from(&dir.file()).unwrap().paths(),
      &[first, second]
    );
  }

  #[test]
  fn keeps_ten_most_recent_projects() {
    let dir = TempDir::new();
    let mut recent = RecentProjects::default();
    for i in 0..12 {
      recent.add(dir.folder(&i.to_string())).unwrap();
    }
    let expected: Vec<_> = (2..12).rev().map(|i| dir.0.join(i.to_string())).collect();
    assert_eq!(recent.paths(), expected);
  }

  #[test]
  fn load_skips_blank_missing_relative_and_non_directory_paths() {
    let dir = TempDir::new();
    let missing = dir.0.join("gone");
    let project = dir.folder("project");
    let file = dir.0.join("history");
    fs::write(
      &file,
      format!(
        "\n   \n.\n{}\n{}\n{}\n",
        missing.display(),
        file.display(),
        project.display()
      ),
    )
    .unwrap();
    assert_eq!(
      RecentProjects::load_from(&file).unwrap().paths(),
      &[project]
    );
  }

  #[test]
  fn invalid_paths_cannot_create_extra_entries() {
    let dir = TempDir::new();
    let mut recent = RecentProjects::default();
    assert!(recent.add("relative".into()).is_err());
    assert!(recent.add(dir.0.join("one\ntwo")).is_err());
    assert!(recent.paths().is_empty());
  }
}
