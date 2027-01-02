mod common;

use common::{Host, TIMEOUT};
use plintel_client::{ClientError, projects_create, projects_list, projects_open};
use plintel_core::protocol::{ErrorCode, ResponsePayload};

#[test]
fn lists_opens_and_creates_projects_over_one_shot_connections() {
  let host = Host::start(|_| {});
  let projects_dir = host.dir.path().join("projects");

  // Starts empty.
  let ResponsePayload::ProjectsList {
    projects_dir: dir,
    projects,
  } = projects_list(host.address.clone(), host.token.clone(), TIMEOUT).unwrap()
  else {
    panic!("expected a projects list");
  };
  assert_eq!(dir, projects_dir.display().to_string());
  assert!(projects.is_empty());

  // Create places a directory under the host's projects folder.
  let ResponsePayload::ProjectCreated { project } = projects_create(
    host.address.clone(),
    host.token.clone(),
    TIMEOUT,
    "new-project",
  )
  .unwrap() else {
    panic!("expected a created project");
  };
  assert_eq!(project.name, "new-project");
  let created = projects_dir.join("new-project");
  assert_eq!(
    project.path,
    created.canonicalize().unwrap().display().to_string()
  );
  assert!(created.is_dir());

  // The new project is now listed, most recent first.
  let ResponsePayload::ProjectsList { projects: list, .. } =
    projects_list(host.address.clone(), host.token.clone(), TIMEOUT).unwrap()
  else {
    panic!("expected a projects list");
  };
  assert_eq!(list, vec![project.clone()]);

  // Open reusing the absolute path returned by create.
  let ResponsePayload::ProjectOpened { project: opened } = projects_open(
    host.address.clone(),
    host.token.clone(),
    TIMEOUT,
    &project.path,
  )
  .unwrap() else {
    panic!("expected an opened project");
  };
  assert_eq!(opened, project);
}

#[test]
fn open_and_create_surface_host_error_codes() {
  let host = Host::start(|_| {});
  // Connecting completes the server's startup (which creates the projects
  // directory), so the file below has a known home.
  let _ = host.connect();
  let projects_dir = host.dir.path().join("projects");
  let file = projects_dir.join("file");
  std::fs::write(&file, "keep").unwrap();

  assert_eq!(
    projects_create(host.address.clone(), host.token.clone(), TIMEOUT, "../bad"),
    Err(ClientError::Host {
      code: ErrorCode::InvalidName,
      message: "Invalid project name".into()
    })
  );
  assert!(matches!(
    projects_open(
      host.address.clone(),
      host.token.clone(),
      TIMEOUT,
      "relative"
    ),
    Err(ClientError::Host {
      code: ErrorCode::InvalidPath,
      ..
    })
  ));
  assert!(matches!(
    projects_open(
      host.address.clone(),
      host.token.clone(),
      TIMEOUT,
      &host.dir.path().join("gone").display().to_string(),
    ),
    Err(ClientError::Host {
      code: ErrorCode::NotFound,
      ..
    })
  ));
  assert!(matches!(
    projects_open(
      host.address.clone(),
      host.token.clone(),
      TIMEOUT,
      &file.display().to_string()
    ),
    Err(ClientError::Host {
      code: ErrorCode::NotADirectory,
      ..
    })
  ));
}
