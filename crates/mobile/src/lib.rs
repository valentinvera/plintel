uniffi::setup_scaffolding!();

mod error;
mod notifications;
mod stream;
mod transcript;
mod types;
mod watcher;

pub use error::MobileError;
pub use notifications::*;
pub use types::*;
pub use watcher::HostWatcher;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use plintel_client::{Client, HostAddress, PairingToken};
use plintel_core::protocol::{RequestPayload, ResponsePayload, SessionInfo};

use stream::Worker;

/// Lock a mutex, treating poisoning as a recoverable state.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A validated host endpoint plus the per-request timeout.
///
/// `PairingToken` redacts itself in `Debug`, so this type is safe to log.
#[derive(Debug)]
pub(crate) struct Endpoint {
  address: HostAddress,
  token: PairingToken,
  timeout: Duration,
}

impl Endpoint {
  fn parse(address: String, token: String, timeout_ms: u64) -> Result<Self, MobileError> {
    Ok(Self {
      address: address.parse()?,
      token: token.parse()?,
      timeout: Duration::from_millis(timeout_ms),
    })
  }

  fn connect(&self) -> Result<Arc<Client>, MobileError> {
    Client::connect_named(
      self.address.clone(),
      self.token.clone(),
      self.timeout,
      "plintel-mobile",
    )
    .map(Arc::new)
    .map_err(Into::into)
  }

  /// One-shot request that closes the connection before returning.
  fn request_once(&self, payload: RequestPayload) -> Result<ResponsePayload, MobileError> {
    let client = self.connect()?;
    let response = client.request(payload);
    client.close();
    response.map_err(Into::into)
  }
}

/// Connect to a host, confirm its version info and identity, then disconnect.
#[uniffi::export]
pub fn probe_host(
  address: String,
  token: String,
  timeout_ms: u64,
) -> Result<MobileHostInfo, MobileError> {
  match Endpoint::parse(address, token, timeout_ms)?.request_once(RequestPayload::HostInfo)? {
    ResponsePayload::HostInfo {
      protocol_version,
      host_id,
      host_name,
      host_version,
      os,
      projects_dir,
    } => Ok(MobileHostInfo {
      protocol_version,
      host_id,
      host_name,
      host_version,
      os,
      projects_dir,
    }),
    _ => Err(MobileError::InvalidFrame),
  }
}

/// The UniFFI-exposed mobile client. Host requests reach a one-shot connection;
/// the attached session's background worker owns its own streaming connection.
#[derive(uniffi::Object)]
pub struct MobileClient {
  endpoint: Arc<Endpoint>,
  listener: Arc<dyn MobileEventListener>,
  worker: Mutex<Option<Worker>>,
  closed: AtomicBool,
}

impl std::fmt::Debug for MobileClient {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    // `Endpoint` redacts the pairing token; never include the worker's state.
    f.debug_struct("MobileClient")
      .field("endpoint", &self.endpoint)
      .finish_non_exhaustive()
  }
}

impl MobileClient {
  fn ensure_open(&self) -> Result<(), MobileError> {
    if self.closed.load(Ordering::Acquire) {
      return Err(MobileError::AlreadyClosed);
    }
    Ok(())
  }

  fn request(&self, payload: RequestPayload) -> Result<ResponsePayload, MobileError> {
    self.endpoint.request_once(payload)
  }

  fn session(&self) -> Result<Arc<stream::Session>, MobileError> {
    let worker = lock(&self.worker);
    worker
      .as_ref()
      .map(|worker| worker.session.clone())
      .ok_or(MobileError::NoActiveSession)
  }

  /// Detach any active streaming worker without stopping the session on the host.
  fn detach(&self) {
    if let Some(worker) = lock(&self.worker).take() {
      worker.stop();
    }
  }

  /// Subscribe a fresh streaming worker to an already-created host session.
  fn attach(&self, session: SessionInfo) -> Result<MobileSessionInfo, MobileError> {
    self.detach();
    let socket = self.endpoint.connect()?;
    let info = MobileSessionInfo::from(session);
    let worker = Worker::start(&info, socket, self.endpoint.clone(), self.listener.clone())?;
    *lock(&self.worker) = Some(worker);
    Ok(info)
  }
}

#[uniffi::export]
impl MobileClient {
  /// Validate the handshake immediately, retaining only the endpoint and listener.
  #[uniffi::constructor]
  pub fn connect(
    address: String,
    token: String,
    timeout_ms: u64,
    listener: Box<dyn MobileEventListener>,
  ) -> Result<Arc<Self>, MobileError> {
    let endpoint = Endpoint::parse(address, token, timeout_ms)?;
    // Confirm the pairing works before returning a client to Kotlin.
    endpoint.connect()?.close();
    Ok(Arc::new(Self {
      endpoint: Arc::new(endpoint),
      listener: Arc::from(listener),
      worker: Mutex::new(None),
      closed: AtomicBool::new(false),
    }))
  }

  pub fn host_info(&self) -> Result<MobileHostInfo, MobileError> {
    self.ensure_open()?;
    match self.request(RequestPayload::HostInfo)? {
      ResponsePayload::HostInfo {
        protocol_version,
        host_id,
        host_name,
        host_version,
        os,
        projects_dir,
      } => Ok(MobileHostInfo {
        protocol_version,
        host_id,
        host_name,
        host_version,
        os,
        projects_dir,
      }),
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn list_projects(&self) -> Result<MobileProjectsList, MobileError> {
    self.ensure_open()?;
    match self.request(RequestPayload::ProjectsList)? {
      ResponsePayload::ProjectsList {
        projects_dir,
        projects,
      } => Ok(MobileProjectsList {
        projects_dir,
        projects: projects.into_iter().map(MobileProjectInfo::from).collect(),
      }),
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn open_project(&self, path: String) -> Result<MobileProjectInfo, MobileError> {
    self.ensure_open()?;
    match self.request(RequestPayload::ProjectsOpen { path })? {
      ResponsePayload::ProjectOpened { project } => Ok(MobileProjectInfo::from(project)),
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn create_project(&self, name: String) -> Result<MobileProjectInfo, MobileError> {
    self.ensure_open()?;
    match self.request(RequestPayload::ProjectsCreate { name })? {
      ResponsePayload::ProjectCreated { project } => Ok(MobileProjectInfo::from(project)),
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn list_agents(&self) -> Result<Vec<MobileAgentInfo>, MobileError> {
    self.ensure_open()?;
    match self.request(RequestPayload::AgentsList)? {
      ResponsePayload::AgentsList { agents } => {
        Ok(agents.into_iter().map(MobileAgentInfo::from).collect())
      }
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn active_sessions(&self) -> Result<Vec<MobileSessionInfo>, MobileError> {
    self.ensure_open()?;
    match self.request(RequestPayload::SessionsActive)? {
      ResponsePayload::SessionsActive { sessions } => {
        Ok(sessions.into_iter().map(MobileSessionInfo::from).collect())
      }
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn start_session(
    &self,
    project: String,
    agent: MobileAgentKind,
  ) -> Result<MobileSessionInfo, MobileError> {
    self.ensure_open()?;
    match self.request(RequestPayload::SessionStart {
      project,
      agent: agent.into(),
    })? {
      ResponsePayload::SessionStarted { session } => self.attach(session),
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn reattach_session(
    &self,
    host_session_id: String,
  ) -> Result<MobileSessionInfo, MobileError> {
    self.ensure_open()?;
    let ResponsePayload::SessionsActive { sessions } =
      self.request(RequestPayload::SessionsActive)?
    else {
      return Err(MobileError::InvalidFrame);
    };
    let session = sessions
      .into_iter()
      .find(|session| session.host_session_id == host_session_id)
      .ok_or(MobileError::Host {
        code: MobileErrorCode::NotFound,
        detail: "Session not found on this host".into(),
      })?;
    self.attach(session)
  }

  pub fn list_saved_sessions(
    &self,
    project: String,
    agent: MobileAgentKind,
  ) -> Result<Vec<MobileSavedSession>, MobileError> {
    self.ensure_open()?;
    match self.request(RequestPayload::SessionListSaved {
      project,
      agent: agent.into(),
    })? {
      ResponsePayload::SavedSessions { sessions } => {
        Ok(sessions.into_iter().map(MobileSavedSession::from).collect())
      }
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn load_session(
    &self,
    project: String,
    agent: MobileAgentKind,
    session_id: String,
  ) -> Result<MobileSessionInfo, MobileError> {
    self.ensure_open()?;
    match self.request(RequestPayload::SessionLoad {
      project,
      agent: agent.into(),
      session_id,
    })? {
      ResponsePayload::SessionStarted { session } => self.attach(session),
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn send_prompt(&self, text: String) -> Result<(), MobileError> {
    self.ensure_open()?;
    let session = self.session()?;
    session.update(|transcript| {
      transcript.begin_prompt(text.clone());
      Vec::new()
    });
    let response = session.socket()?.request(RequestPayload::SessionPrompt {
      host_session_id: session.id.clone(),
      text,
    })?;
    match response {
      ResponsePayload::SessionAccepted { .. } => Ok(()),
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn cancel_turn(&self) -> Result<(), MobileError> {
    self.ensure_open()?;
    let session = self.session()?;
    let response = session.socket()?.request(RequestPayload::SessionCancel {
      host_session_id: session.id.clone(),
    })?;
    match response {
      ResponsePayload::SessionAccepted { .. } => Ok(()),
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn stop_session(&self) -> Result<(), MobileError> {
    self.ensure_open()?;
    let session = self.session()?;
    let response = session.socket()?.request(RequestPayload::SessionStop {
      host_session_id: session.id.clone(),
    })?;
    match response {
      ResponsePayload::SessionAccepted { .. } => Ok(()),
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn respond_permission(
    &self,
    request_id: u64,
    option_id: Option<String>,
  ) -> Result<(), MobileError> {
    self.ensure_open()?;
    let session = self.session()?;
    session.update(|transcript| {
      transcript.sending(request_id, true);
      Vec::new()
    });
    let response = session
      .socket()?
      .request(RequestPayload::SessionRespondPermission {
        host_session_id: session.id.clone(),
        request_id,
        option: option_id,
      })
      .map_err(MobileError::from);
    match response {
      Ok(ResponsePayload::SessionAccepted { .. }) => Ok(()),
      // Another device answered first. Record the loss without dropping the
      // winning choice if the resolution has already been broadcast.
      Err(error @ MobileError::Conflict { .. }) => {
        session.update(|transcript| vec![transcript.conflict(request_id)]);
        Err(error)
      }
      Ok(_) => Err(MobileError::InvalidFrame),
      Err(error) => Err(error),
    }
  }

  pub fn transcript_snapshot(&self) -> Option<MobileTranscriptSnapshot> {
    let worker = lock(&self.worker);
    worker.as_ref().map(|worker| worker.session.snapshot())
  }

  pub fn detach_session(&self) {
    self.detach();
  }

  pub fn disconnect(&self) {
    self.closed.store(true, Ordering::Release);
    self.detach();
  }
}

impl Drop for MobileClient {
  fn drop(&mut self) {
    self.disconnect();
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  struct NoopListener;

  impl MobileEventListener for NoopListener {
    fn on_event(&self, _event: MobileEvent) {}
  }

  #[test]
  fn mobile_client_and_error_never_include_the_token() {
    // Build the client directly so the token test needs no live host.
    let endpoint = Endpoint::parse("localhost".into(), "plt_top_secret".into(), 5000).unwrap();
    let client = MobileClient {
      endpoint: Arc::new(endpoint),
      listener: Arc::new(NoopListener),
      worker: Mutex::new(None),
      closed: AtomicBool::new(false),
    };
    let debug = format!("{client:?}");
    assert!(!debug.contains("plt_top_secret"), "{debug}");

    let error = MobileError::Host {
      code: MobileErrorCode::Unauthenticated,
      detail: "failed using plt_top_secret".into(),
    };
    assert!(!format!("{error}").contains("plt_top_secret"));
    assert!(!format!("{error:?}").contains("plt_top_secret"));

    let conflict = MobileError::Conflict {
      detail: "lost to plt_top_secret".into(),
    };
    assert!(!format!("{conflict}").contains("plt_top_secret"));
    assert!(!format!("{conflict:?}").contains("plt_top_secret"));
  }
}
