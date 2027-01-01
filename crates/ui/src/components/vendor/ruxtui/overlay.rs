// Vendored from ruxtui 0.4.1: src/components/overlay.rs
// License: Apache-2.0 (see crates/ui/licenses/ruxtui/LICENSE and NOTICE)
// Modified for Plintel: keep only the side placement, trigger and attach helpers used by the tooltip.

use gpui_kit::{
  Anchor, Anchored, AnchoredPositionMode, AnyElement, App, Bounds, Div, ElementId, Entity,
  IntoElement, Pixels, Point, Styled, Window, anchored, deferred, div, point, prelude::*, px,
};

/// Paint order of the tooltip layer.
pub(super) const TOOLTIP_LAYER: usize = 3;

const GAP: f32 = 4.;
const WINDOW_MARGIN: f32 = 8.;

/// Side of the trigger where a floating element opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
  /// Above the trigger.
  Top,
  /// To the right of the trigger.
  Right,
  /// Below the trigger.
  #[default]
  Bottom,
  /// To the left of the trigger.
  Left,
}

/// Which edges of a floating element and its trigger line up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
  /// The left edges, or the top edges when it opens to the side.
  Start,
  /// The centers.
  #[default]
  Center,
  /// The right edges, or the bottom edges when it opens to the side.
  End,
}

/// Where a layer goes relative to its trigger.
#[derive(Clone, Copy)]
pub struct Placement {
  pub side: Side,
  pub align: Align,
  /// Distance to the trigger.
  pub gap: Pixels,
  /// Distance kept from the window edge.
  pub margin: Pixels,
}

impl Placement {
  pub fn new(side: Side, align: Align) -> Self {
    Self {
      side,
      align,
      gap: px(GAP),
      margin: px(WINDOW_MARGIN),
    }
  }

  fn corners(&self) -> (Anchor, Anchor) {
    let top = match self.align {
      Align::Start => Anchor::TopLeft,
      Align::Center => Anchor::TopCenter,
      Align::End => Anchor::TopRight,
    };
    let bottom = match self.align {
      Align::Start => Anchor::BottomLeft,
      Align::Center => Anchor::BottomCenter,
      Align::End => Anchor::BottomRight,
    };
    let left = match self.align {
      Align::Start => Anchor::TopLeft,
      Align::Center => Anchor::LeftCenter,
      Align::End => Anchor::BottomLeft,
    };
    let right = match self.align {
      Align::Start => Anchor::TopRight,
      Align::Center => Anchor::RightCenter,
      Align::End => Anchor::BottomRight,
    };
    match self.side {
      Side::Top => (top, bottom),
      Side::Right => (right, left),
      Side::Bottom => (bottom, top),
      Side::Left => (left, right),
    }
  }

  fn offset(&self) -> Point<Pixels> {
    match self.side {
      Side::Top => point(px(0.), -self.gap),
      Side::Right => point(self.gap, px(0.)),
      Side::Bottom => point(px(0.), self.gap),
      Side::Left => point(-self.gap, px(0.)),
    }
  }

  fn position(&self, trigger: Bounds<Pixels>, content: impl IntoElement) -> Anchored {
    let (corner, anchor) = self.corners();
    anchored()
      .position_mode(AnchoredPositionMode::Local)
      .anchor(anchor)
      .attach(Bounds::new(Point::default(), trigger.size), corner)
      .offset(self.offset())
      .snap_to_window_with_margin(self.margin)
      .child(content)
  }
}

fn trigger_state(id: &ElementId, window: &mut Window, cx: &mut App) -> Entity<Bounds<Pixels>> {
  window.use_keyed_state((id.clone(), "trigger"), cx, |_, _| Bounds::default())
}

/// Wraps the elements a layer is attached to.
pub(super) fn trigger(
  id: &ElementId,
  elements: impl IntoIterator<Item = AnyElement>,
  window: &mut Window,
  cx: &mut App,
) -> (Div, Bounds<Pixels>) {
  let state = trigger_state(id, window, cx);
  let bounds = *state.read(cx);
  let elements: Vec<_> = elements.into_iter().collect();
  let count = elements.len();
  let wrapper = div()
    .relative()
    .on_children_prepainted(move |children, _, cx| {
      if let Some(bounds) = children.into_iter().take(count).reduce(|a, b| a.union(&b)) {
        state.update(cx, |state, _| *state = bounds);
      }
    })
    .children(elements);
  (wrapper, bounds)
}

/// Floats `content` next to the trigger.
pub(super) fn attach(
  trigger: Bounds<Pixels>,
  placement: Placement,
  layer: usize,
  content: impl IntoElement,
) -> Div {
  div()
    .absolute()
    .top_0()
    .left_0()
    .child(deferred(placement.position(trigger, content)).with_priority(layer))
}
