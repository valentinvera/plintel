//! The project conversation view: header, transcript and composer.

use std::path::PathBuf;

use futures::StreamExt;
use gpui_kit::base::input::InputEvent;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use plintel_acp::{AcpClient, AcpConfig, AcpEvent, PermissionAnswer};
use plintel_app::conversation::{Conversation, EventEffect, SessionStatus, TranscriptItem};
use plintel_ui::components::button::{Button, ButtonVariant};
use plintel_ui::components::scroll_area::ScrollArea;
use plintel_ui::components::selection::{SelectableText, SelectionArea};
use plintel_ui::components::textarea::{Textarea, TextareaState};
use plintel_ui::components::tooltip::Tooltip;
use plintel_ui::theme::{ThemeMode, ThemeTokens};

pub(super) enum ProjectViewEvent {
  Back,
}

impl EventEmitter<ProjectViewEvent> for ProjectView {}

pub(super) struct ProjectView {
  theme: ThemeTokens,
  project: PathBuf,
  opencode: Option<PathBuf>,
  conversation: Conversation,
  client: Option<AcpClient>,
  generation: u64,
  composer: Entity<TextareaState>,
  composer_focused: bool,
  scroll: ScrollHandle,
  _subscriptions: Vec<Subscription>,
}

impl ProjectView {
  pub(super) fn new(
    mode: ThemeMode,
    project: PathBuf,
    opencode: Option<PathBuf>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    let has_opencode = opencode.is_some();
    let conversation = if has_opencode {
      Conversation::new()
    } else {
      Conversation::not_installed()
    };
    let composer = cx.new(|cx| {
      TextareaState::new(window, cx)
        .rows(3)
        .submit_on_enter(true)
        .placeholder("Message OpenCode…")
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
      opencode,
      conversation,
      client: None,
      generation: 1,
      composer,
      composer_focused: false,
      scroll: ScrollHandle::new(),
      _subscriptions: subscriptions,
    };
    if has_opencode {
      view.start_session(cx);
    }
    cx.focus_view(&view.composer, window);
    view
  }

  fn start_session(&mut self, cx: &mut Context<Self>) {
    let Some(program) = self.opencode.clone() else {
      return;
    };
    let config = AcpConfig {
      program,
      args: vec!["acp".into()],
      cwd: self.project.clone(),
    };
    let generation = self.generation;

    cx.spawn(async move |view, cx| {
      tracing::info!("starting OpenCode ACP session");
      let started = cx
        .background_spawn(async move { AcpClient::start(config) })
        .await;
      let (client, mut stream) = match started {
        Ok(started) => started,
        Err(error) => {
          tracing::warn!(%error, "OpenCode failed to start");
          let _ = view.update(cx, |this, cx| {
            if this.generation != generation {
              return;
            }
            this
              .conversation
              .apply_event(AcpEvent::Error(format!("Couldn't start OpenCode: {error}")));
            this.conversation.apply_event(AcpEvent::Exited);
            cx.notify();
          });
          return;
        }
      };

      let installed = view
        .update(cx, |this, cx| {
          if this.generation != generation {
            return false;
          }
          this.client = Some(client);
          cx.notify();
          true
        })
        .unwrap_or(false);
      if !installed {
        return;
      }

      tracing::info!("OpenCode ACP session started");
      while let Some(event) = stream.next().await {
        let alive = view
          .update(cx, |this, cx| {
            if this.generation != generation {
              return false;
            }
            let follow = this.is_at_bottom();
            let effect = this.conversation.apply_event(event);
            if follow {
              this.scroll.scroll_to_bottom();
            }
            if let EventEffect::DeclinePermission(request_id) = effect
              && let Some(client) = this.client.as_ref()
              && let Err(error) = client.respond_permission(request_id, PermissionAnswer::Cancelled)
            {
              tracing::warn!(%error, "failed to decline permission request");
            }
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
        this.conversation.apply_event(AcpEvent::Exited);
        cx.notify();
      });
      tracing::info!("OpenCode ACP session stream closed");
    })
    .detach();
  }

  fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.opencode.is_none() {
      return;
    }
    self.generation = self.generation.wrapping_add(1);
    self.client = None;
    self.conversation.restart();
    self.scroll.scroll_to_bottom();
    tracing::info!("restarting OpenCode ACP session");
    self.start_session(cx);
    cx.focus_view(&self.composer, window);
    cx.notify();
  }

  fn is_at_bottom(&self) -> bool {
    // Layout rounding can leave a fraction of a pixel above the end.
    self.scroll.offset().y + self.scroll.max_offset().y <= px(1.)
  }

  fn can_send(&self, cx: &Context<Self>) -> bool {
    self.conversation.status() == SessionStatus::Ready
      && !self.composer.read(cx).value().trim().is_empty()
  }

  fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if !self.can_send(cx) {
      return;
    }
    let text = self.composer.read(cx).value().to_string();
    let result = match self.client.as_ref() {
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
      SessionStatus::Starting => self.theme.muted_foreground,
      SessionStatus::Ready => self.theme.success,
      SessionStatus::Working => self.theme.warning,
      SessionStatus::AuthRequired | SessionStatus::NotInstalled | SessionStatus::Exited => {
        self.theme.destructive
      }
    }
  }

  fn status_text_color(&self) -> Hsla {
    match self.conversation.status() {
      SessionStatus::Starting | SessionStatus::Ready | SessionStatus::Working => {
        self.theme.muted_foreground
      }
      SessionStatus::AuthRequired | SessionStatus::NotInstalled | SessionStatus::Exited => {
        self.theme.destructive
      }
    }
  }

  fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let name = self
      .project
      .file_name()
      .unwrap_or(self.project.as_os_str())
      .to_string_lossy()
      .into_owned();
    let status = self.conversation.status();
    let status_text = status.label();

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
                  Tooltip::new("project-name-tooltip", self.project.display().to_string()).child(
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
                  .aria_label(status_text)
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
          .when(status.can_restart(), |header| {
            header.child(
              Button::new("restart-session")
                .variant(ButtonVariant::Outline)
                .label("Restart session")
                .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx))),
            )
          }),
      )
  }

  fn render_item(&self, index: usize, item: &TranscriptItem) -> AnyElement {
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
        .child(SelectableText::new(
          ("transcript-item", index),
          text.clone(),
        ))
        .into_any_element(),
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

  fn render_empty_state(&self) -> impl IntoElement {
    let status = self.conversation.status();
    let name = self
      .project
      .file_name()
      .unwrap_or(self.project.as_os_str())
      .to_string_lossy()
      .into_owned();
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
      .text_center();

    let content = if status == SessionStatus::Starting {
      content.child(
        div()
          .text_sm()
          .text_color(self.theme.muted_foreground)
          .child(status.label()),
      )
    } else {
      content
        .child(
          div()
            .text_base()
            .font_weight(FontWeight::MEDIUM)
            .text_color(self.theme.foreground)
            .child(format!("Ask OpenCode about {name}")),
        )
        .child(
          div()
            .text_sm()
            .text_color(self.theme.muted_foreground)
            .child("Enter to send, Shift+Enter for a new line."),
        )
    };

    div()
      .absolute()
      .inset_0()
      .flex()
      .items_center()
      .justify_center()
      .child(content)
  }

  fn render_transcript(&self) -> impl IntoElement {
    let items = self
      .conversation
      .items()
      .iter()
      .enumerate()
      .map(|(index, item)| self.render_item(index, item))
      .collect::<Vec<_>>();
    let is_empty = items.is_empty();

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
      .when(is_empty, |transcript| {
        transcript.child(self.render_empty_state())
      })
  }

  fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
    let can_send = self.can_send(cx);
    let border = if self.composer_focused {
      self.theme.ring
    } else {
      self.theme.border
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
              .child(
                div().flex_1().min_w_0().child(
                  Textarea::new(&self.composer)
                    .bordered(false)
                    .aria_label("Message OpenCode"),
                ),
              )
              .child(
                Button::new("send-prompt")
                  .label("Send")
                  .disabled(!can_send)
                  .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
              ),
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
      .child(self.render_transcript())
      .child(self.render_composer(cx))
  }
}
