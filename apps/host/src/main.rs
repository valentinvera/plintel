use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use plintel_host::{bind, config, server, status};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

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
    /// Stop idle, unsubscribed sessions after this many minutes (0 disables).
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(..=u64::MAX / 60))]
    idle_timeout_minutes: u64,
    /// Maximum number of active agent sessions.
    #[arg(long, default_value_t = 8, value_parser = parse_max_sessions)]
    max_sessions: usize,
    /// Absolute base directory for new projects (defaults to ~/projects).
    #[arg(long, value_name = "PATH")]
    projects_dir: Option<PathBuf>,
    #[arg(long, value_name = "PATH")]
    config_dir: Option<PathBuf>,
    /// Also serve the Tailscale interface in addition to the primary bind.
    #[arg(long)]
    also_tailscale: bool,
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
      idle_timeout_minutes,
      max_sessions,
      projects_dir,
      config_dir,
      also_tailscale,
    } => {
      let bind_label = address.bind.clone();
      let address = bind::resolve(&address.bind, address.port, allow_all_interfaces)?;
      let dir = config_dir.map_or_else(plintel_core::config_dir, Ok)?;
      let listener = TcpListener::bind(address)
        .await
        .map_err(|err| io::Error::new(err.kind(), format!("Cannot bind {address}: {err}")))?;
      let primary_ip = listener
        .local_addr()
        .map_err(|err| io::Error::new(err.kind(), format!("Cannot read bound address: {err}")))?
        .ip();
      let options = server::ServerOptions {
        idle_timeout: Duration::from_secs(idle_timeout_minutes * 60),
        max_sessions,
        ..server::ServerOptions::default()
      };

      // A wildcard or `--bind tailscale` already covers the Tailscale
      // interface, so `--also-tailscale` has nothing extra to add.
      let tailscale =
        also_tailscale && bind_label != "tailscale" && !primary_ip.to_canonical().is_unspecified();
      if tailscale {
        serve_dual(listener, primary_ip, dir, projects_dir, options).await?;
      } else {
        server::serve_with_options(listener, dir, projects_dir, options, shutdown()).await?;
      }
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

fn parse_max_sessions(input: &str) -> Result<usize, String> {
  let max = tokio::sync::Semaphore::MAX_PERMITS;
  input
    .parse::<usize>()
    .ok()
    .filter(|n| (1..=max).contains(n))
    .ok_or_else(|| format!("expected a number from 1 to {max}"))
}

/// Serve the primary listener plus a Tailscale listener, sharing one server.
///
/// The Tailscale listener is bound immediately when the address is already
/// available, otherwise a background task retries until Tailscale is up and
/// attaches the listener to the running server.
async fn serve_dual(
  listener: TcpListener,
  primary_ip: IpAddr,
  dir: PathBuf,
  projects_dir: Option<PathBuf>,
  options: server::ServerOptions,
) -> io::Result<()> {
  let port = listener
    .local_addr()
    .map_err(|err| io::Error::new(err.kind(), format!("Cannot read bound address: {err}")))?
    .port();
  let (extra_tx, extra_rx) = mpsc::channel(1);
  let mut listeners = vec![listener];
  match bind_tailscale_listener(port, primary_ip).await {
    Some(tailscale) => {
      listeners.push(tailscale);
      drop(extra_tx); // Already bound; no late listener is expected.
    }
    None => {
      eprintln!("plintel-host: Tailscale is not ready yet; retrying in the background");
      tokio::spawn(retry_tailscale_bind(port, primary_ip, extra_tx));
    }
  }
  server::serve_with_extra_listeners(listeners, extra_rx, dir, projects_dir, options, shutdown())
    .await
}

/// Bind a Tailscale listener on `port` when Tailscale reports a distinct IPv4
/// address, resolved off the current-thread runtime.
async fn bind_tailscale_listener(port: u16, primary_ip: IpAddr) -> Option<TcpListener> {
  let ts_ip = tokio::task::spawn_blocking(bind::tailscale_ip)
    .await
    .ok()?
    .ok()?;
  let address = SocketAddr::new(ts_ip.into(), port);
  if address.ip() == primary_ip.to_canonical() {
    return None;
  }
  match TcpListener::bind(address).await {
    Ok(listener) => {
      if let Ok(bound) = listener.local_addr() {
        eprintln!("plintel-host: also serving Tailscale at {bound}");
      }
      Some(listener)
    }
    Err(err) => {
      eprintln!("plintel-host: cannot bind Tailscale at {address}: {err}");
      None
    }
  }
}

/// Keep trying to bind Tailscale until it is available, then attach the
/// listener. The channel closes once the server shuts down, ending the retry.
async fn retry_tailscale_bind(port: u16, primary_ip: IpAddr, extra_tx: mpsc::Sender<TcpListener>) {
  loop {
    tokio::time::sleep(Duration::from_secs(5)).await;
    let Some(listener) = bind_tailscale_listener(port, primary_ip).await else {
      continue;
    };
    if extra_tx.send(listener).await.is_err() {
      break; // The server is shutting down.
    }
    break;
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn serve_limits() {
    assert!(matches!(
      Cli::try_parse_from(["host", "serve"]).unwrap().command,
      Command::Serve {
        idle_timeout_minutes: 30,
        max_sessions: 8,
        ..
      }
    ));
    assert!(matches!(
      Cli::try_parse_from([
        "host",
        "serve",
        "--idle-timeout-minutes",
        "0",
        "--max-sessions",
        "1"
      ])
      .unwrap()
      .command,
      Command::Serve {
        idle_timeout_minutes: 0,
        max_sessions: 1,
        ..
      }
    ));
    let max = tokio::sync::Semaphore::MAX_PERMITS;
    assert!(Cli::try_parse_from(["host", "serve", "--max-sessions", &max.to_string()]).is_ok());
    for (flag, value) in [
      ("--max-sessions", "0"),
      ("--max-sessions", &(max + 1).to_string()),
      ("--idle-timeout-minutes", "-1"),
      ("--idle-timeout-minutes", &u64::MAX.to_string()),
    ] {
      assert!(Cli::try_parse_from(["host", "serve", flag, value]).is_err());
    }
  }

  #[test]
  fn serve_also_tailscale_flag() {
    assert!(matches!(
      Cli::try_parse_from(["host", "serve"]).unwrap().command,
      Command::Serve {
        also_tailscale: false,
        ..
      }
    ));
    assert!(matches!(
      Cli::try_parse_from(["host", "serve", "--also-tailscale"])
        .unwrap()
        .command,
      Command::Serve {
        also_tailscale: true,
        ..
      }
    ));
    // The flag composes with existing options.
    assert!(matches!(
      Cli::try_parse_from([
        "host",
        "serve",
        "--also-tailscale",
        "--port",
        "7420",
        "--max-sessions",
        "4"
      ])
      .unwrap()
      .command,
      Command::Serve {
        also_tailscale: true,
        max_sessions: 4,
        ..
      }
    ));
  }
}
