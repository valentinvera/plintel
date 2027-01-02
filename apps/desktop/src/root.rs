//! The window root: chooses between the start screen and a project view.

use std::path::PathBuf;

use gpui_kit::*;
use plintel_core::agent_launch::AgentLaunch;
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
      let StartScreenEvent::OpenProject { path, agent } = event;
      this.open_project(path.clone(), agent.clone(), window, cx);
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
    path: PathBuf,
    agent: Option<AgentLaunch>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let project = cx.new(|cx| ProjectView::new(self.mode, path, agent, window, cx));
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
