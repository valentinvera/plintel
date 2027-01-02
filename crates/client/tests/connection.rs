mod common;

use std::sync::{Arc, Barrier, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use common::{Host, TIMEOUT};
use plintel_client::{Client, ClientError, PairingToken};
use plintel_core::protocol::{ErrorCode, PROTOCOL_VERSION, RequestPayload, ResponsePayload};

#[test]
fn connects_and_reads_host_projects_and_agents_after_idle() {
  let host = Host::start(|_| {});
  let client =
    Client::connect_named(host.address.clone(), host.token.clone(), TIMEOUT, "test").unwrap();
  let ResponsePayload::Welcome {
    protocol_version: PROTOCOL_VERSION,
    host_id,
    host_name,
    ..
  } = client.welcome()
  else {
    panic!("expected v1 welcome");
  };
  assert_eq!(host_name, "Test host");
  let events = client.events().unwrap();
  assert!(client.events().is_none());
  assert!(matches!(
    events.recv_timeout(Duration::from_millis(100)),
    Err(ClientError::Timeout)
  ));
  let ResponsePayload::HostInfo {
    host_id: id,
    projects_dir,
    ..
  } = client.request(RequestPayload::HostInfo).unwrap()
  else {
    panic!("expected host info");
  };
  assert_eq!(&id, host_id);
  assert_eq!(
    projects_dir,
    host.dir.path().join("projects").display().to_string()
  );
  assert_eq!(
    client.request(RequestPayload::ProjectsList),
    Ok(ResponsePayload::ProjectsList {
      projects_dir,
      projects: vec![],
    })
  );
  assert_eq!(
    client.request(RequestPayload::AgentsList),
    Ok(ResponsePayload::AgentsList { agents: vec![] })
  );
  drop(client);
  assert!(matches!(
    events.recv_timeout(TIMEOUT),
    Err(ClientError::Disconnected)
  ));
}

#[test]
fn rejects_wrong_or_missing_token() {
  let host = Host::start(|_| {});
  let wrong = format!("plt_{}", "A".repeat(43)).parse().unwrap();
  assert!(matches!(
    Client::connect(host.address.clone(), wrong, TIMEOUT),
    Err(ClientError::Unauthorized)
  ));
  assert!(matches!(
    "".parse::<PairingToken>(),
    Err(ClientError::Unauthorized)
  ));
}

#[test]
fn reports_host_and_local_size_errors_without_losing_connection() {
  let host = Host::start(|_| {});
  let client = host.connect();
  assert_eq!(
    client.request(RequestPayload::ProjectsCreate {
      name: "../invalid".into()
    }),
    Err(ClientError::Host {
      code: ErrorCode::InvalidName,
      message: "Invalid project name".into()
    })
  );
  assert!(matches!(
    client.subscribe("missing", None),
    Err(ClientError::Host {
      code: ErrorCode::NotFound,
      ..
    })
  ));
  assert_eq!(
    client.request(RequestPayload::ProjectsCreate {
      name: "x".repeat(256 * 1024)
    }),
    Err(ClientError::RequestTooLarge)
  );
  assert_eq!(
    client.request(RequestPayload::Ping),
    Ok(ResponsePayload::Pong)
  );
}

#[test]
fn concurrent_requests_receive_their_own_responses() {
  let host = Host::start(|_| {});
  let client = host.connect();
  let start = Barrier::new(2);
  thread::scope(|scope| {
    let ping = scope.spawn(|| {
      start.wait();
      client.request(RequestPayload::Ping)
    });
    let info = scope.spawn(|| {
      start.wait();
      client.request(RequestPayload::HostInfo)
    });
    assert_eq!(ping.join().unwrap(), Ok(ResponsePayload::Pong));
    assert!(matches!(
      info.join().unwrap(),
      Ok(ResponsePayload::HostInfo { .. })
    ));
  });
}

// A real agents_list request stays in flight until the test releases the scanner.
fn blocked_host() -> (Host, mpsc::Receiver<()>, mpsc::Sender<()>) {
  let (entered, started) = mpsc::channel();
  let (release, wait) = mpsc::channel();
  let wait = Mutex::new(wait);
  let host = Host::start(|options| {
    options.scanner = Arc::new(move || {
      let _ = entered.send(());
      let _ = wait.lock().unwrap().recv_timeout(TIMEOUT);
      Vec::new()
    });
  });
  (host, started, release)
}

fn check_disconnect(shutdown_host: bool) {
  let (mut host, started, release) = blocked_host();
  let client = host.connect();
  let events = client.events().unwrap();
  thread::scope(|scope| {
    let pending = scope.spawn(|| client.request(RequestPayload::AgentsList));
    started.recv_timeout(TIMEOUT).unwrap();
    if shutdown_host {
      host.shutdown();
    } else {
      client.close();
    }
    assert!(matches!(
      events.recv_timeout(TIMEOUT),
      Err(ClientError::Disconnected)
    ));
    assert_eq!(pending.join().unwrap(), Err(ClientError::Disconnected));
    assert_eq!(
      client.request(RequestPayload::Ping),
      Err(ClientError::Disconnected)
    );
    client.close();
    drop(release);
  });
}

#[test]
fn host_shutdown_interrupts_waiters() {
  check_disconnect(true);
}

#[test]
fn client_close_interrupts_waiters() {
  check_disconnect(false);
}

#[test]
fn late_response_does_not_satisfy_next_request() {
  let (host, started, release) = blocked_host();
  let client = Client::connect(
    host.address.clone(),
    host.token.clone(),
    Duration::from_secs(1),
  )
  .unwrap();
  assert_eq!(
    client.request(RequestPayload::AgentsList),
    Err(ClientError::Timeout)
  );
  started.recv_timeout(TIMEOUT).unwrap();
  drop(release);
  assert_eq!(
    client.request(RequestPayload::Ping),
    Ok(ResponsePayload::Pong)
  );
}
