// Vendored from gpuicn 0.18.3: registry/input/input.rs
// License: MIT
// Modified for Plintel: match Nova focus ring, invalid ring and disabled fill for inputs and textareas.
//! Nova presentation for GPUI Kit's single-line and multi-line editing states.

use std::ops::Range;
use std::rc::Rc;

pub use gpui_kit::base::input::{InputEvent, InputState, TextareaState};
use gpui_kit::base::{
  InputBase, RoleOverride,
  input::{InputAccessibility, InputBaseState, InputEditorStyle, InputModeKind},
};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::{
  App, BoxShadow, ClipboardItem, ContentMask, Context, ElementId, Entity, EventEmitter,
  FocusHandle, Focusable as _, InteractiveElement as _, IntoElement, MouseButton,
  ParentElement as _, RenderOnce, Rgba, Role, SharedString, StatefulInteractiveElement as _,
  Styled, Subscription, UnderlineStyle, Window, canvas, point, prelude::FluentBuilder as _, px,
};
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use gpuicn::menu::MenuItem;
use gpuicn::menu::MenuState;
use gpuicn::theme::{
  ThemeMode, UiColors, UiText, UiTheme, locale,
  primitives::{control, text},
};

type PasteHandler = Rc<dyn Fn(&ClipboardItem, &mut Window, &mut App) -> bool>;

/// The caller owns the editing state, focus and event subscriptions.
///
/// The element's props (disabled, read-only, label, theme colors, text
/// alignment and the right-click menu) are pushed into the state only when
/// they change, not on every frame. A change made directly on the state,
/// such as `set_disabled` or `set_editor_style`, sticks until the element's
/// props change.
#[derive(IntoElement)]
pub struct Input {
  state: Entity<InputState>,
  style: gpui_kit::StyleRefinement,
  core: InputCore,
}

/// Nova presentation for GPUI Kit's ordinary multi-line editing state.
///
/// The element's props (disabled, read-only, label, theme colors, text
/// alignment and the right-click menu, spelling
/// items included) are pushed into the state only when
/// they change, not on every frame. A change made directly on the state,
/// such as `set_disabled` or `set_editor_style`, sticks until the element's
/// props change.
#[derive(IntoElement)]
pub struct Textarea {
  state: Entity<TextareaState>,
  style: gpui_kit::StyleRefinement,
  core: InputCore,
  misspellings: Option<Entity<Misspellings>>,
}

/// Replaces a misspelled range with a suggestion in one undoable edit.
///
/// Reuse gpuicn's registered action so the application does not register the
/// same action name twice.
pub use gpuicn::input::ReplaceMisspelling;

type SpellingMenuHandler = Rc<dyn Fn(&mut SpellingMenu, &mut Window, &mut App)>;

/// Misspelled byte ranges in a textarea, drawn as wavy underlines.
///
/// The application checks the spelling itself, with the platform's checker,
/// and passes the ranges to `set` a moment after typing stops. Edits shift
/// the ranges after them and drop the ones they touch, so no underline sits
/// on the wrong text before fresh ranges arrive. Attach it with
/// `Textarea::misspellings`; `ComposerState` has one built in.
pub struct Misspellings {
  input: Entity<TextareaState>,
  ranges: Vec<Range<usize>>,
  text: SharedString,
  menu: Option<SpellingMenuHandler>,
  /// The right-click menu where the platform has no native popup
  /// (Linux, the web), drawn by the textarea.
  drawn: Entity<MenuState>,
  _subscription: Subscription,
}

/// Notifications from `Misspellings`.
#[derive(Clone, Debug, PartialEq)]
pub enum MisspellingsEvent {
  /// A suggestion replaced a misspelled range.
  Replaced {
    /// The range that was replaced, in the text before the edit.
    range: Range<usize>,
    /// The text that replaced it.
    text: SharedString,
  },
}

impl EventEmitter<MisspellingsEvent> for Misspellings {}

impl Misspellings {
  /// Tracks misspellings for `input`.
  pub fn new(input: &Entity<TextareaState>, cx: &mut Context<Self>) -> Self {
    let subscription = cx.subscribe(input, |this, input, event, cx| {
      if let InputEvent::Change = event {
        if this.ranges.is_empty() {
          return;
        }
        let text = input.read(cx).value();
        let changed = this.follow_edit(&text);
        this.text = text;
        if changed {
          cx.notify();
        }
      }
    });
    Self {
      text: input.read(cx).value(),
      input: input.clone(),
      ranges: Vec::new(),
      menu: None,
      drawn: gpui_kit::AppContext::new(cx, |cx| MenuState::new([], cx)),
      _subscription: subscription,
    }
  }

  /// Replaces the misspelled ranges: byte offsets into the current value.
  /// Ranges outside the text or off character boundaries are dropped.
  pub fn set(&mut self, ranges: impl IntoIterator<Item = Range<usize>>, cx: &mut Context<Self>) {
    let text = self.input.read(cx).value();
    let mut ranges: Vec<_> = ranges
      .into_iter()
      .filter(|range| {
        range.start < range.end
          && text.is_char_boundary(range.start)
          && text.is_char_boundary(range.end)
      })
      .collect();
    ranges.sort_by_key(|range| range.start);
    self.ranges = ranges;
    self.text = text;
    cx.notify();
  }

  /// The current misspelled ranges, in order.
  pub fn ranges(&self) -> &[Range<usize>] {
    &self.ranges
  }

  /// The misspelled range at byte `offset`, its ends included.
  pub fn range_at(&self, offset: usize) -> Option<Range<usize>> {
    self
      .ranges
      .iter()
      .find(|range| range.start <= offset && offset <= range.end)
      .cloned()
  }

  /// Builds the menu for a right-click inside a misspelled range. Its items
  /// go above Cut, Copy, Paste and Select All; a right-click elsewhere shows
  /// only those.
  pub fn on_menu(&mut self, handler: impl Fn(&mut SpellingMenu, &mut Window, &mut App) + 'static) {
    self.menu = Some(Rc::new(handler));
  }

  /// Replaces `range` with `text` as one undoable edit and selects nothing,
  /// leaving the caret after it.
  pub fn replace(
    &mut self,
    range: Range<usize>,
    text: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let text = text.into();
    let value = self.input.read(cx).value();
    if range.end > value.len()
      || !value.is_char_boundary(range.start)
      || !value.is_char_boundary(range.end)
    {
      return;
    }
    let replacement = text.clone();
    self.input.update(cx, |input, cx| {
      input.set_selected_range(range.clone(), cx);
      input.replace(replacement, window, cx);
    });
    cx.emit(MisspellingsEvent::Replaced { range, text });
  }

  /// Moves the ranges after an edit and drops the ranges it touched.
  /// Returns whether any range moved or was dropped.
  fn follow_edit(&mut self, new: &str) -> bool {
    let old = self.text.as_ref();
    if old == new || self.ranges.is_empty() {
      return false;
    }
    let prefix = old
      .char_indices()
      .zip(new.chars())
      .find(|((_, a), b)| a != b)
      .map_or(old.len().min(new.len()), |((index, _), _)| index);
    let suffix = old[prefix..]
      .chars()
      .rev()
      .zip(new[prefix..].chars().rev())
      .take_while(|(a, b)| a == b)
      .map(|(a, _)| a.len_utf8())
      .sum::<usize>();
    let removed = prefix..old.len() - suffix;
    let inserted = new.len() - suffix - prefix;
    let mut changed = false;
    self.ranges.retain_mut(|range| {
      if range.end < removed.start || (range.end == removed.start && inserted == 0) {
        true
      } else if range.start > removed.end
        || (range.start == removed.end && removed.end > removed.start)
      {
        let start = range.start - removed.len() + inserted;
        let end = range.end - removed.len() + inserted;
        if start != range.start || end != range.end {
          range.start = start;
          range.end = end;
          changed = true;
        }
        true
      } else {
        changed = true;
        false
      }
    });
    changed
  }
}

/// The items a right-click on a misspelled word adds above Cut, Copy and
/// Paste: suggestions, then the application's own actions such as
/// "Ignore" or "Add to dictionary".
pub struct SpellingMenu {
  range: Range<usize>,
  word: SharedString,
  entries: Vec<Entry>,
}

/// A row of the right-click menu, shown natively on macOS and Windows and
/// drawn elsewhere.
enum Entry {
  Item {
    label: SharedString,
    action: Box<dyn gpui_kit::Action>,
    disabled: bool,
  },
  Separator,
}

impl Entry {
  fn item(label: SharedString, action: Box<dyn gpui_kit::Action>) -> Self {
    Self::Item {
      label,
      action,
      disabled: false,
    }
  }
}

impl SpellingMenu {
  /// The misspelled byte range under the pointer.
  pub fn range(&self) -> Range<usize> {
    self.range.clone()
  }
  /// The misspelled word.
  pub fn word(&self) -> &SharedString {
    &self.word
  }
  /// Adds a suggestion; choosing it replaces the word in one undoable edit.
  pub fn suggestion(&mut self, text: impl Into<SharedString>) -> &mut Self {
    let text = text.into();
    let action = ReplaceMisspelling {
      range: self.range.clone(),
      text: text.clone(),
    };
    self.entries.push(Entry::item(text, Box::new(action)));
    self
  }
  /// Adds an item that dispatches the application's own action.
  pub fn item(
    &mut self,
    label: impl Into<SharedString>,
    action: Box<dyn gpui_kit::Action>,
  ) -> &mut Self {
    self.entries.push(Entry::item(label.into(), action));
    self
  }
  /// Adds a separator line.
  pub fn separator(&mut self) -> &mut Self {
    self.entries.push(Entry::Separator);
    self
  }
}

/// Cut, Copy, Paste and Select All, after the menu's own items.
fn edit_entries(entries: &mut Vec<Entry>, copyable: bool, editable: bool, cx: &App) {
  if !entries.is_empty() {
    entries.push(Entry::Separator);
  }
  let item = |label: UiText, disabled: bool, action: Box<dyn gpui_kit::Action>| Entry::Item {
    label: locale::text(cx, label),
    action,
    disabled,
  };
  entries.extend([
    item(
      UiText::Cut,
      !(editable && copyable),
      Box::new(gpui_kit::base::input::Cut),
    ),
    item(
      UiText::Copy,
      !copyable,
      Box::new(gpui_kit::base::input::Copy),
    ),
    item(
      UiText::Paste,
      !editable,
      Box::new(gpui_kit::base::input::Paste),
    ),
    Entry::Separator,
    item(
      UiText::SelectAll,
      false,
      Box::new(gpui_kit::base::input::SelectAll),
    ),
  ]);
}

/// Shows the menu as the platform's own popup.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn show_menu(
  entries: Vec<Entry>,
  position: gpui_kit::Point<gpui_kit::Pixels>,
  _: Option<&Entity<MenuState>>,
  _: &FocusHandle,
  window: &mut Window,
  cx: &mut App,
) {
  let mut menu = NativeMenu::new();
  for entry in entries {
    menu = match entry {
      Entry::Item {
        label,
        action,
        disabled,
      } => menu.menu_with_disabled(label, disabled, action),
      Entry::Separator => menu.separator(),
    };
  }
  menu.show(position, window, cx);
}

/// Draws the menu where there is no native popup. GPUI Kit's drawn
/// fallback lives in its own window root, which an app with a root view of
/// its own doesn't have, so the menu never showed on Linux or the web.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn show_menu(
  entries: Vec<Entry>,
  position: gpui_kit::Point<gpui_kit::Pixels>,
  drawn: Option<&Entity<MenuState>>,
  input: &FocusHandle,
  window: &mut Window,
  cx: &mut App,
) {
  let Some(drawn) = drawn else {
    return;
  };
  let items: Vec<MenuItem> = entries
    .into_iter()
    .enumerate()
    .map(|(index, entry)| match entry {
      Entry::Separator => MenuItem::separator(),
      Entry::Item {
        label,
        action,
        disabled,
      } => MenuItem::new(("input-menu", index as u64), label)
        .disabled(disabled)
        // Sent to the input itself: the menu's focus is beside the
        // input's in the tree, so Cut, Copy, Paste and Select All
        // dispatched from it would not reach the input's handlers.
        .on_click({
          let input = input.clone();
          move |_, window, cx| input.dispatch_action(action.as_ref(), window, cx)
        }),
    })
    .collect();
  drawn.update(cx, |menu, cx| {
    menu.set_items(items, cx);
    menu.open_at(Some(position), window, cx);
  });
}

/// Paints a 1px wavy underline under each misspelled range that is laid out.
fn misspelling_underlines(
  input: Entity<TextareaState>,
  misspellings: Entity<Misspellings>,
  theme: &UiTheme,
) -> impl IntoElement {
  let color = theme.colors.destructive;
  canvas(
    |_, _, _| {},
    move |bounds, _, window, cx| {
      let input = input.read(cx);
      let style = UnderlineStyle {
        thickness: px(1.),
        color: Some(color.into()),
        wavy: true,
      };
      window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for range in misspellings.read(cx).ranges() {
          let Some(word) = input.range_to_bounds(range) else {
            continue;
          };
          let line = input.line_height().unwrap_or(px(20.));
          // A word that wraps onto the next line has no single box.
          if word.size.height > line * 1.5 || word.size.width <= px(0.) {
            continue;
          }
          let origin = point(word.left(), word.bottom() - px(3.));
          window.paint_underline(origin, word.size.width, &style);
        }
      });
    },
  )
  .absolute()
  .inset_0()
}

impl Textarea {
  /// Creates a Nova textarea using the caller's retained Kit editing state.
  pub fn new(state: &Entity<TextareaState>) -> Self {
    Self {
      state: state.clone(),
      style: Default::default(),
      core: InputCore::default(),
      misspellings: None,
    }
  }
  /// Draws the placeholder in `color` instead of the theme's muted
  /// foreground, for a field whose hint should recede further, such as a
  /// chat composer's.
  pub fn placeholder_color(mut self, color: impl Into<Rgba>) -> Self {
    self.core.placeholder_color = Some(color.into());
    self
  }
  /// Underlines the ranges in `misspellings` with a wavy destructive line
  /// and adds its spelling items, then Cut, Copy, Paste and Select All, to
  /// the right-click menu.
  pub fn misspellings(mut self, misspellings: &Entity<Misspellings>) -> Self {
    self.misspellings = Some(misspellings.clone());
    self
  }
  /// Sets the accessible name of the control.
  pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
    self.core.label = Some(label.into());
    self
  }
  /// Disables interaction and applies the disabled appearance.
  pub fn disabled(mut self, value: bool) -> Self {
    self.core.disabled = value;
    self
  }
  /// Prevents user changes while preserving focus and reading.
  pub fn read_only(mut self, value: bool) -> Self {
    self.core.read_only = value;
    self
  }
  /// Applies validation error colors and an invalid accessibility description.
  pub fn invalid(mut self, value: bool) -> Self {
    self.core.invalid = value;
    self
  }
  /// Controls the Nova textarea border and background.
  pub fn bordered(mut self, value: bool) -> Self {
    self.core.bordered = value;
    self
  }
  /// Intercepts native clipboard payloads before the default text insertion.
  /// Returning `true` consumes the paste; `false` keeps normal text paste.
  /// Browser image/file paste needs async clipboard permission and is not
  /// available through this synchronous hook.
  pub fn on_paste(
    mut self,
    handler: impl Fn(&ClipboardItem, &mut Window, &mut App) -> bool + 'static,
  ) -> Self {
    self.core.paste_handler = Some(Rc::new(handler));
    self
  }
  #[doc(hidden)]
  pub fn is_disabled(&self) -> bool {
    self.core.disabled
  }
  #[doc(hidden)]
  pub fn is_read_only(&self) -> bool {
    self.core.read_only
  }
  #[doc(hidden)]
  pub fn is_invalid(&self) -> bool {
    self.core.invalid
  }
  #[doc(hidden)]
  pub fn field_focus_handle(&self, cx: &App) -> FocusHandle {
    self.state.read(cx).focus_handle(cx)
  }
}

impl Styled for Textarea {
  fn style(&mut self) -> &mut gpui_kit::StyleRefinement {
    &mut self.style
  }
}
impl Input {
  /// Creates a Nova input using the caller's retained Kit editing state.
  pub fn new(state: &Entity<InputState>) -> Self {
    Self {
      state: state.clone(),
      style: Default::default(),
      core: InputCore::default(),
    }
  }
  /// Sets the accessible name of the control.
  pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
    self.core.label = Some(label.into());
    self
  }
  /// Disables interaction and applies the disabled appearance.
  pub fn disabled(mut self, value: bool) -> Self {
    self.core.disabled = value;
    self
  }
  /// Prevents user changes while preserving focus and reading.
  pub fn read_only(mut self, value: bool) -> Self {
    self.core.read_only = value;
    self
  }
  /// Applies validation error colors and an invalid accessibility description.
  pub fn invalid(mut self, value: bool) -> Self {
    self.core.invalid = value;
    self
  }
  /// Controls the Nova input border and background.
  pub fn bordered(mut self, value: bool) -> Self {
    self.core.bordered = value;
    self
  }
  /// Intercepts native clipboard payloads before the default text insertion.
  /// Returning `true` consumes the paste; `false` keeps normal text paste.
  /// Browser image/file paste needs async clipboard permission and is not
  /// available through this synchronous hook.
  pub fn on_paste(
    mut self,
    handler: impl Fn(&ClipboardItem, &mut Window, &mut App) -> bool + 'static,
  ) -> Self {
    self.core.paste_handler = Some(Rc::new(handler));
    self
  }
  #[doc(hidden)]
  pub fn is_disabled(&self) -> bool {
    self.core.disabled
  }
  #[doc(hidden)]
  pub fn is_read_only(&self) -> bool {
    self.core.read_only
  }
  #[doc(hidden)]
  pub fn is_invalid(&self) -> bool {
    self.core.invalid
  }
  #[doc(hidden)]
  pub fn field_focus_handle(&self, cx: &App) -> FocusHandle {
    self.state.read(cx).focus_handle(cx)
  }
}
impl Styled for Input {
  fn style(&mut self) -> &mut gpui_kit::StyleRefinement {
    &mut self.style
  }
}
impl RenderOnce for Input {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let theme = UiTheme::read(cx).clone();
    let root = self
      .core
      .render("input", self.state, &theme, window, cx)
      .h(theme.space(8.))
      .items_center();
    gpuicn::theme::apply_style(root, &self.style)
  }
}

impl RenderOnce for Textarea {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let theme = UiTheme::read(cx).clone();
    let input = self.state.clone();
    let editable = !self.core.disabled && !self.core.read_only;
    let has_spelling = self.misspellings.is_some();
    let root = self
      .core
      .render_with_menu("textarea", self.state, has_spelling, &theme, window, cx)
      .min_h(theme.space(16.))
      .items_start()
      .py(theme.space(2.));
    let root = match self.misspellings {
      Some(misspellings) => {
        let sync_key = (editable, misspellings.entity_id());
        let changed = window.with_global_id(
          ElementId::from(("textarea-spelling-sync", input.entity_id())),
          |gid, window| {
            window.with_element_state::<(bool, gpui_kit::EntityId), _>(gid, |prev, _| {
              let changed = prev != Some(sync_key);
              (changed, sync_key)
            })
          },
        );
        if changed {
          install_spelling_menu(&input, &misspellings, editable, cx);
        }
        let replacer = misspellings.clone();
        root
          .relative()
          .when(editable, |root| {
            root.on_action(move |action: &ReplaceMisspelling, window, cx| {
              replacer.update(cx, |misspellings, cx| {
                misspellings.replace(action.range.clone(), action.text.clone(), window, cx)
              });
            })
          })
          .child(misspelling_underlines(input, misspellings.clone(), &theme))
          .child(misspellings.read(cx).drawn.clone())
      }
      None => root,
    };
    gpuicn::theme::apply_style(root, &self.style)
  }
}

/// Shows the spelling items and the edit items on a right-click.
fn install_spelling_menu(
  input: &Entity<TextareaState>,
  misspellings: &Entity<Misspellings>,
  editable: bool,
  cx: &mut App,
) {
  let misspellings = misspellings.downgrade();
  let weak_input = input.downgrade();
  input.update(cx, |state, _| {
    state.on_context_menu(Rc::new(move |_, capabilities, position, window, cx| {
      let (Some(input), Some(misspellings)) = (weak_input.upgrade(), misspellings.upgrade()) else {
        return;
      };
      // The right-click has already moved the caret to the word.
      let (cursor, value) = {
        let input = input.read(cx);
        (input.cursor(), input.value())
      };
      let found = misspellings.read(cx).range_at(cursor);
      let handler = misspellings.read(cx).menu.clone();
      let drawn = misspellings.read(cx).drawn.clone();
      let mut entries = Vec::new();
      if let (Some(range), Some(handler), true) = (found, handler, editable) {
        let mut spelling = SpellingMenu {
          word: value
            .get(range.clone())
            .unwrap_or_default()
            .to_string()
            .into(),
          range,
          entries,
        };
        handler(&mut spelling, window, cx);
        entries = spelling.entries;
      }
      edit_entries(
        &mut entries,
        capabilities.is_copyable(),
        editable && !capabilities.is_readonly(),
        cx,
      );
      let focus = input.read(cx).focus_handle(cx);
      show_menu(entries, position, Some(&drawn), &focus, window, cx);
    }));
  });
}

/// The Nova editing frame around any Kit input state. `Input` and `Textarea`
/// differ only in their size, so both build on this.
#[doc(hidden)]
pub struct InputCore {
  pub label: Option<SharedString>,
  pub disabled: bool,
  pub read_only: bool,
  pub invalid: bool,
  pub bordered: bool,
  pub paste_handler: Option<PasteHandler>,
  /// Overrides the placeholder's color, the editor's muted foreground.
  pub placeholder_color: Option<Rgba>,
}

impl Default for InputCore {
  fn default() -> Self {
    Self {
      label: None,
      disabled: false,
      read_only: false,
      invalid: false,
      bordered: true,
      paste_handler: None,
      placeholder_color: None,
    }
  }
}

impl InputCore {
  /// The editor colors every Kit input in a gpuicn app uses.
  pub fn editor_style(theme: &UiTheme) -> InputEditorStyle {
    let colors = theme.colors;
    InputEditorStyle {
      foreground: colors.foreground.into(),
      muted_foreground: colors.muted_foreground.into(),
      background: colors.background.into(),
      border: colors.input.into(),
      selection: colors.ring.opacity(0.3).into(),
      caret: colors.foreground.into(),
      ..Default::default()
    }
  }

  /// This field's editor colors: the theme's, with its own placeholder
  /// color if it has one.
  fn field_editor_style(&self, theme: &UiTheme) -> InputEditorStyle {
    let mut style = Self::editor_style(theme);
    if let Some(color) = self.placeholder_color {
      style.muted_foreground = color.into();
    }
    style
  }

  #[doc(hidden)]
  pub fn render<M: InputModeKind>(
    self,
    kind: &'static str,
    state: Entity<InputBaseState<M>>,
    theme: &UiTheme,
    window: &mut Window,
    cx: &mut App,
  ) -> InputBase {
    self.render_with_menu(kind, state, false, theme, window, cx)
  }

  fn render_with_menu<M: InputModeKind>(
    self,
    kind: &'static str,
    state: Entity<InputBaseState<M>>,
    has_custom_menu: bool,
    theme: &UiTheme,
    window: &mut Window,
    cx: &mut App,
  ) -> InputBase {
    let editor_style = self.field_editor_style(theme);
    let direction = theme.direction;
    let editable = !self.disabled && !self.read_only;
    // Every input gets Cut, Copy, Paste and Select All on a right-click;
    // a textarea with misspellings replaces this with its own menu.
    // On macOS and Windows show_menu uses NativeMenu and ignores drawn.
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let menu = (!has_custom_menu).then(|| {
      window.use_keyed_state(
        ElementId::from(("input-menu", state.entity_id())),
        cx,
        |_, cx| MenuState::new([], cx),
      )
    });
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let menu: Option<Entity<MenuState>> = None;

    #[derive(PartialEq)]
    struct SyncedInput {
      disabled: bool,
      read_only: bool,
      colors: UiColors,
      placeholder_color: Option<Rgba>,
      label: Option<SharedString>,
      masked: bool,
      placeholder: SharedString,
      text_align: gpui_kit::TextAlign,
      has_custom_menu: bool,
    }

    let (masked, placeholder) = {
      let presentation = state.read(cx).presentation();
      (presentation.is_masked(), presentation.placeholder().clone())
    };
    let sync_key = SyncedInput {
      disabled: self.disabled,
      read_only: self.read_only,
      colors: theme.colors,
      placeholder_color: self.placeholder_color,
      label: self.label.clone(),
      masked,
      placeholder: placeholder.clone(),
      text_align: direction.start_align(),
      has_custom_menu,
    };
    // Push the props into the state only when they change, not on every
    // frame. `Input` and `Textarea` document that a direct change on the
    // state sticks until then.
    let needs_sync = window.with_global_id(
      ElementId::from(("input-sync", state.entity_id())),
      |gid, window| {
        window.with_element_state::<SyncedInput, _>(gid, |prev, _| {
          let changed = prev.as_ref() != Some(&sync_key);
          (changed, sync_key)
        })
      },
    );
    if needs_sync {
      let drawn = menu.clone();
      let input_focus = state.read(cx).focus_handle(cx);
      state.update(cx, |state, cx| {
        if !has_custom_menu {
          state.on_context_menu(Rc::new(move |_, capabilities, position, window, cx| {
            let mut entries = Vec::new();
            edit_entries(
              &mut entries,
              capabilities.is_copyable(),
              editable && !capabilities.is_readonly(),
              cx,
            );
            show_menu(entries, position, drawn.as_ref(), &input_focus, window, cx);
          }));
        }
        state.set_disabled(self.disabled, cx);
        state.set_readonly(self.read_only, cx);
        state.set_editor_style(editor_style);
        // The editor owns keyboard focus, text runs and accessible actions.
        // Project the field there, leaving just one accessible input.
        let role = if masked {
          Role::PasswordInput
        } else {
          Role::TextInput
        };
        state.set_accessibility(
          InputAccessibility::new(Some(role))
            .with_label(self.label)
            .with_placeholder(Some(placeholder))
            .with_value_exposed(!masked),
        );
        // Single-line inputs start at the reading edge; Kit leaves
        // multi-line alignment to the text itself.
        state.set_text_align(direction.start_align(), cx);
      });
    }
    let read_only_text = locale::text(cx, UiText::ReadOnly);
    let invalid_text = locale::text(cx, UiText::InvalidValue);
    let read = state.read(cx);
    let focus_handle = read.focus_handle(cx);
    let focused = focus_handle.is_focused(window) && !self.disabled;
    let click_state = state.clone();
    let paste_handler = self
      .paste_handler
      .filter(|_| !self.disabled && !self.read_only);
    let root = InputBase::new(ElementId::from((kind, state.entity_id())))
      .focused(focused)
      .disabled(self.disabled)
      .role(if self.disabled || self.read_only || self.invalid {
        RoleOverride::Role(Role::Group)
      } else {
        RoleOverride::Presentational
      })
      .when(self.read_only, |root| root.aria_description(read_only_text))
      .when(self.invalid, |root| root.aria_description(invalid_text))
      .when(direction.is_rtl(), |root| {
        root.key_context(locale::RTL_INPUT_CONTEXT)
      })
      .when(!self.disabled, |root| {
        root.on_mouse_down(MouseButton::Left, move |_, window, cx| {
          click_state.update(cx, |state, cx| state.focus(window, cx));
        })
      })
      .flex()
      .w_full()
      .min_w_0()
      .px(theme.space(2.5))
      .text_color(theme.colors.foreground);
    let root = if self.bordered {
      let frame = control::frame(root, theme, self.invalid);
      let colors = theme.colors;
      let dark = theme.mode == ThemeMode::Dark;
      if self.invalid {
        let border = if dark {
          colors.destructive.opacity(0.5)
        } else {
          colors.destructive
        };
        let ring = colors.destructive.opacity(if dark { 0.4 } else { 0.2 });
        frame.border_color(border).shadow(ring_shadow(ring))
      } else if focused {
        frame
          .border_color(colors.ring)
          .shadow(ring_shadow(theme.control().ring))
      } else {
        frame
      }
    } else {
      text::sm(root, theme)
    };
    root
      .when(self.disabled, |root| {
        let fill = theme
          .colors
          .input
          .opacity(if theme.mode == ThemeMode::Dark {
            0.8
          } else {
            0.5
          });
        root.bg(fill).cursor_not_allowed()
      })
      .when_some(paste_handler, |root, handler| {
        root.capture_action(move |_: &gpui_kit::base::input::Paste, window, cx| {
          if let Some(clipboard) = cx.read_from_clipboard()
            && handler(&clipboard, window, cx)
          {
            cx.stop_propagation();
          }
        })
      })
      .child(state)
      .when_some(menu, |root, menu| root.child(menu))
  }
}

fn ring_shadow(color: Rgba) -> Vec<BoxShadow> {
  vec![BoxShadow::new(px(0.), px(0.), color.into()).spread_radius(px(3.))]
}
