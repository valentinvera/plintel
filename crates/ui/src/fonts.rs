//! Embedded UI fonts: Geist, upright weights 400-900.

use std::borrow::Cow;

use gpui_kit::{App, Result};

const FONT_FAMILIES: [&str; 1] = ["Geist"];

/// Registers the embedded Geist fonts with GPUI's text system.
pub(crate) fn init(cx: &mut App) -> Result<()> {
  let fonts: Vec<Cow<'static, [u8]>> = vec![
    Cow::Borrowed(include_bytes!("../../../assets/fonts/Geist-Regular.ttf")),
    Cow::Borrowed(include_bytes!("../../../assets/fonts/Geist-Medium.ttf")),
    Cow::Borrowed(include_bytes!("../../../assets/fonts/Geist-SemiBold.ttf")),
    Cow::Borrowed(include_bytes!("../../../assets/fonts/Geist-Bold.ttf")),
    Cow::Borrowed(include_bytes!("../../../assets/fonts/Geist-ExtraBold.ttf")),
    Cow::Borrowed(include_bytes!("../../../assets/fonts/Geist-Black.ttf")),
  ];
  cx.text_system().add_fonts(fonts)?;

  let names = cx.text_system().all_font_names();
  let missing: Vec<&str> = FONT_FAMILIES
    .into_iter()
    .filter(|family| !names.iter().any(|name| name == family))
    .collect();
  if missing.is_empty() {
    tracing::info!("Geist fonts registered");
  } else {
    for family in missing {
      tracing::warn!(
        font_family = family,
        "font family missing after registration"
      );
    }
  }

  Ok(())
}
