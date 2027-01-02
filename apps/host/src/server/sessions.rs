//! Detached ACP workers and ordered, resumable WebSocket subscriptions.

mod events;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use futures::StreamExt;
use plintel_acp::{AcpClient, AcpConfig, AcpError, AcpEvent, EventStream};
use plintel_agents::{AgentKind as DetectedKind, DetectEnv, detect_all};
use plintel_core::agent_launch::launchable_agents;
use plintel_core::protocol::{
  AgentKind, ErrorCode, EventPayload, ResponsePayload, ServerFrame, SessionInfo, SessionState,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};

use super::{auth, projects};

const MAX_ACTIVE_SESSIONS: usize = 8;
const MAX_EVENTS_PER_SESSION: usize = 2_000;
const MAX_BYTES_PER_SESSION: usize = 8 * 1024 * 1024;

/// Resolve the requested agent on a blocking thread, given a canonical project directory.
pub type Launcher = Arc<dyn Fn(AgentKind, PathBuf) -> Result<AcpConfig, ErrorCode> + Send + Sync>;

/// Both limits apply independently to each session’s retained event frames.
#[derive(Clone, Copy)]
pub struct ReplayLimits {
  pub max_events: usize,
  pub max_bytes: usize,
}

impl Default for ReplayLimits {
  fn default() -> Self {
    Self {
      max_events: MAX_EVENTS_PER_SESSION,
      max_bytes: MAX_BYTES_PER_SESSION,
    }
  }
}

pub(super) fn launch(agent: AgentKind, cwd: PathBuf) -> Result<AcpConfig, ErrorCode> {
  let kind = match agent {
    AgentKind::Codex => DetectedKind::Codex,
    AgentKind::OpenCode => DetectedKind::OpenCode,
    AgentKind::ClaudeCode => DetectedKind::ClaudeCode,
  };
  let scan = detect_all(&DetectEnv::from_system());
  launchable_agents(&scan)
    .iter()
    .find(|launch| launch.kind() == kind)
    .ok_or(ErrorCode::AgentUnavailable)?
    .config(cwd)
    .map_err(|_| ErrorCode::AgentUnavailable)
}

fn acp_error(error: AcpError) -> ErrorCode {
  match error {
    AcpError::Closed => ErrorCode::SessionClosed,
    AcpError::LaunchFailed => ErrorCode::AgentUnavailable,
    AcpError::RelativeCwd => ErrorCode::InvalidPath,
    AcpError::Worker(_) => ErrorCode::Internal,
  }
}

type SharedSession = Arc<Mutex<Session>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(|err| err.into_inner())
}

pub(super) struct SessionManager {
  entries: Mutex<Vec<SharedSession>>,
  slots: Arc<Semaphore>,
  launcher: Launcher,
  limits: ReplayLimits,
  stopping: watch::Sender<bool>,
}

impl SessionManager {
  pub(super) fn new(launcher: Launcher, limits: ReplayLimits) -> Self {
    Self {
      entries: Mutex::default(),
      slots: Arc::new(Semaphore::new(MAX_ACTIVE_SESSIONS)),
      launcher,
      limits,
      stopping: watch::Sender::new(false),
    }
  }

  pub(super) fn start(
    &self,
    project: String,
    agent: AgentKind,
  ) -> Result<ResponsePayload, ErrorCode> {
    // Track in-flight launches as well as readers across shutdown.
    let lifetime = self.stopping.subscribe();
    if *lifetime.borrow() {
      return Err(ErrorCode::SessionClosed);
    }
    let cwd = projects::project_dir(project.as_ref())?;
    let slot = Arc::clone(&self.slots)
      .try_acquire_owned()
      .map_err(|_| ErrorCode::Conflict)?;
    let info = SessionInfo {
      host_session_id: auth::random_id().map_err(|_| ErrorCode::Internal)?,
      project: cwd.display().to_string(),
      agent,
      status: SessionState::Starting,
      last_seq: 0,
      subscribers: 0,
    };
    let config = (self.launcher)(agent, cwd)?;
    if *self.stopping.borrow() {
      return Err(ErrorCode::SessionClosed);
    }
    let (client, stream) = AcpClient::start(config).map_err(acp_error)?;

    let session = Arc::new(Mutex::new(Session {
      info: info.clone(),
      client,
      slot: Some(slot),
      history: History::new(self.limits),
      subscribers: HashMap::new(),
      next_id: 0,
    }));
    let mut entries = lock(&self.entries);
    // Bound completed sessions too, while keeping recent exits available for replay.
    let mut exited = entries
      .iter()
      .filter(|entry| lock(entry).info.status == SessionState::Exited)
      .count();
    entries.retain(|entry| {
      if exited > MAX_ACTIVE_SESSIONS && lock(entry).info.status == SessionState::Exited {
        exited -= 1;
        return false;
      }
      true
    });
    if *lifetime.borrow() {
      lock(&session).stop();
    }
    entries.push(Arc::clone(&session));
    tokio::spawn(async move {
      read_events(session, stream).await;
      drop(lifetime);
    });
    Ok(ResponsePayload::SessionStarted { session: info })
  }

  pub(super) fn active(&self) -> ResponsePayload {
    let sessions = lock(&self.entries)
      .iter()
      .map(|entry| {
        let session = lock(entry);
        SessionInfo {
          subscribers: session.subscribers.len(),
          ..session.info.clone()
        }
      })
      .collect();
    ResponsePayload::SessionsActive { sessions }
  }

  fn find(&self, id: &str) -> Result<SharedSession, ErrorCode> {
    lock(&self.entries)
      .iter()
      .find(|entry| lock(entry).info.host_session_id == id)
      .cloned()
      .ok_or(ErrorCode::NotFound)
  }

  pub(super) fn command(
    &self,
    host_session_id: String,
    command: Command,
  ) -> Result<ResponsePayload, ErrorCode> {
    let entry = self.find(&host_session_id)?;
    let mut session = lock(&entry);
    match command {
      Command::Stop => session.stop(),
      _ if session.slot.is_none() => return Err(ErrorCode::SessionClosed),
      Command::Prompt(text) => {
        session.client.prompt(text).map_err(acp_error)?;
        session.info.status = SessionState::Running;
      }
      Command::Cancel => session.client.cancel().map_err(acp_error)?,
    }
    Ok(ResponsePayload::SessionAccepted { host_session_id })
  }

  pub(super) async fn shutdown_all(&self) {
    self.stopping.send_replace(true);
    for entry in lock(&self.entries).iter() {
      lock(entry).stop();
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), self.stopping.closed()).await;
  }
}

pub(super) enum Command {
  Prompt(String),
  Cancel,
  Stop,
}

struct Session {
  info: SessionInfo,
  client: AcpClient,
  slot: Option<OwnedSemaphorePermit>,
  history: History,
  subscribers: HashMap<u64, Subscriber>,
  next_id: u64,
}

impl Session {
  fn stop(&mut self) {
    self.client.shutdown();
    self.slot = None;
  }

  fn publish(&mut self, payload: EventPayload) {
    match payload {
      EventPayload::Initialized { .. } if self.info.status == SessionState::Starting => {
        self.info.status = SessionState::Ready;
      }
      EventPayload::TurnEnded { .. } => self.info.status = SessionState::Ready,
      EventPayload::Exited => {
        self.info.status = SessionState::Exited;
        self.slot = None;
      }
      _ => {}
    }
    self.info.last_seq += 1;
    let seq = self.info.last_seq;
    let frame = Arc::new(ServerFrame::Event {
      host_session_id: Some(self.info.host_session_id.clone()),
      seq,
      payload,
    });
    self.history.push(seq, Arc::clone(&frame));
    self
      .subscribers
      .retain(|&id, subscriber| subscriber.send(id, &frame));
  }
}

async fn read_events(session: SharedSession, mut stream: EventStream) {
  loop {
    let event = stream.next().await.unwrap_or(AcpEvent::Exited);
    if let Some(payload) = events::convert(event) {
      let exited = payload == EventPayload::Exited;
      lock(&session).publish(payload);
      if exited {
        return;
      }
    }
    // A continuously ready futures stream must yield to the socket writers.
    tokio::task::yield_now().await;
  }
}

struct Retained {
  seq: u64,
  bytes: usize,
  frame: Arc<ServerFrame>,
}

struct History {
  limits: ReplayLimits,
  queue: VecDeque<Retained>,
  total_bytes: usize,
}

impl History {
  fn new(limits: ReplayLimits) -> Self {
    Self {
      limits,
      queue: VecDeque::new(),
      total_bytes: 0,
    }
  }

  fn push(&mut self, seq: u64, frame: Arc<ServerFrame>) {
    let bytes = serde_json::to_vec(&*frame).map_or(usize::MAX, |json| json.len());
    if bytes > self.limits.max_bytes {
      // Only a contiguous suffix can be replayed after a live-only frame.
      self.queue.clear();
      self.total_bytes = 0;
      return;
    }
    self.total_bytes += bytes;
    self.queue.push_back(Retained { seq, bytes, frame });
    while self.queue.len() > self.limits.max_events || self.total_bytes > self.limits.max_bytes {
      let Some(old) = self.queue.pop_front() else {
        break;
      };
      self.total_bytes -= old.bytes;
    }
  }

  fn replay(&self, info: &SessionInfo, after: Option<u64>) -> Vec<Arc<ServerFrame>> {
    let earliest = self
      .queue
      .front()
      .map_or_else(|| info.last_seq.saturating_add(1), |event| event.seq);
    let mut frames = Vec::new();
    if let Some(n) = after
      && n < earliest.saturating_sub(1)
    {
      frames.push(Arc::new(ServerFrame::Event {
        host_session_id: Some(info.host_session_id.clone()),
        seq: earliest,
        payload: EventPayload::ReplayGap {
          requested_after_seq: n,
          earliest_available_seq: earliest,
          latest_seq: info.last_seq,
        },
      }));
    }
    frames.extend(
      self
        .queue
        .iter()
        .filter(|event| event.seq > after.unwrap_or(0))
        .map(|event| Arc::clone(&event.frame)),
    );
    frames
  }
}

pub(super) type LiveEvent = (u64, Arc<ServerFrame>);

#[derive(Clone)]
struct Subscriber {
  events: mpsc::Sender<LiveEvent>,
  overflow: mpsc::Sender<()>,
}

impl Subscriber {
  fn send(&self, id: u64, frame: &Arc<ServerFrame>) -> bool {
    match self.events.try_send((id, Arc::clone(frame))) {
      Ok(()) => true,
      Err(mpsc::error::TrySendError::Closed(_)) => false,
      Err(mpsc::error::TrySendError::Full(_)) => {
        // Disconnect the lagging socket so it can resume from its last received seq.
        let _ = self.overflow.try_send(());
        false
      }
    }
  }
}

struct Subscription {
  session: Weak<Mutex<Session>>,
  id: u64,
}

impl Drop for Subscription {
  fn drop(&mut self) {
    if let Some(session) = self.session.upgrade() {
      lock(&session).subscribers.remove(&self.id);
    }
  }
}

pub(super) struct ConnectionSubs {
  subscriber: Subscriber,
  subscriptions: HashMap<String, Subscription>,
  pub(super) replay: Vec<Arc<ServerFrame>>,
}

impl ConnectionSubs {
  pub(super) fn new(events: mpsc::Sender<LiveEvent>, overflow: mpsc::Sender<()>) -> Self {
    Self {
      subscriber: Subscriber { events, overflow },
      subscriptions: HashMap::new(),
      replay: Vec::new(),
    }
  }

  pub(super) fn subscribe(
    &mut self,
    manager: &SessionManager,
    host_session_id: String,
    after: Option<u64>,
  ) -> Result<ResponsePayload, ErrorCode> {
    let entry = manager.find(&host_session_id)?;
    self
      .subscriptions
      .retain(|key, sub| key != &host_session_id && sub.session.strong_count() > 0);
    let mut session = lock(&entry);
    let last_seq = session.info.last_seq;
    self.replay = session.history.replay(&session.info, after);
    session.next_id += 1;
    let id = session.next_id;
    session.subscribers.insert(id, self.subscriber.clone());
    self.subscriptions.insert(
      host_session_id.clone(),
      Subscription {
        session: Arc::downgrade(&entry),
        id,
      },
    );
    Ok(ResponsePayload::SessionSubscribed {
      host_session_id,
      last_seq,
    })
  }

  pub(super) fn unsubscribe(
    &mut self,
    manager: &SessionManager,
    host_session_id: String,
  ) -> Result<ResponsePayload, ErrorCode> {
    manager.find(&host_session_id)?;
    self.subscriptions.remove(&host_session_id);
    Ok(ResponsePayload::SessionUnsubscribed { host_session_id })
  }

  // Suppress frames still queued for an earlier subscription on this socket.
  pub(super) fn current(&self, id: u64, frame: &ServerFrame) -> bool {
    matches!(frame, ServerFrame::Event { host_session_id: Some(key), .. }
      if self.subscriptions.get(key).is_some_and(|sub| sub.id == id))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn event(seq: u64) -> Arc<ServerFrame> {
    Arc::new(ServerFrame::Event {
      host_session_id: Some("s".into()),
      seq,
      payload: EventPayload::Exited,
    })
  }

  #[test]
  fn byte_budget_evicts_only_the_oldest_frames() {
    let bytes = serde_json::to_vec(&*event(1)).unwrap().len();
    let mut history = History::new(ReplayLimits {
      max_events: 10,
      max_bytes: 2 * bytes,
    });
    for seq in 1..=3 {
      history.push(seq, event(seq));
    }
    let info = SessionInfo {
      host_session_id: "s".into(),
      project: "/project".into(),
      agent: AgentKind::Codex,
      status: SessionState::Exited,
      last_seq: 3,
      subscribers: 0,
    };
    assert_eq!(history.total_bytes, 2 * bytes);
    assert_eq!(history.replay(&info, None), [event(2), event(3)]);
    assert_eq!(history.replay(&info, Some(2)), [event(3)]);
    history.limits.max_bytes = bytes - 1;
    history.push(4, event(4));
    let info = SessionInfo {
      last_seq: 4,
      ..info
    };
    assert!(history.replay(&info, None).is_empty());
    let replay = history.replay(&info, Some(3));
    assert!(matches!(
      &*replay[0],
      ServerFrame::Event {
        seq: 5,
        payload: EventPayload::ReplayGap {
          requested_after_seq: 3,
          earliest_available_seq: 5,
          latest_seq: 4
        },
        ..
      }
    ));
  }

  #[test]
  fn full_queue_signals_disconnect_and_stale_events_are_filtered() {
    let (events, mut rx) = mpsc::channel(1);
    let (overflow, mut lagged) = mpsc::channel(1);
    let mut subs = ConnectionSubs::new(events, overflow);
    subs.subscriptions.insert(
      "s".into(),
      Subscription {
        session: Weak::new(),
        id: 1,
      },
    );
    assert!(subs.subscriber.send(1, &event(1)));
    assert!(!subs.subscriber.send(1, &event(2)));
    assert!(lagged.try_recv().is_ok());
    let (id, queued) = rx.try_recv().unwrap();
    assert!(subs.current(id, &queued));
    subs.subscriptions.clear();
    assert!(!subs.current(id, &queued));
  }
}
