use std::{path::Path, sync::Arc};

use plintel_acp::FileDiff;
use plintel_ui::diff::{DiffContent, DiffLine};
use similar::{ChangeTag, TextDiff};

use super::display_path;

const MAX_BYTES: usize = 256 * 1024;
const MAX_LINES: usize = 400;

/// One file on a pending permission card, ready to render without the source files.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PermissionDiff {
  pub path: String,
  pub is_new: bool,
  pub content: Arc<DiffContent>,
}

impl PermissionDiff {
  pub(super) fn new(file: FileDiff, project_root: &Path) -> Self {
    Self {
      path: display_path(&file.path, project_root),
      is_new: file.old_text.is_none(),
      content: Arc::new(build_hunks(
        file.old_text.as_deref().unwrap_or_default(),
        &file.new_text,
      )),
    }
  }
}

fn build_hunks(old: &str, new: &str) -> DiffContent {
  if old.len() + new.len() > MAX_BYTES {
    return DiffContent::TooLarge;
  }

  let diff = TextDiff::from_lines(old, new);
  let mut hunks = Vec::new();
  let mut added = 0;
  let mut removed = 0;
  let mut rendered = 0;
  for group in diff.grouped_ops(3) {
    let mut lines = Vec::new();
    for change in group.iter().flat_map(|op| diff.iter_changes(op)) {
      rendered += 1;
      if rendered > MAX_LINES {
        return DiffContent::TooLarge;
      }
      let text = change.value().trim_end_matches(['\r', '\n']).into();
      lines.push(match change.tag() {
        ChangeTag::Equal => DiffLine::Context(text),
        ChangeTag::Insert => {
          added += 1;
          DiffLine::Added(text)
        }
        ChangeTag::Delete => {
          removed += 1;
          DiffLine::Removed(text)
        }
      });
    }
    hunks.push(lines);
  }
  DiffContent::Hunks {
    added,
    removed,
    hunks,
  }
}

#[cfg(test)]
mod tests {
  use super::{DiffContent, DiffLine, MAX_BYTES, MAX_LINES, build_hunks};

  #[test]
  fn middle_edit_keeps_three_lines_of_context_on_each_side() {
    let old = "0\n1\n2\n3\n4\n5\n6\n7\n8\n9\n";
    assert_eq!(
      build_hunks(old, &old.replace('5', "five")),
      DiffContent::Hunks {
        added: 1,
        removed: 1,
        hunks: vec![vec![
          DiffLine::Context("2".into()),
          DiffLine::Context("3".into()),
          DiffLine::Context("4".into()),
          DiffLine::Removed("5".into()),
          DiffLine::Added("five".into()),
          DiffLine::Context("6".into()),
          DiffLine::Context("7".into()),
          DiffLine::Context("8".into()),
        ]],
      }
    );
  }

  #[test]
  fn identical_text_has_no_hunks() {
    assert_eq!(
      build_hunks("same\n", "same\n"),
      DiffContent::Hunks {
        added: 0,
        removed: 0,
        hunks: vec![]
      }
    );
  }

  #[test]
  fn byte_limit_counts_both_inputs() {
    let half = "a".repeat(MAX_BYTES / 2);
    assert_ne!(build_hunks(&half, &half), DiffContent::TooLarge);
    assert_eq!(
      build_hunks(&half, &format!("{half}b")),
      DiffContent::TooLarge
    );
  }

  #[test]
  fn line_limit_counts_context_and_changes_across_hunks() {
    let middle = "same\n".repeat(MAX_LINES);
    let old = format!("old\n{middle}end\n");
    // Two deletions, six context lines, and the last insertion also count.
    let new = format!("{}{middle}last\n", "new\n".repeat(MAX_LINES - 9));
    assert!(
      matches!(build_hunks(&old, &new), DiffContent::Hunks { hunks, .. } if hunks.len() == 2)
    );
    assert_eq!(
      build_hunks(&old, &format!("more\n{new}")),
      DiffContent::TooLarge
    );
  }
}
