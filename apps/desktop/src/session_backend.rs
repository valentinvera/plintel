//! A project session exposes the same nonblocking commands and event stream on both transports.

mod events;
#[cfg(unix)]
mod local_host;
mod remote;

use std::path::PathBuf;

use futures::{StreamExt, stream::BoxStream};
use plintel_acp::{AcpClient, AcpEvent, PermissionAnswer, SessionId};
use plintel_agents::AgentKind;
use plintel_core::agent_launch::AgentLaunch;
use plintel_core::protocol::{
  ExitReason, PendingPermission, PermissionOutcome as PermissionResolutionOutcome, SessionState,
};

pub(crate) use events::permission_request;
use remote::{HostEndpoint, RemoteSession};

/// Ordered agent output and host notifications for one desktop session.
#[derive(Debug, Eq, PartialEq)]
pub enum BackendEvent {
  Acp(AcpEvent),
  PermissionResolved {
    request_id: u64,
    outcome: PermissionResolutionOutcome,
    option_id: Option<String>,
  },
  PermissionConflict {
    request_id: u64,
  },
  /// A previous attempt may have been interrupted. The host still needs an answer.
  PermissionStillPending {
    request_id: u64,
  },
  Reconnecting,
  Reconnected,
  ReplayGap {
    pending_permissions: Vec<PendingPermission>,
  },
  RemoteExited(ExitReason),
  ReplayState(SessionState),
  SessionEndedOnHost,
}

pub type EventStream = BoxStream<'static, BackendEvent>;

/// Retained across restarts. Credentials are read afresh on the background thread.
#[derive(Clone)]
pub enum SessionTarget {
  Local(AgentLaunch),
  Remote {
    host_id: String,
    host_name: String,
    preferred_agent: Option<AgentKind>,
  },
}

impl SessionTarget {
  /// Blocks during launch. Only call this from a background thread.
  pub fn start(self, project: PathBuf) -> Result<(SessionBackend, EventStream), String> {
    self.launch(project, true)
  }

  /// Explicit restart always asks the host for a fresh session.
  pub fn restart(self, project: PathBuf) -> Result<(SessionBackend, EventStream), String> {
    self.launch(project, false)
  }

  fn launch(
    self,
    project: PathBuf,
    reattach: bool,
  ) -> Result<(SessionBackend, EventStream), String> {
    match self {
      Self::Local(agent) => {
        #[cfg(unix)]
        if !local_host::direct_acp() {
          match local_host::start(&project, agent.kind(), reattach) {
            Ok((session, events)) => return Ok((SessionBackend::Remote(session), events)),
            Err(reason) => tracing::warn!(reason, "local host unavailable, using direct ACP"),
          }
        }
        let name = agent.kind().display_name();
        let config = agent
          .config(project)
          .map_err(|error| format!("Couldn't start {name}: {error}"))?;
        let (client, events) =
          AcpClient::start(config).map_err(|error| format!("Couldn't start {name}: {error}"))?;
        Ok((
          SessionBackend::Local(client),
          events.map(BackendEvent::Acp).boxed(),
        ))
      }
      Self::Remote {
        host_id,
        preferred_agent,
        ..
      } => {
        let path = project
          .into_os_string()
          .into_string()
          .map_err(|_| "Invalid remote project path.")?;
        let host = HostEndpoint::saved(&host_id)?;
        let (session, events) = RemoteSession::start(host, path, preferred_agent, reattach)?;
        Ok((SessionBackend::Remote(session), events))
      }
    }
  }
}

/// Dropping the sole command sender shuts down a local worker or detaches a remote one.
pub enum SessionBackend {
  Local(AcpClient),
  Remote(RemoteSession),
}

impl SessionBackend {
  pub fn prompt(&self, text: String) -> Result<(), String> {
    match self {
      Self::Local(client) => client.prompt(text).map_err(|error| error.to_string()),
      Self::Remote(session) => session.prompt(text),
    }
  }

  pub fn cancel(&self) -> Result<(), String> {
    match self {
      Self::Local(client) => client.cancel().map_err(|error| error.to_string()),
      Self::Remote(session) => session.cancel(),
    }
  }

  pub fn respond_permission(
    &self,
    request_id: u64,
    answer: PermissionAnswer,
  ) -> Result<(), String> {
    match self {
      Self::Local(client) => client
        .respond_permission(request_id, answer)
        .map_err(|error| error.to_string()),
      Self::Remote(session) => session.respond_permission(request_id, answer),
    }
  }

  pub fn list_sessions(&self) -> Result<(), String> {
    match self {
      Self::Local(client) => client.list_sessions().map_err(|error| error.to_string()),
      Self::Remote(session) => session.list_sessions(),
    }
  }

  pub fn switch_session(&self, target: Option<SessionId>) -> Result<(), String> {
    match self {
      Self::Remote(session) => session.switch_session(target),
      Self::Local(client) => match target {
        Some(id) => client.load_session(id),
        None => client.new_session(),
      }
      .map_err(|error| error.to_string()),
    }
  }
}
