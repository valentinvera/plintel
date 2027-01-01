// Vendored from ruxtui 0.4.1: src/components/selection.rs
// License: Apache-2.0 (see crates/ui/licenses/ruxtui/LICENSE and NOTICE)
// Modified for Plintel: restore the private selection registry for the vendored
// ScrollArea and SelectableText/SelectionArea; inline helpers from input, textarea
// and code_block; use plintel selection actions and reuse RuxtUI's Copy/SelectAll.
//! Selection of text that is not a field, with the pointer and with the keyboard.

use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui_kit::{
  AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, DispatchPhase, Div, Element,
  ElementId, Entity, FocusHandle, GlobalElementId, HighlightStyle, Hitbox, HitboxBehavior,
  InspectorElementId, IntoElement, KeyBinding, LayoutId, MouseButton, MouseDownEvent,
  MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, RenderOnce, Role, SharedString,
  Stateful, StyleRefinement, Styled, StyledText, TextAlign, TextLayout, Window, div, fill, point,
  prelude::*, px, size,
};
use ruxtui::{
  ActiveTheme,
  actions::{Copy, SelectAll},
};
use unicode_segmentation::UnicodeSegmentation as _;

use super::focus;

gpui_kit::actions!(
  plintel_selection,
  [
    SelectLeft,
    SelectRight,
    SelectWordLeft,
    SelectWordRight,
    SelectHome,
    SelectEnd,
    SelectUp,
    SelectDown,
    SelectTextStart,
    SelectTextEnd,
  ]
);

const LINE_BREAK_WIDTH: Pixels = px(4.);

/// GPUI panics with ranges out of order or in the middle of a letter.
fn usable(
  code: &str,
  highlights: Vec<(Range<usize>, HighlightStyle)>,
) -> Vec<(Range<usize>, HighlightStyle)> {
  let mut end = 0;
  highlights
    .into_iter()
    .filter(|(range, _)| {
      let fits = range.start >= end && !range.is_empty() && code.get(range.clone()).is_some();
      if fits {
        end = range.end;
      }
      fits
    })
    .collect()
}

fn previous_grapheme(text: &str, offset: usize) -> usize {
  text[..offset]
    .grapheme_indices(true)
    .next_back()
    .map_or(0, |(index, _)| index)
}

fn next_grapheme(text: &str, offset: usize) -> usize {
  text[offset..]
    .graphemes(true)
    .next()
    .map_or(offset, |grapheme| offset + grapheme.len())
}

fn previous_word(text: &str, offset: usize) -> usize {
  text
    .unicode_word_indices()
    .map(|(index, _)| index)
    .take_while(|index| *index < offset)
    .last()
    .unwrap_or(0)
}

fn next_word(text: &str, offset: usize) -> usize {
  text
    .unicode_word_indices()
    .map(|(index, word)| index + word.len())
    .find(|end| *end > offset)
    .unwrap_or(text.len())
}

fn word_at(text: &str, offset: usize) -> Range<usize> {
  text
    .split_word_bound_indices()
    .map(|(index, word)| index..index + word.len())
    .find(|range| range.contains(&offset))
    .unwrap_or(offset..text.len())
}

mod rows;
use rows::{Row, rows};

const KEY_CONTEXT: &str = "PlintelSelection";

pub(crate) fn bind_keys(cx: &mut App) {
  let context = Some(KEY_CONTEXT);
  cx.bind_keys([
    KeyBinding::new("shift-left", SelectLeft, context),
    KeyBinding::new("shift-right", SelectRight, context),
    KeyBinding::new("shift-up", SelectUp, context),
    KeyBinding::new("shift-down", SelectDown, context),
    KeyBinding::new("shift-home", SelectHome, context),
    KeyBinding::new("shift-end", SelectEnd, context),
  ]);
  if cx.platform_info().is_mac() {
    cx.bind_keys([
      KeyBinding::new("cmd-a", SelectAll, context),
      KeyBinding::new("cmd-c", Copy, context),
      KeyBinding::new("cmd-shift-left", SelectHome, context),
      KeyBinding::new("cmd-shift-right", SelectEnd, context),
      KeyBinding::new("cmd-shift-up", SelectTextStart, context),
      KeyBinding::new("cmd-shift-down", SelectTextEnd, context),
      KeyBinding::new("alt-shift-left", SelectWordLeft, context),
      KeyBinding::new("alt-shift-right", SelectWordRight, context),
    ]);
  } else {
    cx.bind_keys([
      KeyBinding::new("ctrl-a", SelectAll, context),
      KeyBinding::new("ctrl-c", Copy, context),
      KeyBinding::new("ctrl-shift-home", SelectTextStart, context),
      KeyBinding::new("ctrl-shift-end", SelectTextEnd, context),
      KeyBinding::new("ctrl-shift-left", SelectWordLeft, context),
      KeyBinding::new("ctrl-shift-right", SelectWordRight, context),
    ]);
  }
}

thread_local! {
    /// Areas being laid out, from the outside in. Texts find the one they belong to here,
    /// because the components between them do not know about it.
    static AREAS: RefCell<Vec<Entity<Selection>>> = const { RefCell::new(Vec::new()) };
}

fn within<R>(area: &Entity<Selection>, draw: impl FnOnce() -> R) -> R {
  AREAS.with_borrow_mut(|areas| areas.push(area.clone()));
  let result = draw();
  AREAS.with_borrow_mut(Vec::pop);
  result
}

fn enclosing() -> Option<Entity<Selection>> {
  AREAS.with_borrow(|areas| areas.last().cloned())
}

/// Whether what is being laid out is inside a [`SelectionArea`].
pub(super) fn is_inside() -> bool {
  AREAS.with_borrow(|areas| !areas.is_empty())
}

/// Lets a press beside the texts of an element that takes the focus, such as a scroll area,
/// start a selection in the [`SelectionArea`] around it.
pub(super) fn start_from(element: Stateful<Div>) -> Stateful<Div> {
  let Some(area) = enclosing() else {
    return element;
  };
  element.on_mouse_down(MouseButton::Left, move |event, window, cx| {
    if !window.default_prevented() {
      press(&area, event, None, window, cx);
    }
  })
}

/// Starts a selection. The area gets the focus, and nothing between it and what was pressed
/// takes it.
fn press(
  area: &Entity<Selection>,
  event: &MouseDownEvent,
  link: Option<(usize, usize)>,
  window: &mut Window,
  cx: &mut App,
) {
  let focus = area.update(cx, |selection, cx| {
    selection.mouse_down(event, cx);
    selection.pressed_link = link;
    selection.focus.clone()
  });
  window.focus(&focus, cx);
  window.prevent_default();
}

/// A position in the texts of an area: which one, and the byte in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
  text: usize,
  offset: usize,
}

struct Text {
  value: SharedString,
  layout: TextLayout,
  align: TextAlign,
}

impl Text {
  fn rows(&self) -> Vec<Row> {
    rows(&self.layout, self.align)
  }
}

/// Texts of an area, in the order they are drawn, and what is selected in them.
struct Selection {
  texts: Vec<Text>,
  anchor: Place,
  cursor: Place,
  /// Whether the pointer is dragging the selection.
  selecting: bool,
  /// Where Up and Down try to stay, so that a short line does not move them.
  goal: Option<Pixels>,
  /// Whether the areas that scroll have to show the cursor.
  reveal: bool,
  /// Text and link under the pointer.
  hovered_link: Option<(usize, usize)>,
  pressed_link: Option<(usize, usize)>,
  focus: FocusHandle,
}

fn distance(value: Pixels, from: Pixels, to: Pixels) -> Pixels {
  (from - value).max(value - to).max(px(0.))
}

fn nearest<T>(items: impl Iterator<Item = T>, far: impl Fn(&T) -> (Pixels, Pixels)) -> Option<T> {
  items.min_by(|a, b| {
    far(a)
      .partial_cmp(&far(b))
      .unwrap_or(std::cmp::Ordering::Equal)
  })
}

impl Selection {
  fn new(cx: &mut Context<Self>) -> Self {
    Self {
      texts: Vec::new(),
      anchor: Place::default(),
      cursor: Place::default(),
      selecting: false,
      goal: None,
      reveal: false,
      hovered_link: None,
      pressed_link: None,
      focus: cx.focus_handle().tab_index(0).tab_stop(true),
    }
  }

  fn value(&self, text: usize) -> &str {
    self.texts.get(text).map_or("", |text| text.value.as_ref())
  }

  /// The texts may have changed since the place was set.
  fn valid(&self, place: Place) -> Place {
    let last = self.texts.len().saturating_sub(1);
    if place.text > last {
      return self.end();
    }
    Place {
      text: place.text,
      offset: self.value(place.text).floor_char_boundary(place.offset),
    }
  }

  fn end(&self) -> Place {
    let text = self.texts.len().saturating_sub(1);
    Place {
      text,
      offset: self.value(text).len(),
    }
  }

  fn range(&self) -> Range<Place> {
    let (anchor, cursor) = (self.valid(self.anchor), self.valid(self.cursor));
    anchor.min(cursor)..anchor.max(cursor)
  }

  fn is_empty(&self) -> bool {
    self.range().is_empty()
  }

  /// Selected part of a text, and whether the selection goes on after it.
  fn range_in(&self, text: usize) -> Option<(Range<usize>, bool)> {
    let Range { start, end } = self.range();
    if start == end || !(start.text..=end.text).contains(&text) {
      return None;
    }
    let from = if text == start.text { start.offset } else { 0 };
    let goes_on = text < end.text;
    let to = if goes_on {
      self.value(text).len()
    } else {
      end.offset
    };
    Some((from..to, goes_on))
  }

  fn selected(&self) -> String {
    let Range { start, end } = self.range();
    let mut selected = String::new();
    for text in start.text..=end.text {
      let Some((range, _)) = self.range_in(text) else {
        continue;
      };
      if text > start.text {
        let (before, bounds) = (
          self.texts[text - 1].layout.bounds(),
          self.texts[text].layout.bounds(),
        );
        let same_row = bounds.top() < before.bottom() && bounds.left() >= before.right();
        selected.push(if same_row { '\t' } else { '\n' });
      }
      selected.push_str(&self.value(text)[range]);
    }
    selected
  }

  fn place_at(&self, position: Point<Pixels>) -> Place {
    let text = nearest(self.texts.iter().enumerate(), |(_, text)| {
      let bounds = text.layout.bounds();
      (
        distance(position.y, bounds.top(), bounds.bottom()),
        distance(position.x, bounds.left(), bounds.right()),
      )
    });
    let Some((index, text)) = text else {
      return Place::default();
    };
    let rows = text.rows();
    let row = rows
      .iter()
      .find(|row| position.y < row.bottom())
      .or(rows.last());
    Place {
      text: index,
      offset: row.map_or(0, |row| row.offset_at(position.x)),
    }
  }

  fn select(&mut self, anchor: Place, cursor: Place, cx: &mut Context<Self>) {
    self.anchor = anchor;
    self.cursor = cursor;
    self.goal = None;
    cx.notify();
  }

  /// Moves the end of the selection with the keyboard.
  fn extend(&mut self, cursor: Place, cx: &mut Context<Self>) {
    self.select(self.valid(self.anchor), cursor, cx);
    self.reveal = true;
  }

  fn mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
    let place = self.place_at(event.position);
    self.selecting = event.click_count == 1;
    if self.selecting {
      let anchor = if event.modifiers.shift {
        self.valid(self.anchor)
      } else {
        place
      };
      return self.select(anchor, place, cx);
    }
    let value = self.value(place.text);
    let start = value[..place.offset].rfind('\n').map_or(0, |at| at + 1);
    let line = value[start..].split('\n').next().unwrap_or_default();
    let range = if event.click_count == 2 {
      word_at(line, place.offset - start)
    } else {
      0..line.len()
    };
    let at = |offset| Place {
      text: place.text,
      offset: start + offset,
    };
    self.select(at(range.start), at(range.end), cx);
  }

  fn drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
    if !self.selecting {
      return;
    }
    if !event.dragging() {
      // The button was released outside the window.
      self.selecting = false;
      return;
    }
    let place = self.place_at(event.position);
    if place != self.cursor {
      self.extend(place, cx);
    }
  }

  fn character_before(&self) -> Place {
    let cursor = self.valid(self.cursor);
    self.end_before(cursor).unwrap_or_else(|| Place {
      offset: previous_grapheme(self.value(cursor.text), cursor.offset),
      ..cursor
    })
  }

  fn character_after(&self) -> Place {
    let cursor = self.valid(self.cursor);
    self.start_after(cursor).unwrap_or_else(|| Place {
      offset: next_grapheme(self.value(cursor.text), cursor.offset),
      ..cursor
    })
  }

  fn word_before(&self) -> Place {
    let cursor = self.valid(self.cursor);
    let from = self.end_before(cursor).unwrap_or(cursor);
    Place {
      offset: previous_word(self.value(from.text), from.offset),
      ..from
    }
  }

  fn word_after(&self) -> Place {
    let cursor = self.valid(self.cursor);
    let from = self.start_after(cursor).unwrap_or(cursor);
    Place {
      offset: next_word(self.value(from.text), from.offset),
      ..from
    }
  }

  /// End of the text before, when the place is at the start of one.
  fn end_before(&self, place: Place) -> Option<Place> {
    let text = place.text.checked_sub(1)?;
    (place.offset == 0).then(|| Place {
      text,
      offset: self.value(text).len(),
    })
  }

  /// Start of the text after, when the place is at the end of one.
  fn start_after(&self, place: Place) -> Option<Place> {
    let text = place.text + 1;
    let at_end = place.offset == self.value(place.text).len();
    (at_end && text < self.texts.len()).then_some(Place { text, offset: 0 })
  }

  fn cursor_row(&self) -> Option<Row> {
    let cursor = self.valid(self.cursor);
    let mut rows = self.texts.get(cursor.text)?.rows();
    let index = rows
      .iter()
      .position(|row| row.holds(cursor.offset))
      .unwrap_or(rows.len().checked_sub(1)?);
    Some(rows.swap_remove(index))
  }

  fn select_vertically(&mut self, down: bool, cx: &mut Context<Self>) {
    let Some(current) = self.cursor_row() else {
      return;
    };
    let goal = self
      .goal
      .unwrap_or_else(|| current.x(self.valid(self.cursor).offset));
    let rows = self.texts.iter().enumerate().flat_map(|(index, text)| {
      let rows = text.rows().into_iter().map(move |row| (index, row));
      rows.collect::<Vec<_>>()
    });
    let tolerance = px(1.);
    let beyond = rows.filter(|(_, row)| {
      if down {
        row.top >= current.bottom() - tolerance
      } else {
        row.bottom() <= current.top + tolerance
      }
    });
    let next = nearest(beyond, |(_, row)| {
      (
        (row.top - current.top).abs(),
        distance(goal, row.x(row.range.start), row.x(row.range.end)),
      )
    });
    let place = match next {
      Some((text, row)) => Place {
        text,
        offset: row.offset_at(goal),
      },
      None if down => self.end(),
      None => Place::default(),
    };
    self.extend(place, cx);
    self.goal = Some(goal);
  }

  fn select_row_edge(&mut self, end: bool, cx: &mut Context<Self>) {
    let Some(row) = self.cursor_row() else {
      return;
    };
    let cursor = self.valid(self.cursor);
    let offset = if end {
      row.visible_end(self.value(cursor.text))
    } else {
      row.range.start
    };
    self.extend(Place { offset, ..cursor }, cx);
  }

  fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
    if self.is_empty() {
      return cx.propagate();
    }
    cx.write_to_clipboard(ClipboardItem::new_string(self.selected()));
  }

  fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
    self.select(Place::default(), self.end(), cx);
  }
}

fn with_keys(area: Stateful<Div>, state: &Entity<Selection>) -> Stateful<Div> {
  macro_rules! keys {
        ($area:expr, $($action:ty => $run:expr),+ $(,)?) => {
            $area$(.on_action({
                let state = state.clone();
                move |_: &$action, _: &mut Window, cx: &mut App| {
                    let run: fn(&mut Selection, &mut Context<Selection>) = $run;
                    state.update(cx, run);
                }
            }))+
        };
    }
  keys!(area,
      SelectLeft => |this, cx| this.extend(this.character_before(), cx),
      SelectRight => |this, cx| this.extend(this.character_after(), cx),
      SelectWordLeft => |this, cx| this.extend(this.word_before(), cx),
      SelectWordRight => |this, cx| this.extend(this.word_after(), cx),
      SelectUp => |this, cx| this.select_vertically(false, cx),
      SelectDown => |this, cx| this.select_vertically(true, cx),
      SelectHome => |this, cx| this.select_row_edge(false, cx),
      SelectEnd => |this, cx| this.select_row_edge(true, cx),
      SelectTextStart => |this, cx| this.extend(Place::default(), cx),
      SelectTextEnd => |this, cx| this.extend(this.end(), cx),
  )
}

/// Texts that the user selects and copies as one, from the first to the last.
///
/// It reaches the text of [`Heading`](super::Heading), [`Paragraph`](super::Paragraph),
/// [`TextList`](super::TextList), [`Code`](super::Code), [`Markdown`](super::Markdown),
/// [`CodeBlock`](super::CodeBlock), [`Table`](super::Table), [`Card`](super::Card),
/// [`Alert`](super::Alert), [`Bubble`](super::Bubble) and
/// [`DescriptionList`](super::DescriptionList) anywhere inside it. Wrap any other text in a
/// [`SelectableText`]. What a [`VirtualList`](super::VirtualList) does not draw cannot be
/// selected.
///
/// Dragging selects, a double click selects a word and a triple click a line. Tab reaches the
/// area, Shift with the arrows selects from the keyboard, and the usual shortcuts select
/// everything and copy.
///
/// Example vendored from RuxtUI; not compiled here (uses `gpui` directly, which Plintel only gets through gpui-kit).
/// ```ignore
/// # use gpui::ParentElement;
/// # use ruxtui::{Heading, Paragraph, SelectionArea};
/// SelectionArea::new("notes", "Release notes")
///     .child(Heading::new("title", "Version 1.4"))
///     .child(Paragraph::new("Opens large files three times faster."));
/// ```
#[derive(IntoElement)]
pub struct SelectionArea {
  id: ElementId,
  label: SharedString,
  role: Role,
  children: Vec<AnyElement>,
  style: StyleRefinement,
}

impl SelectionArea {
  /// Creates an empty area. The `id` must be unique in the window, and screen readers
  /// announce the `label`.
  pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
    Self {
      id: id.into(),
      label: label.into(),
      role: Role::Group,
      children: Vec::new(),
      style: StyleRefinement::default(),
    }
  }
}

impl ParentElement for SelectionArea {
  fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
    self.children.extend(elements);
  }
}

impl Styled for SelectionArea {
  fn style(&mut self) -> &mut StyleRefinement {
    &mut self.style
  }
}

impl RenderOnce for SelectionArea {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let state = window.use_keyed_state((self.id.clone(), "selection"), cx, |_, cx| {
      Selection::new(cx)
    });
    let selection = state.read(cx);
    let handle = selection.focus.clone();
    // The selection already shows where the keyboard is.
    let ring = (selection.is_empty() && focus::is_visible(&handle, window))
      .then(|| focus::ring(cx.theme().colors.ring.opacity(0.5), cx.theme().radius));

    let mut area = div()
      .id(self.id)
      .role(self.role)
      .aria_label(self.label)
      .relative()
      .min_w_0();
    area.style().refine(&self.style);
    let pressed = state.clone();
    let area = with_keys(area, &state)
      .on_action(window.listener_for(&state, Selection::copy))
      .on_action(window.listener_for(&state, Selection::select_all))
      // Around the texts. A control inside the area keeps the click for itself.
      .on_mouse_down(MouseButton::Left, move |event, window, cx| {
        if !window.default_prevented() {
          press(&pressed, event, None, window, cx);
        }
      })
      .children(self.children)
      .children(ring);
    Area {
      child: focus::track(area, &handle, cx)
        .key_context(KEY_CONTEXT)
        .into_any_element(),
      state,
    }
  }
}

/// Lets the texts inside find the area, and follows the pointer that drags.
struct Area {
  state: Entity<Selection>,
  child: AnyElement,
}

impl Element for Area {
  type RequestLayoutState = ();
  type PrepaintState = ();

  fn id(&self) -> Option<ElementId> {
    None
  }

  fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
    None
  }

  fn request_layout(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    window: &mut Window,
    cx: &mut App,
  ) -> (LayoutId, ()) {
    let child = &mut self.child;
    let layout = within(&self.state, || child.request_layout(window, cx));
    (layout, ())
  }

  fn prepaint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    _: Bounds<Pixels>,
    (): &mut (),
    window: &mut Window,
    cx: &mut App,
  ) {
    self
      .state
      .update(cx, |selection, _| selection.texts.clear());
    let child = &mut self.child;
    within(&self.state, || child.prepaint(window, cx));
  }

  fn paint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    _: Bounds<Pixels>,
    (): &mut (),
    (): &mut (),
    window: &mut Window,
    cx: &mut App,
  ) {
    // Listeners of the window, so that selecting goes on with the pointer outside.
    let dragged = self.state.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
      if phase == DispatchPhase::Capture {
        dragged.update(cx, |selection, cx| selection.drag(event, cx));
      }
    });
    let released = self.state.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
      released.update(cx, |selection, _| {
        selection.selecting = false;
        // The texts inside handle the click before this.
        if phase == DispatchPhase::Bubble {
          selection.pressed_link = None;
        }
      });
    });
    self.child.paint(window, cx);
  }
}

/// Text that the user can select and copy, such as an address or the number of an order.
///
/// Alone it has its own selection. Inside a [`SelectionArea`] it is part of the selection of
/// the area. It has the size and the color of the element around it.
///
/// ```
/// # use ruxtui::SelectableText;
/// SelectableText::new("order", "Order 4021-B");
/// ```
#[derive(IntoElement)]
pub struct SelectableText {
  id: ElementId,
  text: SharedString,
  highlights: Vec<(Range<usize>, HighlightStyle)>,
}

impl SelectableText {
  /// Creates a text. The `id` must be unique in the window.
  pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
    Self {
      id: id.into(),
      text: text.into(),
      highlights: Vec::new(),
    }
  }

  /// Sets the look of parts of the text, by their positions in bytes. They go in order.
  /// A part that overlaps the one before, or does not fit in the text, is left out.
  pub fn highlights(
    mut self,
    highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
  ) -> Self {
    self.highlights = highlights.into_iter().collect();
    self
  }
}

impl RenderOnce for SelectableText {
  fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
    let highlights = usable(&self.text, self.highlights);
    let text = styled(
      self.text.clone(),
      StyledText::new(self.text.clone()).with_highlights(highlights),
    );
    if is_inside() {
      return text.into_any_element();
    }
    let mut area = SelectionArea::new(self.id, self.text).child(text);
    area.role = Role::Paragraph;
    area.into_any_element()
  }
}

/// Text with colors and fonts. `value` is what `styled` shows.
pub(super) fn styled(value: SharedString, styled: StyledText) -> TextPart {
  TextPart {
    value,
    styled,
    links: Vec::new(),
    on_link: None,
    area: None,
    align: TextAlign::Left,
  }
}

type LinkHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

pub(super) struct TextPart {
  value: SharedString,
  styled: StyledText,
  links: Vec<Range<usize>>,
  on_link: Option<LinkHandler>,
  area: Option<Entity<Selection>>,
  align: TextAlign,
}

impl TextPart {
  fn paint_selection(&self, area: &Entity<Selection>, index: usize, window: &mut Window, cx: &App) {
    let selection = area.read(cx);
    if !selection.focus.contains_focused(window, cx) {
      return;
    }
    let Some((selected, goes_on)) = selection.range_in(index) else {
      return;
    };
    let color = cx.theme().colors.primary.opacity(0.2);
    let end = self.value.len();
    for row in rows(self.styled.layout(), self.align) {
      let from = selected.start.max(row.range.start);
      let to = selected.end.min(row.range.end);
      let has_break = row.ends_line
        && selected.start <= row.range.end
        && (selected.end > row.range.end || goes_on && row.range.end >= end);
      if from >= to && !has_break {
        continue;
      }
      let line_break = if has_break { LINE_BREAK_WIDTH } else { px(0.) };
      window.paint_quad(fill(
        Bounds::from_corners(
          point(row.x(from), row.top),
          point(row.x(to) + line_break, row.bottom()),
        ),
        color,
      ));
    }
  }

  fn listen(&self, area: &Entity<Selection>, index: usize, hitbox: &Hitbox, window: &mut Window) {
    let link_at = {
      let (links, layout) = (self.links.clone(), self.styled.layout().clone());
      Rc::new(move |position| {
        let offset = layout.index_for_position(position).ok()?;
        let link = links.iter().position(|link| link.contains(&offset))?;
        Some((index, link))
      })
    };
    let (state, over, link_under) = (area.clone(), hitbox.clone(), link_at.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
      if phase != DispatchPhase::Bubble
        || event.button != MouseButton::Left
        || !over.is_hovered(window)
        || window.default_prevented()
      {
        return;
      }
      press(&state, event, link_under(event.position), window, cx);
    });

    let Some(on_link) = self.on_link.clone() else {
      return;
    };
    let (state, over, link_under) = (area.clone(), hitbox.clone(), link_at.clone());
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
      if phase != DispatchPhase::Bubble || !over.is_hovered(window) {
        return;
      }
      let selection = state.read(cx);
      let released = link_under(event.position);
      if let Some((_, link)) = released
        && released == selection.pressed_link
        && selection.is_empty()
      {
        on_link(link, window, cx);
      }
    });
    let (state, over) = (area.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
      if phase != DispatchPhase::Bubble {
        return;
      }
      let hovered = over
        .is_hovered(window)
        .then(|| link_at(event.position))
        .flatten();
      state.update(cx, |selection, cx| {
        let was_here = selection
          .hovered_link
          .is_some_and(|(text, _)| text == index);
        if hovered != selection.hovered_link && (hovered.is_some() || was_here) {
          selection.hovered_link = hovered;
          cx.notify();
        }
      });
    });
  }
}

impl Element for TextPart {
  type RequestLayoutState = ();
  type PrepaintState = Option<(usize, Hitbox)>;

  fn id(&self) -> Option<ElementId> {
    None
  }

  fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
    None
  }

  fn request_layout(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    window: &mut Window,
    cx: &mut App,
  ) -> (LayoutId, ()) {
    self.area = enclosing();
    self.align = window.text_style().text_align;
    self.styled.request_layout(None, None, window, cx)
  }

  fn prepaint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    bounds: Bounds<Pixels>,
    (): &mut (),
    window: &mut Window,
    cx: &mut App,
  ) -> Self::PrepaintState {
    self
      .styled
      .prepaint(None, None, bounds, &mut (), window, cx);
    let area = self.area.as_ref()?;
    let (index, reveal) = area.update(cx, |selection, _| {
      let index = selection.texts.len();
      selection.texts.push(Text {
        value: self.value.clone(),
        layout: self.styled.layout().clone(),
        align: self.align,
      });
      let reveal = selection.reveal && selection.cursor.text == index;
      if reveal {
        selection.reveal = false;
      }
      (index, reveal.then(|| selection.cursor_row()).flatten())
    });
    if let Some(row) = reveal {
      let x = row.x(area.read(cx).valid(area.read(cx).cursor).offset);
      window.request_autoscroll(Bounds::new(
        point(x, row.top),
        size(px(1.), row.bottom() - row.top),
      ));
    }
    Some((index, window.insert_hitbox(bounds, HitboxBehavior::Normal)))
  }

  fn paint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    bounds: Bounds<Pixels>,
    (): &mut (),
    placed: &mut Self::PrepaintState,
    window: &mut Window,
    cx: &mut App,
  ) {
    let (Some(area), Some((index, hitbox))) = (&self.area, placed) else {
      self
        .styled
        .paint(None, None, bounds, &mut (), &mut (), window, cx);
      return;
    };
    let on_link = area
      .read(cx)
      .hovered_link
      .is_some_and(|(text, _)| text == *index);
    let cursor = if on_link {
      CursorStyle::PointingHand
    } else {
      CursorStyle::IBeam
    };
    window.set_cursor_style(cursor, hitbox);
    self.listen(area, *index, hitbox, window);

    // The selection goes over the background of inline code and under the letters.
    let layout = self.styled.layout();
    let _ = layout.paint_background(window, cx);
    self.paint_selection(area, *index, window, cx);
    let _ = layout.paint_foreground(window, cx);
  }
}

#[cfg(all(test, feature = "desktop"))]
mod tests;
