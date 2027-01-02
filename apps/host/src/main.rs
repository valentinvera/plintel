use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use plintel_host::{bind, config, server, status};
use tokio::net::TcpListener;

#[derive(Parser)]
#[command(version, about = "Run or pair with a Plintel host")]
struct Cli {
  #[command(subcommand)]
  command: Command,
}

#[derive(Subcommand)]
enum Command {
  /// Start the headless host.
  Serve {
    #[command(flatten)]
    address: Address,
    /// Permit an unspecified address such as 0.0.0.0 or ::.
    #[arg(long)]
    allow_all_interfaces: bool,
    /// Absolute base directory for new projects (defaults to ~/projects).
    #[arg(long, value_name = "PATH")]
    projects_dir: Option<PathBuf>,
    #[arg(long, value_name = "PATH")]
    config_dir: Option<PathBuf>,
  },
  /// Create a client token and print it once.
  Pair {
    #[arg(long, value_name = "NAME")]
    label: Option<String>,
    /// Set a persistent display name for this host.
    #[arg(long, value_name = "NAME")]
    name: Option<String>,
    #[arg(long, value_name = "PATH")]
    config_dir: Option<PathBuf>,
  },
  /// Query a running host's health endpoint.
  Status(Address),
}

#[derive(Args)]
struct Address {
  /// IP address, IP:port (overrides --port), or tailscale.
  #[arg(long, default_value = bind::DEFAULT_BIND, value_name = "ADDR|tailscale")]
  bind: String,
  #[arg(long, default_value_t = bind::DEFAULT_PORT)]
  port: u16,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
  match run(Cli::parse().command).await {
    Ok(()) => ExitCode::SUCCESS,
    Err(err) => {
      eprintln!("plintel-host: {err}");
      ExitCode::FAILURE
    }
  }
}

async fn run(command: Command) -> io::Result<()> {
  match command {
    Command::Serve {
      address,
      allow_all_interfaces,
      projects_dir,
      config_dir,
    } => {
      let address = bind::resolve(&address.bind, address.port, allow_all_interfaces)?;
      let dir = config_dir.map_or_else(plintel_core::config_dir, Ok)?;
      let listener = TcpListener::bind(address)
        .await
        .map_err(|err| io::Error::new(err.kind(), format!("Cannot bind {address}: {err}")))?;
      server::serve(listener, dir, projects_dir, shutdown()).await?;
    }
    Command::Pair {
      label,
      name,
      config_dir,
    } => {
      let dir = config_dir.map_or_else(plintel_core::config_dir, Ok)?;
      let token = config::pair(&dir, label, name.as_deref())?;
      eprintln!("Save this pairing token securely. It is shown only once.");
      println!("{token}");
    }
    Command::Status(address) => {
      let address = bind::resolve(&address.bind, address.port, false)?;
      let health = status::status(address).await.map_err(|err| {
        io::Error::new(err.kind(), format!("Cannot query {address}/health: {err}"))
      })?;
      println!(
        "{} v{} (uptime {}s)",
        health.host_name, health.version, health.uptime_secs
      );
    }
  }
  Ok(())
}

async fn shutdown() {
  #[cfg(unix)]
  let result = {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
      Ok(mut terminate) => tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminate.recv() => Ok(()),
      },
      Err(err) => Err(err),
    }
  };
  #[cfg(not(unix))]
  let result = tokio::signal::ctrl_c().await;

  if let Err(err) = result {
    eprintln!("Cannot listen for shutdown signals: {err}");
  }
}
