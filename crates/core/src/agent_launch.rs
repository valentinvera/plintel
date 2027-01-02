//! Resolve detected agents to the programs that speak ACP.

mod node;

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

use plintel_acp::AcpConfig;
use plintel_agents::{AdapterStatus, AgentKind, Detection};

const OPENCODE_CONFIG_CONTENT: &str = r#"{"permissions":[{"action":"edit","resource":"*","effect":"ask"},{"action":"shell","resource":"*","effect":"ask"}]}"#;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentLaunch {
  kind: AgentKind,
  program: PathBuf,
}

impl AgentLaunch {
  pub fn kind(&self) -> AgentKind {
    self.kind
  }

  /// Resolve the adapter and probe Node off the UI thread before starting ACP.
  pub fn config(&self, cwd: PathBuf) -> Result<AcpConfig, &'static str> {
    self.config_with_node(cwd, node::find_node)
  }

  fn config_with_node(
    &self,
    cwd: PathBuf,
    find_node: impl FnOnce() -> Option<PathBuf>,
  ) -> Result<AcpConfig, &'static str> {
    let mut config = AcpConfig {
      program: self.program.clone(),
      args: vec![],
      env: vec![],
      cwd,
    };
    if self.kind == AgentKind::OpenCode {
      config.args.push("acp".into());
      config.env.push((
        "OPENCODE_CONFIG_CONTENT".into(),
        OPENCODE_CONFIG_CONTENT.into(),
      ));
      return Ok(config);
    }

    let script = self
      .program
      .canonicalize()
      .map_err(|_| "Couldn't resolve the adapter.")?;
    let mut header = [0; 2];
    let bytes = File::open(&script)
      .and_then(|mut file| file.read(&mut header))
      .map_err(|_| "Couldn't read the adapter.")?;
    if &header[..bytes] == b"#!" {
      let node = find_node().ok_or("Node.js 22 or newer was not found.")?;
      let path = node::child_path(&node).ok_or("Couldn't prepare the adapter PATH.")?;
      config.program = node;
      config.args.push(
        script
          .into_os_string()
          .into_string()
          .map_err(|_| "Invalid adapter path.")?,
      );
      config.env.push(("PATH".into(), path));
    }
    Ok(config)
  }
}

pub fn launchable_agents(scan: &[(AgentKind, Detection)]) -> Vec<AgentLaunch> {
  AgentKind::ALL
    .into_iter()
    .filter_map(|kind| {
      let (_, detection) = scan.iter().find(|(agent, _)| *agent == kind)?;
      let Detection::Installed { path, adapter, .. } = detection else {
        return None;
      };
      let program = match (kind, adapter) {
        (AgentKind::OpenCode, AdapterStatus::NotNeeded | AdapterStatus::Installed { .. }) => path,
        (AgentKind::Codex | AgentKind::ClaudeCode, AdapterStatus::Installed { path }) => path,
        _ => return None,
      };
      Some(AgentLaunch {
        kind,
        program: program.clone(),
      })
    })
    .collect()
}

/// Honor a still-available pick, defaulting to OpenCode and then the first ready agent.
pub fn choose_agent(agents: &[AgentLaunch], picked: Option<AgentKind>) -> Option<&AgentLaunch> {
  let find = |kind| agents.iter().find(|agent| agent.kind == kind);
  picked
    .and_then(find)
    .or_else(|| find(AgentKind::OpenCode))
    .or_else(|| agents.first())
}

pub fn agent_name(kind: Option<AgentKind>) -> &'static str {
  kind.map_or("No agent", AgentKind::display_name)
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use plintel_agents::AgentKind::{ClaudeCode, Codex, OpenCode};
  use plintel_agents::{AdapterStatus, AgentKind, Detection};

  use super::{AgentLaunch, choose_agent, launchable_agents};

  fn installed(path: &str, adapter: AdapterStatus) -> Detection {
    Detection::Installed {
      path: path.into(),
      version: None,
      adapter,
    }
  }

  fn launch(kind: AgentKind, program: &str) -> AgentLaunch {
    AgentLaunch {
      kind,
      program: program.into(),
    }
  }

  #[test]
  fn ready_agents_use_their_acp_programs_in_all_order() {
    let adapter = |path: &str| AdapterStatus::Installed { path: path.into() };
    let scan = [
      (
        ClaudeCode,
        installed("claude", adapter("bin/claude-agent-acp")),
      ),
      (
        OpenCode,
        installed("bin/opencode", AdapterStatus::NotNeeded),
      ),
      (Codex, installed("codex", adapter("bin/codex-acp"))),
    ];
    assert_eq!(
      launchable_agents(&scan),
      [
        launch(Codex, "bin/codex-acp"),
        launch(OpenCode, "bin/opencode"),
        launch(ClaudeCode, "bin/claude-agent-acp"),
      ]
    );
  }

  #[test]
  fn missing_agents_and_agents_without_required_adapters_are_excluded() {
    for adapter in [AdapterStatus::Missing, AdapterStatus::NotNeeded] {
      let scan = [
        (Codex, installed("codex", adapter)),
        (OpenCode, installed("opencode", AdapterStatus::NotNeeded)),
        (ClaudeCode, Detection::Missing),
      ];
      assert_eq!(launchable_agents(&scan), [launch(OpenCode, "opencode")]);
    }
  }

  #[test]
  fn default_prefers_opencode_then_codex_then_claude_code() {
    let agents = [
      launch(Codex, "codex-acp"),
      launch(OpenCode, "opencode"),
      launch(ClaudeCode, "claude-agent-acp"),
    ];
    assert_eq!(choose_agent(&agents, None), Some(&agents[1]));

    let [codex, _, claude] = agents;
    let fallback = [codex, claude];
    assert_eq!(choose_agent(&fallback, None), Some(&fallback[0]));
    assert_eq!(choose_agent(&fallback[1..], None), Some(&fallback[1]));
    assert_eq!(choose_agent(&[], None), None);
  }

  #[test]
  fn scan_keeps_a_launchable_pick_and_replaces_an_unavailable_one() {
    let agents = [launch(Codex, "codex-acp"), launch(OpenCode, "opencode")];
    assert_eq!(choose_agent(&agents, Some(Codex)), Some(&agents[0]));
    assert_eq!(choose_agent(&agents, Some(ClaudeCode)), Some(&agents[1]));
  }

  #[test]
  fn opencode_keeps_the_acp_argument_and_permission_config() {
    let config = launch(OpenCode, "bin/opencode")
      .config("/project".into())
      .unwrap();
    assert_eq!(config.program, PathBuf::from("bin/opencode"));
    assert_eq!(config.cwd, PathBuf::from("/project"));
    assert_eq!(config.args, ["acp"]);
    assert_eq!(config.env, [(
      "OPENCODE_CONFIG_CONTENT".into(),
      r#"{"permissions":[{"action":"edit","resource":"*","effect":"ask"},{"action":"shell","resource":"*","effect":"ask"}]}"#.into(),
    )]);
  }

  #[test]
  fn native_adapters_launch_unchanged_without_node() {
    for kind in [Codex, ClaudeCode] {
      let agent = AgentLaunch {
        kind,
        program: std::env::current_exe().unwrap(),
      };
      let config = agent
        .config_with_node("/project".into(), || panic!("unexpected Node probe"))
        .unwrap();
      assert_eq!(config.program, agent.program);
      assert_eq!(config.cwd, PathBuf::from("/project"));
      assert!(config.args.is_empty());
      assert!(config.env.is_empty());
    }
  }

  #[cfg(unix)]
  mod unix {
    use std::env;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{AgentLaunch, ClaudeCode, Codex};
    use crate::agent_launch::node;

    struct TempDir(PathBuf);

    impl TempDir {
      fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("plintel-node-{}-{id}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
      }
    }

    impl Drop for TempDir {
      fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
      }
    }

    fn fake_node(dir: &Path, version: &str) -> PathBuf {
      fs::create_dir_all(dir).unwrap();
      let path = dir.join("node");
      fs::write(
        &path,
        format!("#!/bin/sh\n[ \"$1\" = --version ] || exit 1\necho {version}\n"),
      )
      .unwrap();
      fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
      path
    }

    #[test]
    fn path_wins_then_fnm_default_when_path_node_is_old() {
      let home = TempDir::new();
      let bin = home.0.join("bin");
      let dirs = node::search_dirs(|key| match key {
        "PATH" => Some(bin.clone().into_os_string()),
        "HOME" => Some(home.0.clone().into_os_string()),
        _ => None,
      });
      let fnm = fake_node(
        &home.0.join(".local/share/fnm/aliases/default/bin"),
        "v22.0.0",
      );
      fake_node(&home.0.join(".volta/bin"), "v24.0.0");
      let path = fake_node(&bin, "v23.1.0");
      assert_eq!(node::find_in(&dirs), Some(path));
      fake_node(&bin, "v21.9.0");
      assert_eq!(node::find_in(&dirs), Some(fnm));
    }

    #[test]
    fn skips_old_or_missing_nodes_without_guessing_versions() {
      let home = TempDir::new();
      let fnm = home.0.join("fnm");
      let nvm = home.0.join("nvm");
      let mut dirs = node::search_dirs(|key| match key {
        "FNM_DIR" => Some(fnm.clone().into_os_string()),
        "NVM_DIR" => Some(nvm.clone().into_os_string()),
        _ => None,
      });
      // Exclude the host's system directories from the no-Node case.
      dirs.retain(|dir| dir.starts_with(&home.0));
      fake_node(&fnm.join("aliases/default/bin"), "v18.20.0");
      fake_node(&nvm.join("versions/node/v24/bin"), "v24.0.0");
      assert_eq!(node::find_in(&dirs), None);
      let current = fake_node(&nvm.join("current/bin"), "v22.1.0");
      assert_eq!(node::find_in(&dirs), Some(current));
    }

    #[test]
    fn symlinked_adapters_require_node_and_use_real_script_with_prefixed_path() {
      let dir = TempDir::new();
      let script = dir.0.join("index.js");
      fs::write(&script, "#!/usr/bin/env node\n").unwrap();
      let program = dir.0.join("adapter");
      symlink("index.js", &program).unwrap();
      let node = fake_node(&dir.0.join("node bin"), "v22.0.0");
      for kind in [Codex, ClaudeCode] {
        let agent = AgentLaunch {
          kind,
          program: program.clone(),
        };
        assert!(matches!(
          agent.config_with_node(dir.0.clone(), || None),
          Err("Node.js 22 or newer was not found.")
        ));
        let config = agent
          .config_with_node(dir.0.clone(), || Some(node.clone()))
          .unwrap();
        assert_eq!(config.program, node);
        assert_eq!(
          config.args,
          [script.canonicalize().unwrap().to_str().unwrap()]
        );
        assert_eq!(config.env.len(), 1);
        assert_eq!(config.env[0].0, "PATH");
        let mut dirs = env::split_paths(&config.env[0].1);
        assert_eq!(dirs.next().as_deref(), node.parent());
        assert!(dirs.eq(env::var_os("PATH").iter().flat_map(env::split_paths)));
      }
    }
  }
}
