//! Selectable Markdown backed by GPUI Kit's rich text view.

use gpui_kit::base::{TextView, TextViewStyle, TypographyTokens};
use gpui_kit::{
  App, ElementId, FontWeight, HighlightStyle, IntoElement, Overflow, RenderOnce, SharedString,
  StyleRefinement, Styled, WhiteSpace, Window, px, rems,
};

use crate::theme::{ThemeMode, ThemeTokens};

/// Markdown styled with Plintel tokens, for agent replies and other rich text.
#[derive(IntoElement)]
pub struct Markdown {
  id: ElementId,
  text: SharedString,
  selectable: bool,
}

impl Markdown {
  /// Creates Markdown content with a stable element `id`.
  pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
    Self {
      id: id.into(),
      text: text.into(),
      selectable: true,
    }
  }

  /// Sets whether the rendered text can be selected with the mouse.
  pub fn selectable(mut self, selectable: bool) -> Self {
    self.selectable = selectable;
    self
  }
}

impl RenderOnce for Markdown {
  fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
    let mode = match gpuicn::UiTheme::read(cx).mode {
      gpuicn::ThemeMode::Dark => ThemeMode::Dark,
      gpuicn::ThemeMode::Light => ThemeMode::Light,
    };
    let tokens = ThemeTokens::for_mode(mode);
    // The app embeds Geist (sans) only; code uses gpui-kit's platform
    // monospace default rather than the unregistered Geist Mono name.
    let mono = TypographyTokens::default().mono;

    let inline_code_style = StyleRefinement::default()
      .font_family(mono.clone())
      .bg(tokens.muted)
      .rounded(tokens.radius)
      .px(px(3.));

    let mut code_block_refinement = StyleRefinement::default();
    code_block_refinement.overflow.x = Some(Overflow::Scroll);
    code_block_refinement.text.white_space = Some(WhiteSpace::Nowrap);
    let code_block = code_block_refinement
      .font_family(mono)
      .text_size(px(13.))
      .bg(tokens.muted)
      .border_1()
      .border_color(tokens.border)
      .rounded(tokens.radius);

    let style = TextViewStyle::default()
      .with_foreground(tokens.foreground)
      .with_muted_foreground(tokens.muted_foreground)
      .with_link(tokens.foreground)
      .with_link_hover(tokens.foreground)
      .with_selection(tokens.ring.opacity(0.3))
      .with_code_background(tokens.muted)
      .with_border(tokens.border)
      .with_paragraph_gap(rems(0.5))
      .with_heading(|level| {
        let size = match level {
          1 => px(16.),
          2 => px(15.),
          _ => px(14.),
        };
        StyleRefinement::default()
          .text_size(size)
          .font_weight(FontWeight::MEDIUM)
      })
      .with_code_block(code_block)
      .with_inline_code(HighlightStyle {
        background_color: Some(tokens.muted),
        ..Default::default()
      })
      .with_dark(mode == ThemeMode::Dark);

    TextView::markdown(self.id, self.text)
      .style(style)
      .inline_code_style(inline_code_style)
      .selectable(self.selectable)
      .w_full()
      .min_w_0()
      .text_sm()
      .font_family(tokens.font_sans)
      .text_color(tokens.foreground)
  }
}

#[cfg(test)]
mod tests {
  use gpui_kit::{
    Context, IntoElement, ParentElement as _, Render, Styled, TestAppContext, Window, div, px,
  };

  use super::Markdown;
  use crate::theme::ThemeMode;

  struct Host;

  impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
      div().w(px(480.)).child(Markdown::new(
        "markdown-test",
        "# Heading\n\nA paragraph with **bold** and `inline code`.\n\n- one\n- two\n\n```rust\nfn main() {\n    println!(\"hello\");\n}\n```\n",
      ))
    }
  }

  #[gpui_kit::test]
  fn renders_markdown_blocks(cx: &mut TestAppContext) {
    cx.update(|cx| crate::init(cx, ThemeMode::Light));
    let (_, cx) = cx.add_window_view(|_, _| Host);
    cx.run_until_parked();
    cx.update(|window, cx| {
      window.refresh();
      window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
  }
}
