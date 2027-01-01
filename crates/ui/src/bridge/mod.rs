//! Bridges Plintel tokens into each desktop component library's own theme.

#[cfg(feature = "desktop")]
pub(crate) mod ely;
#[cfg(feature = "desktop")]
pub(crate) mod gpui_kit;
#[cfg(feature = "desktop")]
pub(crate) mod gpuicn;
#[cfg(feature = "desktop")]
pub(crate) mod ruxtui;

use crate::theme::ThemeTokens;

/// Whether the token palette is dark, inferred from its background lightness.
pub(crate) fn is_dark(tokens: &ThemeTokens) -> bool {
  tokens.background.l < 0.5
}

/// Applies tokens to every bridged library.
#[cfg(feature = "desktop")]
pub(crate) fn apply(tokens: &ThemeTokens, cx: &mut ::gpui_kit::App) {
  // gpuicn's setter also syncs gpui-component, so apply gpui-kit last to keep
  // the direct token mapping authoritative.
  ruxtui::apply(tokens, cx);
  ely::apply(tokens, cx);
  gpuicn::apply(tokens, cx);
  gpui_kit::apply(tokens, cx);
}
