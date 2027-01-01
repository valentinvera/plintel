use gpui_kit::App;

use super::is_dark;
use crate::theme::ThemeTokens;

/// Writes Plintel tokens into RuxtUI's global theme.
pub(crate) fn apply(tokens: &ThemeTokens, cx: &mut App) {
  let mode = if is_dark(tokens) {
    ::ruxtui::ThemeMode::Dark
  } else {
    ::ruxtui::ThemeMode::Light
  };
  let mut theme = cx
    .try_global::<::ruxtui::Theme>()
    .cloned()
    .unwrap_or_else(|| ::ruxtui::Theme::for_mode(mode));

  theme.mode = mode;
  theme.font_family = tokens.font_sans.clone();
  theme.mono_font_family = super::gpui_kit::mono_font_family(cx);
  theme.radius = tokens.radius;

  theme.colors.background = tokens.background;
  theme.colors.foreground = tokens.foreground;
  theme.colors.card = tokens.card;
  theme.colors.card_foreground = tokens.card_foreground;
  theme.colors.popover = tokens.popover;
  theme.colors.popover_foreground = tokens.popover_foreground;
  theme.colors.primary = tokens.primary;
  theme.colors.primary_foreground = tokens.primary_foreground;
  theme.colors.secondary = tokens.secondary;
  theme.colors.secondary_foreground = tokens.secondary_foreground;
  theme.colors.muted = tokens.muted;
  theme.colors.muted_foreground = tokens.muted_foreground;
  theme.colors.destructive = tokens.destructive;
  theme.colors.border = tokens.border;
  theme.colors.input = tokens.input;
  theme.colors.ring = tokens.ring;
  theme.colors.charts = [
    tokens.chart_1,
    tokens.chart_2,
    tokens.chart_3,
    tokens.chart_4,
    tokens.chart_5,
  ];
  // accent and accent_foreground: RuxtUI has no accent fields; it uses muted/foreground.
  // destructive_foreground: RuxtUI has no destructive text field; it uses foreground.
  // sidebar: RuxtUI has no sidebar token fields; it derives its sidebar from background, card and muted.

  theme.apply(cx);
}
