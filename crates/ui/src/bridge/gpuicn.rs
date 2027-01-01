use gpui_kit::App;

use super::is_dark;
use crate::theme::ThemeTokens;

/// Writes Plintel tokens into gpuicn's global theme.
pub(crate) fn apply(tokens: &ThemeTokens, cx: &mut App) {
  let mut theme = cx
    .try_global::<::gpuicn::UiTheme>()
    .cloned()
    .unwrap_or_else(::gpuicn::UiTheme::neutral_light);

  theme.mode = if is_dark(tokens) {
    ::gpuicn::ThemeMode::Dark
  } else {
    ::gpuicn::ThemeMode::Light
  };
  theme.fonts.body = tokens.font_sans.clone();
  theme.fonts.heading = tokens.font_sans.clone();
  theme.fonts.mono = super::gpui_kit::mono_font_family(cx);
  theme.radius = ::gpuicn::UiRadius::new(tokens.radius);

  theme.colors.background = tokens.background.into();
  theme.colors.foreground = tokens.foreground.into();
  theme.colors.card = tokens.card.into();
  theme.colors.card_foreground = tokens.card_foreground.into();
  theme.colors.popover = tokens.popover.into();
  theme.colors.popover_foreground = tokens.popover_foreground.into();
  theme.colors.primary = tokens.primary.into();
  theme.colors.primary_foreground = tokens.primary_foreground.into();
  theme.colors.secondary = tokens.secondary.into();
  theme.colors.secondary_foreground = tokens.secondary_foreground.into();
  theme.colors.muted = tokens.muted.into();
  theme.colors.muted_foreground = tokens.muted_foreground.into();
  theme.colors.accent = tokens.accent.into();
  theme.colors.accent_foreground = tokens.accent_foreground.into();
  theme.colors.destructive = tokens.destructive.into();
  theme.colors.destructive_foreground = tokens.destructive_foreground.into();
  theme.colors.border = tokens.border.into();
  theme.colors.input = tokens.input.into();
  theme.colors.ring = tokens.ring.into();
  theme.colors.chart_1 = tokens.chart_1.into();
  theme.colors.chart_2 = tokens.chart_2.into();
  theme.colors.chart_3 = tokens.chart_3.into();
  theme.colors.chart_4 = tokens.chart_4.into();
  theme.colors.chart_5 = tokens.chart_5.into();
  theme.colors.sidebar = tokens.sidebar.into();
  theme.colors.sidebar_foreground = tokens.sidebar_foreground.into();
  theme.colors.sidebar_primary = tokens.sidebar_primary.into();
  theme.colors.sidebar_primary_foreground = tokens.sidebar_primary_foreground.into();
  theme.colors.sidebar_accent = tokens.sidebar_accent.into();
  theme.colors.sidebar_accent_foreground = tokens.sidebar_accent_foreground.into();
  theme.colors.sidebar_border = tokens.sidebar_border.into();
  theme.colors.sidebar_ring = tokens.sidebar_ring.into();
  // Nova overlays use bg-black/10 in both light and dark mode.
  theme.colors.overlay = gpui_kit::black().opacity(0.10).into();
  // success, warning, info, link and optional tokens have no Plintel
  // token yet, so keep gpuicn's defaults for them.

  ::gpuicn::UiTheme::set(cx, theme);
}
