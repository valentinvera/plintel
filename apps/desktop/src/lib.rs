//! Headless application orchestration, independent of the desktop UI.

pub mod conversation;
pub mod session_backend;

#[cfg(test)]
mod tests {
  // Compiling and running this harness without `desktop` is the smoke test.
  #[test]
  fn headless_test_harness_runs() {}
}
