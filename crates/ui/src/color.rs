//! Color space conversions for the theme tokens.

/// Converts an OKLCH color to sRGB with an alpha channel.
///
/// All channels are clamped to `0..=1`. The conversion uses Björn Ottosson's
/// OKLab to linear sRGB matrices and the standard sRGB transfer function.
pub fn oklch(l: f64, c: f64, h: f64, alpha: f64) -> [f32; 4] {
  let hue = h.to_radians();
  let a = c * hue.cos();
  let b = c * hue.sin();

  let l_ = l + 0.3963377774 * a + 0.2158037573 * b;
  let m_ = l - 0.1055613458 * a - 0.0638541728 * b;
  let s_ = l - 0.0894841775 * a - 1.2914855480 * b;

  let l = l_ * l_ * l_;
  let m = m_ * m_ * m_;
  let s = s_ * s_ * s_;

  let red = 4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s;
  let green = -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s;
  let blue = -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s;

  [
    encode_srgb(red) as f32,
    encode_srgb(green) as f32,
    encode_srgb(blue) as f32,
    alpha.clamp(0.0, 1.0) as f32,
  ]
}

fn encode_srgb(channel: f64) -> f64 {
  let linear = channel.clamp(0.0, 1.0);
  let encoded = if linear >= 0.003_130_8 {
    1.055 * linear.powf(1.0 / 2.4) - 0.055
  } else {
    12.92 * linear
  };
  encoded.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
  use super::oklch;

  fn hex(l: f64, c: f64, h: f64) -> String {
    let [r, g, b, _] = oklch(l, c, h, 1.0);
    let channel = |value: f32| (value * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", channel(r), channel(g), channel(b))
  }

  #[test]
  fn oklch_neutral_matches_shadcn_hex_values() {
    assert_eq!(hex(1.0, 0.0, 0.0), "#ffffff");
    assert_eq!(hex(0.985, 0.0, 0.0), "#fafafa");
    assert_eq!(hex(0.97, 0.0, 0.0), "#f5f5f5");
    assert_eq!(hex(0.922, 0.0, 0.0), "#e5e5e5");
    assert_eq!(hex(0.708, 0.0, 0.0), "#a1a1a1");
    assert_eq!(hex(0.556, 0.0, 0.0), "#737373");
    assert_eq!(hex(0.371, 0.0, 0.0), "#404040");
    assert_eq!(hex(0.269, 0.0, 0.0), "#262626");
    assert_eq!(hex(0.205, 0.0, 0.0), "#171717");
    assert_eq!(hex(0.145, 0.0, 0.0), "#0a0a0a");
    assert_eq!(hex(0.577, 0.245, 27.325), "#e7000b");
    assert_eq!(hex(0.704, 0.191, 22.216), "#ff6467");
  }
}
