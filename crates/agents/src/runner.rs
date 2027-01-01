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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginStatus {
  SignedIn,
  SignedOut,
  Unknown,
}

/// Check the CLI's login state off the UI thread, discarding all command output.
pub fn login_status(kind: AgentKind, cli: &Path) -> LoginStatus {
  probe_login(kind, cli, Duration::from_secs(5)).unwrap_or(LoginStatus::Unknown)
}

fn probe_login(kind: AgentKind, cli: &Path, timeout: Duration) -> Option<LoginStatus> {
  let args = match kind {
    AgentKind::Codex => ["login", "status"],
    AgentKind::ClaudeCode => ["auth", "status"],
    AgentKind::OpenCode => ["auth", "list"],
  };
  // Drain concurrently so a full pipe can't stall the CLI. Only the verdict
  // leaves the reader, even if a descendant holds the pipe open past exit.
  let (mut reader, writer) = io::pipe().ok()?;
  let (sender, receiver) = mpsc::channel();
  thread::Builder::new()
    .spawn(move || {
      let mut output = String::new();
      if reader.read_to_string(&mut output).is_ok() {
        let _ = sender.send(parse_login(kind, &output));
      }
    })
    .ok()?;
  let deadline = Instant::now() + timeout;
  let stderr = if kind == AgentKind::Codex {
    Some(writer.try_clone().ok()?)
  } else {
    None
  };
  let mut child = {
    let mut command = login_command(cli);
    command.args(args).stdout(writer);
    if let Some(stderr) = stderr {
      command.stderr(stderr);
    }
    command.spawn().ok()?
  };
  let result = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()));
  if result.is_err() {
    kill_tree(child.id());
    let _ = child.kill();
    let _ = child.wait();
    return None;
  }
  let Ok(Some(status)) = wait_until(&mut child, deadline) else {
    kill_tree(child.id());
    return None;
  };
  match (kind, status.code()?) {
    (_, 0) | (AgentKind::ClaudeCode, _) => result.ok(),
    (AgentKind::Codex, _) => Some(LoginStatus::SignedOut),
    (AgentKind::OpenCode, _) => None,
  }
}

fn parse_login(kind: AgentKind, output: &str) -> LoginStatus {
  use LoginStatus::*;
  match kind {
    AgentKind::Codex if output.contains("Logged in") => SignedIn,
    AgentKind::Codex => Unknown,
    AgentKind::OpenCode if output.lines().any(|line| line.trim().ends_with("stored")) => SignedIn,
    AgentKind::OpenCode => SignedOut,
    AgentKind::ClaudeCode => {
      // Match a complete boolean field, not a quoted value or a prefix.
      let value = output
        .split_once("\"loggedIn\"")
        .and_then(|(_, rest)| rest.trim_start().strip_prefix(':'))
        .and_then(|rest| rest.split_once([',', '}']));
      match value.map(|(value, _)| value.trim()) {
        Some("true") => SignedIn,
        Some("false") => SignedOut,
        _ => Unknown,
      }
    }
  }
}

#[derive(Debug, PartialEq, Eq)]
pub enum LoginError {
  InteractiveOnly,
  SpawnFailed,
}

/// A browser login and its helpers. Cancel or drop it on a worker thread.
pub struct LoginProcess {
  child: Child,
  cancelled: bool,
}

/// Start a non-interactive browser login with all standard streams disconnected.
pub fn start_login(kind: AgentKind, cli: &Path) -> Result<LoginProcess, LoginError> {
  let args: &[&str] = match kind {
    AgentKind::Codex => &["login"],
    AgentKind::ClaudeCode => &["auth", "login", "--claudeai"],
    AgentKind::OpenCode => return Err(LoginError::InteractiveOnly),
  };
  let child = login_command(cli)
    .args(args)
    .stdout(Stdio::null())
    .spawn()
    .map_err(|_| LoginError::SpawnFailed)?;
  Ok(LoginProcess {
    child,
    cancelled: false,
  })
}

impl LoginProcess {
  pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
    self.child.try_wait()
  }

  pub fn cancel(&mut self) {
    if !self.cancelled {
      self.cancelled = true;
      kill_tree(self.child.id());
      let _ = self.child.kill();
      let _ = self.child.wait();
    }
  }
}

impl Drop for LoginProcess {
  fn drop(&mut self) {
    self.cancel();
  }
}

fn login_command(cli: &Path) -> Command {
  let mut command = Command::new(cli);
  command.stdin(Stdio::null()).stderr(Stdio::null());
  #[cfg(unix)]
  {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
  }
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW
  }
  command
}

fn kill_tree(pid: u32) {
  // Child::kill alone leaves the callback server alive behind a CLI wrapper.
  #[cfg(unix)]
  let _ = Command::new("/bin/kill")
    .args(["-KILL", "--", &format!("-{pid}")])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .status();
  #[cfg(windows)]
  let _ = login_command(Path::new("taskkill.exe"))
    .args(["/F", "/T", "/PID", &pid.to_string()])
    .stdout(Stdio::null())
    .status();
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
    // Isolate the writable descriptor from concurrent forks in other tests.
    // Otherwise executing a just-written script can fail with ETXTBSY.
    assert!(
      Command::new("/bin/sh")
        .args(["-c", r#"printf '%s' "$1" > "$0""#])
        .arg(&path)
        .arg(body)
        .status()
        .expect("write script")
        .success()
    );
    let mut permissions = fs::metadata(&path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&path, permissions).expect("set permissions");
    path
  }

  #[cfg(unix)]
  mod login {
    use super::*;
    use AgentKind::*;
    use LoginStatus::*;

    fn check(kind: AgentKind, body: &str) -> LoginStatus {
      let dir = TempDir::new("status");
      let cli = write_script(dir.path(), "cli", &format!("#!/bin/sh\n{body}\n"));
      login_status(kind, &cli)
    }

    #[test]
    fn codex_requires_a_successful_login_status_and_confirmation() {
      assert_eq!(
        check(
          Codex,
          r#"[ "$*" = "login status" ] && echo 'Logged in using ChatGPT' >&2"#
        ),
        SignedIn
      );
      assert_eq!(check(Codex, "echo 'Not logged in' >&2; exit 1"), SignedOut);
      assert_eq!(check(Codex, "exit 0"), Unknown);
    }

    #[test]
    fn claude_reads_the_boolean_even_on_nonzero_exit() {
      assert_eq!(
        check(
          ClaudeCode,
          r#"[ "$*" = "auth status" ] && echo '{"loggedIn":true,"other":false}'"#
        ),
        SignedIn
      );
      assert_eq!(
        check(ClaudeCode, r#"echo '{ "loggedIn" : false }'; exit 1"#),
        SignedOut
      );
      for body in [
        r#"echo '{"loggedIn":"true"}'"#,
        r#"echo '{"loggedIn":falsehood}'"#,
        "exit 1",
      ] {
        assert_eq!(check(ClaudeCode, body), Unknown);
      }
    }

    #[test]
    fn opencode_requires_success_and_a_stored_connection() {
      assert_eq!(
        check(
          OpenCode,
          r#"[ "$*" = "auth list" ] && printf 'header\n  connection stored  \nfooter\n'"#
        ),
        SignedIn
      );
      assert_eq!(check(OpenCode, "echo 'stored connections'"), SignedOut);
      assert_eq!(check(OpenCode, "echo stored; exit 1"), Unknown);
    }

    #[test]
    fn status_spawn_failure_and_timeout_are_unknown_for_every_agent() {
      let dir = TempDir::new("status-timeout");
      let cli = write_script(dir.path(), "slow", "#!/bin/sh\nsleep 15\n");
      let started = Instant::now();
      thread::scope(|scope| {
        for kind in AgentKind::ALL {
          assert_eq!(login_status(kind, &dir.path().join("missing")), Unknown);
          let cli = &cli;
          scope.spawn(move || assert_eq!(login_status(kind, cli), Unknown));
        }
      });
      assert!(started.elapsed() >= Duration::from_secs(5));
      assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn browser_login_uses_agent_specific_arguments_and_no_input() {
      let dir = TempDir::new("browser-login");
      let cli = write_script(
        dir.path(),
        "cli",
        r#"#!/bin/sh
if read -r line; then exit 1; fi
printf '%s\n' "$@" > "$0.args"
"#,
      );
      for (kind, expected) in [
        (Codex, "login\n"),
        (ClaudeCode, "auth\nlogin\n--claudeai\n"),
      ] {
        let mut process = start_login(kind, &cli).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while process.try_wait().unwrap().is_none() {
          assert!(Instant::now() < deadline);
          thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
          fs::read_to_string(cli.with_extension("args")).unwrap(),
          expected
        );
      }
    }

    #[test]
    fn opencode_login_is_rejected_without_spawning() {
      let dir = TempDir::new("interactive");
      let cli = write_script(dir.path(), "cli", "#!/bin/sh\ntouch \"$0.ran\"\n");
      assert!(matches!(
        start_login(OpenCode, &cli),
        Err(LoginError::InteractiveOnly)
      ));
      assert!(!cli.with_extension("ran").exists());
      assert!(matches!(
        start_login(Codex, &dir.path().join("missing")),
        Err(LoginError::SpawnFailed)
      ));
    }

    #[test]
    fn cancel_and_drop_kill_the_whole_login_group() {
      let dir = TempDir::new("login-group");
      for name in ["cancel", "drop"] {
        let cli = write_script(
          dir.path(),
          name,
          r#"#!/bin/sh
( : > "$0.ready"; sleep 0.4; : > "$0.survived" ) &
wait
"#,
        );
        let mut process = start_login(Codex, &cli).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !cli.with_extension("ready").exists() {
          assert!(Instant::now() < deadline);
          thread::sleep(Duration::from_millis(10));
        }
        assert!(process.try_wait().unwrap().is_none());
        if name == "cancel" {
          process.cancel();
          assert!(process.try_wait().unwrap().is_some());
        } else {
          drop(process);
        }
        thread::sleep(Duration::from_millis(500));
        assert!(!cli.with_extension("survived").exists());
      }
    }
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
