use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use futures::channel::oneshot;
use plintel_client::{Client, HostAddress, PairingToken};
use plintel_host::{config, serve_for_test, server::ServerOptions};
use tempfile::TempDir;

pub const TIMEOUT: Duration = Duration::from_secs(10);

pub struct Host {
  pub dir: TempDir,
  pub address: HostAddress,
  pub token: PairingToken,
  shutdown: Option<oneshot::Sender<()>>,
  task: Option<thread::JoinHandle<std::io::Result<()>>>,
}

impl Host {
  pub fn start(configure: impl FnOnce(&mut ServerOptions)) -> Self {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_owned();
    let token = config::pair(&root.join("config"), None, Some("Test host"))
      .unwrap()
      .parse()
      .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string().parse().unwrap();
    let mut options = ServerOptions {
      scanner: Arc::new(Vec::new),
      ..ServerOptions::default()
    };
    configure(&mut options);
    let (shutdown, signal) = oneshot::channel();
    let task = thread::spawn(move || {
      serve_for_test(listener, root, options, async move {
        let _ = signal.await;
      })
    });
    Self {
      dir,
      token,
      address,
      shutdown: Some(shutdown),
      task: Some(task),
    }
  }

  pub fn connect(&self) -> Client {
    Client::connect(self.address.clone(), self.token.clone(), TIMEOUT).unwrap()
  }

  pub fn shutdown(&mut self) {
    self.shutdown.take();
  }
}

impl Drop for Host {
  fn drop(&mut self) {
    self.shutdown();
    if let Some(task) = self.task.take() {
      task.join().unwrap().unwrap();
    }
  }
}
