//! Headless application orchestration, independent of the desktop UI.

pub mod agent_launch;
pub mod conversation;
pub mod recent_projects;

#[cfg(test)]
mod tests {
  // Compiling and running this harness without `desktop` is the smoke test.
  #[test]
  fn headless_test_harness_runs() {}
}
