//! Headless application orchestration, independent of the desktop UI.
//!
//! The GPUI probe remains in the binary, behind the `desktop` feature.

#[cfg(test)]
mod tests {
  // Compiling and running this harness without `desktop` is the smoke test.
  #[test]
  fn headless_test_harness_runs() {}
}
