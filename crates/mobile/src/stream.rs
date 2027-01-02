//! One subscriber per attachment. The client transport routes replies independently
//! of the event receiver, so commands can share the authenticated socket.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use plintel_client::{Client, EventReceiver, Progress, SessionCursor};
use plintel_core::protocol::{EventPayload, PendingPermission, ResponsePayload, ServerFrame};

use crate::{
  Endpoint, MobileConnectionState as Connection, MobileError, MobileErrorCode, MobileEvent,
  MobileEventListener, MobileExitReason, MobileSessionInfo, MobileTranscriptSnapshot, lock,
  transcript::Transcript,
};

struct Subscription {
  events: EventReceiver,
  cursor: SessionCursor,
  history: Vec<EventPayload>,
  pending: Vec<PendingPermission>,
}

impl Subscription {
  fn open(
    socket: &Client,
    id: &str,
    after: Option<u64>,
    timeout: Duration,
  ) -> Result<Self, MobileError> {
    // An explicit zero asks the host for a gap marker even on first attachment.
    let after = after.unwrap_or(0);
    let ResponsePayload::SessionSubscribed {
      host_session_id,
      last_seq,
      pending_permissions,
    } = socket.subscribe(id, Some(after))?
    else {
      return Err(MobileError::InvalidFrame);
    };
    if host_session_id != id || last_seq < after {
      return Err(MobileError::InvalidFrame);
    }
    let mut stream = Self {
      events: socket.events().ok_or(MobileError::InvalidFrame)?,
      cursor: SessionCursor::default(),
      history: Vec::new(),
      pending: pending_permissions,
    };
    stream.cursor.reset(id, after);
    // Do not advance the committed cursor or publish historical permissions
    // until the whole replay through the authoritative checkpoint is available.
    while stream.cursor.after_seq(id) < Some(last_seq) {
      let frame = stream.events.recv_timeout(timeout)?;
      if let Some(payload) = stream.record(id, frame)? {
        stream.history.push(payload);
      }
    }
    Ok(stream)
  }

  fn record(&mut self, id: &str, frame: ServerFrame) -> Result<Option<EventPayload>, MobileError> {
    let progress = self.cursor.record(&frame);
    let ServerFrame::Event {
      host_session_id: Some(session),
      seq,
      payload,
    } = frame
    else {
      return Ok(None);
    };
    if session != id {
      return Err(MobileError::InvalidFrame);
    }
    match progress {
      Progress::Applied => Ok(Some(payload)),
      Progress::Duplicate | Progress::Untracked => Ok(None),
      Progress::Gap { expected, .. } => {
        if let EventPayload::ReplayGap {
          earliest_available_seq,
          requested_after_seq,
          ..
        } = payload
          && earliest_available_seq == seq
          && seq > expected
          && requested_after_seq == expected - 1
        {
          // The marker and the first retained event share a sequence number.
          self.cursor.reset(id, seq - 1);
          Ok(Some(payload))
        } else {
          Err(MobileError::InvalidFrame)
        }
      }
    }
  }
}

struct Model {
  transcript: Transcript,
  notifications: VecDeque<MobileEvent>,
  dispatching: bool,
}

pub(crate) struct Session {
  pub id: String,
  socket: Mutex<Option<Arc<Client>>>,
  model: Mutex<Model>,
  listener: Arc<dyn MobileEventListener>,
}

impl Session {
  pub fn socket(&self) -> Result<Arc<Client>, MobileError> {
    lock(&self.socket).clone().ok_or(MobileError::Disconnected)
  }

  pub fn snapshot(&self) -> MobileTranscriptSnapshot {
    lock(&self.model).transcript.snapshot.clone()
  }

  // Mutations and their notifications have one total order. Invoke foreign
  // code outside the lock, including when the listener calls back into Rust.
  pub fn update(&self, change: impl FnOnce(&mut Transcript) -> Vec<MobileEvent>) {
    let mut model = lock(&self.model);
    let events = change(&mut model.transcript);
    let snapshot = model.transcript.snapshot.clone();
    model.notifications.extend(events);
    model
      .notifications
      .push_back(MobileEvent::TranscriptUpdated { snapshot });
    if model.dispatching {
      return;
    }
    model.dispatching = true;
    while let Some(event) = model.notifications.pop_front() {
      drop(model);
      if lock(&self.socket).is_some() {
        self.listener.on_event(event);
      }
      model = lock(&self.model);
    }
    model.dispatching = false;
  }

  fn connection(&self, state: Connection) {
    self.update(|t| {
      t.snapshot.connection = state.clone();
      vec![MobileEvent::ConnectionChanged { state }]
    });
  }

  fn run(&self, endpoint: Arc<Endpoint>, mut stream: Subscription, stop: mpsc::Receiver<()>) {
    loop {
      self.update(|t| {
        let mut events = Vec::new();
        for payload in stream.history.drain(..) {
          events.extend(t.apply(payload));
        }
        t.reconcile(std::mem::take(&mut stream.pending));
        t.snapshot.connection = Connection::Connected;
        events.push(MobileEvent::ConnectionChanged {
          state: Connection::Connected,
        });
        events
      });
      if self.snapshot().exit_reason.is_some() {
        return;
      }
      while let Ok(frame) = stream.events.recv() {
        if lock(&self.socket).is_none() {
          return;
        }
        let payload = match stream.record(&self.id, frame) {
          Ok(Some(payload)) => payload,
          Ok(None) => continue,
          Err(_) => break,
        };
        let exited = matches!(payload, EventPayload::Exited { .. });
        self.update(|t| t.apply(payload).into_iter().collect());
        if exited {
          return;
        }
      }
      let after = stream.cursor.after_seq(&self.id);
      let Some(resumed) = self.reconnect(&endpoint, after, &stop) else {
        return;
      };
      stream = resumed;
    }
  }

  fn reconnect(
    &self,
    endpoint: &Endpoint,
    after: Option<u64>,
    stop: &mpsc::Receiver<()>,
  ) -> Option<Subscription> {
    self.socket().ok()?.close();
    let mut attempt = 0u32;
    loop {
      attempt = attempt.saturating_add(1);
      self.connection(Connection::Reconnecting { attempt });
      let delay = match attempt {
        1 => 200,
        2 => 500,
        3 => 1000,
        4 => 2000,
        _ => 5000,
      };
      if !matches!(
        stop.recv_timeout(Duration::from_millis(delay)),
        Err(mpsc::RecvTimeoutError::Timeout)
      ) {
        return None;
      }
      let result = endpoint.connect().and_then(|socket| {
        {
          let mut current = lock(&self.socket);
          if current.is_none() {
            return Err(MobileError::AlreadyClosed);
          }
          *current = Some(socket.clone());
        }
        Subscription::open(&socket, &self.id, after, endpoint.timeout)
      });
      match result {
        Ok(subscription) => return Some(subscription),
        Err(MobileError::AlreadyClosed) => return None,
        Err(MobileError::Host {
          code: MobileErrorCode::SessionClosed | MobileErrorCode::NotFound,
          ..
        }) => {
          self.update(|t| {
            t.snapshot.connection = Connection::Connected;
            vec![
              MobileEvent::ConnectionChanged {
                state: Connection::Connected,
              },
              t.exit(MobileExitReason::AgentExited),
            ]
          });
          return None;
        }
        Err(error @ (MobileError::Unauthorized | MobileError::ProtocolMismatch)) => {
          self.connection(Connection::Disconnected {
            reason: error.to_string(),
          });
          return None;
        }
        Err(_) => self.socket().ok()?.close(),
      }
    }
  }
}

pub(crate) struct Worker {
  pub session: Arc<Session>,
  stop: mpsc::Sender<()>,
  handle: thread::JoinHandle<()>,
}

impl Worker {
  pub fn start(
    info: &MobileSessionInfo,
    socket: Arc<Client>,
    endpoint: Arc<Endpoint>,
    listener: Arc<dyn MobileEventListener>,
  ) -> Result<Self, MobileError> {
    let stream = Subscription::open(&socket, &info.host_session_id, None, endpoint.timeout)?;
    let session = Arc::new(Session {
      id: info.host_session_id.clone(),
      socket: Mutex::new(Some(socket)),
      model: Mutex::new(Model {
        transcript: Transcript::new(info),
        notifications: VecDeque::new(),
        dispatching: false,
      }),
      listener,
    });
    let (stop, signal) = mpsc::channel();
    let worker = session.clone();
    let handle = thread::Builder::new()
      .name("plintel-mobile".into())
      .spawn(move || worker.run(endpoint, stream, signal))
      .map_err(|error| MobileError::Connect {
        message: error.kind().to_string(),
      })?;
    Ok(Self {
      session,
      stop,
      handle,
    })
  }

  pub fn stop(self) {
    let _ = self.stop.send(());
    // Closing this attachment's socket drops the host subscription even if
    // the transport can no longer acknowledge SessionUnsubscribe.
    if let Some(socket) = lock(&self.session.socket).take() {
      socket.close();
    }
    if self.handle.thread().id() != thread::current().id() {
      let _ = self.handle.join();
    }
  }
}
