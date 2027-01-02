//! Owned values for the host-wide notification callback.

use plintel_core::protocol::{HostNotification, NotificationPermission, PermissionOutcome};

use crate::{
  MobileAgentKind, MobileConnectionState, MobileExitReason, MobilePermissionOption, error::redact,
};

#[uniffi::export(callback_interface)]
pub trait HostNotificationListener: Send + Sync {
  fn on_notification_event(&self, event: MobileNotificationEvent);
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct MobileNotificationPermission {
  pub host_session_id: String,
  pub project: String,
  pub agent: MobileAgentKind,
  pub request_id: u64,
  pub title: String,
  pub options: Vec<MobilePermissionOption>,
}

impl From<NotificationPermission> for MobileNotificationPermission {
  fn from(value: NotificationPermission) -> Self {
    Self {
      host_session_id: value.host_session_id,
      project: value.project,
      agent: value.agent.into(),
      request_id: value.request_id,
      title: value.title,
      options: value.options.into_iter().map(Into::into).collect(),
    }
  }
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum MobileNotificationEvent {
  Connected {
    pending_permissions: Vec<MobileNotificationPermission>,
  },
  ConnectionChanged {
    state: MobileConnectionState,
  },
  PermissionRequested {
    permission: MobileNotificationPermission,
  },
  PermissionResolved {
    host_session_id: String,
    project: String,
    agent: MobileAgentKind,
    request_id: u64,
    option_id: Option<String>,
    cancelled: bool,
  },
  TurnFinished {
    host_session_id: String,
    project: String,
    agent: MobileAgentKind,
    stop_reason: String,
  },
  TurnFailed {
    host_session_id: String,
    project: String,
    agent: MobileAgentKind,
    detail: String,
  },
  SessionExited {
    host_session_id: String,
    project: String,
    agent: MobileAgentKind,
    reason: MobileExitReason,
  },
}

impl From<HostNotification> for MobileNotificationEvent {
  fn from(value: HostNotification) -> Self {
    match value {
      HostNotification::PermissionRequested(permission) => Self::PermissionRequested {
        permission: permission.into(),
      },
      HostNotification::PermissionResolved {
        host_session_id,
        project,
        agent,
        request_id,
        outcome,
        option_id,
      } => Self::PermissionResolved {
        host_session_id,
        project,
        agent: agent.into(),
        request_id,
        option_id,
        cancelled: outcome == PermissionOutcome::Cancelled,
      },
      HostNotification::TurnFinished {
        host_session_id,
        project,
        agent,
        stop_reason,
      } => Self::TurnFinished {
        host_session_id,
        project,
        agent: agent.into(),
        stop_reason,
      },
      HostNotification::TurnFailed {
        host_session_id,
        project,
        agent,
        message,
      } => Self::TurnFailed {
        host_session_id,
        project,
        agent: agent.into(),
        detail: redact(message),
      },
      HostNotification::SessionExited {
        host_session_id,
        project,
        agent,
        reason,
      } => Self::SessionExited {
        host_session_id,
        project,
        agent: agent.into(),
        reason: reason.into(),
      },
    }
  }
}
