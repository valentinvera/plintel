//! A separate host cursor. Snapshot, replay boundary and live registration
//! share one lock, without acquiring any session locks on subscription.

use std::collections::VecDeque;
use std::sync::Arc;

use plintel_core::protocol::{
  EventPayload, ExitReason, HostNotification, NotificationPermission, ResponsePayload, ServerFrame,
  SessionInfo,
};
use tokio::sync::broadcast;

use super::{ConnectionSubs, SessionManager, lock};

const CAPACITY: usize = 256;
type Frame = Arc<ServerFrame>;

pub(super) struct Hub {
  last_seq: u64,
  pending: Vec<NotificationPermission>,
  history: VecDeque<(u64, Frame)>,
  live: broadcast::Sender<Frame>,
}

impl Default for Hub {
  fn default() -> Self {
    Self {
      last_seq: 0,
      pending: Vec::new(),
      history: VecDeque::new(),
      live: broadcast::Sender::new(CAPACITY),
    }
  }
}

impl Hub {
  pub(super) fn publish(&mut self, notification: HostNotification) {
    match &notification {
      HostNotification::PermissionRequested(permission) => self.pending.push(permission.clone()),
      HostNotification::PermissionResolved {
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
    self.last_seq += 1;
    let frame = Arc::new(ServerFrame::Event {
      host_session_id: None,
      seq: self.last_seq,
      payload: EventPayload::Notification { notification },
    });
    if self.history.len() == CAPACITY {
      self.history.pop_front();
    }
    self.history.push_back((self.last_seq, frame.clone()));
    let _ = self.live.send(frame);
  }
}

impl ConnectionSubs {
  pub(in crate::server) fn subscribe_notifications(
    &mut self,
    manager: &SessionManager,
    after: Option<u64>,
  ) -> ResponsePayload {
    let hub = lock(&manager.notifications);
    self.notifications = Some(hub.live.subscribe());
    if let Some(after) = after {
      self.replay.extend(
        hub
          .history
          .iter()
          .filter(|(seq, _)| *seq > after)
          .map(|(_, frame)| frame.clone()),
      );
    }
    ResponsePayload::NotificationsSubscribed {
      last_seq: hub.last_seq,
      pending_permissions: hub.pending.clone(),
    }
  }

  pub(in crate::server) async fn next_notification(
    &mut self,
  ) -> Result<Frame, broadcast::error::RecvError> {
    match &mut self.notifications {
      Some(receiver) => receiver.recv().await,
      None => std::future::pending().await,
    }
  }
}

// ACP follows TurnFailed with a diagnostic. A terminal transport failure
// instead reports a diagnostic before Exited.
#[derive(Default)]
pub(super) enum Failure {
  #[default]
  None,
  Turn,
  Agent,
}

pub(super) fn convert(
  info: &SessionInfo,
  payload: &EventPayload,
  failure: &mut Failure,
) -> Option<HostNotification> {
  let session = || info.host_session_id.clone();
  let project = || info.project.clone();
  let agent = info.agent;
  Some(match payload {
    EventPayload::PermissionRequested {
      request_id,
      title,
      options,
      ..
    } => HostNotification::PermissionRequested(NotificationPermission {
      host_session_id: session(),
      project: project(),
      agent,
      request_id: *request_id,
      title: title.chars().take(160).collect(),
      options: options.clone(),
    }),
    EventPayload::PermissionResolved {
      request_id,
      outcome,
      option_id,
    } => HostNotification::PermissionResolved {
      host_session_id: session(),
      project: project(),
      agent,
      request_id: *request_id,
      outcome: *outcome,
      option_id: option_id.clone(),
    },
    EventPayload::TurnEnded { stop_reason } => HostNotification::TurnFinished {
      host_session_id: session(),
      project: project(),
      agent,
      stop_reason: stop_reason.clone(),
    },
    EventPayload::Error { message } | EventPayload::AuthRequired { message } => {
      if !matches!(failure, Failure::Turn) {
        *failure = Failure::Agent;
        return None;
      }
      *failure = Failure::None;
      HostNotification::TurnFailed {
        host_session_id: session(),
        project: project(),
        agent,
        message: message.chars().take(160).collect(),
      }
    }
    EventPayload::Exited {
      reason: reason @ (ExitReason::AgentExited | ExitReason::Error),
    } => {
      HostNotification::SessionExited {
        host_session_id: session(),
        project: project(),
        agent,
        // Older session clients only know AgentExited. Refine it on this feed.
        reason: if matches!(failure, Failure::Agent) {
          ExitReason::Error
        } else {
          *reason
        },
      }
    }
    _ => return None,
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use plintel_core::protocol::{AgentKind, SessionState};

  fn info() -> SessionInfo {
    SessionInfo {
      host_session_id: "session".into(),
      project: "project".into(),
      agent: AgentKind::Codex,
      status: SessionState::Running,
      last_seq: 0,
      subscribers: 0,
      pending_permissions: 0,
      session_id: None,
    }
  }

  #[test]
  fn compact_text_preserves_whole_characters_and_pending_outlives_replay() {
    let mut hub = Hub::default();
    let mut failure = Failure::None;
    let long = "界".repeat(180);
    let request = EventPayload::PermissionRequested {
      request_id: 42,
      tool_call_id: "tool".into(),
      title: long.clone(),
      options: vec![],
      diffs: vec![],
    };
    hub.publish(convert(&info(), &request, &mut failure).unwrap());
    for _ in 0..CAPACITY {
      hub.publish(
        convert(
          &info(),
          &EventPayload::TurnEnded {
            stop_reason: "end_turn".into(),
          },
          &mut failure,
        )
        .unwrap(),
      );
    }
    assert_eq!(hub.history.len(), CAPACITY);
    assert_eq!(hub.history.front().unwrap().0, 2);
    assert_eq!(hub.pending[0].title, "界".repeat(160));

    let error = EventPayload::Error { message: long };
    failure = Failure::Turn;
    assert!(matches!(convert(&info(), &error, &mut failure),
      Some(HostNotification::TurnFailed { message, .. }) if message == "界".repeat(160)));
  }

  #[test]
  fn only_terminal_diagnostics_refine_unexpected_exits() {
    let mut failure = Failure::None;
    let exit = EventPayload::Exited {
      reason: ExitReason::AgentExited,
    };
    let error = EventPayload::Error {
      message: "transport closed".into(),
    };
    assert!(matches!(
      convert(&info(), &exit, &mut failure),
      Some(HostNotification::SessionExited {
        reason: ExitReason::AgentExited,
        ..
      })
    ));
    assert_eq!(convert(&info(), &error, &mut failure), None);
    assert!(matches!(
      convert(&info(), &exit, &mut failure),
      Some(HostNotification::SessionExited {
        reason: ExitReason::Error,
        ..
      })
    ));
    for reason in [
      ExitReason::Stopped,
      ExitReason::Idle,
      ExitReason::Shutdown,
      ExitReason::LoadFailed,
    ] {
      assert_eq!(
        convert(&info(), &EventPayload::Exited { reason }, &mut failure),
        None
      );
    }
  }
}
