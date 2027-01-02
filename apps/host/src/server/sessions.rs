//! Detached ACP workers and ordered, resumable WebSocket subscriptions.

mod events;
mod notifications;
mod saved;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use futures::StreamExt;
use plintel_acp::{AcpClient, AcpConfig, AcpError, AcpEvent, EventStream, PermissionAnswer};
use plintel_agents::{AgentKind as DetectedKind, DetectEnv, detect_all};
use plintel_core::agent_launch::launchable_agents;
use plintel_core::protocol::{
  AgentKind, ErrorCode, EventPayload, ExitReason, PendingPermission, PermissionOutcome,
  ResponsePayload, ServerFrame, SessionInfo, SessionState,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};
use tokio::task::spawn_blocking;
use tokio::time::Instant;

use super::{RequestError, auth, projects};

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
  notifications: Arc<Mutex<notifications::Hub>>,
  entries: Mutex<Vec<SharedSession>>,
  slots: Arc<Semaphore>,
  listings: Semaphore,
  loads: Mutex<saved::Loads>,
  max_sessions: usize,
  launcher: Launcher,
  limits: ReplayLimits,
  // Each launch, reader, listing and load holds a receiver until cleanup finishes.
  stopping: watch::Sender<bool>,
}

type Lifetime = watch::Receiver<bool>;
type Reply = Result<ResponsePayload, RequestError>;

impl SessionManager {
  pub(super) fn new(launcher: Launcher, limits: ReplayLimits, max_sessions: usize) -> Self {
    Self {
      entries: Mutex::default(),
      notifications: Arc::default(),
      slots: Arc::new(Semaphore::new(max_sessions)),
      listings: Semaphore::new(2),
      loads: Mutex::default(),
      max_sessions,
      launcher,
      limits,
      stopping: watch::Sender::new(false),
    }
  }

  pub(super) fn start_reaper(self: &Arc<Self>, timeout: Duration) {
    if timeout.is_zero() {
      return;
    }
    let manager = Arc::clone(self);
    let mut stopping = self.stopping.subscribe();
    let interval = (timeout / 4).clamp(Duration::from_millis(10), Duration::from_secs(30));
    tokio::spawn(async move {
      loop {
        tokio::select! {
          _ = stopping.changed() => break,
          _ = tokio::time::sleep(interval) => {
            for entry in lock(&manager.entries).iter() {
              let mut session = lock(entry);
              if session.idle_for(timeout) {
                session.stop(ExitReason::Idle);
              }
            }
          }
        }
      }
    });
  }

  fn lifetime(&self) -> Result<Lifetime, ErrorCode> {
    let lifetime = self.stopping.subscribe();
    if *lifetime.borrow() {
      return Err(ErrorCode::SessionClosed);
    }
    Ok(lifetime)
  }

  pub(super) async fn start(self: &Arc<Self>, project: String, agent: AgentKind) -> Reply {
    let manager = Arc::clone(self);
    let lifetime = self.lifetime()?;
    tokio::spawn(async move {
      let cwd = project_dir(project).await?;
      let (session, stream) = manager
        .open(cwd, agent, SessionState::Starting, None)
        .await?;
      manager.attach(session, stream, lifetime)
    })
    .await
    .map_err(|_| ErrorCode::Internal)?
  }

  async fn launch_client(
    &self,
    cwd: PathBuf,
    agent: AgentKind,
    deadline: Option<Instant>,
  ) -> Result<(AcpClient, EventStream), ErrorCode> {
    let launcher = Arc::clone(&self.launcher);
    let mut stopping = self.lifetime()?;
    let configure = spawn_blocking(move || launcher(agent, cwd));
    let config = tokio::select! {
      _ = stopping.changed() => return Err(ErrorCode::SessionClosed),
      result = async {
        match deadline {
          Some(end) => tokio::time::timeout_at(end, configure).await.map_err(|_| ErrorCode::Timeout),
          None => Ok(configure.await),
        }
      } => result?.map_err(|_| ErrorCode::Internal)??,
    };
    // Once process creation starts, always collect the client so the owner can
    // shut it down and drain Exited, even across a timeout or disconnection.
    spawn_blocking(move || AcpClient::start(config))
      .await
      .map_err(|_| ErrorCode::Internal)?
      .map_err(acp_error)
  }

  async fn open(
    &self,
    cwd: PathBuf,
    agent: AgentKind,
    status: SessionState,
    deadline: Option<Instant>,
  ) -> Result<(Session, EventStream), RequestError> {
    let slot = Arc::clone(&self.slots)
      .try_acquire_owned()
      .map_err(|_| RequestError::conflict("Active session limit reached"))?;
    let info = SessionInfo {
      host_session_id: auth::random_id().map_err(|_| ErrorCode::Internal)?,
      project: cwd.display().to_string(),
      agent,
      status,
      last_seq: 0,
      subscribers: 0,
      session_id: None,
      pending_permissions: 0,
    };
    let (client, stream) = self.launch_client(cwd, agent, deadline).await?;
    Ok((
      Session {
        info,
        notifications: self.notifications.clone(),
        failure: notifications::Failure::None,
        client,
        slot: Some(slot),
        history: History::new(self.limits),
        subscribers: HashMap::new(),
        next_id: 0,
        pending: BTreeMap::new(),
        last_request: None,
        cancelling: 0,
        last_activity: Instant::now(),
        exit_reason: None,
      },
      stream,
    ))
  }

  fn attach(&self, session: Session, stream: EventStream, lifetime: Lifetime) -> Reply {
    let info = session.snapshot();
    let session = Arc::new(Mutex::new(session));
    let mut entries = lock(&self.entries);
    let stopping = *lifetime.borrow();
    if stopping {
      lock(&session).stop(ExitReason::Shutdown);
    } else {
      // Bound completed sessions too, while keeping recent exits available for replay.
      let mut exited = entries
        .iter()
        .filter(|entry| lock(entry).info.status == SessionState::Exited)
        .count();
      entries.retain(|entry| {
        if exited > self.max_sessions && lock(entry).info.status == SessionState::Exited {
          exited -= 1;
          return false;
        }
        true
      });
      entries.push(Arc::clone(&session));
    }
    tokio::spawn(async move {
      read_events(session, stream).await;
      drop(lifetime);
    });
    if stopping {
      return Err(ErrorCode::SessionClosed.into());
    }
    Ok(ResponsePayload::SessionStarted { session: info })
  }

  pub(super) fn active(&self) -> ResponsePayload {
    let sessions = lock(&self.entries)
      .iter()
      .map(|entry| lock(entry).snapshot())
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

  pub(super) fn command(&self, host_session_id: String, command: Command) -> Reply {
    let entry = self.find(&host_session_id)?;
    let mut session = lock(&entry);
    match command {
      Command::Stop => session.stop(ExitReason::Stopped),
      _ if session.slot.is_none() => return Err(ErrorCode::SessionClosed.into()),
      Command::Prompt(text) => {
        if matches!(
          session.info.status,
          SessionState::Running | SessionState::Loading
        ) || !session.pending.is_empty()
        {
          return Err(RequestError::conflict("Session is busy"));
        }
        session.client.prompt(text).map_err(acp_error)?;
        session.info.status = SessionState::Running;
        session.last_activity = Instant::now();
      }
      Command::Cancel => {
        session.client.cancel().map_err(acp_error)?;
        session.cancelling += 1;
        session.cancel_pending();
      }
      Command::Respond(id, option) => session.answer(id, option)?,
    }
    Ok(ResponsePayload::SessionAccepted { host_session_id })
  }

  pub(super) async fn shutdown_all(&self) {
    self.stopping.send_replace(true);
    for entry in lock(&self.entries).iter() {
      lock(entry).stop(ExitReason::Shutdown);
    }
    self.stopping.closed().await;
  }
}

async fn project_dir(project: String) -> Result<PathBuf, ErrorCode> {
  spawn_blocking(move || projects::project_dir(project.as_ref()))
    .await
    .map_err(|_| ErrorCode::Internal)?
}

pub(super) enum Command {
  Prompt(String),
  Cancel,
  Stop,
  Respond(u64, Option<String>),
}

struct Session {
  info: SessionInfo,
  notifications: Arc<Mutex<notifications::Hub>>,
  failure: notifications::Failure,
  client: AcpClient,
  slot: Option<OwnedSemaphorePermit>,
  history: History,
  subscribers: HashMap<u64, Subscriber>,
  next_id: u64,
  pending: BTreeMap<u64, PendingPermission>,
  last_request: Option<u64>,
  cancelling: usize,
  last_activity: Instant,
  exit_reason: Option<ExitReason>,
}

impl Session {
  fn snapshot(&self) -> SessionInfo {
    SessionInfo {
      subscribers: self.subscribers.len(),
      pending_permissions: self.pending.len(),
      ..self.info.clone()
    }
  }

  fn idle_for(&self, timeout: Duration) -> bool {
    self.slot.is_some()
      && matches!(
        self.info.status,
        SessionState::Starting | SessionState::Ready
      )
      && self.subscribers.is_empty()
      && self.pending.is_empty()
      && self.last_activity.elapsed() >= timeout
  }

  fn stop(&mut self, reason: ExitReason) {
    self.exit_reason.get_or_insert(reason);
    self.cancel_pending();
    self.client.shutdown();
    self.slot = None;
  }

  fn answer(&mut self, id: u64, option: Option<String>) -> Result<(), RequestError> {
    let Some(request) = self.pending.get(&id) else {
      // ACP assigns consecutive local IDs starting at zero. No need to
      // retain answered requests or consult the bounded replay queue.
      if self.last_request.is_some_and(|last| id <= last) {
        return Err(RequestError::conflict("Permission already resolved"));
      }
      return Err(ErrorCode::NotFound.into());
    };
    let answer = match &option {
      Some(value) if request.options.iter().any(|o| o.option_id == *value) => {
        PermissionAnswer::Selected(value.clone().into())
      }
      Some(_) => return Err(ErrorCode::InvalidRequest.into()),
      None => PermissionAnswer::Cancelled,
    };
    self
      .client
      .respond_permission(id, answer)
      .map_err(acp_error)?;
    self.resolve(id, option);
    Ok(())
  }

  fn resolve(&mut self, request_id: u64, option_id: Option<String>) {
    self.pending.remove(&request_id);
    self.last_activity = Instant::now();
    let outcome = if option_id.is_some() {
      PermissionOutcome::Selected
    } else {
      PermissionOutcome::Cancelled
    };
    self.publish(EventPayload::PermissionResolved {
      request_id,
      outcome,
      option_id,
    });
  }

  fn cancel_pending(&mut self) {
    while let Some(&id) = self.pending.keys().next() {
      self.resolve(id, None);
    }
  }

  fn ready(&mut self) {
    self.info.status = SessionState::Ready;
    self.last_activity = Instant::now();
  }

  fn receive(&mut self, event: AcpEvent) {
    // Once shutdown has been requested, discard late worker output (including
    // transport errors from closing stdio) and wait for the actual exit.
    if self.slot.is_none() && !matches!(event, AcpEvent::Exited) {
      return;
    }
    match event {
      AcpEvent::PermissionsCancelled => {
        self.cancelling = self.cancelling.saturating_sub(1);
        self.cancel_pending();
        return;
      }
      AcpEvent::TurnFailed => {
        self.failure = notifications::Failure::Turn;
        self.cancel_pending();
        self.ready();
        return;
      }
      AcpEvent::Exited => {
        self.cancel_pending();
        self.info.status = SessionState::Exited;
        self.slot = None;
        let reason = *self.exit_reason.get_or_insert(ExitReason::AgentExited);
        self.publish(EventPayload::Exited { reason });
        return;
      }
      _ => {}
    }
    let Some(payload) = events::convert(event) else {
      return;
    };
    match &payload {
      EventPayload::Initialized { .. } if self.info.status == SessionState::Starting => {
        self.info.status = SessionState::Ready;
      }
      EventPayload::SessionStarted { session_id } => {
        self.info.session_id = Some(session_id.clone())
      }
      EventPayload::SessionLoaded { session_id } => {
        self.info.session_id = Some(session_id.clone());
        self.ready();
      }
      EventPayload::TurnEnded { .. } => {
        self.cancel_pending();
        self.ready();
      }
      EventPayload::PermissionRequested {
        request_id,
        tool_call_id,
        title,
        options,
        diffs,
      } => {
        self.last_request = Some(*request_id);
        self.pending.insert(
          *request_id,
          PendingPermission {
            request_id: *request_id,
            tool_call_id: tool_call_id.clone(),
            title: title.clone(),
            options: options.clone(),
            diffs: diffs.clone(),
          },
        );
      }
      _ => {}
    }
    self.publish(payload);
    // A request may already be queued ahead of the worker's cancellation
    // acknowledgement. Never expose it as answerable between those events.
    if self.cancelling > 0 {
      self.cancel_pending();
    }
  }

  fn publish(&mut self, payload: EventPayload) {
    if let Some(notification) = notifications::convert(&self.info, &payload, &mut self.failure) {
      lock(&self.notifications).publish(notification);
    }
    self.info.last_seq += 1;
    let seq = self.info.last_seq;
    let frame = Arc::new(ServerFrame::Event {
      host_session_id: Some(self.info.host_session_id.clone()),
      seq,
      payload,
    });
    self.history.push(seq, Arc::clone(&frame));
    let subscribed = !self.subscribers.is_empty();
    self
      .subscribers
      .retain(|&id, subscriber| subscriber.send(id, &frame));
    if subscribed && self.subscribers.is_empty() {
      self.last_activity = Instant::now();
    }
  }
}

async fn read_events(session: SharedSession, mut stream: EventStream) {
  loop {
    let event = stream.next().await.unwrap_or(AcpEvent::Exited);
    let exited = matches!(event, AcpEvent::Exited);
    lock(&session).receive(event);
    if exited {
      return;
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
      let mut session = lock(&session);
      if session.subscribers.remove(&self.id).is_some() && session.subscribers.is_empty() {
        session.last_activity = Instant::now();
      }
    }
  }
}

pub(super) struct ConnectionSubs {
  pub(super) notifications: Option<tokio::sync::broadcast::Receiver<Arc<ServerFrame>>>,
  subscriber: Subscriber,
  subscriptions: HashMap<String, Subscription>,
  pub(super) replay: Vec<Arc<ServerFrame>>,
}

impl ConnectionSubs {
  pub(super) fn new(events: mpsc::Sender<LiveEvent>, overflow: mpsc::Sender<()>) -> Self {
    Self {
      subscriber: Subscriber { events, overflow },
      notifications: None,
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
    session.last_activity = Instant::now();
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
      pending_permissions: session.pending.values().cloned().collect(),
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
      payload: EventPayload::Exited {
        reason: ExitReason::Stopped,
      },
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
      pending_permissions: 0,
      session_id: None,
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
