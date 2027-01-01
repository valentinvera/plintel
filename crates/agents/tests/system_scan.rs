use plintel_agents::{DetectEnv, detect_all};

#[test]
#[ignore = "inspects the agent CLIs installed on the host machine"]
fn scan_system_for_agents() {
  let env = DetectEnv::from_system();
  println!("search_dirs: {:?}", env.search_dirs());
  for (kind, detection) in detect_all(&env) {
    println!(
      "{} ({}): {:?}",
      kind.display_name(),
      kind.binary_name(),
      detection
    );
  }
}
