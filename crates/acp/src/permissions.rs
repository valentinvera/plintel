use std::collections::HashMap;

use agent_client_protocol as acp;
use agent_client_protocol::v1::{
  Responder,
  schema::{
    RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    SelectedPermissionOutcome,
  },
};
use futures::channel::mpsc::UnboundedSender;

use crate::{AcpEvent, PermissionAnswer, PermissionOptionId, SessionId};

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

    let tool_call_id = request.tool_call.tool_call_id;
    let title = request
      .tool_call
      .fields
      .title
      .unwrap_or_else(|| tool_call_id.to_string());
    let event = AcpEvent::PermissionRequested {
      request_id,
      tool_call_id,
      title,
      options: request.options,
    };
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

fn cancel(responder: Reply) -> acp::Result<()> {
  responder.respond(RequestPermissionResponse::new(
    RequestPermissionOutcome::Cancelled,
  ))
}
