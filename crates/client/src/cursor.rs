use std::collections::HashMap;

use plintel_core::protocol::{EventPayload, ServerFrame};

/// Tracks the contiguous history applied for each session across connections.
#[derive(Debug, Default)]
pub struct SessionCursor {
  positions: HashMap<String, u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
  Applied,
  Duplicate,
  /// The cursor stays put. Recover the missing history or explicitly accept the gap.
  Gap {
    expected: u64,
    received: u64,
  },
  /// A response or a non-session event.
  Untracked,
}

impl SessionCursor {
  /// Use as the next subscription's `after_seq`. Unknown sessions start at the beginning.
  pub fn after_seq(&self, host_session_id: &str) -> Option<u64> {
    self.positions.get(host_session_id).copied()
  }

  /// Record a contiguous session event. Only apply `Applied` frames to the transcript.
  pub fn record(&mut self, frame: &ServerFrame) -> Progress {
    let ServerFrame::Event {
      host_session_id: Some(id),
      seq,
      payload,
    } = frame
    else {
      return Progress::Untracked;
    };
    let last = self.after_seq(id).unwrap_or(0);
    if *seq <= last {
      return Progress::Duplicate;
    }
    // The host assigns the marker and the first available event the same seq.
    if *seq != last + 1 || matches!(payload, EventPayload::ReplayGap { .. }) {
      return Progress::Gap {
        expected: last + 1,
        received: *seq,
      };
    }
    self.reset(id, *seq);
    Progress::Applied
  }

  /// Restore a checkpoint. To accept lost history, reset to the first retained seq minus one.
  pub fn reset(&mut self, host_session_id: &str, last_applied: u64) {
    if let Some(position) = self.positions.get_mut(host_session_id) {
      *position = last_applied;
    } else {
      self
        .positions
        .insert(host_session_id.to_owned(), last_applied);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn event(id: &str, seq: u64) -> ServerFrame {
    ServerFrame::Event {
      host_session_id: Some(id.into()),
      seq,
      payload: EventPayload::Heartbeat,
    }
  }

  #[test]
  fn duplicate_and_missing_events_do_not_advance_sessions() {
    let mut cursor = SessionCursor::default();
    assert_eq!(cursor.after_seq("a"), None);
    assert_eq!(cursor.record(&event("a", 1)), Progress::Applied);
    assert_eq!(cursor.record(&event("a", 1)), Progress::Duplicate);
    assert_eq!(
      cursor.record(&event("a", 3)),
      Progress::Gap {
        expected: 2,
        received: 3
      }
    );
    assert_eq!(cursor.after_seq("a"), Some(1));
    assert_eq!(cursor.record(&event("b", 1)), Progress::Applied);
    assert_eq!(cursor.record(&event("a", 2)), Progress::Applied);
    assert_eq!(cursor.record(&event("a", 1)), Progress::Duplicate);
    assert_eq!(cursor.after_seq("a"), Some(2));
    assert_eq!(cursor.after_seq("b"), Some(1));
  }

  #[test]
  fn gap_marker_does_not_consume_first_retained_event() {
    let mut cursor = SessionCursor::default();
    cursor.reset("a", 1);
    let marker = ServerFrame::Event {
      host_session_id: Some("a".into()),
      seq: 4,
      payload: EventPayload::ReplayGap {
        requested_after_seq: 1,
        earliest_available_seq: 4,
        latest_seq: 7,
      },
    };
    assert_eq!(
      cursor.record(&marker),
      Progress::Gap {
        expected: 2,
        received: 4
      }
    );
    assert_eq!(cursor.after_seq("a"), Some(1));
    cursor.reset("a", 3);
    assert_eq!(cursor.record(&event("a", 4)), Progress::Applied);
  }
}
