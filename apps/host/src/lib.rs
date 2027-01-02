//! Plintel's headless host and local health client.

mod auth;
pub mod bind;
pub mod config;
pub mod server;
pub mod status;

/// Run the real host in blocking integration tests that have no async runtime.
#[cfg(feature = "test-support")]
pub fn serve_for_test(
  listener: std::net::TcpListener,
  dir: std::path::PathBuf,
  options: server::ServerOptions,
  shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
  listener.set_nonblocking(true)?;
  tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()?
    .block_on(async move {
      server::serve_with_options(
        tokio::net::TcpListener::from_std(listener)?,
        dir.join("config"),
        Some(dir.join("projects")),
        options,
        shutdown,
      )
      .await
    })
}
