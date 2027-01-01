// Vendored from ruxtui 0.4.1: src/components/tooltip.rs
// License: Apache-2.0 (see crates/ui/licenses/ruxtui/LICENSE and NOTICE)
// Modified for Plintel: replace the 10x5 triangle arrow with Nova's 10px rotated rounded-square arrow.
use gpui_kit::{
  AnyElement, App, Bounds, ElementId, FocusHandle, IntoElement, MouseButton, ParentElement, Pixels,
  RenderOnce, Role, SharedString, Styled, Window, deferred, div, prelude::*, px, svg,
};

use super::{
  focus,
  overlay::{self, Align, Placement, Side},
};
use ruxtui::{
  ActiveTheme,
  tokens::{TextToken as _, space, text},
};

const MAX_WIDTH: f32 = 320.;
/// Side length of Nova's rotated square arrow (`size-2.5`).
const ARROW_SIZE: f32 = 10.;
/// Bounding box of a square of side `ARROW_SIZE` rotated 45 degrees.
const ARROW_EXTENT: f32 = ARROW_SIZE * std::f32::consts::SQRT_2;
const ARROW_HALF: f32 = ARROW_EXTENT / 2.;
/// Distance from the trigger to the bubble edge; half the arrow layout size.
const ARROW_GAP: f32 = ARROW_SIZE / 2.;
/// Nova shifts the rotated arrow 2px into the bubble (`-50% - 2px`).
const ARROW_INSET: f32 = 2.;
/// Room above the trigger for the arrow and three lines of text.
const CLEARANCE: f32 = 72.;
const WINDOW_MARGIN: f32 = 4.;

const ARROW: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 14.142 14.142"><path d="M8.485 1.414 L12.728 5.657 A2 2 0 0 1 12.728 8.485 L8.485 12.728 A2 2 0 0 1 5.657 12.728 L1.414 8.485 A2 2 0 0 1 1.414 5.657 L5.657 1.414 A2 2 0 0 1 8.485 1.414 Z"/></svg>"#;

struct State {
  /// Only tells whether focus is inside. It is never a tab stop.
  focus: FocusHandle,
  hovered: bool,
  dismissed: bool,
}

/// Short hint for a control, shown on hover and on keyboard focus.
///
/// Wraps the control it describes. It appears above it, or below when there is no
/// room, and Escape or a click hides it. Do not put essential information here:
/// touch users may never see it.
#[derive(IntoElement)]
pub struct Tooltip {
  id: ElementId,
  text: SharedString,
  side: Option<Side>,
  children: Vec<AnyElement>,
}

impl Tooltip {
  /// Creates a tooltip. The `id` must be unique in the window.
  pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
    Self {
      id: id.into(),
      text: text.into(),
      side: None,
      children: Vec::new(),
    }
  }

  /// Sets the side where it appears, for a control whose neighbors are above and below.
  pub fn side(mut self, side: Side) -> Self {
    self.side = Some(side);
    self
  }
}

impl ParentElement for Tooltip {
  fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
    self.children.extend(elements);
  }
}

fn arrow(side: Side, trigger: Bounds<Pixels>, cx: &App) -> impl IntoElement {
  let width = trigger.size.width;
  let height = trigger.size.height;
  let center_x = width / 2.;
  let center_y = height / 2.;
  let distance = px(ARROW_GAP + ARROW_INSET);
  let (x, y) = match side {
    Side::Top => (center_x, px(0.) - distance),
    Side::Bottom => (center_x, height + distance),
    Side::Left => (px(0.) - distance, center_y),
    Side::Right => (width + distance, center_y),
  };
  svg()
    .data(ARROW)
    .absolute()
    .top(y - px(ARROW_HALF))
    .left(x - px(ARROW_HALF))
    .size(px(ARROW_EXTENT))
    .text_color(cx.theme().colors.foreground)
}

fn bubble(text: SharedString, side: Side, trigger: Bounds<Pixels>, cx: &App) -> impl IntoElement {
  let theme = cx.theme();
  let content = div()
    .id("tooltip")
    .role(Role::Tooltip)
    .aria_label(text.clone())
    .debug_selector(|| "ruxtui-tooltip".into())
    .max_w(px(MAX_WIDTH))
    .px(space::MD)
    .py(px(6.))
    .rounded(theme.radius_sm())
    .bg(theme.colors.foreground)
    .text_color(theme.colors.background)
    .text_token(text::XS)
    .child(text);
  let placement = Placement {
    gap: px(ARROW_GAP),
    margin: px(WINDOW_MARGIN),
    ..Placement::new(side, Align::Center)
  };
  overlay::attach(trigger, placement, overlay::TOOLTIP_LAYER, content)
}

impl RenderOnce for Tooltip {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| State {
      focus: cx.focus_handle(),
      hovered: false,
      dismissed: false,
    });
    let focus = state.read(cx).focus.clone();
    let focused = focus::is_visible_within(&focus, window, cx);
    let visible = state.update(cx, |state, _| {
      let wanted = state.hovered || focused;
      state.dismissed &= wanted;
      wanted && !state.dismissed
    });

    let dismiss = {
      let state = state.clone();
      move |cx: &mut App| {
        state.update(cx, |state, cx| {
          state.dismissed = true;
          cx.notify();
        });
      }
    };
    let (wrapper, trigger) = overlay::trigger(&self.id, self.children, window, cx);
    wrapper
      .id(self.id)
      .debug_selector(|| "ruxtui-tooltip-trigger".into())
      .track_focus(&focus)
      .on_hover(move |hovered, _, cx| {
        state.update(cx, |state, cx| {
          state.hovered = *hovered;
          cx.notify();
        });
      })
      .capture_any_mouse_down({
        let dismiss = dismiss.clone();
        move |event, _, cx| {
          if event.button == MouseButton::Left {
            dismiss(cx);
          }
        }
      })
      .when(visible, |this| {
        this.on_key_down(move |event, _, cx| {
          if event.keystroke.key == "escape" {
            dismiss(cx);
            cx.stop_propagation();
          }
        })
      })
      .when(visible, |this| {
        let above_or_below = if trigger.top() >= px(CLEARANCE) {
          Side::Top
        } else {
          Side::Bottom
        };
        let side = self.side.unwrap_or(above_or_below);
        let arrow = div()
          .absolute()
          .top_0()
          .left_0()
          .child(arrow(side, trigger, cx));
        this
          .child(deferred(arrow).with_priority(overlay::TOOLTIP_LAYER))
          .child(bubble(self.text, side, trigger, cx))
      })
  }
}
