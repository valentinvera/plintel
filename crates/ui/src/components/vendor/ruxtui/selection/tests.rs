use gpui_kit::{
  AnyElement, ClipboardItem, Context, IntoElement, Modifiers, MouseButton, Pixels, Point, Render,
  TestAppContext, VisualTestContext, Window, div, point, px,
};

use super::*;
use crate::{
  components::{
    scroll_area::ScrollArea,
    selection::{SelectableText, SelectionArea},
  },
  theme::ThemeMode,
};

struct Host<F>(F);

impl<F: Fn() -> AnyElement + 'static> Render for Host<F> {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    div().size_full().child((self.0)())
  }
}

fn draw(
  cx: &mut TestAppContext,
  build: impl Fn() -> AnyElement + 'static,
) -> &mut VisualTestContext {
  cx.update(|cx| crate::init(cx, ThemeMode::Light));
  let (_, cx) = cx.add_window_view(|_, _| Host(build));
  cx.update(|window, _| window.activate_window());
  cx.run_until_parked();
  cx
}

fn at(cx: &mut VisualTestContext, selector: &'static str) -> gpui_kit::Bounds<Pixels> {
  cx.debug_bounds(selector).expect("painted")
}

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
  let none = Modifiers::default();
  cx.simulate_mouse_down(from, MouseButton::Left, none);
  cx.simulate_mouse_move(to, MouseButton::Left, none);
  cx.simulate_mouse_up(to, MouseButton::Left, none);
}

fn copied(cx: &mut VisualTestContext) -> Option<String> {
  cx.write_to_clipboard(ClipboardItem::new_string("nothing".into()));
  cx.simulate_keystrokes("ctrl-c");
  cx.read_from_clipboard()
    .and_then(|item| item.text())
    .filter(|text| text != "nothing")
}

fn line(id: &'static str, text: &'static str) -> impl IntoElement {
  div()
    .debug_selector(move || id.into())
    .child(SelectableText::new(id, text))
}

#[gpui_kit::test]
fn drags_across_lines_inside_a_scroll_area(cx: &mut TestAppContext) {
  let cx = draw(cx, || {
    div()
      .size_full()
      .child(
        ScrollArea::new("scroll", "Text")
          .w(px(300.))
          .h(px(100.))
          .child(
            SelectionArea::new("scroll-selection", "Text")
              .p_3()
              .flex()
              .flex_col()
              .gap_1()
              .child(line("line-0", "Line one"))
              .child(line("line-1", "Line two")),
          ),
      )
      .into_any_element()
  });
  let first = at(cx, "line-0");
  let second = at(cx, "line-1");
  drag(
    cx,
    first.origin + point(px(1.), first.size.height / 2.),
    second.bottom_right() - point(px(1.), second.size.height / 2.),
  );
  assert_eq!(copied(cx).as_deref(), Some("Line one\nLine two"));
}

#[gpui_kit::test]
fn drag_from_beside_text_inside_a_scroll_area_starts_selection(cx: &mut TestAppContext) {
  let cx = draw(cx, || {
    div()
      .size_full()
      .child(
        SelectionArea::new("outer", "Text").w(px(300.)).child(
          div().debug_selector(|| "scroll".into()).child(
            ScrollArea::new("scroll", "Text")
              .size(px(120.))
              .child(div().p_3().child(line("line-0", "Some text"))),
          ),
        ),
      )
      .into_any_element()
  });
  let text = at(cx, "line-0");
  let scroll = at(cx, "scroll");
  drag(
    cx,
    point(scroll.left() + px(2.), text.top() + text.size.height / 2.),
    text.right_center() - point(px(1.), px(0.)),
  );
  assert_eq!(copied(cx).as_deref(), Some("Some text"));
}

#[gpui_kit::test]
fn keyboard_selection_scrolls_and_copies_inside_a_scroll_area(cx: &mut TestAppContext) {
  let cx = draw(cx, || {
    div()
      .size_full()
      .child(
        ScrollArea::new("scroll", "Text")
          .size(px(100.))
          .w(px(300.))
          .child(
            SelectionArea::new("outer", "Text").children((0..20).map(|index| {
              div()
                .debug_selector(move || format!("line-{index}").into())
                .child(SelectableText::new(
                  format!("line-{index}"),
                  format!("Line {index}"),
                ))
            })),
          ),
      )
      .into_any_element()
  });
  let before = at(cx, "line-19").top();
  let last = at(cx, "line-0");
  cx.simulate_click(
    point(last.origin.x + px(2.), last.origin.y + px(2.)),
    Modifiers::default(),
  );
  cx.dispatch_action(SelectTextEnd);
  cx.run_until_parked();
  assert!(at(cx, "line-19").top() < before);
  let all = copied(cx).expect("selected");
  assert!(all.starts_with("Line 0\nLine 1\n"));
  assert!(all.ends_with("Line 19"));
}
