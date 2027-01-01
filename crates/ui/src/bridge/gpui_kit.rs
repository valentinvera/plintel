use ::gpui_kit::component::{Theme, ThemeMode};
use ::gpui_kit::{App, SharedString};

use super::is_dark;
use crate::theme::ThemeTokens;

/// Returns the installed monospace family gpui-component resolved by default.
pub(crate) fn mono_font_family(cx: &mut App) -> SharedString {
  if !cx.has_global::<Theme>() {
    ::gpui_kit::component::init(cx);
  }
  Theme::global(cx).mono_font_family.clone()
}

/// Writes Plintel tokens into gpui-component's global theme.
pub(crate) fn apply(tokens: &ThemeTokens, cx: &mut App) {
  if !cx.has_global::<Theme>() {
    ::gpui_kit::component::init(cx);
  }

  let mode = if is_dark(tokens) {
    ThemeMode::Dark
  } else {
    ThemeMode::Light
  };
  // Changing mode reloads the registered theme and overwrites colors, so do
  // it before writing the token fields.
  if Theme::global(cx).mode != mode {
    Theme::change(mode, None, cx);
  }

  Theme::update(cx, |theme| {
    theme.background = tokens.background;
    theme.foreground = tokens.foreground;
    theme.group_box = tokens.card;
    theme.group_box_foreground = tokens.card_foreground;
    theme.popover = tokens.popover;
    theme.popover_foreground = tokens.popover_foreground;
    theme.primary = tokens.primary;
    theme.primary_foreground = tokens.primary_foreground;
    theme.secondary = tokens.secondary;
    theme.secondary_foreground = tokens.secondary_foreground;
    theme.muted = tokens.muted;
    theme.muted_foreground = tokens.muted_foreground;
    theme.accent = tokens.accent;
    theme.accent_foreground = tokens.accent_foreground;
    theme.danger = tokens.destructive;
    theme.danger_foreground = tokens.destructive_foreground;
    theme.border = tokens.border;
    theme.input = tokens.input;
    theme.ring = tokens.ring;

    theme.chart_1 = tokens.chart_1;
    theme.chart_2 = tokens.chart_2;
    theme.chart_3 = tokens.chart_3;
    theme.chart_4 = tokens.chart_4;
    theme.chart_5 = tokens.chart_5;

    theme.sidebar = tokens.sidebar;
    theme.sidebar_foreground = tokens.sidebar_foreground;
    theme.sidebar_primary = tokens.sidebar_primary;
    theme.sidebar_primary_foreground = tokens.sidebar_primary_foreground;
    theme.sidebar_accent = tokens.sidebar_accent;
    theme.sidebar_accent_foreground = tokens.sidebar_accent_foreground;
    theme.sidebar_border = tokens.sidebar_border;

    // Derived interaction states follow the tokens because components read
    // these resolved fields and tokens rather than the base color.
    theme.primary_hover = tokens.primary.opacity(0.9);
    theme.primary_active = tokens.primary.opacity(0.8);
    theme.secondary_hover = tokens.secondary.opacity(0.8);
    theme.secondary_active = tokens.secondary.opacity(0.7);
    theme.danger_hover = tokens.destructive.opacity(0.9);
    theme.danger_active = tokens.destructive.opacity(0.8);

    theme.button = tokens.background;
    theme.button_foreground = tokens.foreground;
    theme.button_hover = tokens.accent;
    theme.button_active = tokens.muted;
    theme.button_primary = tokens.primary;
    theme.button_primary_foreground = tokens.primary_foreground;
    theme.button_primary_hover = tokens.primary.opacity(0.9);
    theme.button_primary_active = tokens.primary.opacity(0.8);
    theme.button_secondary = tokens.secondary;
    theme.button_secondary_foreground = tokens.secondary_foreground;
    theme.button_secondary_hover = tokens.secondary.opacity(0.8);
    theme.button_secondary_active = tokens.secondary.opacity(0.7);
    theme.button_danger = tokens.destructive;
    theme.button_danger_foreground = tokens.destructive_foreground;
    theme.button_danger_hover = tokens.destructive.opacity(0.9);
    theme.button_danger_active = tokens.destructive.opacity(0.8);

    theme.caret = tokens.foreground;
    theme.window_border = tokens.border;

    // success, warning, info, chart_bullish, chart_bearish, chart_grid,
    // sidebar_ring, link, selection and overlay have no Plintel token, so keep
    // gpui-component's defaults for them.

    theme.font_family = tokens.font_sans.clone();
    // Keep the installed monospace family gpui-component resolved.
    theme.radius = tokens.radius;
    theme.radius_lg = tokens.radius * 1.4;
  });
}
