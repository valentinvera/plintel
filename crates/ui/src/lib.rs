//! Shared UI for Plintel: the single source of composite assets and theme tokens.
//! Application code must import UI only from `plintel_ui`.

#[cfg(feature = "desktop")]
pub mod assets;
#[cfg(feature = "desktop")]
pub mod bridge;
pub mod color;
#[cfg(feature = "desktop")]
pub mod components;
pub mod diff;
#[cfg(feature = "desktop")]
pub mod fonts;
#[cfg(feature = "desktop")]
pub mod theme;

/// Initializes every desktop component library and applies Plintel's theme to it.
#[cfg(feature = "desktop")]
pub fn init(cx: &mut ::gpui_kit::App, mode: theme::ThemeMode) {
  if let Err(error) = fonts::init(cx) {
    tracing::error!(?error, "font registration failed");
  }
  gpui_kit::init(cx);
  if let Err(error) = ruxtui::init(cx) {
    tracing::error!(?error, "ruxtui init failed");
  }
  components::selection::bind_keys(cx);
  if let Err(error) = ely_gpui_component::init(cx) {
    tracing::error!(?error, "ely_gpui_component init failed");
  }
  gpuicn::init(cx);

  let tokens = theme::ThemeTokens::for_mode(mode);
  bridge::apply(&tokens, cx);
}
