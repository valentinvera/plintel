//! Prepared line changes shared by headless application state and the desktop view.

use std::sync::Arc;

/// One row of a unified diff, without its line terminator.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DiffLine {
  Context(Arc<str>),
  Added(Arc<str>),
  Removed(Arc<str>),
}

/// The bounded preview for one file. Omitted changes have no misleading counts.
#[derive(Debug, Eq, PartialEq)]
pub enum DiffContent {
  Hunks {
    added: usize,
    removed: usize,
    hunks: Vec<Vec<DiffLine>>,
  },
  TooLarge,
}
