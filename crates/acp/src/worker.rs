use std::{
  path::{Path, PathBuf},
  pin::pin,
  sync::{Mutex, MutexGuard, mpsc::Sender},
};

use acp::{
  AcpAgent, AcpAgentConfig, Agent, ErrorCode,
  schema::ProtocolVersion,
  v1::{
    ConnectionTo,
    schema::{
      AgentCapabilities, CancelNotification, ContentBlock, ContentChunk, InitializeRequest,
      ListSessionsRequest, LoadSessionRequest, NewSessionRequest, PromptRequest, PromptResponse,
      RequestPermissionRequest, SessionNotification, SessionUpdate, TextContent,
    },
  },
};
use agent_client_protocol as acp;
use futures::{
  FutureExt, StreamExt,
  channel::mpsc::{UnboundedReceiver, UnboundedSender},
  future::{Fuse, FusedFuture},
  select_biased,
};

use crate::{
  AcpConfig, AcpEvent, Command, SessionId, SessionSummary,
  permissions::{Permissions, file_diffs},
};

struct Session {
  events: UnboundedSender<AcpEvent>,
  id: Mutex<Option<SessionId>>,
  permissions: Mutex<Permissions>,
}

pub(super) async fn run(
  config: AcpConfig,
  commands: UnboundedReceiver<Command>,
  events: UnboundedSender<AcpEvent>,
  started: Sender<()>,
) {
  let agent = AcpAgent::new(
    AcpAgentConfig::new(config.program)
      .args(config.args)
      .envs(config.env),
  );
  let session = Session {
    events,
    id: Mutex::default(),
    permissions: Mutex::default(),
  };

  let result = acp::Client
    .v1()
    .on_receive_notification(
      async |notification: SessionNotification, _| {
        if session.id().as_ref() == Some(&notification.session_id)
          && let Some(event) = update_event(notification.update)
        {
          session.emit(event);
        }
        Ok(())
      },
      acp::on_receive_notification!(),
    )
    .on_receive_request(
      async |request: RequestPermissionRequest, responder, _| {
        session
          .permissions()
          .request(request, responder, &session.events)
      },
      acp::on_receive_request!(),
    )
    .connect_with(agent, async |connection| {
      // The SDK polls its process driver before starting the foreground.
      // A failed spawn drops this sender without acknowledging launch.
      let _ = started.send(());
      tracing::info!("ACP agent started");
      session.drive(connection, config.cwd, commands).await
    })
    .await;

  if let Err(error) = result {
    session.emit(AcpEvent::PermissionsCancelled);
    session.report(error);
  }
  tracing::info!("ACP agent exited");
  session.emit(AcpEvent::Exited);
}

impl Session {
  // Both callbacks and the foreground run on this worker. Never hold the
  // guard across an await or wait for caller input in the dispatch loop.
  fn id(&self) -> MutexGuard<'_, Option<SessionId>> {
    self.id.lock().unwrap_or_else(|e| e.into_inner())
  }

  fn permissions(&self) -> MutexGuard<'_, Permissions> {
    self.permissions.lock().unwrap_or_else(|e| e.into_inner())
  }

  fn emit(&self, event: AcpEvent) {
    let _ = self.events.unbounded_send(event);
  }

  fn report(&self, error: acp::Error) {
    tracing::warn!(code = error.code.value(), "ACP request failed");
    if error.code == ErrorCode::AUTH_REQUIRED {
      self.emit(AcpEvent::AuthRequired {
        message: error.message,
      });
    } else {
      // Process errors may carry raw stderr in their diagnostic data.
      self.emit(AcpEvent::Error(format!(
        "ACP request failed (code {})",
        error.code.value()
      )));
    }
  }

  async fn initialize(&self, connection: &ConnectionTo<Agent>) -> acp::Result<AgentCapabilities> {
    // V1 defaults to no client-side file access or terminal support.
    let init = connection
      .send_request(InitializeRequest::new(ProtocolVersion::V1))
      .block_task()
      .await?;
    if init.protocol_version != ProtocolVersion::V1 {
      return Err(acp::Error::invalid_params());
    }
    tracing::info!("ACP initialized");
    let (agent_name, agent_version) = init
      .agent_info
      .map(|info| (info.name, info.version))
      .unzip();
    self.emit(AcpEvent::Initialized {
      agent_name,
      agent_version,
      auth_methods: init.auth_methods,
      can_load_sessions: init.agent_capabilities.load_session,
      can_list_sessions: init.agent_capabilities.session_capabilities.list.is_some(),
    });
    Ok(init.agent_capabilities)
  }

  async fn list(&self, connection: &ConnectionTo<Agent>, cwd: &Path) {
    let request = ListSessionsRequest::new().cwd(cwd.to_owned());
    match connection.send_request(request).block_task().await {
      Ok(page) => {
        let summaries = page
          .sessions
          .into_iter()
          .map(|session| SessionSummary {
            id: session.session_id,
            title: session.title,
            updated_at: session.updated_at,
          })
          .collect();
        self.emit(AcpEvent::SessionsListed(summaries));
      }
      // A refresh can overlap a prompt or replay. A turn error would end it.
      Err(_) => self.emit(AcpEvent::SessionListFailed),
    }
  }

  async fn load(
    &self,
    connection: &ConnectionTo<Agent>,
    cwd: &Path,
    session_id: SessionId,
  ) -> acp::Result<()> {
    // The agent replays updates before replying to session/load.
    let previous = self.id().replace(session_id.clone());
    let request = LoadSessionRequest::new(session_id.clone(), cwd);
    if let Err(error) = connection.send_request(request).block_task().await {
      *self.id() = previous;
      return Err(error);
    }
    self.emit(AcpEvent::SessionLoaded { session_id });
    Ok(())
  }

  async fn prompt(
    &self,
    connection: &ConnectionTo<Agent>,
    cwd: &Path,
    text: String,
  ) -> acp::Result<PromptResponse> {
    let current = self.id().clone();
    let id = if let Some(id) = current {
      id
    } else {
      let session = connection
        .send_request(NewSessionRequest::new(cwd))
        .block_task()
        .await?;
      let session_id = session.session_id;
      *self.id() = Some(session_id.clone());
      self.emit(AcpEvent::SessionStarted {
        session_id: session_id.clone(),
      });
      session_id
    };

    self.permissions().begin_turn(id.clone());
    let request = PromptRequest::new(id, vec![ContentBlock::Text(TextContent::new(text))]);
    connection.send_request(request).block_task().await
  }

  async fn drive(
    &self,
    connection: ConnectionTo<Agent>,
    cwd: PathBuf,
    mut commands: UnboundedReceiver<Command>,
  ) -> acp::Result<()> {
    let mut initializing = pin!(self.initialize(&connection).fuse());
    let mut loading = pin!(Fuse::terminated());
    let mut listing = pin!(Fuse::terminated());
    let mut capabilities = AgentCapabilities::default();
    let mut turn = pin!(Fuse::terminated());
    let mut queued = None;
    loop {
      select_biased! {
        result = initializing => {
          capabilities = result?;
          if capabilities.session_capabilities.list.is_some() {
            listing.set(self.list(&connection, &cwd).fuse());
          }
        },
        result = loading => {
          if let Err(error) = result {
            self.emit(AcpEvent::LoadFailed);
            self.report(error);
          }
        },
        () = listing => {},
        result = turn => {
          self.permissions().cancel_all()?;
          match result {
            Ok(PromptResponse { stop_reason, .. }) => self.emit(AcpEvent::TurnEnded { stop_reason }),
            Err(error) if acp::is_incoming_transport_closed(&error) => return Err(error),
            Err(error) => {
              self.emit(AcpEvent::TurnFailed);
              self.report(error);
            }
          }
        },
        _ = connection.incoming_closed().fuse() => return Ok(()),
        command = commands.next() => match command {
          None => return self.permissions().cancel_all(),
          Some(Command::ListSessions) => {
            if capabilities.session_capabilities.list.is_some() {
              listing.set(self.list(&connection, &cwd).fuse());
            }
          }
          Some(command @ (Command::NewSession | Command::LoadSession(_))) => {
            if !initializing.is_terminated() || !loading.is_terminated() || !turn.is_terminated() {
              self.emit(AcpEvent::Error("The agent is busy".into()));
              continue;
            }
            if let Command::LoadSession(id) = command {
              if !capabilities.load_session {
                self.emit(AcpEvent::Error("The agent doesn't support loading sessions".into()));
                continue;
              }
              loading.set(self.load(&connection, &cwd, id).fuse());
            } else {
              *self.id() = None;
              self.emit(AcpEvent::SessionCleared);
            }
          }
          Some(Command::Prompt(text)) => {
            if queued.is_some() || !turn.is_terminated() {
              self.emit(AcpEvent::Error("A prompt is already in progress".into()));
            } else {
              queued = Some(text);
            }
          }
          Some(Command::Cancel) => {
            self.permissions().cancel_all()?;
            self.emit(AcpEvent::PermissionsCancelled);
            // While session/new is pending there is no session to notify.
            // Drop the turn so its prompt cannot be sent after cancellation.
            if queued.take().is_some() || (!turn.is_terminated() && self.id().is_none()) {
              turn.set(Fuse::terminated());
              self.emit(AcpEvent::TurnEnded { stop_reason: crate::StopReason::Cancelled });
            } else if !turn.is_terminated() && let Some(id) = self.id().as_ref() {
              connection.send_notification(CancelNotification::new(id.clone()))?;
            }
          }
          Some(Command::Respond(id, answer)) => self.permissions().answer(id, answer)?,
        },
      }

      if initializing.is_terminated()
        && loading.is_terminated()
        && let Some(text) = queued.take()
      {
        turn.set(self.prompt(&connection, &cwd, text).fuse());
      }
    }
  }
}

fn update_event(update: SessionUpdate) -> Option<AcpEvent> {
  match update {
    SessionUpdate::UserMessageChunk(ContentChunk {
      content: ContentBlock::Text(text),
      ..
    }) => Some(AcpEvent::UserMessageChunk(text.text)),
    SessionUpdate::AgentMessageChunk(ContentChunk {
      content: ContentBlock::Text(text),
      ..
    }) => Some(AcpEvent::AgentMessageChunk(text.text)),
    SessionUpdate::AgentThoughtChunk(ContentChunk {
      content: ContentBlock::Text(text),
      ..
    }) => Some(AcpEvent::AgentThoughtChunk(text.text)),
    SessionUpdate::ToolCall(call) => Some(AcpEvent::ToolCall {
      id: call.tool_call_id,
      title: call.title,
      kind: call.kind,
      status: call.status,
      locations: call
        .locations
        .into_iter()
        .map(|location| location.path)
        .collect(),
      command: tool_command(call.raw_input.as_ref()),
      diffs: file_diffs(call.content),
    }),
    SessionUpdate::ToolCallUpdate(call) => Some(AcpEvent::ToolCallUpdate {
      id: call.tool_call_id,
      title: call.fields.title,
      kind: call.fields.kind,
      status: call.fields.status,
      locations: call.fields.locations.map(|locations| {
        locations
          .into_iter()
          .map(|location| location.path)
          .collect()
      }),
      command: tool_command(call.fields.raw_input.as_ref()),
      diffs: call.fields.content.map(file_diffs),
    }),
    _ => None,
  }
}

fn tool_command(raw_input: Option<&serde_json::Value>) -> Option<String> {
  raw_input?.get("command")?.as_str().map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
  use agent_client_protocol::v1::schema::{
    Diff, SessionUpdate, ToolCall, ToolCallContent, ToolCallUpdate, ToolCallUpdateFields,
  };

  use super::update_event;
  use crate::{AcpEvent, FileDiff};

  fn diff_blocks() -> Vec<ToolCallContent> {
    vec![
      ToolCallContent::from("description"),
      Diff::new("/project/edit.txt", "alpha\nBETA\ngamma\n")
        .old_text("alpha\nbeta\ngamma\n")
        .into(),
    ]
  }

  fn expected_diffs() -> Vec<FileDiff> {
    vec![FileDiff {
      path: "/project/edit.txt".into(),
      old_text: Some("alpha\nbeta\ngamma\n".into()),
      new_text: "alpha\nBETA\ngamma\n".into(),
    }]
  }

  #[test]
  fn tool_call_maps_diff_content_and_ignores_other_blocks() {
    let call = ToolCall::new("edit", "Edit file").content(diff_blocks());
    let event = update_event(SessionUpdate::ToolCall(call)).expect("tool call event");
    assert!(matches!(
      event,
      AcpEvent::ToolCall { diffs, .. } if diffs == expected_diffs()
    ));

    let without_content = update_event(SessionUpdate::ToolCall(ToolCall::new("read", "Read")))
      .expect("tool call event");
    assert!(matches!(
      without_content,
      AcpEvent::ToolCall { diffs, .. } if diffs.is_empty()
    ));
  }

  #[test]
  fn tool_call_update_maps_present_diff_content_and_ignores_other_blocks() {
    let update = ToolCallUpdate::new("edit", ToolCallUpdateFields::new().content(diff_blocks()));
    let event = update_event(SessionUpdate::ToolCallUpdate(update)).expect("update event");
    assert!(matches!(
      event,
      AcpEvent::ToolCallUpdate { diffs: Some(diffs), .. } if diffs == expected_diffs()
    ));

    let non_diff = ToolCallUpdate::new(
      "edit",
      ToolCallUpdateFields::new().content(vec![ToolCallContent::from("description")]),
    );
    let event = update_event(SessionUpdate::ToolCallUpdate(non_diff)).expect("update event");
    assert!(matches!(
      event,
      AcpEvent::ToolCallUpdate { diffs: Some(diffs), .. } if diffs.is_empty()
    ));
  }

  #[test]
  fn tool_call_update_without_content_has_no_diffs() {
    let update = ToolCallUpdate::new("edit", ToolCallUpdateFields::new());
    let event = update_event(SessionUpdate::ToolCallUpdate(update)).expect("update event");
    assert!(matches!(
      event,
      AcpEvent::ToolCallUpdate { diffs: None, .. }
    ));
  }
}
