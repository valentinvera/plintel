//! Nova-styled badges backed by gpuicn, with the missing `link` variant added.

use gpui_kit::{
  App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
  StyleRefinement, Styled, Window, div,
};
use gpuicn::badge::{Badge as GpuicnBadge, BadgeVariant as GpuicnBadgeVariant};

pub use gpuicn::badge::format_count;

/// Nova badge color treatments.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BadgeVariant {
  /// Primary fill.
  #[default]
  Default,
  /// Neutral secondary fill.
  Secondary,
  /// Tinted destructive treatment.
  Destructive,
  /// Transparent with a border.
  Outline,
  /// Text only, with no fill or border.
  Ghost,
  /// Primary-colored link text with an underline on hover.
  Link,
}

/// A small, noninteractive pill that labels or counts something.
#[derive(IntoElement)]
pub struct Badge {
  inner: GpuicnBadge,
  variant: BadgeVariant,
}

impl Badge {
  /// Creates a `Badge` showing `label`.
  pub fn new(label: impl Into<SharedString>) -> Self {
    Self {
      inner: GpuicnBadge::new(label),
      variant: BadgeVariant::Default,
    }
  }

  /// Creates a count `Badge`, showing `max+` once `count` exceeds `max`.
  pub fn count(count: usize, max: usize) -> Self {
    Self {
      inner: GpuicnBadge::count(count, max),
      variant: BadgeVariant::Default,
    }
  }

  /// Selects the Nova color treatment.
  pub fn variant(mut self, variant: BadgeVariant) -> Self {
    let mapped = match variant {
      BadgeVariant::Default => GpuicnBadgeVariant::Default,
      BadgeVariant::Secondary => GpuicnBadgeVariant::Secondary,
      BadgeVariant::Destructive => GpuicnBadgeVariant::Destructive,
      BadgeVariant::Outline => GpuicnBadgeVariant::Outline,
      BadgeVariant::Ghost | BadgeVariant::Link => GpuicnBadgeVariant::Ghost,
    };
    self.inner = self.inner.variant(mapped);
    self.variant = variant;
    self
  }
}

impl Styled for Badge {
  fn style(&mut self) -> &mut StyleRefinement {
    gpui_kit::Styled::style(&mut self.inner)
  }
}

impl RenderOnce for Badge {
  fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
    let theme = gpuicn::UiTheme::read(cx);
    let inner = match self.variant {
      BadgeVariant::Link => self.inner.text_color(theme.colors.primary),
      BadgeVariant::Destructive if theme.mode == gpuicn::ThemeMode::Dark => {
        let background = theme.colors.destructive.opacity(0.2);
        self.inner.bg(background)
      }
      _ => self.inner,
    };
    if self.variant == BadgeVariant::Link {
      div()
        .flex()
        .hover(|style| style.underline())
        .child(inner)
        .into_any_element()
    } else {
      inner.into_any_element()
    }
  }
}
