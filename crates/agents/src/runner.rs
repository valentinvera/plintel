use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::AgentKind;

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

/// Run a blocking `--version` probe and return the first non-empty line on success.
pub fn probe_version(binary: &Path, timeout: Duration) -> Option<String> {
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
  let status = wait_until(&mut child, deadline).ok()??;
  if !status.success() {
    return None;
  }
  let remaining = deadline.saturating_duration_since(Instant::now());
  let output = receiver.recv_timeout(remaining).ok()?;
  parse_version(&output)
}

// A timeout returns None. Always reap the child, including on polling errors.
fn wait_until(child: &mut Child, deadline: Instant) -> io::Result<Option<ExitStatus>> {
  let result = loop {
    match child.try_wait() {
      Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
      Ok(Some(status)) => return Ok(Some(status)),
      result => break result,
    }
  };
  let _ = child.kill();
  let _ = child.wait();
  result
}

#[derive(Debug, PartialEq, Eq)]
pub enum InstallError {
  NoAdapter,
  Failed,
  TimedOut,
}

/// Install the agent's ACP adapter globally with Bun. Blocks for up to five minutes.
pub fn install_adapter(bun: &Path, kind: AgentKind) -> Result<(), InstallError> {
  install_with_timeout(bun, kind, Duration::from_secs(300))
}

fn install_with_timeout(
  bun: &Path,
  kind: AgentKind,
  timeout: Duration,
) -> Result<(), InstallError> {
  let adapter = kind.adapter().ok_or(InstallError::NoAdapter)?;
  // Drain both streams together without retaining output or blocking on a full pipe.
  let (mut reader, writer) = io::pipe().map_err(|_| InstallError::Failed)?;
  let stderr = writer.try_clone().map_err(|_| InstallError::Failed)?;
  thread::Builder::new()
    .spawn(move || io::copy(&mut reader, &mut io::sink()))
    .map_err(|_| InstallError::Failed)?;

  let mut child = Command::new(bun)
    .args(["add", "-g", adapter.package])
    .stdin(Stdio::null())
    .stdout(writer)
    .stderr(stderr)
    .spawn()
    .map_err(|_| InstallError::Failed)?;
  match wait_until(&mut child, Instant::now() + timeout) {
    Ok(Some(status)) if status.success() => Ok(()),
    Ok(None) => Err(InstallError::TimedOut),
    _ => Err(InstallError::Failed),
  }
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
  fn missing_binary_returns_none() {
    let dir = TempDir::new("missing");
    let missing = dir.path().join("does-not-exist");
    assert_eq!(probe_version(&missing, Duration::from_secs(1)), None);
  }

  #[cfg(unix)]
  #[test]
  fn failed_version_command_returns_none() {
    let dir = TempDir::new("failure");
    let script = write_script(dir.path(), "fails", "#!/bin/sh\nexit 1\n");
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

  #[cfg(unix)]
  #[test]
  fn installs_only_the_requested_global_package() {
    let dir = TempDir::new("install");
    let bun = write_script(
      dir.path(),
      "bun",
      r#"#!/bin/sh
test "$#" = 3 && test "$1" = add && test "$2" = -g || exit 1
printf '%s' "$3" > "$0.package"
"#,
    );
    for (kind, package) in [
      (AgentKind::Codex, "@agentclientprotocol/codex-acp"),
      (
        AgentKind::ClaudeCode,
        "@agentclientprotocol/claude-agent-acp",
      ),
    ] {
      install_adapter(&bun, kind).unwrap();
      assert_eq!(
        fs::read_to_string(bun.with_extension("package")).unwrap(),
        package
      );
    }
  }

  #[cfg(unix)]
  #[test]
  fn opencode_rejected_without_running_bun() {
    let dir = TempDir::new("no-adapter");
    let bun = write_script(dir.path(), "bun", "#!/bin/sh\ntouch \"$0.ran\"\n");
    assert_eq!(
      install_adapter(&bun, AgentKind::OpenCode),
      Err(InstallError::NoAdapter)
    );
    assert!(!bun.with_extension("ran").exists());
  }

  #[cfg(unix)]
  #[test]
  fn reports_failed_install() {
    let dir = TempDir::new("install-failure");
    let bun = write_script(
      dir.path(),
      "bun",
      "#!/bin/sh\necho out\necho err >&2\nexit 1\n",
    );
    assert_eq!(
      install_adapter(&bun, AgentKind::Codex),
      Err(InstallError::Failed)
    );
  }

  #[cfg(unix)]
  #[test]
  fn reports_install_timeout() {
    let dir = TempDir::new("install-timeout");
    let bun = write_script(dir.path(), "bun", "#!/bin/sh\nexec sleep 5\n");
    let started = Instant::now();
    assert_eq!(
      install_with_timeout(&bun, AgentKind::ClaudeCode, Duration::from_millis(100)),
      Err(InstallError::TimedOut)
    );
    assert!(started.elapsed() < Duration::from_secs(2));
  }
}
