use std::collections::HashMap;

use agent_client_protocol as acp;
use agent_client_protocol::v1::{
  Responder,
  schema::{
    RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    SelectedPermissionOutcome, ToolCallContent,
  },
};
use futures::channel::mpsc::UnboundedSender;

use crate::{AcpEvent, FileDiff, PermissionAnswer, PermissionOptionId, SessionId};

type Reply = Responder<RequestPermissionResponse>;

struct Pending {
  responder: Reply,
  options: Vec<PermissionOptionId>,
}

#[derive(Default)]
pub(super) struct Permissions {
  next_id: u64,
  active_session: Option<SessionId>,
  pending: HashMap<u64, Pending>,
}

impl Permissions {
  pub fn begin_turn(&mut self, session_id: SessionId) {
    self.active_session = Some(session_id);
  }

  pub fn request(
    &mut self,
    request: RequestPermissionRequest,
    responder: Reply,
    events: &UnboundedSender<AcpEvent>,
  ) -> acp::Result<()> {
    // Also decline requests already in flight when the caller cancelled.
    if self.active_session.as_ref() != Some(&request.session_id) {
      return cancel(responder);
    }
    let request_id = self.next_id;
    self.next_id += 1;
    let options = request
      .options
      .iter()
      .map(|o| o.option_id.clone())
      .collect();
    self
      .pending
      .insert(request_id, Pending { responder, options });

    let event = permission_event(request_id, request);
    if events.unbounded_send(event).is_err() {
      self.cancel_all()?;
    }
    Ok(())
  }

  pub fn answer(&mut self, id: u64, answer: PermissionAnswer) -> acp::Result<()> {
    let Some(pending) = self.pending.remove(&id) else {
      // A late answer may race with cancellation.
      return Ok(());
    };
    match answer {
      PermissionAnswer::Selected(option) if pending.options.contains(&option) => {
        pending.responder.respond(RequestPermissionResponse::new(
          RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option)),
        ))
      }
      _ => cancel(pending.responder),
    }
  }

  pub fn cancel_all(&mut self) -> acp::Result<()> {
    self.active_session = None;
    // Attempt every reply even if the transport closes during the drain.
    let mut result = Ok(());
    for (_, pending) in self.pending.drain() {
      result = result.and(cancel(pending.responder));
    }
    result
  }
}

fn permission_event(request_id: u64, request: RequestPermissionRequest) -> AcpEvent {
  let tool_call_id = request.tool_call.tool_call_id;
  let fields = request.tool_call.fields;
  let title = fields.title.unwrap_or_else(|| tool_call_id.to_string());
  let diffs = file_diffs(fields.content.unwrap_or_default());
  AcpEvent::PermissionRequested {
    request_id,
    tool_call_id,
    title,
    options: request.options,
    diffs,
  }
}

pub(super) fn file_diffs(content: Vec<ToolCallContent>) -> Vec<FileDiff> {
  content
    .into_iter()
    .filter_map(|block| match block {
      ToolCallContent::Diff(diff) => Some(FileDiff {
        path: diff.path,
        old_text: diff.old_text,
        new_text: diff.new_text,
      }),
      _ => None,
    })
    .collect()
}

fn cancel(responder: Reply) -> acp::Result<()> {
  responder.respond(RequestPermissionResponse::new(
    RequestPermissionOutcome::Cancelled,
  ))
}

#[cfg(test)]
mod tests {
  use agent_client_protocol::v1::schema::{
    Diff, RequestPermissionRequest, ToolCallContent, ToolCallUpdate, ToolCallUpdateFields,
  };

  use super::permission_event;
  use crate::{AcpEvent, FileDiff};

  #[test]
  fn permission_preserves_edits_and_new_files_in_order_and_skips_other_content() {
    let fields = ToolCallUpdateFields::new().content(vec![
      Diff::new("/project/edit.txt", "alpha\nBETA\ngamma\n")
        .old_text("alpha\nbeta\ngamma\n")
        .into(),
      ToolCallContent::from("description"),
      Diff::new("/project/new.txt", "hello").into(),
    ]);
    let request =
      RequestPermissionRequest::new("session", ToolCallUpdate::new("edit", fields), vec![]);
    let AcpEvent::PermissionRequested { diffs, .. } = permission_event(7, request) else {
      panic!("expected permission request");
    };
    assert_eq!(
      diffs,
      vec![
        FileDiff {
          path: "/project/edit.txt".into(),
          old_text: Some("alpha\nbeta\ngamma\n".into()),
          new_text: "alpha\nBETA\ngamma\n".into(),
        },
        FileDiff {
          path: "/project/new.txt".into(),
          old_text: None,
          new_text: "hello".into(),
        },
      ]
    );
  }
}
