use gpui_kit::App;

use super::is_dark;
use crate::theme::ThemeTokens;

/// Writes Plintel tokens into Ely's global theme.
pub(crate) fn apply(tokens: &ThemeTokens, cx: &mut App) {
  if !cx.has_global::<ely_gpui_component::theme::Theme>() {
    ely_gpui_component::theme::Theme::init(cx);
  }

  let mode = if is_dark(tokens) {
    ely_gpui_component::theme::Mode::Dark
  } else {
    ely_gpui_component::theme::Mode::Light
  };
  ely_gpui_component::theme::Theme::set_mode_now(mode, cx);

  let mut palette = {
    use ely_gpui_component::theme::ActiveTheme as _;
    cx.theme().colors.clone()
  };
  palette.bg = tokens.background;
  palette.surface = tokens.card;
  palette.sunken = tokens.muted;
  palette.overlay = tokens.popover;
  palette.hover = tokens.accent;
  palette.border = tokens.border;
  palette.border_strong = tokens.input;
  palette.fg = tokens.foreground;
  palette.fg_muted = tokens.muted_foreground;
  palette.accent = tokens.primary;
  palette.accent_hover = tokens.primary.opacity(0.9);
  palette.on_accent = tokens.primary_foreground;
  palette.focus = tokens.ring;
  palette.danger = tokens.destructive;
  palette.chart[..5].copy_from_slice(&[
    tokens.chart_1,
    tokens.chart_2,
    tokens.chart_3,
    tokens.chart_4,
    tokens.chart_5,
  ]);
  // card_foreground: Ely has no separate on-card text color; it uses fg.
  // popover_foreground: Ely has no separate on-overlay text color; it uses fg.
  // secondary and secondary_foreground: Ely has no secondary fill token; its
  // secondary button uses surface and fg.
  // accent_foreground: Ely hover fills have no separate foreground token.
  // destructive_foreground: Ely danger buttons share on_accent with primary.
  // sidebar: Ely has no sidebar token fields.
  // success, warning, info, syntax, overlays and the remaining three chart hues
  // have no Plintel token yet.

  // Ely has no base radius token, only a scale over its 6px Radius::Md
  // control radius; scale it so control corners match Plintel's radius.
  let radius_scale = f32::from(tokens.radius) / 6.0;
  let font_family = tokens.font_sans.clone();
  let mono_family = super::gpui_kit::mono_font_family(cx);

  ely_gpui_component::theme::Theme::update(cx, move |theme| {
    theme.colors = palette;
    theme.font_family = font_family;
    theme.mono_family = mono_family;
    theme.radius_scale = radius_scale;
  });
}
