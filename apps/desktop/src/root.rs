//! The window root: chooses between the start screen and a project view.

use gpui_kit::*;
use plintel_app::session_backend::SessionTarget;
use plintel_ui::theme::ThemeMode;

use crate::project_view::{ProjectView, ProjectViewEvent};
use crate::start_screen::{StartScreen, StartScreenEvent};

pub(super) struct RootView {
  mode: ThemeMode,
  start: Entity<StartScreen>,
  project: Option<Entity<ProjectView>>,
  _start_subscription: Subscription,
  _project_subscription: Option<Subscription>,
}

impl RootView {
  pub(super) fn new(mode: ThemeMode, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let start = cx.new(|cx| StartScreen::new(mode, window, cx));
    let start_subscription = cx.subscribe_in(&start, window, |this, _, event, window, cx| {
      this.open_project(event, window, cx);
    });
    Self {
      mode,
      start,
      project: None,
      _start_subscription: start_subscription,
      _project_subscription: None,
    }
  }

  fn open_project(
    &mut self,
    event: &StartScreenEvent,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let (path, target) = match event {
      StartScreenEvent::OpenProject { path, agent } => {
        (path.clone(), agent.clone().map(SessionTarget::Local))
      }
      StartScreenEvent::OpenRemoteProject {
        host_id,
        host_name,
        path,
        preferred_agent,
      } => (
        path.into(),
        Some(SessionTarget::Remote {
          host_id: host_id.clone(),
          host_name: host_name.clone(),
          preferred_agent: *preferred_agent,
        }),
      ),
    };
    let project = cx.new(|cx| ProjectView::new(self.mode, path, target, window, cx));
    let subscription = cx.subscribe_in(
      &project,
      window,
      |this, _, event: &ProjectViewEvent, _, cx| match event {
        ProjectViewEvent::Back => {
          this.project = None;
          this._project_subscription = None;
          cx.notify();
        }
      },
    );
    self.project = Some(project);
    self._project_subscription = Some(subscription);
    cx.notify();
  }
}

impl Render for RootView {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    if let Some(project) = &self.project {
      project.clone().into_any_element()
    } else {
      self.start.clone().into_any_element()
    }
  }
}
