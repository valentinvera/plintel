//! One independent notification socket per host, with no session attachment.

use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use plintel_client::{Client, EventReceiver};
use plintel_core::protocol::{EventPayload, RequestPayload, ResponsePayload, ServerFrame};

use crate::{
  Endpoint, HostNotificationListener, MobileConnectionState as Connection, MobileError,
  MobileNotificationEvent as Event, MobileNotificationPermission as Permission, lock,
};

struct Subscription {
  events: EventReceiver,
  last_seq: u64,
  pending: Vec<Permission>,
  replay: Vec<Event>,
}

impl Subscription {
  fn open(socket: &Client, after: Option<u64>, timeout: Duration) -> Result<Self, MobileError> {
    let ResponsePayload::NotificationsSubscribed {
      last_seq,
      pending_permissions,
    } = socket.subscribe_notifications(after)?
    else {
      return Err(MobileError::InvalidFrame);
    };
    let mut stream = Self {
      events: socket.events().ok_or(MobileError::InvalidFrame)?,
      // A smaller checkpoint means the host restarted with an empty history.
      last_seq: after.unwrap_or(last_seq).min(last_seq),
      pending: pending_permissions.into_iter().map(Into::into).collect(),
      replay: Vec::new(),
    };
    // Commit no partial replay if the socket drops before the checkpoint.
    // A bounded host history can start beyond the requested cursor.
    while stream.last_seq < last_seq {
      let frame = stream.events.recv_timeout(timeout)?;
      if let Some(event) = stream.record(frame) {
        stream.replay.push(event);
      }
    }
    Ok(stream)
  }

  fn record(&mut self, frame: ServerFrame) -> Option<Event> {
    let ServerFrame::Event {
      host_session_id: None,
      seq,
      payload: EventPayload::Notification { notification },
    } = frame
    else {
      return None;
    };
    if seq <= self.last_seq {
      return None;
    }
    self.last_seq = seq;
    Some(notification.into())
  }
}

struct State {
  connection: Connection,
  socket: Option<Arc<Client>>,
  pending: Vec<Permission>,
}

impl State {
  fn contains(&self, permission: &Permission) -> bool {
    self.pending.iter().any(|p| {
      p.host_session_id == permission.host_session_id && p.request_id == permission.request_id
    })
  }

  fn apply(&mut self, event: &Event) -> bool {
    match event {
      Event::PermissionRequested { permission } => {
        if self.contains(permission) {
          return false;
        }
        self.pending.push(permission.clone());
      }
      Event::PermissionResolved {
        host_session_id,
        request_id,
        ..
      } => {
        self
          .pending
          .retain(|p| p.host_session_id != *host_session_id || p.request_id != *request_id);
      }
      _ => {}
    }
    true
  }

  fn reconcile(&mut self, stream: &mut Subscription) {
    // Never ask for an already resolved permission while replaying offline turns.
    stream.replay.retain(|event| {
      if let Event::PermissionRequested { permission } = event
        && !stream.pending.contains(permission)
      {
        return false;
      }
      self.apply(event)
    });
    // Requests older than the ring can still be pending in the snapshot.
    for permission in &stream.pending {
      if !self.contains(permission) {
        stream.replay.push(Event::PermissionRequested {
          permission: permission.clone(),
        });
      }
    }
    self.pending = std::mem::take(&mut stream.pending);
    self.connection = Connection::Connected;
  }
}

struct Watch {
  endpoint: Endpoint,
  state: Mutex<State>,
}

impl Watch {
  fn run(
    &self,
    mut stream: Subscription,
    listener: Box<dyn HostNotificationListener>,
    stop: mpsc::Receiver<()>,
  ) {
    loop {
      for event in stream.replay.drain(..) {
        if stop.try_recv().is_ok() {
          return;
        }
        listener.on_notification_event(event);
      }
      while let Ok(frame) = stream.events.recv() {
        if stop.try_recv().is_ok() {
          return;
        }
        let Some(event) = stream.record(frame) else {
          continue;
        };
        // A listener can synchronously query or disconnect this watcher.
        let deliver = lock(&self.state).apply(&event);
        if deliver {
          listener.on_notification_event(event);
        }
      }
      let Some(next) = self.reconnect(stream.last_seq, &*listener, &stop) else {
        return;
      };
      stream = next;
    }
  }

  fn reconnect(
    &self,
    after: u64,
    listener: &dyn HostNotificationListener,
    stop: &mpsc::Receiver<()>,
  ) -> Option<Subscription> {
    let mut attempt = 0u32;
    let mut delay = Duration::from_millis(200);
    loop {
      attempt = attempt.saturating_add(1);
      let connection = Connection::Reconnecting { attempt };
      let socket = {
        let mut state = lock(&self.state);
        if matches!(state.connection, Connection::Disconnected { .. }) {
          return None;
        }
        state.connection = connection.clone();
        state.socket.take()
      };
      drop(socket);
      listener.on_notification_event(Event::ConnectionChanged { state: connection });
      if !matches!(
        stop.recv_timeout(delay),
        Err(mpsc::RecvTimeoutError::Timeout)
      ) {
        return None;
      }
      match self.resume(after) {
        Ok(stream) => {
          listener.on_notification_event(Event::ConnectionChanged {
            state: Connection::Connected,
          });
          return Some(stream);
        }
        Err(MobileError::AlreadyClosed) => return None,
        Err(error @ (MobileError::Unauthorized | MobileError::ProtocolMismatch)) => {
          let state = Connection::Disconnected {
            reason: error.to_string(),
          };
          lock(&self.state).connection = state.clone();
          listener.on_notification_event(Event::ConnectionChanged { state });
          return None;
        }
        Err(_) => delay = (delay * 2).min(Duration::from_secs(5)),
      }
    }
  }

  fn resume(&self, after: u64) -> Result<Subscription, MobileError> {
    let socket = self.endpoint.connect()?;
    {
      let mut state = lock(&self.state);
      if matches!(state.connection, Connection::Disconnected { .. }) {
        return Err(MobileError::AlreadyClosed);
      }
      // Allow disconnect to interrupt a blocked subscribe or replay.
      state.socket = Some(socket.clone());
    }
    let mut stream = Subscription::open(&socket, Some(after), self.endpoint.timeout)?;
    let mut state = lock(&self.state);
    if state.socket.is_none() {
      return Err(MobileError::AlreadyClosed);
    }
    state.reconcile(&mut stream);
    Ok(stream)
  }
}

#[derive(uniffi::Object)]
pub struct HostWatcher {
  watch: Arc<Watch>,
  stop: mpsc::Sender<()>,
  worker: Mutex<Option<thread::JoinHandle<()>>>,
}

#[uniffi::export]
impl HostWatcher {
  #[uniffi::constructor]
  pub fn connect(
    address: String,
    token: String,
    timeout_ms: u64,
    listener: Box<dyn HostNotificationListener>,
  ) -> Result<Arc<Self>, MobileError> {
    let endpoint = Endpoint::parse(address, token, timeout_ms)?;
    let socket = endpoint.connect()?;
    let mut stream = Subscription::open(&socket, None, endpoint.timeout)?;
    let pending = std::mem::take(&mut stream.pending);
    let watch = Arc::new(Watch {
      endpoint,
      state: Mutex::new(State {
        connection: Connection::Connected,
        socket: Some(socket),
        pending: pending.clone(),
      }),
    });
    let (stop, signal) = mpsc::channel();
    listener.on_notification_event(Event::Connected {
      pending_permissions: pending,
    });
    let background = watch.clone();
    let worker = thread::Builder::new()
      .name("plintel-host-watcher".into())
      .spawn(move || background.run(stream, listener, signal))
      .map_err(|error| MobileError::Connect {
        detail: error.kind().to_string(),
      })?;
    Ok(Arc::new(Self {
      watch,
      stop,
      worker: Mutex::new(Some(worker)),
    }))
  }

  pub fn pending_permissions(&self) -> Vec<Permission> {
    lock(&self.watch.state).pending.clone()
  }

  pub fn connection_state(&self) -> Connection {
    lock(&self.watch.state).connection.clone()
  }

  pub fn respond_permission(
    &self,
    host_session_id: String,
    request_id: u64,
    option_id: Option<String>,
  ) -> Result<(), MobileError> {
    let socket = {
      let state = lock(&self.watch.state);
      match state.connection {
        Connection::Connected => state.socket.clone(),
        Connection::Reconnecting { .. } => None,
        Connection::Disconnected { .. } => return Err(MobileError::AlreadyClosed),
      }
    };
    let request = RequestPayload::SessionRespondPermission {
      host_session_id,
      request_id,
      option: option_id,
    };
    let response = match socket {
      Some(socket) => socket.request(request)?,
      None => self.watch.endpoint.request_once(request)?,
    };
    match response {
      ResponsePayload::SessionAccepted { .. } => Ok(()),
      _ => Err(MobileError::InvalidFrame),
    }
  }

  pub fn disconnect(&self) {
    let worker = lock(&self.worker).take();
    let Some(worker) = worker else { return };
    let socket = {
      let mut state = lock(&self.watch.state);
      state.connection = Connection::Disconnected {
        reason: "Watcher disconnected".into(),
      };
      state.socket.take()
    };
    let _ = self.stop.send(());
    if let Some(socket) = socket {
      socket.close();
    }
    if worker.thread().id() != thread::current().id() {
      let _ = worker.join();
    }
  }
}

impl Drop for HostWatcher {
  fn drop(&mut self) {
    self.disconnect();
  }
}
