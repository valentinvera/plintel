//! Semantic theme tokens for Plintel.
//!
//! Values are shadcn/ui's official neutral palette (cssVarsV4) from
//! https://ui.shadcn.com/r/colors/neutral.json, MIT, (c) shadcn.
//! Success and warning use Tailwind CSS v4 emerald-500 and amber-500 from
//! https://github.com/tailwindlabs/tailwindcss/blob/v4.0.0/packages/tailwindcss/theme.css,
//! MIT, (c) Tailwind Labs, Inc.

use gpui_kit::{Hsla, Pixels, Rgba, SharedString, px};

/// Which of the two token palettes is active.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeMode {
  /// The light palette.
  Light,
  /// The dark palette.
  Dark,
}

/// Semantic color, radius and font tokens for the UI.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeTokens {
  pub background: Hsla,
  pub foreground: Hsla,
  pub card: Hsla,
  pub card_foreground: Hsla,
  pub popover: Hsla,
  pub popover_foreground: Hsla,
  pub primary: Hsla,
  pub primary_foreground: Hsla,
  pub secondary: Hsla,
  pub secondary_foreground: Hsla,
  pub muted: Hsla,
  pub muted_foreground: Hsla,
  pub accent: Hsla,
  pub accent_foreground: Hsla,
  pub success: Hsla,
  pub warning: Hsla,
  pub destructive: Hsla,
  pub destructive_foreground: Hsla,
  pub border: Hsla,
  pub input: Hsla,
  pub ring: Hsla,
  pub chart_1: Hsla,
  pub chart_2: Hsla,
  pub chart_3: Hsla,
  pub chart_4: Hsla,
  pub chart_5: Hsla,
  pub sidebar: Hsla,
  pub sidebar_foreground: Hsla,
  pub sidebar_primary: Hsla,
  pub sidebar_primary_foreground: Hsla,
  pub sidebar_accent: Hsla,
  pub sidebar_accent_foreground: Hsla,
  pub sidebar_border: Hsla,
  pub sidebar_ring: Hsla,
  /// Base corner radius in pixels.
  pub radius: Pixels,
  /// Default sans-serif font family.
  pub font_sans: SharedString,
  /// Default monospace font family, filled from gpui-kit's resolved default.
  pub font_mono: SharedString,
}

impl ThemeTokens {
  /// Returns the light palette.
  pub fn light() -> Self {
    Self {
      background: oklch(1.0, 0.0, 0.0, 1.0),
      foreground: oklch(0.145, 0.0, 0.0, 1.0),
      card: oklch(1.0, 0.0, 0.0, 1.0),
      card_foreground: oklch(0.145, 0.0, 0.0, 1.0),
      popover: oklch(1.0, 0.0, 0.0, 1.0),
      popover_foreground: oklch(0.145, 0.0, 0.0, 1.0),
      primary: oklch(0.205, 0.0, 0.0, 1.0),
      primary_foreground: oklch(0.985, 0.0, 0.0, 1.0),
      secondary: oklch(0.97, 0.0, 0.0, 1.0),
      secondary_foreground: oklch(0.205, 0.0, 0.0, 1.0),
      muted: oklch(0.97, 0.0, 0.0, 1.0),
      muted_foreground: oklch(0.556, 0.0, 0.0, 1.0),
      accent: oklch(0.97, 0.0, 0.0, 1.0),
      accent_foreground: oklch(0.205, 0.0, 0.0, 1.0),
      success: oklch(0.696, 0.17, 162.48, 1.0),
      warning: oklch(0.769, 0.188, 70.08, 1.0),
      destructive: oklch(0.577, 0.245, 27.325, 1.0),
      // shadcn v4 has no destructive-foreground variable; its destructive button uses text-white.
      destructive_foreground: oklch(1.0, 0.0, 0.0, 1.0),
      border: oklch(0.922, 0.0, 0.0, 1.0),
      input: oklch(0.922, 0.0, 0.0, 1.0),
      ring: oklch(0.708, 0.0, 0.0, 1.0),
      chart_1: oklch(0.87, 0.0, 0.0, 1.0),
      chart_2: oklch(0.556, 0.0, 0.0, 1.0),
      chart_3: oklch(0.439, 0.0, 0.0, 1.0),
      chart_4: oklch(0.371, 0.0, 0.0, 1.0),
      chart_5: oklch(0.269, 0.0, 0.0, 1.0),
      sidebar: oklch(0.985, 0.0, 0.0, 1.0),
      sidebar_foreground: oklch(0.145, 0.0, 0.0, 1.0),
      sidebar_primary: oklch(0.205, 0.0, 0.0, 1.0),
      sidebar_primary_foreground: oklch(0.985, 0.0, 0.0, 1.0),
      sidebar_accent: oklch(0.97, 0.0, 0.0, 1.0),
      sidebar_accent_foreground: oklch(0.205, 0.0, 0.0, 1.0),
      sidebar_border: oklch(0.922, 0.0, 0.0, 1.0),
      sidebar_ring: oklch(0.708, 0.0, 0.0, 1.0),
      // --radius: 0.625rem (10px at 16px root).
      radius: px(10.),
      font_sans: "Geist".into(),
      font_mono: SharedString::default(),
    }
  }

  /// Returns the dark palette.
  pub fn dark() -> Self {
    Self {
      background: oklch(0.145, 0.0, 0.0, 1.0),
      foreground: oklch(0.985, 0.0, 0.0, 1.0),
      card: oklch(0.205, 0.0, 0.0, 1.0),
      card_foreground: oklch(0.985, 0.0, 0.0, 1.0),
      popover: oklch(0.205, 0.0, 0.0, 1.0),
      popover_foreground: oklch(0.985, 0.0, 0.0, 1.0),
      primary: oklch(0.922, 0.0, 0.0, 1.0),
      primary_foreground: oklch(0.205, 0.0, 0.0, 1.0),
      secondary: oklch(0.269, 0.0, 0.0, 1.0),
      secondary_foreground: oklch(0.985, 0.0, 0.0, 1.0),
      muted: oklch(0.269, 0.0, 0.0, 1.0),
      muted_foreground: oklch(0.708, 0.0, 0.0, 1.0),
      accent: oklch(0.269, 0.0, 0.0, 1.0),
      accent_foreground: oklch(0.985, 0.0, 0.0, 1.0),
      success: oklch(0.696, 0.17, 162.48, 1.0),
      warning: oklch(0.769, 0.188, 70.08, 1.0),
      destructive: oklch(0.704, 0.191, 22.216, 1.0),
      // shadcn v4 has no destructive-foreground variable; its destructive button uses text-white.
      destructive_foreground: oklch(1.0, 0.0, 0.0, 1.0),
      border: oklch(1.0, 0.0, 0.0, 0.10),
      input: oklch(1.0, 0.0, 0.0, 0.15),
      ring: oklch(0.556, 0.0, 0.0, 1.0),
      chart_1: oklch(0.87, 0.0, 0.0, 1.0),
      chart_2: oklch(0.556, 0.0, 0.0, 1.0),
      chart_3: oklch(0.439, 0.0, 0.0, 1.0),
      chart_4: oklch(0.371, 0.0, 0.0, 1.0),
      chart_5: oklch(0.269, 0.0, 0.0, 1.0),
      sidebar: oklch(0.205, 0.0, 0.0, 1.0),
      sidebar_foreground: oklch(0.985, 0.0, 0.0, 1.0),
      sidebar_primary: oklch(0.488, 0.243, 264.376, 1.0),
      sidebar_primary_foreground: oklch(0.985, 0.0, 0.0, 1.0),
      sidebar_accent: oklch(0.269, 0.0, 0.0, 1.0),
      sidebar_accent_foreground: oklch(0.985, 0.0, 0.0, 1.0),
      sidebar_border: oklch(1.0, 0.0, 0.0, 0.10),
      sidebar_ring: oklch(0.556, 0.0, 0.0, 1.0),
      // --radius: 0.625rem (10px at 16px root).
      radius: px(10.),
      font_sans: "Geist".into(),
      font_mono: SharedString::default(),
    }
  }

  /// Returns the tokens for the given mode.
  pub fn for_mode(mode: ThemeMode) -> Self {
    match mode {
      ThemeMode::Light => Self::light(),
      ThemeMode::Dark => Self::dark(),
    }
  }
}

fn oklch(l: f64, c: f64, h: f64, alpha: f64) -> Hsla {
  let [r, g, b, a] = crate::color::oklch(l, c, h, alpha);
  Rgba { r, g, b, a }.into()
}
