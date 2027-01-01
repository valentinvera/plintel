use std::env;
use std::fs;
use std::path::{Path, PathBuf};

mod runner;
pub use runner::{
  CommandRunner, InstallError, LoginError, LoginProcess, LoginStatus, install_adapter,
  login_status, probe_version, start_login,
};

use runner::SystemCommandRunner;

/// A coding-agent CLI supported by Plintel's ACP layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentKind {
  Codex,
  OpenCode,
  ClaudeCode,
}

/// The npm package that provides an agent's ACP adapter and its binary name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterInfo {
  pub package: &'static str,
  pub binary_name: &'static str,
}

impl AgentKind {
  /// Every supported agent, in the order returned by [`detect_all`].
  pub const ALL: [AgentKind; 3] = [AgentKind::Codex, AgentKind::OpenCode, AgentKind::ClaudeCode];

  /// The CLI binary searched for on the machine.
  pub const fn binary_name(self) -> &'static str {
    match self {
      AgentKind::Codex => "codex",
      AgentKind::OpenCode => "opencode",
      AgentKind::ClaudeCode => "claude",
    }
  }

  /// Human-readable agent name for display in the UI.
  pub const fn display_name(self) -> &'static str {
    match self {
      AgentKind::Codex => "Codex",
      AgentKind::OpenCode => "OpenCode",
      AgentKind::ClaudeCode => "Claude Code",
    }
  }

  /// ACP adapter package and binary, or `None` when the agent speaks ACP natively.
  pub const fn adapter(self) -> Option<AdapterInfo> {
    match self {
      AgentKind::Codex => Some(AdapterInfo {
        package: "@agentclientprotocol/codex-acp",
        binary_name: "codex-acp",
      }),
      AgentKind::OpenCode => None,
      AgentKind::ClaudeCode => Some(AdapterInfo {
        package: "@agentclientprotocol/claude-agent-acp",
        binary_name: "claude-agent-acp",
      }),
    }
  }
}

/// Detection result for an agent's ACP adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterStatus {
  NotNeeded,
  Missing,
  Installed { path: PathBuf },
}

/// Detection result for a single agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detection {
  Missing,
  Installed {
    path: PathBuf,
    version: Option<String>,
    adapter: AdapterStatus,
  },
}

/// Inputs for [`detect_all`]: search directories and a command runner.
pub struct DetectEnv {
  search_dirs: Vec<PathBuf>,
  runner: Box<dyn CommandRunner>,
}

impl DetectEnv {
  /// Builds an environment from explicit search dirs and a custom runner.
  pub fn new(search_dirs: Vec<PathBuf>, runner: Box<dyn CommandRunner>) -> Self {
    Self {
      search_dirs,
      runner,
    }
  }

  /// Builds the system environment from `PATH` plus known install dirs under `$HOME`.
  pub fn from_system() -> Self {
    Self {
      search_dirs: system_search_dirs(),
      runner: Box::new(SystemCommandRunner::new(
        SystemCommandRunner::DEFAULT_TIMEOUT,
      )),
    }
  }

  /// The directories searched for agent and adapter binaries, in order.
  pub fn search_dirs(&self) -> &[PathBuf] {
    &self.search_dirs
  }
}

/// Detects every supported coding-agent CLI and its ACP adapter.
///
/// This function is blocking by design: it checks the filesystem and runs
/// `<binary> --version` for each installed agent with a hard timeout. Callers
/// must run it off the GPUI main thread, for example on a background executor.
/// Version probe failures and timeouts produce `version: None`; they never
/// fail the whole scan.
pub fn detect_all(env: &DetectEnv) -> Vec<(AgentKind, Detection)> {
  AgentKind::ALL
    .into_iter()
    .map(|kind| (kind, detect_one(env, kind)))
    .collect()
}

fn detect_one(env: &DetectEnv, kind: AgentKind) -> Detection {
  let Some(path) = find_executable(&env.search_dirs, kind.binary_name()) else {
    return Detection::Missing;
  };

  let version = env.runner.version(&path);
  let adapter = match kind.adapter() {
    None => AdapterStatus::NotNeeded,
    Some(info) => match find_executable(&env.search_dirs, info.binary_name) {
      Some(path) => AdapterStatus::Installed { path },
      None => AdapterStatus::Missing,
    },
  };

  Detection::Installed {
    path,
    version,
    adapter,
  }
}

/// Locate Bun in the same directories as agent binaries, without invoking a shell.
pub fn find_bun() -> Option<PathBuf> {
  let dirs = system_search_dirs();
  #[cfg(windows)]
  return dirs
    .iter()
    .map(|dir| dir.join("bun.exe"))
    .find(|path| is_executable(path));
  #[cfg(not(windows))]
  find_executable(&dirs, "bun")
}

fn system_search_dirs() -> Vec<PathBuf> {
  let mut dirs = Vec::new();

  if let Some(path) = env::var_os("PATH") {
    for dir in env::split_paths(&path) {
      push_unique(&mut dirs, dir);
    }
  }

  let Some(home) = home_dir() else {
    return dirs;
  };

  for relative in [
    ".local/bin",
    ".opencode/bin",
    ".bun/bin",
    ".cargo/bin",
    ".npm-global/bin",
  ] {
    push_unique(&mut dirs, home.join(relative));
  }

  if let Some(prefix) = npm_global_prefix(&home) {
    push_unique(&mut dirs, npm_bin_dir(&prefix));
  }

  dirs
}

fn push_unique(dirs: &mut Vec<PathBuf>, dir: PathBuf) {
  if dir.as_os_str().is_empty() || dirs.contains(&dir) {
    return;
  }
  dirs.push(dir);
}

fn home_dir() -> Option<PathBuf> {
  env::var_os("HOME")
    .filter(|value| !value.is_empty())
    .map(PathBuf::from)
    .or_else(|| {
      env::var_os("USERPROFILE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    })
}

fn npm_global_prefix(home: &Path) -> Option<PathBuf> {
  if let Some(prefix) = env::var_os("NPM_CONFIG_PREFIX").filter(|value| !value.is_empty()) {
    return Some(PathBuf::from(prefix));
  }

  let npmrc = fs::read_to_string(home.join(".npmrc")).ok()?;
  parse_npmrc_prefix(&npmrc, home)
}

fn parse_npmrc_prefix(contents: &str, home: &Path) -> Option<PathBuf> {
  for line in contents.lines() {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
      continue;
    }
    let Some((key, value)) = line.split_once('=') else {
      continue;
    };
    if key.trim() != "prefix" {
      continue;
    }
    let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
    if value.is_empty() {
      continue;
    }
    if value == "~" {
      return Some(home.to_path_buf());
    }
    if let Some(rest) = value.strip_prefix("~/") {
      return Some(home.join(rest));
    }
    let path = PathBuf::from(value);
    if path.is_absolute() {
      return Some(path);
    }
    return Some(home.join(path));
  }
  None
}

fn npm_bin_dir(prefix: &Path) -> PathBuf {
  if cfg!(windows) {
    prefix.to_path_buf()
  } else {
    prefix.join("bin")
  }
}

fn find_executable(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
  for dir in dirs {
    if let Some(path) = find_in_dir(dir, name) {
      return Some(path);
    }
  }
  None
}

fn find_in_dir(dir: &Path, name: &str) -> Option<PathBuf> {
  #[cfg(not(windows))]
  {
    let direct = dir.join(name);
    if is_executable(&direct) {
      return Some(direct);
    }
  }

  #[cfg(windows)]
  for suffix in ["exe", "cmd", "bat", "com"] {
    let candidate = dir.join(format!("{name}.{suffix}"));
    if is_executable(&candidate) {
      return Some(candidate);
    }
  }

  None
}

fn is_executable(path: &Path) -> bool {
  let Ok(metadata) = fs::metadata(path) else {
    return false;
  };
  if !metadata.is_file() {
    return false;
  }

  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;

    metadata.permissions().mode() & 0o111 != 0
  }

  #[cfg(not(unix))]
  {
    const WINDOWS_EXTENSIONS: [&str; 4] = ["exe", "cmd", "bat", "com"];

    path
      .extension()
      .and_then(|extension| extension.to_str())
      .is_some_and(|extension| {
        WINDOWS_EXTENSIONS
          .into_iter()
          .any(|candidate| extension.eq_ignore_ascii_case(candidate))
      })
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::HashMap;

  struct TempDir {
    path: PathBuf,
  }

  impl TempDir {
    fn new(label: &str) -> Self {
      static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
      let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
      let path = std::env::temp_dir().join(format!(
        "plintel-agents-{label}-{}-{id}",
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

  fn write_fake_binary(dir: &Path, name: &str) -> PathBuf {
    #[cfg(windows)]
    let path = dir.join(format!("{name}.cmd"));
    #[cfg(not(windows))]
    let path = dir.join(name);

    fs::write(&path, b"#!/bin/sh\nexit 0\n").expect("write fake binary");
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;

      let mut permissions = fs::metadata(&path).expect("metadata").permissions();
      permissions.set_mode(0o755);
      fs::set_permissions(&path, permissions).expect("set permissions");
    }
    path
  }

  #[derive(Default)]
  struct FakeRunner {
    responses: HashMap<PathBuf, Option<String>>,
  }

  impl FakeRunner {
    fn new() -> Self {
      Self::default()
    }

    fn respond(mut self, binary: &Path, version: Option<&str>) -> Self {
      self
        .responses
        .insert(binary.to_path_buf(), version.map(str::to_owned));
      self
    }
  }

  impl CommandRunner for FakeRunner {
    fn version(&self, binary: &Path) -> Option<String> {
      self.responses.get(binary).cloned().flatten()
    }
  }

  fn detect(env: &DetectEnv, kind: AgentKind) -> Detection {
    detect_all(env)
      .into_iter()
      .find_map(|(candidate, detection)| (candidate == kind).then_some(detection))
      .expect("kind is always returned by detect_all")
  }

  #[test]
  fn all_missing() {
    let dir = TempDir::new("all-missing");
    let env = DetectEnv::new(vec![dir.path().to_path_buf()], Box::new(FakeRunner::new()));
    let results = detect_all(&env);

    assert_eq!(
      results.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
      vec![AgentKind::Codex, AgentKind::OpenCode, AgentKind::ClaudeCode]
    );
    assert!(
      results
        .iter()
        .all(|(_, detection)| *detection == Detection::Missing)
    );
  }

  #[test]
  fn installed_with_version() {
    let dir = TempDir::new("installed-version");
    let opencode = write_fake_binary(dir.path(), "opencode");
    let runner = FakeRunner::new().respond(&opencode, Some("opencode 1.2.3"));
    let env = DetectEnv::new(vec![dir.path().to_path_buf()], Box::new(runner));

    assert_eq!(
      detect(&env, AgentKind::OpenCode),
      Detection::Installed {
        path: opencode,
        version: Some("opencode 1.2.3".to_owned()),
        adapter: AdapterStatus::NotNeeded,
      }
    );
    assert_eq!(detect(&env, AgentKind::Codex), Detection::Missing);
    assert_eq!(detect(&env, AgentKind::ClaudeCode), Detection::Missing);
  }

  #[test]
  fn version_timeout_reports_none() {
    let dir = TempDir::new("version-timeout");
    let codex = write_fake_binary(dir.path(), "codex");
    let runner = FakeRunner::new().respond(&codex, None);
    let env = DetectEnv::new(vec![dir.path().to_path_buf()], Box::new(runner));

    assert_eq!(
      detect(&env, AgentKind::Codex),
      Detection::Installed {
        path: codex,
        version: None,
        adapter: AdapterStatus::Missing,
      }
    );
  }

  #[test]
  fn codex_installed_adapter_missing() {
    let dir = TempDir::new("codex-adapter-missing");
    let codex = write_fake_binary(dir.path(), "codex");
    let runner = FakeRunner::new().respond(&codex, Some("codex-cli 0.42.0"));
    let env = DetectEnv::new(vec![dir.path().to_path_buf()], Box::new(runner));

    assert_eq!(
      detect(&env, AgentKind::Codex),
      Detection::Installed {
        path: codex,
        version: Some("codex-cli 0.42.0".to_owned()),
        adapter: AdapterStatus::Missing,
      }
    );
  }

  #[test]
  fn codex_adapter_installed() {
    let dir = TempDir::new("codex-adapter");
    let codex = write_fake_binary(dir.path(), "codex");
    let adapter = write_fake_binary(dir.path(), "codex-acp");
    let runner = FakeRunner::new().respond(&codex, Some("codex-cli 0.42.0"));
    let env = DetectEnv::new(vec![dir.path().to_path_buf()], Box::new(runner));

    assert_eq!(
      detect(&env, AgentKind::Codex),
      Detection::Installed {
        path: codex,
        version: Some("codex-cli 0.42.0".to_owned()),
        adapter: AdapterStatus::Installed { path: adapter },
      }
    );
  }

  #[test]
  fn claude_code_adapter_installed() {
    let dir = TempDir::new("claude-adapter");
    let claude = write_fake_binary(dir.path(), "claude");
    let adapter = write_fake_binary(dir.path(), "claude-agent-acp");
    let runner = FakeRunner::new().respond(&claude, Some("1.0.0 (Claude Code)"));
    let env = DetectEnv::new(vec![dir.path().to_path_buf()], Box::new(runner));

    assert_eq!(
      detect(&env, AgentKind::ClaudeCode),
      Detection::Installed {
        path: claude,
        version: Some("1.0.0 (Claude Code)".to_owned()),
        adapter: AdapterStatus::Installed { path: adapter },
      }
    );
  }

  #[test]
  fn binary_found_only_in_known_dir_not_path() {
    let temp = TempDir::new("known-dir");
    let path_dir = temp.path().join("usr-bin");
    let known_dir = temp.path().join(".local/bin");
    fs::create_dir_all(&path_dir).expect("create PATH dir");
    fs::create_dir_all(&known_dir).expect("create known dir");
    let opencode = write_fake_binary(&known_dir, "opencode");
    let runner = FakeRunner::new().respond(&opencode, Some("opencode 1.2.3"));
    let env = DetectEnv::new(vec![path_dir, known_dir], Box::new(runner));

    assert_eq!(
      detect(&env, AgentKind::OpenCode),
      Detection::Installed {
        path: opencode,
        version: Some("opencode 1.2.3".to_owned()),
        adapter: AdapterStatus::NotNeeded,
      }
    );
  }

  #[test]
  fn non_executable_files_are_ignored() {
    let dir = TempDir::new("non-executable");
    let path = dir.path().join("codex");
    fs::write(&path, b"not executable").expect("write file");
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;

      let mut permissions = fs::metadata(&path).expect("metadata").permissions();
      permissions.set_mode(0o644);
      fs::set_permissions(&path, permissions).expect("set permissions");
    }
    let env = DetectEnv::new(vec![dir.path().to_path_buf()], Box::new(FakeRunner::new()));

    assert_eq!(detect(&env, AgentKind::Codex), Detection::Missing);
  }

  #[test]
  fn parses_npmrc_prefix_without_shell() {
    let home = Path::new("/home/example");

    assert_eq!(
      parse_npmrc_prefix(
        "registry=https://registry.npmjs.org\nprefix=~/.npm-global\n",
        home
      ),
      Some(PathBuf::from("/home/example/.npm-global"))
    );
    assert_eq!(
      parse_npmrc_prefix("prefix = \"/opt/npm\"\n", home),
      Some(PathBuf::from("/opt/npm"))
    );
    assert_eq!(
      parse_npmrc_prefix("registry=https://example.test\n", home),
      None
    );
  }
}
