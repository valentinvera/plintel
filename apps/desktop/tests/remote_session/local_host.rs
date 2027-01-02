//! The real server runs in the parent. Subprocesses isolate desktop environment
//! overrides and provide the pairing CLI using the same host configuration API.

use std::env;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use futures::{StreamExt, executor::block_on};
use plintel_acp::AcpEvent;
use plintel_agents::{AdapterStatus, AgentKind, Detection};
use plintel_app::session_backend::{SessionBackend, SessionTarget};
use plintel_core::agent_launch::launchable_agents;
use plintel_core::protocol::AgentKind as WireKind;
use plintel_host::config;
use serde_json::Value;

use super::{Host, configure, host_address, next, sessions};

pub(super) fn pair() {
  let dir = plintel_core::config_dir().unwrap();
  let args: Vec<_> = env::args_os().skip(2).collect();
  assert_eq!(&args[..3], ["--label", "desktop", "--config-dir"]);
  assert_eq!(args[3], dir);
  let pairing_dir = env::var_os("TEST_PAIR_DIR")
    .map(PathBuf::from)
    .unwrap_or(dir);
  let token = config::pair(&pairing_dir, Some("desktop".into()), None).unwrap();
  // The desktop captures this pipe, just like the host CLI.
  println!("{token}");
}

pub(super) fn open() {
  let project = PathBuf::from(env::args_os().nth(2).unwrap());
  let hosted = env::args().nth(3).as_deref() == Some("hosted");
  let agent = launchable_agents(&[(
    AgentKind::OpenCode,
    Detection::Installed {
      path: env::current_exe().unwrap(),
      version: None,
      adapter: AdapterStatus::NotNeeded,
    },
  )])
  .remove(0);
  let (backend, mut stream) = SessionTarget::Local(agent).start(project).unwrap();
  assert_eq!(matches!(backend, SessionBackend::Remote(_)), hosted);
  assert!(matches!(next(&mut stream), AcpEvent::Initialized { .. }));
  drop(backend);
  if hosted {
    assert!(block_on(stream.next()).is_none());
  }
}

pub(super) fn lifecycle() {
  let host = Host::start(|options| {
    configure(options);
    // The selected OpenCode agent must win even when another is listed first.
    let scan = Arc::clone(&options.scanner);
    options.scanner = Arc::new(move || {
      let mut agents = scan();
      let mut other = agents[0].clone();
      other.kind = WireKind::Codex;
      other.name = "Codex".into();
      agents.insert(0, other);
      agents
    });
  });
  let observer = host.connect();
  let root = host.dir.path();
  let dir = root.join("config");
  let home = root.join("desktop");
  fs::create_dir(&home).unwrap();
  symlink(&dir, home.join("plintel")).unwrap();
  let alias = root.join("alias");
  symlink(root.join("projects"), &alias).unwrap();

  // Control both the executable's sibling directory and PATH.
  let exe = home.join("test-desktop");
  let driver = env::current_exe().unwrap();
  fs::hard_link(&driver, &exe)
    .or_else(|_| fs::copy(&driver, &exe).map(|_| ()))
    .unwrap();
  let other = root.join("other");
  let other_dir = other.join("plintel");
  let launch = |mode: &str, direct: &str| {
    let status = Command::new(&exe)
      .args(["--local", alias.to_str().unwrap(), mode])
      .env("HOME", &home)
      .env(
        "XDG_CONFIG_HOME",
        if mode == "mismatch" { &other } else { &home },
      )
      .env(
        "TEST_PAIR_DIR",
        if mode == "rejected" { &other_dir } else { &dir },
      )
      .env("PATH", &home)
      .env_remove("APPDIR")
      .env_remove("APPIMAGE")
      .env("PLINTEL_DIRECT_ACP", direct)
      .env("PLINTEL_HOST_PORT", host_address(&host).port().to_string())
      .status()
      .unwrap();
    assert!(status.success());
  };
  let pairings = |dir: &std::path::Path| {
    let json: Value = serde_json::from_slice(&fs::read(dir.join("host.json")).unwrap()).unwrap();
    json["tokens"].as_array().unwrap().len()
  };
  let token = dir.join("local-host-token");
  launch("direct", "0"); // No binary.
  symlink(&exe, home.join("plintel-host")).unwrap();
  launch("direct", "1");
  let stale = config::pair(&other_dir, None, None).unwrap();
  launch("mismatch", "0");
  assert!(!other_dir.join("local-host-token").exists());
  assert!(sessions(&observer).is_empty());
  assert!(!token.exists());

  launch("hosted", "0");
  assert_eq!(pairings(&dir), 2); // Observer plus desktop.
  assert_eq!(
    token.metadata().unwrap().permissions().mode() & 0o777,
    0o600
  );
  let first = fs::read(&token).unwrap();
  launch("hosted", "0");
  assert!(fs::read(&token).unwrap() == first);
  assert_eq!(pairings(&dir), 2);

  // Syntactically valid but rejected during the real WebSocket upgrade.
  fs::write(&token, &stale).unwrap();
  launch("hosted", "0");
  assert_eq!(pairings(&dir), 3);
  assert!(fs::read(&token).unwrap() != first);
  // A second unauthorized response must fall back without pairing in a loop.
  fs::write(&token, stale).unwrap();
  launch("rejected", "0");
  assert_eq!(pairings(&other_dir), 2);
  assert!(!dir.join("hosts.json").exists());
  assert_eq!(
    sessions(&observer).len(),
    1,
    "should reattach via canonical path"
  );
}
