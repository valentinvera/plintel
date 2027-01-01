use std::env;

use futures::{StreamExt, executor::block_on};
use plintel_acp::{AcpClient, AcpConfig, AcpEvent};

#[test]
#[ignore = "requires PLINTEL_OPENCODE pointing to a local OpenCode executable"]
fn opencode_opens_a_session() {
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
    assert!(matches!(
      events.next().await,
      Some(AcpEvent::SessionStarted { .. })
    ));
    println!("SessionStarted");
    client.shutdown();
    assert_eq!(events.next().await, Some(AcpEvent::Exited));
    println!("Exited");
  });
}
