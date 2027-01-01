//! A read-only unified diff with a fixed header and a scrollable body.

use std::sync::Arc;

use gpui_kit::{
  App, ElementId, FontWeight, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window,
  base::TypographyTokens, div, prelude::FluentBuilder, rems,
};

use crate::{
  components::scroll_area::{ScrollArea, ScrollAxes},
  diff::{DiffContent, DiffLine},
  theme::{ThemeMode, ThemeTokens},
};

/// Displays one prepared file change. The caller owns the preview between frames.
#[derive(IntoElement)]
pub struct DiffView {
  id: ElementId,
  path: SharedString,
  is_new: bool,
  content: Arc<DiffContent>,
}

impl DiffView {
  /// Use a stable ID for each file so its scroll position survives redraws.
  pub fn new(
    id: impl Into<ElementId>,
    path: impl Into<SharedString>,
    content: Arc<DiffContent>,
  ) -> Self {
    Self {
      id: id.into(),
      path: path.into(),
      is_new: false,
      content,
    }
  }

  /// Labels a file creation in the header.
  pub fn new_file(mut self, is_new: bool) -> Self {
    self.is_new = is_new;
    self
  }
}

impl RenderOnce for DiffView {
  fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
    let tokens = ThemeTokens::for_mode(match gpuicn::UiTheme::read(cx).mode {
      gpuicn::ThemeMode::Dark => ThemeMode::Dark,
      gpuicn::ThemeMode::Light => ThemeMode::Light,
    });
    let header = div()
      .flex()
      .flex_wrap()
      .items_center()
      .gap_2()
      .px_3()
      .py_2()
      .child(
        div()
          .min_w_0()
          .font_weight(FontWeight::MEDIUM)
          .child(self.path.clone()),
      )
      .when(self.is_new, |header| {
        header.child(div().text_color(tokens.muted_foreground).child("new file"))
      });
    let frame = div()
      .pb_2()
      .w_full()
      .min_w_0()
      .rounded(tokens.radius)
      .border_1()
      .border_color(tokens.border)
      .text_sm()
      .text_color(tokens.foreground);

    match self.content.as_ref() {
      DiffContent::TooLarge => frame.child(header).child(
        div()
          .px_3()
          .text_color(tokens.muted_foreground)
          .child("Diff too large to show"),
      ),
      DiffContent::Hunks {
        added,
        removed,
        hunks,
      } => {
        let (added, removed) = (*added, *removed);
        let header = header
          .when(added > 0, |header| {
            let count = div().text_color(tokens.success).child(format!("+{added}"));
            #[cfg(test)]
            let count = gpui_kit::InteractiveElement::debug_selector(count, || "diff-added".into());
            header.child(count)
          })
          .when(removed > 0, |header| {
            let count = div()
              .text_color(tokens.destructive)
              .child(format!("−{removed}"));
            #[cfg(test)]
            let count =
              gpui_kit::InteractiveElement::debug_selector(count, || "diff-removed".into());
            header.child(count)
          });
        frame.child(header).when(!hunks.is_empty(), |frame| {
          frame.child(
            ScrollArea::new(self.id, format!("Changes to {}", self.path))
              .axes(ScrollAxes::Both)
              .max_h(rems(20.))
              .font_family(TypographyTokens::default().mono)
              .text_size(rems(0.8125))
              .line_height(rems(1.25))
              .whitespace_nowrap()
              .children(hunks.iter().enumerate().map(|(ix, hunk)| {
                let group = div();
                #[cfg(test)]
                let group =
                  gpui_kit::InteractiveElement::debug_selector(group, || format!("hunk-{ix}"));
                group
                  .when(ix > 0, |hunk| hunk.border_t_1().border_color(tokens.border))
                  .children(hunk.iter().map(|line| render_line(line, &tokens)))
              })),
          )
        })
      }
    }
  }
}

fn render_line(line: &DiffLine, tokens: &ThemeTokens) -> impl IntoElement + use<> {
  let (sign, text, color, background) = match line {
    DiffLine::Context(text) => (" ", text, tokens.muted_foreground, tokens.muted),
    DiffLine::Added(text) => ("+", text, tokens.success, tokens.success.opacity(0.1)),
    DiffLine::Removed(text) => (
      "−",
      text,
      tokens.destructive,
      tokens.destructive.opacity(0.1),
    ),
  };
  div()
    .flex()
    .px_3()
    .bg(background)
    .child(div().w_5().flex_none().text_color(color).child(sign))
    .child(SharedString::from(text))
}

#[cfg(test)]
mod tests {
  use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, ScrollDelta, ScrollEvent,
    Styled, TestAppContext, Window, div, point, px,
  };
  use std::sync::Arc;

  use super::{DiffContent, DiffLine, DiffView, ThemeMode};

  struct Host(Arc<DiffContent>);

  impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
      div().size_full().child(
        div()
          .debug_selector(|| "preview".into())
          .flex()
          .flex_col()
          .w(px(480.))
          .child(DiffView::new("diff-test", "example.txt", self.0.clone())),
      )
    }
  }

  #[gpui_kit::test]
  fn renders_a_compact_diff_with_a_header_and_four_rows(cx: &mut TestAppContext) {
    cx.update(|cx| crate::init(cx, ThemeMode::Light));
    let content = DiffContent::Hunks {
      added: 1,
      removed: 1,
      hunks: vec![vec![
        DiffLine::Context("alpha".into()),
        DiffLine::Removed("beta".into()),
        DiffLine::Added("BETA".into()),
        DiffLine::Context("gamma".into()),
      ]],
    };
    let (_, cx) = cx.add_window_view(|_, _| Host(content.into()));
    cx.run_until_parked();
    let frame = cx.debug_bounds("preview").expect("diff was painted");
    let hunk = cx.debug_bounds("hunk-0").expect("hunk was painted");
    assert!(hunk.top() > frame.top());
    assert!(hunk.bottom() <= frame.bottom());
    assert_eq!(hunk.size.height, px(80.));
  }

  #[gpui_kit::test]
  fn header_omits_zero_removed_count(cx: &mut TestAppContext) {
    cx.update(|cx| crate::init(cx, ThemeMode::Light));
    let content = DiffContent::Hunks {
      added: 2,
      removed: 0,
      hunks: vec![vec![
        DiffLine::Added("one".into()),
        DiffLine::Added("two".into()),
      ]],
    };
    let (_, cx) = cx.add_window_view(|_, _| Host(content.into()));
    cx.run_until_parked();
    assert!(cx.debug_bounds("diff-added").is_some());
    assert!(cx.debug_bounds("diff-removed").is_none());
  }

  #[gpui_kit::test]
  fn header_omits_zero_added_count(cx: &mut TestAppContext) {
    cx.update(|cx| crate::init(cx, ThemeMode::Light));
    let content = DiffContent::Hunks {
      added: 0,
      removed: 1,
      hunks: vec![vec![DiffLine::Removed("old".into())]],
    };
    let (_, cx) = cx.add_window_view(|_, _| Host(content.into()));
    cx.run_until_parked();
    assert!(cx.debug_bounds("diff-added").is_none());
    assert!(cx.debug_bounds("diff-removed").is_some());
  }

  #[gpui_kit::test]
  fn long_lines_and_tall_hunks_scroll_inside_the_preview(cx: &mut TestAppContext) {
    cx.update(|cx| crate::init(cx, ThemeMode::Dark));
    let content = DiffContent::Hunks {
      added: 40,
      removed: 0,
      hunks: vec![vec![DiffLine::Added("long line ".repeat(32).into()); 40]],
    };
    let (_, cx) = cx.add_window_view(|_, _| Host(content.into()));
    cx.run_until_parked();
    let frame = cx.debug_bounds("preview").unwrap();
    let before = cx.debug_bounds("hunk-0").unwrap();
    assert!(
      frame.size.height < px(400.) && frame.size.width == px(480.),
      "{frame:?}"
    );
    for delta in [point(px(-40.), px(0.)), point(px(0.), px(-40.))] {
      cx.simulate_event(ScrollEvent {
        position: frame.center(),
        delta: ScrollDelta::Pixels(delta),
        ..Default::default()
      });
    }
    let after = cx.debug_bounds("hunk-0").unwrap();
    assert!(
      after.left() < before.left() && after.top() < before.top(),
      "{before:?} -> {after:?}"
    );
    assert_eq!(cx.debug_bounds("preview"), Some(frame));
  }
}
