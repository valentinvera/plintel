//! The project conversation view: header, transcript and composer.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::SystemTime;

use futures::StreamExt;
use gpui_kit::base::input::InputEvent;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use plintel_acp::{AcpEvent, PermissionAnswer, PermissionOptionId, SessionId};
use plintel_agents::AgentKind;
use plintel_app::conversation::{
  Conversation, EventEffect, FileChange, PermissionCard, PermissionOutcome, SessionStatus,
  ToolCallRow, ToolCallState, TranscriptItem, relative_time,
};
use plintel_app::session_backend::{BackendEvent, SessionBackend, SessionTarget};
use plintel_core::agent_launch::agent_name;
use plintel_ui::components::button::{Button, ButtonSize, ButtonVariant};
use plintel_ui::components::diff_view::DiffView;
use plintel_ui::components::markdown::Markdown;
use plintel_ui::components::scroll_area::ScrollArea;
use plintel_ui::components::selection::{SelectableText, SelectionArea};
use plintel_ui::components::textarea::{Textarea, TextareaState};
use plintel_ui::components::tooltip::Tooltip;
use plintel_ui::diff::DiffContent;
use plintel_ui::theme::{ThemeMode, ThemeTokens};

pub(super) enum ProjectViewEvent {
  Back,
}

impl EventEmitter<ProjectViewEvent> for ProjectView {}

pub(super) struct ProjectView {
  theme: ThemeTokens,
  project: PathBuf,
  target: Option<SessionTarget>,
  conversation: Conversation,
  backend: Option<SessionBackend>,
  agent: Option<AgentKind>,
  stopping: bool,
  generation: u64,
  composer: Entity<TextareaState>,
  composer_focused: bool,
  scroll: ScrollHandle,
  expanded_thoughts: HashSet<usize>,
  expanded_tool_diffs: HashSet<usize>,
  _subscriptions: Vec<Subscription>,
}

impl ProjectView {
  pub(super) fn new(
    mode: ThemeMode,
    project: PathBuf,
    target: Option<SessionTarget>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    let agent = match &target {
      Some(SessionTarget::Local(launch)) => Some(launch.kind()),
      _ => None,
    };
    let name = if matches!(target, Some(SessionTarget::Remote { .. })) {
      "agent"
    } else {
      agent_name(agent)
    };
    let conversation = match &target {
      Some(SessionTarget::Remote { .. }) => Conversation::remote(project.clone()),
      Some(SessionTarget::Local(_)) => Conversation::new(project.clone()),
      None => Conversation::not_installed(project.clone()),
    };
    let composer = cx.new(|cx| {
      TextareaState::new(window, cx)
        .rows(3)
        .submit_on_enter(true)
        .placeholder(format!("Message {name}…"))
    });
    let composer_focus = composer.read(cx).focus_handle(cx);
    let subscriptions = vec![
      cx.subscribe_in(
        &composer,
        window,
        |this, _, event: &InputEvent, window, cx| match event {
          InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
          InputEvent::Change => cx.notify(),
          _ => {}
        },
      ),
      cx.on_focus(&composer_focus, window, |this, _, cx| {
        this.composer_focused = true;
        cx.notify();
      }),
      cx.on_blur(&composer_focus, window, |this, _, cx| {
        this.composer_focused = false;
        cx.notify();
      }),
    ];

    let mut view = Self {
      theme: ThemeTokens::for_mode(mode),
      project,
      agent,
      conversation,
      target,
      backend: None,
      stopping: false,
      generation: 1,
      composer,
      composer_focused: false,
      scroll: ScrollHandle::new(),
      expanded_thoughts: HashSet::new(),
      expanded_tool_diffs: HashSet::new(),
      _subscriptions: subscriptions,
    };
    view.start_session(false, cx);
    cx.focus_view(&view.composer, window);
    view
  }

  fn remote_host(&self) -> Option<&str> {
    match &self.target {
      Some(SessionTarget::Remote { host_name, .. }) => Some(host_name),
      _ => None,
    }
  }

  fn start_session(&mut self, restart: bool, cx: &mut Context<Self>) {
    let Some(target) = self.target.clone() else {
      return;
    };
    let project = self.project.clone();
    let generation = self.generation;

    cx.spawn(async move |view, cx| {
      let started = cx
        .background_spawn(async move {
          if restart {
            target.restart(project)
          } else {
            target.start(project)
          }
        })
        .await;
      let (client, mut stream) = match started {
        Ok(started) => started,
        Err(error) => {
          let _ = view.update(cx, |this, cx| {
            if this.generation != generation {
              return;
            }
            this.conversation.apply_event(AcpEvent::Error(error));
            this.conversation.apply_event(AcpEvent::Exited);
            cx.notify();
          });
          return;
        }
      };

      let installed = view
        .update_in(cx, |this, window, cx| {
          if this.generation != generation {
            return false;
          }
          if let SessionBackend::Remote(session) = &client {
            this.agent = Some(session.agent());
            this.composer.update(cx, |state, cx| {
              state.set_placeholder(
                format!("Message {}…", session.agent().display_name()),
                window,
                cx,
              );
            });
          }
          this
            .conversation
            .set_remote(matches!(client, SessionBackend::Remote(_)));
          this.backend = Some(client);
          cx.notify();
          true
        })
        .unwrap_or(false);
      if !installed {
        return;
      }

      while let Some(event) = stream.next().await {
        let alive = view
          .update(cx, |this, cx| {
            if this.generation != generation {
              return false;
            }
            if matches!(event, BackendEvent::Acp(AcpEvent::SessionCleared)) {
              this.reset_transcript_view();
            }
            let follow = this.is_at_bottom()
              || (this.conversation.status() == SessionStatus::Clearing
                && matches!(event, BackendEvent::Acp(AcpEvent::Error(_))));
            if matches!(
              event,
              BackendEvent::Acp(AcpEvent::Error(_) | AcpEvent::Exited)
                | BackendEvent::Reconnecting
                | BackendEvent::RemoteExited(_)
                | BackendEvent::SessionEndedOnHost
            ) {
              this.stopping = false;
            }
            let effect = this.conversation.apply_backend_event(event);
            if follow {
              this.scroll.scroll_to_bottom();
            }
            this.perform_effect(effect);
            cx.notify();
            true
          })
          .unwrap_or(false);
        if !alive {
          return;
        }
      }

      let _ = view.update(cx, |this, cx| {
        if this.generation != generation {
          return;
        }
        this.backend = None;
        this.stopping = false;
        this.conversation.apply_event(AcpEvent::Exited);
        cx.notify();
      });
    })
    .detach();
  }

  fn perform_effect(&mut self, effect: EventEffect) {
    match effect {
      EventEffect::None => {}
      EventEffect::RefreshSessions => {
        if let Some(client) = &self.backend
          && client.list_sessions().is_err()
        {
          self.conversation.apply_event(AcpEvent::SessionListFailed);
        }
      }
      EventEffect::SelectPermission {
        request_id,
        option_id,
      } => {
        if let Some(client) = self.backend.as_ref()
          && let Err(error) =
            client.respond_permission(request_id, PermissionAnswer::Selected(option_id))
        {
          tracing::warn!(%error, "failed to answer permission request");
        }
      }
      EventEffect::CancelTurn => {
        if let Some(client) = self.backend.as_ref()
          && let Err(error) = client.cancel()
        {
          tracing::warn!(%error, "failed to cancel ACP turn");
        }
      }
    }
  }

  fn reset_transcript_view(&mut self) {
    self.scroll = ScrollHandle::new();
    self.expanded_thoughts.clear();
    self.expanded_tool_diffs.clear();
  }

  fn switch_session(
    &mut self,
    target: Option<SessionId>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    if self.stopping || self.conversation.status() != SessionStatus::Ready {
      return;
    }
    let Some(client) = &self.backend else {
      return;
    };
    let loading = target.is_some();
    let result = client.switch_session(target);
    if let Err(error) = result {
      self.conversation.apply_event(AcpEvent::Error(format!(
        "Couldn't switch sessions: {error}"
      )));
      self.scroll.scroll_to_bottom();
    } else if loading {
      self.reset_transcript_view();
      self.conversation.begin_load();
    } else {
      self.conversation.begin_new_session();
    }
    cx.focus_view(&self.composer, window);
    cx.notify();
  }

  fn stop_session(&mut self, cx: &mut Context<Self>) {
    let Some(SessionBackend::Remote(session)) = &self.backend else {
      return;
    };
    if self.stopping || self.conversation.status() == SessionStatus::Reconnecting {
      return;
    }
    match session.stop() {
      Ok(()) => self.stopping = true,
      Err(error) => {
        // A disconnect can race the click. The worker owns terminal events.
        self.conversation.apply_event(AcpEvent::Error(error));
      }
    }
    cx.notify();
  }

  fn stop(&mut self, cx: &mut Context<Self>) {
    if self.stopping || self.conversation.status() == SessionStatus::Reconnecting {
      return;
    }
    let effect = self.conversation.request_stop();
    self.perform_effect(effect);
    cx.notify();
  }

  fn answer_permission(
    &mut self,
    request_id: u64,
    option_id: PermissionOptionId,
    cx: &mut Context<Self>,
  ) {
    if self.stopping || self.conversation.status() == SessionStatus::Reconnecting {
      return;
    }
    let effect = self.conversation.answer_permission(request_id, option_id);
    self.perform_effect(effect);
    cx.notify();
  }

  fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.target.is_none() {
      return;
    }
    self.generation = self.generation.wrapping_add(1);
    self.backend = None;
    self.stopping = false;
    if self.remote_host().is_some() {
      self.agent = None;
      self.composer.update(cx, |state, cx| {
        state.set_placeholder("Message agent…", window, cx)
      });
    }
    self.conversation.restart();
    self.scroll.scroll_to_bottom();
    tracing::info!("restarting ACP session");
    self.start_session(true, cx);
    cx.focus_view(&self.composer, window);
    cx.notify();
  }

  fn is_at_bottom(&self) -> bool {
    // Layout rounding can leave a fraction of a pixel above the end.
    self.scroll.offset().y + self.scroll.max_offset().y <= px(1.)
  }

  fn can_send(&self, cx: &Context<Self>) -> bool {
    !self.stopping
      && self.conversation.status() == SessionStatus::Ready
      && !self.composer.read(cx).value().trim().is_empty()
  }

  fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if !self.can_send(cx) {
      return;
    }
    let text = self.composer.read(cx).value().to_string();
    let result = match self.backend.as_ref() {
      Some(client) => client.prompt(text.clone()),
      None => return,
    };
    if let Err(error) = result {
      tracing::warn!(%error, "failed to send ACP prompt");
      self.conversation.apply_event(AcpEvent::Error(format!(
        "Couldn't send the message: {error}"
      )));
      cx.notify();
      return;
    }

    self.conversation.begin_prompt(text);
    self.composer.update(cx, |state, cx| {
      state.set_value("", window, cx);
      state.focus(window, cx);
    });
    self.scroll.scroll_to_bottom();
    cx.notify();
  }

  fn status_color(&self) -> Hsla {
    match self.conversation.status() {
      SessionStatus::Starting
      | SessionStatus::Loading
      | SessionStatus::Clearing
      | SessionStatus::Reconnecting => self.theme.muted_foreground,
      SessionStatus::Ready => self.theme.success,
      SessionStatus::Working => self.theme.warning,
      SessionStatus::AuthRequired | SessionStatus::NotInstalled | SessionStatus::Exited => {
        self.theme.destructive
      }
    }
  }

  fn status_text_color(&self) -> Hsla {
    match self.conversation.status() {
      SessionStatus::Starting
      | SessionStatus::Loading
      | SessionStatus::Reconnecting
      | SessionStatus::Clearing
      | SessionStatus::Ready
      | SessionStatus::Working => self.theme.muted_foreground,
      SessionStatus::AuthRequired | SessionStatus::NotInstalled | SessionStatus::Exited => {
        self.theme.destructive
      }
    }
  }

  fn project_name(&self) -> String {
    if self.remote_host().is_some() {
      // A Windows host may supply backslashes to a Linux desktop.
      let path = self.project.to_string_lossy();
      return path
        .rsplit(['/', '\\'])
        .find(|name| !name.is_empty())
        .unwrap_or(&path)
        .to_owned();
    }
    self
      .project
      .file_name()
      .unwrap_or(self.project.as_os_str())
      .to_string_lossy()
      .into_owned()
  }

  fn status_label(&self) -> String {
    if self.stopping {
      return "Stopping session…".into();
    }
    let status = self.conversation.status();
    if let Some(host) = self.remote_host() {
      if status == SessionStatus::AuthRequired && self.backend.is_some() {
        return format!(
          "Sign in to {} on {host}, then stop and restart the session.",
          agent_name(self.agent)
        );
      }
      if status == SessionStatus::Starting && self.backend.is_none() {
        return "Connecting…".into();
      }
      if status == SessionStatus::Exited && self.agent.is_none() {
        return "Session stopped.".into();
      }
    }
    self.conversation.status_label(self.agent)
  }

  fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let mut name = self.project_name();
    let mut tooltip = self.project.display().to_string();
    let host = self.remote_host();
    if let Some(host) = host {
      name = format!("{name} on {host}");
      tooltip = format!("{tooltip} on {host}");
    }
    let status = self.conversation.status();
    let status_text = SharedString::from(self.status_label());
    // A sign-in request can end a turn without terminating the remote agent.
    let active_remote =
      matches!(self.backend, Some(SessionBackend::Remote(_))) && status != SessionStatus::Exited;

    div()
      .id("project-header")
      .role(Role::Banner)
      .aria_label(format!("Project, {name}"))
      .flex()
      .flex_col()
      .items_center()
      .w_full()
      .flex_shrink_0()
      .border_b_1()
      .border_color(self.theme.border)
      .child(
        div()
          .flex()
          .items_center()
          .gap_3()
          .w_full()
          .max_w(rems(48.))
          .px_6()
          .py_3()
          .child(
            Button::new("back-to-start")
              .variant(ButtonVariant::Ghost)
              .label("Back")
              .aria_label("Back to start screen")
              .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectViewEvent::Back))),
          )
          .child(
            div()
              .flex()
              .flex_col()
              .gap_1()
              .flex_1()
              .min_w_0()
              .child(
                div().min_w_0().w_full().child(
                  Tooltip::new("project-name-tooltip", tooltip).child(
                    div()
                      .id("project-name")
                      .role(Role::Heading)
                      .aria_label(format!("Project, {name}"))
                      .w_full()
                      .min_w_0()
                      .truncate()
                      .text_base()
                      .font_weight(FontWeight::MEDIUM)
                      .child(name),
                  ),
                ),
              )
              .child(
                div()
                  .id("session-status")
                  .role(Role::Status)
                  .aria_label(status_text.clone())
                  .flex()
                  .items_center()
                  .gap_2()
                  .min_w_0()
                  .child(
                    div()
                      .size_2()
                      .flex_shrink_0()
                      .rounded_full()
                      .bg(self.status_color()),
                  )
                  .child(
                    div()
                      .flex_1()
                      .min_w_0()
                      .text_sm()
                      .font_weight(FontWeight::NORMAL)
                      .text_color(self.status_text_color())
                      .child(status_text),
                  ),
              ),
          )
          .when(active_remote, |header| {
            header.child(
              Button::new("stop-session")
                .variant(ButtonVariant::Outline)
                .label("Stop session")
                .disabled(self.stopping || status == SessionStatus::Reconnecting)
                .on_click(cx.listener(|this, _, _, cx| this.stop_session(cx))),
            )
          })
          .when(
            !self.conversation.items().is_empty()
              && (!self.conversation.is_remote() || status == SessionStatus::Ready),
            |header| {
              header.child(
                Button::new("new-session")
                  .variant(ButtonVariant::Outline)
                  .label("New session")
                  .disabled(self.stopping || status != SessionStatus::Ready)
                  .on_click(
                    cx.listener(|this, _, window, cx| this.switch_session(None, window, cx)),
                  ),
              )
            },
          )
          .when(status.can_restart() && !active_remote, |header| {
            header.child(
              Button::new("restart-session")
                .variant(ButtonVariant::Outline)
                .label("Restart session")
                .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx))),
            )
          }),
      )
  }

  fn render_permission_card(
    &self,
    index: usize,
    card: &PermissionCard,
    cx: &mut Context<Self>,
  ) -> AnyElement {
    if let Some(line) = card.result_line() {
      return div()
        .w_full()
        .min_w_0()
        .text_color(self.theme.muted_foreground)
        .child(SelectableText::new(("transcript-item", index), line))
        .into_any_element();
    }

    let sending = card.outcome == PermissionOutcome::Sending;
    let disabled =
      sending || self.stopping || self.conversation.status() == SessionStatus::Reconnecting;
    let request_id = card.request_id;
    let buttons = card
      .options
      .iter()
      .enumerate()
      .map(|(option_index, option)| {
        let option_id = option.option_id.clone();
        let variant = if option.is_reject {
          ButtonVariant::Destructive
        } else {
          ButtonVariant::Default
        };
        Button::new(format!("permission-option-{index}-{option_index}"))
          .variant(variant)
          .label(option.name.clone())
          .disabled(disabled)
          .on_click(cx.listener(move |this, _, _, cx| {
            this.answer_permission(request_id, option_id.clone(), cx);
          }))
      })
      .collect::<Vec<_>>();

    div()
      .id(("permission-card", index))
      .role(Role::Group)
      .aria_label(format!("Permission request: {}", card.title))
      .flex()
      .flex_col()
      .gap_3()
      .w_full()
      .min_w_0()
      .p_3()
      .rounded(self.theme.radius)
      .border_1()
      .border_color(self.theme.border)
      .bg(self.theme.card)
      .text_color(self.theme.card_foreground)
      .child(
        div()
          .font_weight(FontWeight::MEDIUM)
          .child(card.title.clone()),
      )
      .children(card.diffs.iter().enumerate().map(|(file_index, diff)| {
        DiffView::new(
          format!("permission-diff-{index}-{file_index}"),
          diff.path.clone(),
          diff.content.clone(),
        )
        .new_file(diff.is_new)
      }))
      .child(
        div()
          .flex()
          .flex_wrap()
          .items_center()
          .gap_2()
          .children(buttons)
          .when(sending, |row| {
            row.child(
              div()
                .id(("permission-sending", index))
                .role(Role::Status)
                .aria_label("Sending…")
                .text_color(self.theme.muted_foreground)
                .child("Sending…"),
            )
          }),
      )
      .into_any_element()
  }

  fn render_thought(
    &self,
    index: usize,
    text: &str,
    streaming: bool,
    cx: &mut Context<Self>,
  ) -> AnyElement {
    let expanded = self.expanded_thoughts.contains(&index);
    let header_text = if streaming { "Thinking…" } else { "Thought" };
    let aria_label = if expanded {
      "Hide thinking"
    } else {
      "Show thinking"
    };
    let chevron = if expanded { "⌄" } else { "›" };

    let header = Button::new(("thought-toggle", index))
      .variant(ButtonVariant::Ghost)
      .size(ButtonSize::Xs)
      .aria_label(aria_label)
      .h_auto()
      .px_1()
      .py_0p5()
      .justify_start()
      .font_weight(FontWeight::NORMAL)
      .text_color(self.theme.muted_foreground)
      .on_click(cx.listener(move |this, _, _, cx| {
        if !this.expanded_thoughts.remove(&index) {
          this.expanded_thoughts.insert(index);
        }
        cx.notify();
      }))
      .child(
        div()
          .flex()
          .items_center()
          .gap_1()
          .text_sm()
          .child(div().flex_shrink_0().child(chevron))
          .child(div().truncate().child(header_text)),
      );

    div()
      .w_full()
      .min_w_0()
      .flex()
      .flex_col()
      .child(header)
      .when(expanded, |block| {
        block.child(
          div()
            .w_full()
            .min_w_0()
            .border_l_1()
            .border_color(self.theme.border)
            .pl_3()
            .pt_1()
            .text_color(self.theme.muted_foreground)
            .text_sm()
            .child(SelectableText::new(
              ("thought-body", index),
              text.to_owned(),
            )),
        )
      })
      .into_any_element()
  }

  fn render_tool_call(
    &self,
    index: usize,
    row: &ToolCallRow,
    cx: &mut Context<Self>,
  ) -> AnyElement {
    let status_color = match row.state {
      ToolCallState::Done => self.theme.success,
      ToolCallState::Failed => self.theme.destructive,
      ToolCallState::Running | ToolCallState::Cancelled => self.theme.muted_foreground,
    };
    let label = div()
      .flex_1()
      .min_w_0()
      .truncate()
      .child(SelectableText::new(
        ("transcript-item", index),
        row.label(&self.project),
      ));
    let status = div()
      .flex_shrink_0()
      .text_color(status_color)
      .child(row.state.label());

    if row.diffs.is_empty() {
      return div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap_3()
        .child(label)
        .child(status)
        .into_any_element();
    }

    let expanded = self.expanded_tool_diffs.contains(&index);
    let (added, removed) = diff_totals(&row.diffs);
    let summary = div()
      .flex()
      .flex_shrink_0()
      .items_center()
      .gap_1()
      .when(added > 0, |summary| {
        summary.child(
          div()
            .text_color(self.theme.success)
            .child(format!("+{added}")),
        )
      })
      .when(removed > 0, |summary| {
        summary.child(
          div()
            .text_color(self.theme.destructive)
            .child(format!("−{removed}")),
        )
      });
    let aria_label = if expanded {
      "Hide changes"
    } else {
      "Show changes"
    };
    let has_changes = added > 0 || removed > 0;
    let chevron = if expanded { "⌄" } else { "›" };
    let toggle = Button::new(("tool-diff-toggle", index))
      .variant(ButtonVariant::Ghost)
      .size(ButtonSize::Xs)
      .aria_label(aria_label)
      .h_auto()
      .px_1()
      .py_0p5()
      .justify_start()
      .font_weight(FontWeight::NORMAL)
      .text_color(self.theme.muted_foreground)
      .on_click(cx.listener(move |this, _, _, cx| {
        if !this.expanded_tool_diffs.remove(&index) {
          this.expanded_tool_diffs.insert(index);
        }
        cx.notify();
      }))
      .child(
        div()
          .flex()
          .items_center()
          .text_sm()
          .child(div().flex_shrink_0().child(chevron)),
      );

    div()
      .w_full()
      .min_w_0()
      .flex()
      .flex_col()
      .child(
        div()
          .w_full()
          .min_w_0()
          .flex()
          .items_center()
          .gap_3()
          .child(label)
          .when(has_changes, |row| row.child(summary))
          .child(toggle)
          .child(status),
      )
      .when(expanded, |section| {
        section.child(
          div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .border_l_1()
            .border_color(self.theme.border)
            .pl_3()
            .pt_1()
            .children(row.diffs.iter().enumerate().map(|(file_index, diff)| {
              DiffView::new(
                format!("tool-diff-{index}-{file_index}"),
                diff.path.clone(),
                diff.content.clone(),
              )
              .new_file(diff.is_new)
            })),
        )
      })
      .into_any_element()
  }

  fn render_item(&self, index: usize, item: &TranscriptItem, cx: &mut Context<Self>) -> AnyElement {
    match item {
      TranscriptItem::User(text) => div()
        .flex()
        .w_full()
        .justify_end()
        .child(
          div()
            .max_w(rems(36.))
            .rounded(self.theme.radius)
            .bg(self.theme.muted)
            .text_color(self.theme.foreground)
            .px_3()
            .py_2()
            .child(SelectableText::new(
              ("transcript-item", index),
              text.clone(),
            )),
        )
        .into_any_element(),
      TranscriptItem::Agent(text) => div()
        .w_full()
        .min_w_0()
        .child(Markdown::new(("transcript-item", index), text.clone()))
        .into_any_element(),
      TranscriptItem::Thought { text, streaming } => {
        self.render_thought(index, text, *streaming, cx)
      }
      TranscriptItem::Notice(text) => div()
        .w_full()
        .min_w_0()
        .text_color(self.theme.muted_foreground)
        .child(SelectableText::new(
          ("transcript-item", index),
          text.clone(),
        ))
        .into_any_element(),
      TranscriptItem::Error(text) => div()
        .w_full()
        .min_w_0()
        .text_color(self.theme.destructive)
        .child(SelectableText::new(
          ("transcript-item", index),
          text.clone(),
        ))
        .into_any_element(),
      TranscriptItem::Permission(card) => self.render_permission_card(index, card, cx),
      TranscriptItem::ToolCall(row) => self.render_tool_call(index, row, cx),
      TranscriptItem::Divider(text) => div()
        .flex()
        .items_center()
        .gap_3()
        .w_full()
        .child(div().flex_1().border_t_1().border_color(self.theme.border))
        .child(
          div()
            .flex_shrink_0()
            .text_color(self.theme.muted_foreground)
            .child(text.clone()),
        )
        .child(div().flex_1().border_t_1().border_color(self.theme.border))
        .into_any_element(),
    }
  }

  fn render_recent_sessions(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let now = SystemTime::now();
    let disabled = self.stopping || self.conversation.status() != SessionStatus::Ready;
    let rows = self.conversation.sessions().iter().map(|session| {
      let id = session.id.clone();
      let title = session
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("Untitled session");
      let time = session
        .updated_at
        .as_deref()
        .and_then(|value| relative_time(value, now));
      let label = match &time {
        Some(time) => format!("Resume {title}, {time}"),
        None => format!("Resume {title}"),
      };
      Button::new(format!("resume-{id}"))
        .variant(ButtonVariant::Ghost)
        .aria_label(label)
        .disabled(disabled)
        .w_full()
        .px_2()
        .gap_3()
        .font_weight(FontWeight::NORMAL)
        .on_click(cx.listener(move |this, _, window, cx| {
          this.switch_session(Some(id.clone()), window, cx);
        }))
        .child(div().flex_1().min_w_0().truncate().child(title.to_owned()))
        .when_some(time, |row, time| {
          row.child(
            div()
              .flex_shrink_0()
              .text_color(self.theme.muted_foreground)
              .child(time),
          )
        })
    });

    div()
      .id("recent-sessions")
      .role(Role::Group)
      .aria_label("Recent sessions")
      .flex()
      .flex_col()
      .w_full()
      .max_w(rems(36.))
      .mt_6()
      .text_left()
      .child(
        div()
          .px_2()
          .mb_1()
          .text_sm()
          .font_weight(FontWeight::MEDIUM)
          .text_color(self.theme.muted_foreground)
          .child("Recent sessions"),
      )
      .children(rows)
  }

  fn render_empty_state(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let status = self.conversation.status();
    let name = self.project_name();
    let content = div()
      .id("transcript-empty")
      .role(Role::Group)
      .aria_label("Empty conversation")
      .flex()
      .flex_col()
      .items_center()
      .gap_1()
      .w_full()
      .max_w(rems(48.))
      .px_6()
      .py_6()
      .text_center();

    let show_status = matches!(
      status,
      SessionStatus::Starting | SessionStatus::Reconnecting
    ) || (self.conversation.is_remote()
      && (self.stopping || status.can_restart()));
    let content = if show_status {
      content.child(
        div()
          .text_sm()
          .text_color(self.theme.muted_foreground)
          .child(self.status_label()),
      )
    } else {
      content
        .child(
          div()
            .text_base()
            .font_weight(FontWeight::MEDIUM)
            .text_color(self.theme.foreground)
            .child(format!("Ask {} about {name}", agent_name(self.agent))),
        )
        .child(
          div()
            .text_sm()
            .text_color(self.theme.muted_foreground)
            .child("Enter to send, Shift+Enter for a new line."),
        )
        .when(!self.conversation.sessions().is_empty(), |content| {
          content.child(self.render_recent_sessions(cx))
        })
    };

    div()
      .flex()
      .flex_col()
      .flex_1()
      .min_h_0()
      .justify_center()
      .child(
        ScrollArea::new("empty-conversation", "Conversation")
          .w_full()
          .child(div().flex().justify_center().w_full().child(content)),
      )
  }

  fn render_transcript(&self, cx: &mut Context<Self>) -> impl IntoElement {
    if self.conversation.items().is_empty() {
      return self.render_empty_state(cx).into_any_element();
    }
    let items = self
      .conversation
      .items()
      .iter()
      .enumerate()
      .map(|(index, item)| self.render_item(index, item, cx))
      .collect::<Vec<_>>();

    div()
      .relative()
      .flex()
      .flex_col()
      .flex_1()
      .min_h_0()
      .child(
        ScrollArea::new("transcript", "Conversation")
          .handle(self.scroll.clone())
          .flex_1()
          .min_h_0()
          .child(
            div().flex().flex_col().items_center().w_full().child(
              SelectionArea::new("transcript-selection", "Conversation transcript")
                .flex()
                .flex_col()
                .gap_4()
                .w_full()
                .max_w(rems(48.))
                .px_6()
                .py_6()
                .children(items),
            ),
          ),
      )
      .into_any_element()
  }

  fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let can_send = self.can_send(cx);
    let working = self.conversation.status() == SessionStatus::Working;
    let border = if self.composer_focused {
      self.theme.ring
    } else {
      self.theme.border
    };
    let action_button = if working {
      Button::new("stop-turn")
        .disabled(self.stopping)
        .variant(ButtonVariant::Outline)
        .label("Stop")
        .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
    } else {
      Button::new("send-prompt")
        .label("Send")
        .disabled(!can_send)
        .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
    };

    div()
      .flex()
      .flex_col()
      .items_center()
      .w_full()
      .flex_shrink_0()
      .child(
        div()
          .flex()
          .flex_col()
          .w_full()
          .max_w(rems(48.))
          .px_6()
          .pt_2()
          .pb_4()
          .child(
            div()
              .id("composer")
              .role(Role::Group)
              .aria_label("Message composer")
              .flex()
              .items_end()
              .gap_2()
              .w_full()
              .p_2()
              .rounded(self.theme.radius)
              .border_1()
              .border_color(border)
              .bg(self.theme.card)
              .text_color(self.theme.card_foreground)
              .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                  this.stop(cx);
                }
              }))
              .child(div().flex_1().min_w_0().child(
                Textarea::new(&self.composer).bordered(false).aria_label(
                  if self.agent.is_none() && self.remote_host().is_some() {
                    "Message agent".to_owned()
                  } else {
                    format!("Message {}", agent_name(self.agent))
                  },
                ),
              ))
              .child(action_button),
          ),
      )
  }
}

impl Render for ProjectView {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    div()
      .flex()
      .flex_col()
      .size_full()
      .bg(self.theme.background)
      .text_color(self.theme.foreground)
      .text_sm()
      .child(self.render_header(cx))
      .child(self.render_transcript(cx))
      .child(self.render_composer(cx))
  }
}

fn diff_totals(diffs: &[FileChange]) -> (usize, usize) {
  diffs.iter().fold((0, 0), |(added, removed), diff| {
    match diff.content.as_ref() {
      DiffContent::Hunks {
        added: file_added,
        removed: file_removed,
        ..
      } => (added + file_added, removed + file_removed),
      DiffContent::TooLarge => (added, removed),
    }
  })
}
