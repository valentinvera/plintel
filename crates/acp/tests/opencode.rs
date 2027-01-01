use std::env;

use futures::{StreamExt, executor::block_on};
use plintel_acp::{AcpClient, AcpConfig, AcpEvent};

#[test]
#[ignore = "requires PLINTEL_OPENCODE pointing to OpenCode with session history support"]
fn opencode_lists_sessions_without_creating_one_on_reset() {
  let Some(program) = env::var_os("PLINTEL_OPENCODE") else {
    eprintln!("Skipping OpenCode smoke test because PLINTEL_OPENCODE is unset");
    return;
  };
  let (client, mut events) = AcpClient::start(AcpConfig {
    program: program.into(),
    args: vec!["acp".into()],
    env: Vec::new(),
    cwd: env::current_dir().unwrap(),
  })
  .unwrap();

  block_on(async {
    assert!(matches!(
      events.next().await,
      Some(AcpEvent::Initialized { .. })
    ));
    println!("Initialized");
    let Some(AcpEvent::SessionsListed(sessions)) = events.next().await else {
      panic!("expected the first page of sessions");
    };

    client.new_session().unwrap();
    assert_eq!(events.next().await, Some(AcpEvent::SessionCleared));
    client.list_sessions().unwrap();
    let Some(AcpEvent::SessionsListed(refreshed)) = events.next().await else {
      panic!("expected a refreshed page of sessions");
    };
    assert!(
      sessions
        .iter()
        .map(|s| &s.id)
        .eq(refreshed.iter().map(|s| &s.id))
    );
    client.shutdown();
    assert_eq!(events.next().await, Some(AcpEvent::Exited));
    println!("Exited");
  });
}
