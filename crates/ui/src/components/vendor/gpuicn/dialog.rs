// Vendored from gpuicn 0.18.3: registry/dialog/dialog.rs
// License: MIT
// Modified for Plintel: use Nova title leading-none and dialog surface without shadow.
//! Nova modal surfaces using Kit's dialog host and caller-owned handles.
#[doc(hidden)]
pub mod modal_focus;
pub use gpui_kit::base::{Dialog, DialogChangeReason, DialogHandle};
use gpui_kit::{
  AnyElement, App, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
  ParentElement, SharedString, Stateful, StatefulInteractiveElement as _, Styled, Window, div, px,
  svg,
};
use gpuicn::theme::{
  UiText, UiTheme,
  locale::{self, DirectionalStyled as _},
  presence,
  primitives::{dismiss, text},
};

use super::button::{Button, ButtonSize, ButtonVariant};

#[derive(Clone, Copy)]
#[doc(hidden)]
pub enum DialogControlAction {
  Cancel,
  Confirm,
}

/// A styled dialog button that routes its action through its own dialog tree.
#[derive(IntoElement)]
pub struct DialogControl {
  button: Button,
  action: DialogControlAction,
  anchor_key: &'static str,
  anchor_id: ElementId,
}

impl DialogControl {
  #[doc(hidden)]
  pub fn new(
    id: impl Into<ElementId>,
    action: DialogControlAction,
    anchor_key: &'static str,
  ) -> Self {
    let id = id.into();
    Self {
      button: Button::new(id.clone()),
      action,
      anchor_key,
      anchor_id: id,
    }
  }

  /// Sets the visual variant.
  pub fn variant(mut self, variant: ButtonVariant) -> Self {
    self.button = self.button.variant(variant);
    self
  }

  /// Sets the visual size.
  pub fn size(mut self, size: ButtonSize) -> Self {
    self.button = self.button.size(size);
    self
  }

  /// Prevents activation and removes the button from tab order.
  pub fn disabled(mut self, disabled: bool) -> Self {
    self.button = self.button.disabled(disabled);
    self
  }

  /// Sets the accessible name for icon or custom content.
  pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
    self.button = self.button.aria_label(label);
    self
  }

  /// Adds visible text and uses it as the accessible name.
  pub fn label(mut self, label: impl Into<SharedString>) -> Self {
    self.button = self.button.label(label);
    self
  }
}

impl ParentElement for DialogControl {
  fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
    self.button.extend(elements);
  }
}

impl Styled for DialogControl {
  fn style(&mut self) -> &mut gpui_kit::StyleRefinement {
    self.button.style()
  }
}

impl gpui_kit::RenderOnce for DialogControl {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let anchor = window
      .use_keyed_state((self.anchor_id, self.anchor_key), cx, |_, cx| {
        cx.focus_handle()
      })
      .read(cx)
      .clone();
    let dispatch_from = anchor.clone();
    let action = self.action;

    self
      .button
      .child(div().absolute().size_0().track_focus(&anchor))
      .on_click(move |_, window, cx| match action {
        DialogControlAction::Cancel => {
          dispatch_from.dispatch_action(&gpui_kit::base::actions::Cancel, window, cx)
        }
        DialogControlAction::Confirm => dispatch_from.dispatch_action(
          &gpui_kit::base::actions::Confirm { secondary: false },
          window,
          cx,
        ),
      })
  }
}

/// Like [`dialog`], but builds the popup only while the dialog is open.
///
/// Keep the host mounted while closed so it can return focus; `build` runs
/// only on frames where `handle` is open, so a closed dialog costs no more
/// than its focus bookkeeping. Prefer this over [`dialog`] whenever the
/// content takes work to build.
pub fn dialog_with<E: IntoElement>(
  id: impl Into<ElementId>,
  handle: &DialogHandle,
  build: impl FnOnce(&mut Window, &mut App) -> E,
  window: &mut Window,
  cx: &mut App,
) -> Dialog {
  let popup = lazy_popup(handle, build, window, cx);
  dialog(id, handle, popup, window, cx)
}

/// The popup `build` returns while `handle` is open, and an empty element
/// while it is closed.
#[doc(hidden)]
pub fn lazy_popup<E: IntoElement>(
  handle: &DialogHandle,
  build: impl FnOnce(&mut Window, &mut App) -> E,
  window: &mut Window,
  cx: &mut App,
) -> gpui_kit::AnyElement {
  if handle.is_open() {
    build(window, cx).into_any_element()
  } else {
    div().into_any_element()
  }
}

/// Keep the host mounted while closed so it can restore focus after dismissal.
///
/// The caller builds `popup` on every frame, open or closed; use
/// [`dialog_with`] to build it only while the dialog is open.
pub fn dialog(
  id: impl Into<ElementId>,
  handle: &DialogHandle,
  popup: impl IntoElement,
  window: &mut Window,
  cx: &mut App,
) -> Dialog {
  let id = id.into();
  let open = handle.is_open();
  let focus = modal_focus::prepare(id.clone(), open, window, cx);
  let scope = modal_focus::ModalFocus::new(id.clone());
  // Kit removes the popup when the handle closes, so only the entrance is
  // animated: a fade with a short rise, as in shadcn's `zoom-in-95`.
  let entrance = presence((id.clone(), "presence"), open, window, cx).progress;
  let t = UiTheme::read(cx).clone();
  let popup = dismiss::on_escape(scope.trap(div(), true), |window, cx| {
    window.dispatch_action(Box::new(gpui_kit::base::actions::Cancel), cx);
    true
  })
  .id(id.clone())
  .track_focus(&focus)
  // The popup sets its own width: `dialog_popup` caps it at 384 px, and a
  // wider sheet overrides that with its own `max_w`.
  .w_full()
  .relative()
  .top(t.space(2.) * (1. - entrance))
  .opacity(entrance)
  .child(scope.boundary(false))
  .child(scope.boundary(true))
  .child(modal_viewport((id.clone(), "viewport"), popup, window, cx));
  Dialog::new(cx)
    .handle(handle.clone())
    .close_on_escape(false)
    .flex()
    .items_center()
    .justify_center()
    .p(t.space(4.))
    .backdrop(dismiss_backdrop(cx).opacity(entrance))
    .popup(popup)
    // Enter in an arbitrary child must not dismiss an unfinished form.
    .on_ok(|_, _, _| false)
}
/// Keeps a modal's full content reachable even in a short window.
///
/// The wheel reaches this viewport only through surfaces that use
/// `block_mouse_except_scroll()`, as `dialog_popup` does; a custom surface
/// that calls `occlude()` hides the wheel from it and stays clipped.
#[doc(hidden)]
pub fn modal_viewport(
  id: impl Into<ElementId>,
  popup: impl IntoElement,
  window: &Window,
  cx: &App,
) -> Stateful<Div> {
  div()
    .id(id)
    .max_h((window.viewport_size().height - UiTheme::read(cx).space(8.)).max(px(0.)))
    .overflow_y_scroll()
    .w_full()
    .flex()
    .flex_col()
    .items_center()
    .child(popup)
}

/// A keyboard-accessible button opening the caller's handle.
pub fn dialog_trigger(id: impl Into<ElementId>, handle: &DialogHandle) -> Button {
  let handle = handle.clone();
  Button::new(id)
    .variant(ButtonVariant::Outline)
    .on_click(move |_, window, cx| handle.open(window, cx))
}
/// Full-window modal backdrop.
pub fn dialog_backdrop(cx: &App) -> Div {
  div()
    .absolute()
    .inset_0()
    .bg(UiTheme::read(cx).colors.overlay)
    .occlude()
}
/// A backdrop that dismisses its dialog when pressed. The occluding backdrop
/// hides the press from Kit's host, so it routes Cancel through the dialog's
/// veto callback itself.
#[doc(hidden)]
pub fn dismiss_backdrop(cx: &App) -> Div {
  dialog_backdrop(cx).on_mouse_down(MouseButton::Left, |_, window, cx| {
    window.dispatch_action(Box::new(gpui_kit::base::actions::Cancel), cx);
    cx.stop_propagation();
  })
}
/// Stacked dialog heading content.
pub fn dialog_header(cx: &App) -> Div {
  div().flex().flex_col().gap(UiTheme::read(cx).space(2.))
}
/// Inset action footer.
pub fn dialog_footer(cx: &App) -> Div {
  let t = UiTheme::read(cx);
  div()
    .mx(-t.space(4.))
    .mb(-t.space(4.))
    .flex_row_in(t.direction)
    .justify_end()
    .gap(t.space(2.))
    .rounded_b(t.radius.xl)
    .border_t_1()
    .border_color(t.colors.border)
    .bg(t.colors.muted.opacity(0.5))
    .p(t.space(4.))
}
/// Named popup surface with modal Tab traversal, including caller-owned inputs.
///
/// It is at most 384 px wide; call `.max_w(..)` on it for a wider sheet.
pub fn dialog_popup(
  id: impl Into<ElementId>,
  label: impl Into<SharedString>,
  cx: &App,
) -> Stateful<Div> {
  let t = UiTheme::read(cx);
  let id = id.into();
  let popup = div()
    .id(id)
    .aria_label(label)
    // Blocks clicks and hover behind the surface but lets the wheel reach
    // the host's `modal_viewport`, which `occlude` would hide it from.
    .block_mouse_except_scroll()
    .w_full()
    .min_w(px(0.))
    .max_w(t.space(96.))
    .flex()
    .flex_col()
    .gap(t.space(4.))
    .p(t.space(4.));
  // The host's viewport scrolls a tall dialog; the surface itself never does,
  // so there is one scroll container and the footer stays with the content.
  let popup = text::sm(popup, t);
  let popup = if t.direction.is_rtl() {
    popup.text_align(gpui_kit::TextAlign::Right)
  } else {
    popup
  };
  popup
    .rounded(t.radius.xl)
    .border_1()
    .border_color(t.control().surface_border)
    .bg(t.colors.popover)
    .text_color(t.colors.popover_foreground)
}
/// Medium-weight dialog title.
pub fn dialog_title(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
  let t = UiTheme::read(cx);
  text::control(div().id(id), t, t.text(16.))
    .line_height(t.text(16.))
    .role(gpui_kit::Role::Heading)
    .aria_level(2)
    .font_family(t.fonts.heading.clone())
    .font_weight(FontWeight::MEDIUM)
    .text_color(t.colors.popover_foreground)
}
/// Muted dialog description.
pub fn dialog_description(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
  let t = UiTheme::read(cx);
  text::muted(div().id(id), t)
}
/// Icon-only close control; Kit routes Cancel through the owning dialog's veto callback.
pub fn dialog_close(id: impl Into<ElementId>, cx: &App) -> DialogControl {
  let t = UiTheme::read(cx);
  DialogControl::new(
    id,
    DialogControlAction::Cancel,
    "gpuicn-dialog-close-anchor",
  )
  .aria_label(locale::text(cx, UiText::Close))
  .variant(ButtonVariant::Ghost)
  .size(ButtonSize::IconSm)
  .absolute()
  .top(t.space(2.))
  .inset_end(t.direction, t.space(2.))
  .child(
    svg()
      .data(CLOSE_ICON)
      .size(t.space(4.))
      .text_color(t.colors.popover_foreground),
  )
}
const CLOSE_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18" /><path d="m6 6 12 12" /></svg>"#;

/// Create form actions with `Button`; close the handle after successful validation.
pub fn dialog_action(id: impl Into<ElementId>, handle: &DialogHandle) -> Button {
  let handle = handle.clone();
  Button::new(id).on_click(move |_, window, cx| handle.close(window, cx))
}
