// Vendored from ruxtui 0.4.1: src/components/focus.rs
// License: Apache-2.0 (see crates/ui/licenses/ruxtui/LICENSE and NOTICE)
// Modified for Plintel: keep only the focus helpers used by the vendored tooltip and scroll area.

use gpui_kit::{
  App, Div, ElementId, FocusHandle, InteractiveElement as _, Pixels, Stateful, Styled, Window, div,
  px,
};

const RING_WIDTH: f32 = 3.;
const CONTROL_BORDER: f32 = 1.;

/// Focus handle that outlives the frame, keyed by the control's id.
pub(super) fn handle(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
  window
    .use_keyed_state(id.clone(), cx, |_, cx| {
      cx.focus_handle().tab_index(0).tab_stop(true)
    })
    .read(cx)
    .clone()
}

/// Gives focus to a control, like `track_focus`.
pub(super) fn track(control: Stateful<Div>, handle: &FocusHandle, _cx: &App) -> Stateful<Div> {
  control.track_focus(handle)
}

pub(super) fn is_visible(handle: &FocusHandle, window: &Window) -> bool {
  handle.is_focused(window) && window.last_input_was_keyboard()
}

/// Whether something inside `handle` has visible focus.
pub(super) fn is_visible_within(handle: &FocusHandle, window: &Window, cx: &App) -> bool {
  handle.contains_focused(window, cx) && window.last_input_was_keyboard()
}

/// Ring around a control with a 1px border.
pub(super) fn ring(color: gpui_kit::Hsla, control_radius: Pixels) -> Div {
  div()
    .absolute()
    .inset(px(-RING_WIDTH - CONTROL_BORDER))
    .rounded(control_radius + px(RING_WIDTH))
    .border(px(RING_WIDTH))
    .border_color(color)
}
