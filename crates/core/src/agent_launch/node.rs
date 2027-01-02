use std::env;
use std::path::{Path, PathBuf};
use std::time::Duration;

use plintel_agents::probe_version;

pub(super) fn find_node() -> Option<PathBuf> {
  let dirs = search_dirs(|key| env::var_os(key));
  find_in(&dirs)
}

pub(super) fn search_dirs(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Vec<PathBuf> {
  let mut dirs = get("PATH")
    .map(|path| env::split_paths(&path).collect::<Vec<_>>())
    .unwrap_or_default();
  let env_dir = |key: &str| {
    get(key)
      .filter(|value| !value.is_empty())
      .map(PathBuf::from)
  };

  #[cfg(windows)]
  if let Some(root) = env_dir("ProgramFiles") {
    dirs.push(root.join("nodejs"));
  }
  #[cfg(not(windows))]
  {
    let home = env_dir("HOME");
    let fnm =
      env_dir("FNM_DIR").or_else(|| home.as_ref().map(|home| home.join(".local/share/fnm")));
    if let Some(root) = fnm {
      dirs.push(root.join("aliases/default/bin"));
    }
    if let Some(root) = env_dir("NVM_DIR") {
      dirs.push(root.join("current/bin"));
    }
    if let Some(home) = home {
      dirs.push(home.join(".volta/bin"));
      dirs.push(home.join(".local/share/mise/shims"));
    }
    dirs.extend([PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")]);
  }
  dirs
}

pub(super) fn find_in(dirs: &[PathBuf]) -> Option<PathBuf> {
  let executable = if cfg!(windows) { "node.exe" } else { "node" };
  let mut seen = std::collections::HashSet::new();
  dirs
    .iter()
    .filter(|dir| !dir.as_os_str().is_empty() && seen.insert(*dir))
    .filter_map(|dir| std::path::absolute(dir.join(executable)).ok())
    .find(|node| node.is_file() && supported(node))
}

fn supported(node: &Path) -> bool {
  let Some(version) = probe_version(node, Duration::from_secs(2)) else {
    return false;
  };
  let version = version.strip_prefix('v').unwrap_or(&version);
  version
    .split('.')
    .next()
    .and_then(|major| major.parse::<u32>().ok())
    .is_some_and(|major| major >= 22)
}

pub(super) fn child_path(node: &Path) -> Option<String> {
  let inherited = env::var_os("PATH");
  let dirs =
    std::iter::once(node.parent()?.to_owned()).chain(inherited.iter().flat_map(env::split_paths));
  env::join_paths(dirs).ok()?.into_string().ok()
}
