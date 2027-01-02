//! Short-lived listings and loads that become detached sessions only on success.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use plintel_acp::{AcpEvent, EventStream, SessionSummary};
use plintel_core::protocol::{
  AgentKind, ErrorCode, ExitReason, ResponsePayload, SavedSession, SessionInfo, SessionState,
};
use tokio::sync::watch;
use tokio::time::Instant;

use super::{Lifetime, Reply, RequestError, Session, SessionManager, lock, project_dir};

const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, PartialEq)]
pub(super) struct Key {
  cwd: PathBuf,
  agent: AgentKind,
  session_id: String,
}

pub(super) type Loads = Vec<(Key, watch::Receiver<Option<Reply>>)>;

impl SessionManager {
  fn live(&self, cwd: &Path, agent: AgentKind, id: &str) -> Option<SessionInfo> {
    lock(&self.entries).iter().find_map(|entry| {
      let session = lock(entry);
      let info = &session.info;
      (session.slot.is_some()
        && info.agent == agent
        && Path::new(&info.project) == cwd
        && info.session_id.as_deref() == Some(id))
      .then(|| session.snapshot())
    })
  }

  pub(in crate::server) async fn list_saved(
    self: &Arc<Self>,
    project: String,
    agent: AgentKind,
  ) -> Reply {
    let manager = Arc::clone(self);
    let mut lifetime = self.lifetime()?;
    tokio::spawn(async move {
      let deadline = Instant::now() + TIMEOUT;
      let cwd = wait_for(&mut lifetime, deadline, project_dir(project)).await?;
      let _permit = manager
        .listings
        .try_acquire()
        .map_err(|_| RequestError::conflict("Saved session listing limit reached"))?;
      let (client, mut stream) = manager
        .launch_client(cwd.clone(), agent, Some(deadline))
        .await?;
      let result = wait_for(&mut lifetime, deadline, first_page(&mut stream)).await;
      client.shutdown();
      drain(&mut stream).await;
      let sessions = result?
        .into_iter()
        .map(|summary| {
          let session_id = summary.id.to_string();
          let host_session_id = manager
            .live(&cwd, agent, &session_id)
            .map(|info| info.host_session_id);
          SavedSession {
            session_id,
            host_session_id,
            title: summary.title,
            updated_at: summary.updated_at,
          }
        })
        .collect();
      Ok(ResponsePayload::SavedSessions { sessions })
    })
    .await
    .map_err(|_| ErrorCode::Internal)?
  }

  pub(in crate::server) async fn load(
    self: &Arc<Self>,
    project: String,
    agent: AgentKind,
    session_id: String,
  ) -> Reply {
    if session_id.trim().is_empty() {
      return Err(ErrorCode::InvalidRequest.into());
    }
    let deadline = Instant::now() + TIMEOUT;
    let mut lifetime = self.lifetime()?;
    let key = Key {
      cwd: wait_for(&mut lifetime, deadline, project_dir(project)).await?,
      agent,
      session_id,
    };
    let mut result = {
      let mut loads = lock(&self.loads);
      if let Some(session) = self.live(&key.cwd, agent, &key.session_id) {
        return Ok(ResponsePayload::SessionStarted { session });
      }
      if let Some((_, result)) = loads.iter().find(|(other, _)| *other == key) {
        result.clone()
      } else {
        // Reserve before launching. All waiters share the outcome, and dropping
        // even the last socket cannot cancel the task that owns the process.
        let manager = Arc::clone(self);
        let (done, result) = watch::channel(None);
        loads.push((key.clone(), result.clone()));
        tokio::spawn(async move {
          let reply = manager.resume(&key, lifetime, deadline).await;
          lock(&manager.loads).retain(|(other, _)| *other != key);
          done.send_replace(Some(reply));
        });
        result
      }
    };
    result
      .wait_for(Option::is_some)
      .await
      .map_err(|_| ErrorCode::Internal)?
      .clone()
      .ok_or(ErrorCode::Internal)?
  }

  async fn resume(&self, key: &Key, mut lifetime: Lifetime, deadline: Instant) -> Reply {
    let (mut session, mut stream) = self
      .open(
        key.cwd.clone(),
        key.agent,
        SessionState::Loading,
        Some(deadline),
      )
      .await?;
    let replay = replay_saved(&mut session, &mut stream, &key.session_id);
    if let Err(error) = wait_for(&mut lifetime, deadline, replay).await {
      let reason = if *lifetime.borrow() {
        ExitReason::Shutdown
      } else {
        ExitReason::LoadFailed
      };
      session.stop(reason);
      drain(&mut stream).await;
      return Err(error.into());
    }
    self.attach(session, stream, lifetime)
  }
}

async fn wait_for<T>(
  lifetime: &mut Lifetime,
  deadline: Instant,
  operation: impl Future<Output = Result<T, ErrorCode>>,
) -> Result<T, ErrorCode> {
  tokio::select! {
    biased;
    _ = lifetime.wait_for(|stopping| *stopping) => Err(ErrorCode::SessionClosed),
    _ = tokio::time::sleep_until(deadline) => Err(ErrorCode::Timeout),
    result = operation => result,
  }
}

async fn drain(stream: &mut EventStream) {
  while let Some(event) = stream.next().await {
    if matches!(event, AcpEvent::Exited) {
      break;
    }
    tokio::task::yield_now().await;
  }
}

async fn first_page(stream: &mut EventStream) -> Result<Vec<SessionSummary>, ErrorCode> {
  while let Some(event) = stream.next().await {
    match event {
      AcpEvent::Initialized {
        can_list_sessions: false,
        ..
      } => return Err(ErrorCode::Unsupported),
      AcpEvent::SessionsListed(page) => return Ok(page),
      AcpEvent::AuthRequired { .. } => return Err(ErrorCode::AgentUnavailable),
      AcpEvent::SessionListFailed | AcpEvent::Error(_) | AcpEvent::Exited => break,
      _ => {}
    }
    tokio::task::yield_now().await;
  }
  Err(ErrorCode::Internal)
}

async fn replay_saved(
  session: &mut Session,
  stream: &mut EventStream,
  id: &str,
) -> Result<(), ErrorCode> {
  while let Some(event) = stream.next().await {
    match event {
      AcpEvent::Initialized {
        can_load_sessions: false,
        ..
      } => return Err(ErrorCode::Unsupported),
      AcpEvent::Initialized { .. } => {
        session.receive(event);
        session
          .client
          .load_session(id.to_owned().into())
          .map_err(|_| ErrorCode::Internal)?;
      }
      AcpEvent::SessionLoaded { .. } => {
        session.receive(event);
        return Ok(());
      }
      AcpEvent::AuthRequired { .. } => return Err(ErrorCode::AgentUnavailable),
      AcpEvent::LoadFailed => {
        // The worker follows the marker with the diagnostic for this load.
        return match stream.next().await {
          Some(AcpEvent::AuthRequired { .. }) => Err(ErrorCode::AgentUnavailable),
          _ => Err(ErrorCode::Internal),
        };
      }
      AcpEvent::Exited => break,
      _ => session.receive(event),
    }
    tokio::task::yield_now().await;
  }
  Err(ErrorCode::Internal)
}
