//! The desktop entry point for inspecting local agents and choosing a project.

use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use plintel_agents::{AdapterStatus, AgentKind, DetectEnv, Detection, detect_all};
use plintel_app::recent_projects::RecentProjects;
use plintel_ui::components::badge::{Badge, BadgeVariant};
use plintel_ui::components::button::{Button, ButtonVariant};
use plintel_ui::components::scroll_area::ScrollArea;
use plintel_ui::components::tooltip::Tooltip;
use plintel_ui::theme::{ThemeMode, ThemeTokens};

pub(super) struct StartScreen {
  theme: ThemeTokens,
  agents: Option<Vec<(AgentKind, Detection)>>,
  recent: Option<io::Result<RecentProjects>>,
  current: Option<PathBuf>,
  picking: bool,
  project_error: Option<&'static str>,
  pending_save: Option<Task<()>>,
  save_failed: bool,
}

impl StartScreen {
  pub(super) fn new(mode: ThemeMode, cx: &mut Context<Self>) -> Self {
    let scan = cx.background_spawn(async { detect_all(&DetectEnv::from_system()) });
    cx.spawn(async move |view, cx| {
      let agents = scan.await;
      let _ = view.update(cx, |this, cx| {
        this.agents = Some(agents);
        cx.notify();
      });
    })
    .detach();

    let load = cx.background_spawn(async { RecentProjects::load() });
    cx.spawn(async move |view, cx| {
      let recent = load.await;
      let _ = view.update(cx, |this, cx| {
        this.recent = Some(recent);
        cx.notify();
      });
    })
    .detach();

    cx.on_app_quit(|this, _| {
      let pending = this.pending_save.take();
      async move {
        if let Some(save) = pending {
          save.await;
        }
      }
    })
    .detach();

    Self {
      theme: ThemeTokens::for_mode(mode),
      agents: None,
      recent: None,
      current: None,
      picking: false,
      project_error: None,
      pending_save: None,
      save_failed: false,
    }
  }

  fn open_folder(&mut self, cx: &mut Context<Self>) {
    let selection = cx.prompt_for_paths(PathPromptOptions {
      files: false,
      directories: true,
      multiple: false,
      prompt: Some("Open folder".into()),
    });
    self.picking = true;
    cx.notify();
    cx.spawn(async move |view, cx| {
      let result = selection.await;
      let _ = view.update(cx, |this, cx| {
        this.picking = false;
        match result {
          Ok(Ok(Some(paths))) => {
            if let Some(path) = paths.into_iter().next() {
              this.select_project(path, cx);
              return;
            }
          }
          Ok(Ok(None)) => {}
          _ => this.project_error = Some("Couldn’t open the folder picker."),
        }
        cx.notify();
      });
    })
    .detach();
  }

  fn select_project(&mut self, path: PathBuf, cx: &mut Context<Self>) {
    self.current = Some(path.clone());
    self.project_error = None;
    cx.notify();

    // Never overwrite a history file that we couldn't read.
    let Some(Ok(recent)) = &mut self.recent else {
      return;
    };
    if recent.add(path).is_err() {
      self.project_error = Some("This folder’s path can’t be saved in recent projects.");
      return;
    }

    // Await the previous write before starting another, even for rapid selections.
    let snapshot = recent.clone();
    let previous = self.pending_save.take();
    self.pending_save = Some(cx.spawn(async move |view, cx| {
      if let Some(save) = previous {
        save.await;
      }
      let result = cx.background_spawn(async move { snapshot.save() }).await;
      let _ = view.update(cx, |this, cx| {
        if this.save_failed != result.is_err() {
          this.save_failed = result.is_err();
          cx.notify();
        }
      });
    }));
  }

  fn render_agents(&self) -> Div {
    let section = div()
      .flex()
      .flex_col()
      .gap_3()
      .child(heading("agents", "Agents"));
    match &self.agents {
      None => section.child(self.status("detecting", "Detecting agents…")),
      Some(agents) => section.children(
        agents
          .iter()
          .map(|(kind, result)| self.agent_row(*kind, result)),
      ),
    }
  }

  fn agent_row(&self, kind: AgentKind, detection: &Detection) -> Stateful<Div> {
    let (status, variant) = match detection {
      Detection::Missing => ("Not installed", BadgeVariant::Outline),
      Detection::Installed {
        adapter: AdapterStatus::Missing,
        ..
      } => ("Adapter missing", BadgeVariant::Secondary),
      Detection::Installed { .. } => ("Installed", BadgeVariant::Default),
    };

    let mut row = div()
      .id(kind.binary_name())
      .role(Role::Group)
      .aria_label(format!("{}, {status}", kind.display_name()))
      .flex()
      .items_center()
      .gap_3()
      .py_1();
    let mut info = div().flex().flex_col().flex_1().min_w_0().gap_1();
    let name = div()
      .font_weight(FontWeight::MEDIUM)
      .child(kind.display_name());
    if let Detection::Installed { version, path, .. } = detection {
      let version = version.as_deref().unwrap_or("Version unavailable");
      row = row.aria_description(format!("{version}, {}", path.display()));
      info = info
        .child(
          div()
            .flex()
            .items_baseline()
            .gap_2()
            .child(name.flex_shrink_0())
            .child(self.detail(version)),
        )
        .child(self.path_label(format!("{}-path", kind.binary_name()), path));
    } else {
      info = info.child(name);
    }
    row.child(info).child(Badge::new(status).variant(variant))
  }

  fn render_projects(&self, cx: &Context<Self>) -> Div {
    let mut section = div()
      .flex()
      .flex_col()
      .gap_2()
      .child(
        div()
          .flex()
          .items_center()
          .justify_between()
          .child(heading("projects", "Projects"))
          .child(
            Button::new("open-folder")
              .label("Open folder")
              .disabled(self.picking || self.recent.is_none())
              .on_click(cx.listener(|this, _, _, cx| this.open_folder(cx))),
          ),
      )
      .when(self.save_failed, |section| {
        section.child(self.error("save-error", "Couldn’t save recent projects."))
      })
      .when_some(self.project_error, |section, message| {
        section.child(self.error("project-error", message))
      });

    match &self.recent {
      None => section.child(self.status("loading", "Loading recent projects…")),
      Some(Err(_)) => section.child(self.error(
        "load-error",
        "Couldn’t load recent projects. History won’t be updated.",
      )),
      Some(Ok(recent)) if recent.paths().is_empty() => {
        section.child(self.status("empty", "No recent projects"))
      }
      Some(Ok(recent)) => {
        for path in recent.paths() {
          let selected = self.current.as_ref() == Some(path);
          let variant = if selected {
            ButtonVariant::Secondary
          } else {
            ButtonVariant::Ghost
          };
          let project = path.clone();
          section = section.child(
            Button::new(format!("recent-{}", path.display()))
              .variant(variant)
              .aria_label(format!("Open {}", path.display()))
              .w_full()
              .h_auto()
              .py_2()
              .justify_start()
              .child(self.project_label(path, format!("path-{}", path.display())))
              .on_click(
                cx.listener(move |this, _, _, cx| this.select_project(project.clone(), cx)),
              ),
          );
        }
        section
      }
    }
  }

  fn project_label(&self, path: &Path, id: impl Into<ElementId>) -> Div {
    let name = path
      .file_name()
      .unwrap_or(path.as_os_str())
      .to_string_lossy();
    div()
      .flex()
      .flex_col()
      .min_w_0()
      .w_full()
      .text_left()
      .child(
        div()
          .truncate()
          .font_weight(FontWeight::MEDIUM)
          .child(name.into_owned()),
      )
      .child(self.path_label(id, path))
  }

  fn path_label(&self, id: impl Into<ElementId>, path: &Path) -> Tooltip {
    let path = path.display().to_string();
    Tooltip::new(id, path.clone()).child(self.detail(&path).text_ellipsis_middle())
  }

  fn detail(&self, text: &str) -> Div {
    div()
      .min_w_0()
      .truncate()
      .text_sm()
      .font_weight(FontWeight::NORMAL)
      .text_color(self.theme.muted_foreground)
      .child(text.to_owned())
  }

  fn status(&self, id: &'static str, text: &'static str) -> Stateful<Div> {
    self.detail(text).id(id).role(Role::Status).aria_label(text)
  }

  fn error(&self, id: &'static str, message: &'static str) -> Stateful<Div> {
    div()
      .id(id)
      .role(Role::Status)
      .aria_label(message)
      .text_sm()
      .text_color(self.theme.destructive)
      .child(message)
  }
}

fn heading(id: &'static str, text: &'static str) -> Stateful<Div> {
  div()
    .id(id)
    .role(Role::Heading)
    .aria_label(text)
    .text_lg()
    .font_weight(FontWeight::SEMIBOLD)
    .child(text)
}

impl Render for StartScreen {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    ScrollArea::new("start-screen", "Plintel")
      .size_full()
      .bg(self.theme.background)
      .text_color(self.theme.foreground)
      .text_sm()
      .child(
        div().flex().justify_center().child(
          div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(rems(46.))
            .min_w_0()
            .p_8()
            .gap_6()
            .child(heading("title", "Plintel").text_xl())
            .when_some(self.current.as_deref(), |page, path| {
              page.child(
                div()
                  .id("current-project")
                  .role(Role::Status)
                  .aria_label(format!("Current project, {}", path.display()))
                  .flex()
                  .flex_col()
                  .gap_1()
                  .child(self.detail("Current project"))
                  .child(self.project_label(path, "current-project-path")),
              )
            })
            .child(self.render_agents())
            .child(div().border_b_1().border_color(self.theme.border))
            .child(self.render_projects(cx)),
        ),
      )
  }
}
