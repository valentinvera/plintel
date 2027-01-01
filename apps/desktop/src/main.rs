//! Startup pattern adapted from GPUI Kit Getting Started (Apache-2.0 examples):
//! https://gpui-kit.com/docs/getting-started
use gpui_kit::*;
use plintel_ui::components::badge::{Badge, BadgeVariant};
use plintel_ui::components::button::{Button, ButtonVariant};
use plintel_ui::components::dialog::{
  DialogHandle, dialog_action, dialog_close, dialog_description, dialog_footer, dialog_header,
  dialog_popup, dialog_title, dialog_with,
};
use plintel_ui::components::input::{Input, InputState};
use plintel_ui::components::scroll_area::{ScrollArea, ScrollAxes};
use plintel_ui::components::selection::{SelectableText, SelectionArea};
use plintel_ui::components::tabs::{Tab, Tabs, tabs_content};
use plintel_ui::components::textarea::{Textarea, TextareaState};
use plintel_ui::components::tooltip::Tooltip;
use plintel_ui::theme::ThemeMode;

const BUTTONS: [(&str, &str, ButtonVariant); 6] = [
  ("showcase-button-default", "Default", ButtonVariant::Default),
  (
    "showcase-button-destructive",
    "Destructive",
    ButtonVariant::Destructive,
  ),
  ("showcase-button-outline", "Outline", ButtonVariant::Outline),
  (
    "showcase-button-secondary",
    "Secondary",
    ButtonVariant::Secondary,
  ),
  ("showcase-button-ghost", "Ghost", ButtonVariant::Ghost),
  ("showcase-button-link", "Link", ButtonVariant::Link),
];

const BADGES: [(&str, BadgeVariant); 6] = [
  ("Default", BadgeVariant::Default),
  ("Secondary", BadgeVariant::Secondary),
  ("Destructive", BadgeVariant::Destructive),
  ("Outline", BadgeVariant::Outline),
  ("Ghost", BadgeVariant::Ghost),
  ("Link", BadgeVariant::Link),
];

const TYPOGRAPHY_WEIGHTS: [(&str, FontWeight); 6] = [
  ("400", FontWeight::NORMAL),
  ("500", FontWeight::MEDIUM),
  ("600", FontWeight::SEMIBOLD),
  ("700", FontWeight::BOLD),
  ("800", FontWeight::EXTRA_BOLD),
  ("900", FontWeight::BLACK),
];

struct Showcase {
  input: Entity<InputState>,
  textarea: Entity<TextareaState>,
  selected_tab: SharedString,
  dialog: DialogHandle,
}

impl Showcase {
  fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("you@example.com"));
    let textarea = cx.new(|cx| {
      TextareaState::new(window, cx)
        .rows(4)
        .placeholder("Write a message")
    });
    Self {
      input,
      textarea,
      selected_tab: "account".into(),
      dialog: DialogHandle::new(false),
    }
  }
}

impl Render for Showcase {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let selected = self.selected_tab.clone();
    let view = cx.entity();
    let dialog = self.dialog.clone();
    let dialog_trigger_handle = dialog.clone();
    let dialog_popup_handle = dialog.clone();

    div()
      .id("showcase-root")
      .size_full()
      .overflow_y_scroll()
      .flex()
      .flex_col()
      .gap_3()
      .p_6()
      .child("Plintel — GPUI probe; product flows not implemented yet")
      .child(
        div()
          .flex()
          .flex_col()
          .gap_1()
          .child("Typography")
          .children(TYPOGRAPHY_WEIGHTS.into_iter().map(|(weight, font_weight)| {
            div()
              .font_family("Geist")
              .font_weight(font_weight)
              .child(format!("Geist {weight} The quick brown fox"))
          })),
      )
      .child(
        div().flex().flex_wrap().gap_2().children(
          BUTTONS
            .into_iter()
            .map(|(id, label, variant)| Button::new(id).variant(variant).label(label)),
        ),
      )
      .child(
        div()
          .flex()
          .gap_4()
          .child(
            div()
              .w(px(280.))
              .child(Input::new(&self.input).aria_label("Email address")),
          )
          .child(
            div()
              .w(px(280.))
              .child(Textarea::new(&self.textarea).aria_label("Message")),
          ),
      )
      .child(
        div().flex().flex_wrap().gap_2().children(
          BADGES
            .into_iter()
            .map(|(label, variant)| Badge::new(label).variant(variant)),
        ),
      )
      .child(
        div()
          .flex()
          .items_center()
          .gap_4()
          .child(
            Tooltip::new("showcase-tooltip", "Nova tooltip").child(
              Button::new("showcase-tooltip-button")
                .variant(ButtonVariant::Outline)
                .label("Hover for tooltip"),
            ),
          )
          .child(
            Button::new("showcase-dialog-open")
              .variant(ButtonVariant::Outline)
              .label("Open Dialog")
              .on_click(move |_, window, cx| dialog_trigger_handle.open(window, cx)),
          ),
      )
      .child(
        div()
          .flex()
          .flex_col()
          .gap_2()
          .child(
            Tabs::new("showcase-tabs")
              .selected(selected.clone())
              .item(Tab::new("showcase-tab-account", "account", "Account"))
              .item(Tab::new("showcase-tab-password", "password", "Password"))
              .on_change(move |value, _, cx| {
                let next = value.clone();
                view.update(cx, |this, cx| {
                  this.selected_tab = next;
                  cx.notify();
                });
              }),
          )
          .child(
            tabs_content("showcase-tabs-content", selected.clone(), cx).child(
              if selected.as_ref() == "account" {
                "Account settings"
              } else {
                "Password settings"
              },
            ),
          ),
      )
      .child(
        ScrollArea::new("showcase-scroll", "Scroll area demo")
          .axes(ScrollAxes::Both)
          .w(px(420.))
          .h(px(140.))
          .child(
            SelectionArea::new("showcase-scroll-selection", "Scroll area content")
              .w(px(520.))
              .p_3()
              .flex()
              .flex_col()
              .gap_1()
              .children((1..=30).map(|line| {
                SelectableText::new(
                  format!("showcase-scroll-line-{line}"),
                  format!("Scroll area line {line}"),
                )
              })),
          ),
      )
      .child(dialog_with(
        "showcase-dialog",
        &dialog,
        move |_, cx| {
          dialog_popup("showcase-dialog-popup", "Confirm action", cx)
            .child(dialog_close("showcase-dialog-close", cx))
            .child(
              dialog_header(cx)
                .child(dialog_title("showcase-dialog-title", cx).child("Confirm action"))
                .child(
                  dialog_description("showcase-dialog-description", cx)
                    .child("This dialog is built from plintel_ui components."),
                ),
            )
            .child(
              dialog_footer(cx)
                .child(
                  dialog_action("showcase-dialog-cancel", &dialog_popup_handle)
                    .variant(ButtonVariant::Outline)
                    .label("Cancel"),
                )
                .child(
                  dialog_action("showcase-dialog-confirm", &dialog_popup_handle).label("Confirm"),
                ),
            )
        },
        window,
        cx,
      ))
  }
}

fn main() {
  tracing_subscriber::fmt()
    .with_env_filter(
      tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
    )
    .init();

  gpui_kit::application()
    .with_assets(plintel_ui::assets::Assets)
    .run(|cx| {
      plintel_ui::init(cx, ThemeMode::Light);
      gpui_kit::open_window(Default::default(), cx, |window, cx| {
        cx.new(|cx| Showcase::new(window, cx))
      })
      .detach_and_log_err(cx);
    });
}
