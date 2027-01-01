// Vendored from ruxtui 0.4.1: src/components/selection/rows.rs
// License: Apache-2.0 (see crates/ui/licenses/ruxtui/LICENSE and NOTICE)
// Modified for Plintel: import glyph layout types through gpui_kit.
//! Rows of a text as they show on the screen, after it wraps.

use std::{ops::Range, sync::Arc};

use gpui_kit::{Pixels, TextAlign, TextLayout, WrappedLineLayout, px};

pub(super) struct Row {
  /// In bytes of the text.
  pub(super) range: Range<usize>,
  pub(super) top: Pixels,
  height: Pixels,
  /// Whether the text has a line break, or ends, after the row.
  pub(super) ends_line: bool,
  line: Arc<WrappedLineLayout>,
  line_start: usize,
  /// Where the line would start if it did not wrap.
  line_left: Pixels,
}

impl Row {
  pub(super) fn bottom(&self) -> Pixels {
    self.top + self.height
  }

  pub(super) fn x(&self, offset: usize) -> Pixels {
    let layout = &self.line.unwrapped_layout;
    self.line_left + layout.x_for_index(offset - self.line_start)
  }

  pub(super) fn offset_at(&self, x: Pixels) -> usize {
    let layout = &self.line.unwrapped_layout;
    let offset = layout.closest_index_for_x(x - self.line_left);
    (self.line_start + offset).clamp(self.range.start, self.range.end)
  }

  /// The end of a row that wraps is the start of the next one, so it does not count.
  pub(super) fn holds(&self, offset: usize) -> bool {
    self.range.contains(&offset) || (self.ends_line && offset == self.range.end)
  }

  /// End of the row without the space where it wraps.
  pub(super) fn visible_end(&self, text: &str) -> usize {
    if self.ends_line {
      return self.range.end;
    }
    let row = &text[self.range.clone()];
    let without_space = row.trim_end().len();
    if without_space < row.len() {
      self.range.start + without_space
    } else {
      // A long word that wraps in the middle.
      self.range.start + row.char_indices().next_back().map_or(0, |(at, _)| at)
    }
  }
}

pub(super) fn rows(layout: &TextLayout, align: TextAlign) -> Vec<Row> {
  let (bounds, height) = (layout.bounds(), layout.line_height());
  let mut rows = Vec::new();
  let mut top = bounds.top();
  let mut line_start = 0;
  for line in layout.line_layouts() {
    let unwrapped = &line.unwrapped_layout;
    let wraps = line
      .wrap_boundaries()
      .iter()
      .map(|wrap| unwrapped.runs[wrap.run_ix].glyphs[wrap.glyph_ix].index);
    let mut start = 0;
    for end in wraps.chain([line.len()]) {
      let left = unwrapped.x_for_index(start);
      let free = bounds.size.width - (unwrapped.x_for_index(end) - left);
      let indent = match align {
        TextAlign::Left => px(0.),
        TextAlign::Center => free / 2.,
        TextAlign::Right => free,
      };
      rows.push(Row {
        range: line_start + start..line_start + end,
        top,
        height,
        ends_line: end == line.len(),
        line: line.clone(),
        line_start,
        line_left: bounds.left() + indent - left,
      });
      top += height;
      start = end;
    }
    line_start += line.len() + 1;
  }
  rows
}
