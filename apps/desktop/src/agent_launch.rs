//! Resolve detected agents to the programs that speak ACP.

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

  pub fn config(&self, cwd: PathBuf) -> AcpConfig {
    let (args, env) = match self.kind {
      AgentKind::OpenCode => (
        vec!["acp".into()],
        vec![(
          "OPENCODE_CONFIG_CONTENT".into(),
          OPENCODE_CONFIG_CONTENT.into(),
        )],
      ),
      AgentKind::Codex | AgentKind::ClaudeCode => (vec![], vec![]),
    };
    AcpConfig {
      program: self.program.clone(),
      args,
      env,
      cwd,
    }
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
    let config = launch(OpenCode, "bin/opencode").config("/project".into());
    assert_eq!(config.program, PathBuf::from("bin/opencode"));
    assert_eq!(config.cwd, PathBuf::from("/project"));
    assert_eq!(config.args, ["acp"]);
    assert_eq!(config.env, [(
      "OPENCODE_CONFIG_CONTENT".into(),
      r#"{"permissions":[{"action":"edit","resource":"*","effect":"ask"},{"action":"shell","resource":"*","effect":"ask"}]}"#.into(),
    )]);
  }

  #[test]
  fn adapters_launch_without_arguments_or_environment_overrides() {
    for agent in [
      launch(Codex, "codex-acp"),
      launch(ClaudeCode, "claude-agent-acp"),
    ] {
      let config = agent.config("/project".into());
      assert_eq!(config.program, agent.program);
      assert_eq!(config.cwd, PathBuf::from("/project"));
      assert!(config.args.is_empty());
      assert!(config.env.is_empty());
    }
  }
}
