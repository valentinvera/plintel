use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Runs the version probe for a detected agent binary.
///
/// Implementations must not block longer than their timeout and must return
/// `None` for any failure, timeout, or empty output.
pub trait CommandRunner: Send + Sync {
  /// Returns the first non-empty line printed by `<binary> --version`.
  fn version(&self, binary: &Path) -> Option<String>;
}

pub(crate) struct SystemCommandRunner {
  timeout: Duration,
}

impl SystemCommandRunner {
  pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(2);

  pub(crate) const fn new(timeout: Duration) -> Self {
    Self { timeout }
  }
}

impl CommandRunner for SystemCommandRunner {
  fn version(&self, binary: &Path) -> Option<String> {
    probe_version(binary, self.timeout)
  }
}

pub(crate) fn probe_version(binary: &Path, timeout: Duration) -> Option<String> {
  let mut child = Command::new(binary)
    .arg("--version")
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .ok()?;

  let Some(stdout) = child.stdout.take() else {
    let _ = child.kill();
    let _ = child.wait();
    return None;
  };

  let (sender, receiver) = mpsc::channel();
  let _reader = thread::spawn(move || {
    let mut pipe = stdout;
    let mut output = String::new();
    let _ = pipe.read_to_string(&mut output);
    let _ = sender.send(output);
  });

  let deadline = Instant::now() + timeout;
  let status = loop {
    match child.try_wait() {
      Ok(Some(status)) => break Some(status),
      Ok(None) => {
        if Instant::now() >= deadline {
          let _ = child.kill();
          let _ = child.wait();
          break None;
        }
        thread::sleep(Duration::from_millis(10));
      }
      Err(_) => {
        let _ = child.kill();
        let _ = child.wait();
        break None;
      }
    }
  };

  let status = status?;
  if !status.success() {
    return None;
  }
  let remaining = deadline.saturating_duration_since(Instant::now());
  let output = receiver.recv_timeout(remaining).ok()?;
  parse_version(&output)
}

fn parse_version(output: &str) -> Option<String> {
  output
    .lines()
    .map(str::trim)
    .find(|line| !line.is_empty())
    .map(str::to_owned)
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::fs;
  use std::sync::atomic::{AtomicU64, Ordering};

  struct TempDir {
    path: std::path::PathBuf,
  }

  impl TempDir {
    fn new(label: &str) -> Self {
      static COUNTER: AtomicU64 = AtomicU64::new(0);
      let id = COUNTER.fetch_add(1, Ordering::Relaxed);
      let path = std::env::temp_dir().join(format!(
        "plintel-agents-runner-{label}-{}-{id}",
        std::process::id()
      ));
      fs::create_dir_all(&path).expect("create temp dir");
      Self { path }
    }

    fn path(&self) -> &Path {
      &self.path
    }
  }

  impl Drop for TempDir {
    fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.path);
    }
  }

  #[cfg(unix)]
  fn write_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join(name);
    fs::write(&path, body).expect("write script");
    let mut permissions = fs::metadata(&path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&path, permissions).expect("set permissions");
    path
  }

  #[test]
  fn parses_first_non_empty_version_line() {
    assert_eq!(
      parse_version("\n  codex-cli 0.42.0  \nother\n"),
      Some("codex-cli 0.42.0".to_owned())
    );
    assert_eq!(parse_version("\n \n"), None);
  }

  #[test]
  fn failed_version_command_returns_none() {
    let dir = TempDir::new("failure");
    let script = dir.path().join("fails");
    fs::write(&script, b"#!/bin/sh\nexit 1\n").expect("write script");
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;

      let mut permissions = fs::metadata(&script).expect("metadata").permissions();
      permissions.set_mode(0o755);
      fs::set_permissions(&script, permissions).expect("set permissions");
    }
    assert_eq!(probe_version(&script, Duration::from_secs(1)), None);
  }

  #[cfg(unix)]
  #[test]
  fn slow_version_command_is_killed_on_timeout() {
    let dir = TempDir::new("timeout");
    let script = write_script(dir.path(), "slow", "#!/bin/sh\nsleep 5\n");
    let started = Instant::now();
    let version = probe_version(&script, Duration::from_millis(100));
    assert_eq!(version, None);
    assert!(
      started.elapsed() < Duration::from_secs(2),
      "timeout took {:?}",
      started.elapsed()
    );
  }
}
