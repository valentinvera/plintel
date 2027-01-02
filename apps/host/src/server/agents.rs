//! Convert blocking detection and login probes to the public agent summary.

use std::path::Path;

use plintel_agents::{
  AdapterStatus, AgentKind, DetectEnv, Detection, LoginStatus, detect_all, login_status,
};
use plintel_core::agent_launch::launchable_agents;
use plintel_core::protocol::{AgentAdapter, AgentInfo, AgentKind as WireKind, AgentLogin};

pub(super) fn scan() -> Vec<AgentInfo> {
  summarize(detect_all(&DetectEnv::from_system()), login_status)
}

// The detector returns the first line of stdout. Only expose a numeric version.
fn version_number(line: &str) -> Option<String> {
  line.split_whitespace().find_map(|word| {
    let version = word.strip_prefix('v').unwrap_or(word);
    let mut parts = version.split('.');
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    (parts.next().is_some_and(numeric) && parts.next().is_some_and(numeric) && parts.all(numeric))
      .then(|| version.to_owned())
  })
}

fn summarize(
  scan: Vec<(AgentKind, Detection)>,
  login: impl Fn(AgentKind, &Path) -> LoginStatus,
) -> Vec<AgentInfo> {
  let launchable = launchable_agents(&scan);
  // detect_all returns exactly one entry per kind in AgentKind::ALL order.
  scan
    .into_iter()
    .map(|(kind, detection)| {
      let mut info = AgentInfo {
        kind: match kind {
          AgentKind::Codex => WireKind::Codex,
          AgentKind::OpenCode => WireKind::OpenCode,
          AgentKind::ClaudeCode => WireKind::ClaudeCode,
        },
        name: kind.display_name().into(),
        installed: false,
        version: None,
        adapter: if kind.adapter().is_some() {
          AgentAdapter::Missing
        } else {
          AgentAdapter::NotNeeded
        },
        login: AgentLogin::Unknown,
        launchable: launchable.iter().any(|agent| agent.kind() == kind),
      };
      if let Detection::Installed {
        path,
        version,
        adapter,
      } = detection
      {
        info.installed = true;
        info.version = version.as_deref().and_then(version_number);
        info.adapter = match adapter {
          AdapterStatus::NotNeeded => AgentAdapter::NotNeeded,
          AdapterStatus::Missing => AgentAdapter::Missing,
          AdapterStatus::Installed { .. } => AgentAdapter::Installed,
        };
        info.login = match login(kind, &path) {
          LoginStatus::SignedIn => AgentLogin::SignedIn,
          LoginStatus::SignedOut => AgentLogin::SignedOut,
          LoginStatus::Unknown => AgentLogin::Unknown,
        };
      }
      info
    })
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn maps_only_versions_and_login_verdicts_for_installed_agents() {
    let scan = vec![
      (
        AgentKind::Codex,
        Detection::Installed {
          path: "codex".into(),
          version: Some("codex-cli 0.42.0".into()),
          adapter: AdapterStatus::Missing,
        },
      ),
      (AgentKind::OpenCode, Detection::Missing),
      (
        AgentKind::ClaudeCode,
        Detection::Installed {
          path: "claude".into(),
          version: Some("diagnostic".into()),
          adapter: AdapterStatus::Installed {
            path: "adapter".into(),
          },
        },
      ),
    ];
    let agents = summarize(scan, |kind, cli| {
      assert_eq!(cli, Path::new(kind.binary_name()));
      match kind {
        AgentKind::Codex => LoginStatus::SignedOut,
        AgentKind::OpenCode => panic!("missing CLI"),
        AgentKind::ClaudeCode => LoginStatus::SignedIn,
      }
    });
    assert_eq!(agents[0].version.as_deref(), Some("0.42.0"));
    assert_eq!(agents[0].login, AgentLogin::SignedOut);
    assert!(!agents[0].launchable);
    assert!(!agents[1].installed);
    assert_eq!(agents[1].login, AgentLogin::Unknown);
    assert_eq!(agents[1].adapter, AgentAdapter::NotNeeded);
    assert_eq!(agents[2].version, None);
    assert_eq!(agents[2].login, AgentLogin::SignedIn);
    assert!(agents[2].launchable);
  }
}
