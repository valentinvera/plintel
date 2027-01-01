//! The desktop entry point for choosing a project and checking local agents.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use plintel_agents::{
  AdapterStatus, AgentKind, DetectEnv, Detection, detect_all, find_bun, install_adapter,
};
use plintel_app::agent_launch::{AgentLaunch, choose_agent, launchable_agents};
use plintel_app::recent_projects::RecentProjects;
use plintel_ui::components::button::{Button, ButtonSize, ButtonVariant};
use plintel_ui::components::scroll_area::ScrollArea;
use plintel_ui::components::tabs::{Tab, Tabs};
use plintel_ui::components::tooltip::Tooltip;
use plintel_ui::theme::{ThemeMode, ThemeTokens};

pub(super) enum StartScreenEvent {
  OpenProject {
    path: PathBuf,
    agent: Option<AgentLaunch>,
  },
}

impl EventEmitter<StartScreenEvent> for StartScreen {}

#[derive(Default)]
struct AdapterInstalls {
  bun: Option<PathBuf>,
  active: Option<AgentKind>,
  failed: HashSet<AgentKind>,
}

impl AdapterInstalls {
  fn disabled(&self) -> bool {
    self.bun.is_none() || self.active.is_some()
  }

  fn begin(&mut self, kind: AgentKind) -> Option<PathBuf> {
    if self.disabled() {
      return None;
    }
    self.active = Some(kind);
    self.failed.remove(&kind);
    self.bun.clone()
  }

  fn fail(&mut self) {
    if let Some(kind) = self.active.take() {
      self.failed.insert(kind);
    }
  }

  fn scanned(&mut self, bun: Option<PathBuf>, agents: &[(AgentKind, Detection)]) {
    self.bun = bun;
    // A successful Bun exit still needs a discoverable adapter.
    for (kind, detection) in agents {
      if !needs_adapter(detection) {
        self.failed.remove(kind);
      } else if self.active == Some(*kind) {
        self.failed.insert(*kind);
      }
    }
    self.active = None;
  }
}

pub(super) struct StartScreen {
  theme: ThemeTokens,
  home: Option<PathBuf>,
  agents: Option<Vec<(AgentKind, Detection)>>,
  launchable: Vec<AgentLaunch>,
  picked_agent: Option<AgentKind>,
  installs: AdapterInstalls,
  recent: Option<io::Result<RecentProjects>>,
  current: Option<PathBuf>,
  pending_open: Option<PathBuf>,
  picking: bool,
  project_error: Option<&'static str>,
  pending_save: Option<Task<()>>,
  save_failed: bool,
}

impl StartScreen {
  pub(super) fn new(mode: ThemeMode, cx: &mut Context<Self>) -> Self {
    Self::scan_agents(cx);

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
      home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|path| path.is_absolute()),
      agents: None,
      launchable: Vec::new(),
      picked_agent: None,
      installs: AdapterInstalls::default(),
      recent: None,
      current: None,
      pending_open: None,
      picking: false,
      project_error: None,
      pending_save: None,
      save_failed: false,
    }
  }

  fn scan_agents(cx: &mut Context<Self>) {
    let scan = cx.background_spawn(async { (detect_all(&DetectEnv::from_system()), find_bun()) });
    cx.spawn(async move |view, cx| {
      let (agents, bun) = scan.await;
      let _ = view.update(cx, |this, cx| {
        this.installs.scanned(bun, &agents);
        this.launchable = launchable_agents(&agents);
        this.picked_agent = this
          .picked_agent
          .filter(|kind| this.launchable.iter().any(|agent| agent.kind() == *kind));
        this.agents = Some(agents);
        if let Some(path) = this.pending_open.take() {
          this.open_project(path, cx);
        }
        cx.notify();
      });
    })
    .detach();
  }

  fn install(&mut self, kind: AgentKind, cx: &mut Context<Self>) {
    let Some(bun) = self.installs.begin(kind) else {
      return;
    };
    cx.notify();
    let install = cx.background_spawn(async move { install_adapter(&bun, kind) });
    cx.spawn(async move |view, cx| {
      let result = install.await;
      let _ = view.update(cx, |this, cx| {
        if result.is_ok() {
          Self::scan_agents(cx);
        } else {
          this.installs.fail();
          cx.notify();
        }
      });
    })
    .detach();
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

    // Never overwrite a history file that we couldn't read.
    if let Some(Ok(recent)) = &mut self.recent {
      if recent.add(path.clone()).is_err() {
        self.project_error = Some("This folder’s path can’t be saved in recent projects.");
        self.pending_open = None;
        cx.notify();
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

    self.open_project(path, cx);
  }

  fn open_project(&mut self, path: PathBuf, cx: &mut Context<Self>) {
    if self.agents.is_some() {
      let agent = self.selected_agent().cloned();
      self.pending_open = None;
      cx.emit(StartScreenEvent::OpenProject { path, agent });
    } else {
      self.pending_open = Some(path);
    }
    cx.notify();
  }

  fn selected_agent(&self) -> Option<&AgentLaunch> {
    choose_agent(&self.launchable, self.picked_agent)
  }

  fn card(&self) -> Div {
    div()
      .flex()
      .flex_col()
      .gap_3()
      .p_4()
      .rounded(self.theme.radius)
      .border_1()
      .border_color(self.theme.border)
      .bg(self.theme.card)
      .text_color(self.theme.card_foreground)
  }

  fn render_agents(&self, cx: &Context<Self>) -> Div {
    let summary = match &self.agents {
      None => self.status("detecting", "Detecting…"),
      Some(agents) => {
        let ready = agents.iter().filter(|(_, result)| is_ready(result)).count();
        self.status(
          "agent-summary",
          format!("{ready} of {} ready", agents.len()),
        )
      }
    };
    let section = self.card().child(
      div()
        .flex()
        .items_center()
        .justify_between()
        .child(heading("agents", "Agents"))
        .child(summary),
    );
    section
      .when_some(self.agents.as_ref(), |section, agents| {
        section.child(
          div().flex().flex_col().children(
            agents
              .iter()
              .map(|(kind, result)| self.agent_row(*kind, result, cx)),
          ),
        )
      })
      .child(self.render_agent_picker(cx))
  }

  fn render_agent_picker(&self, cx: &Context<Self>) -> Div {
    const LABEL: &str = "Agent for new projects";
    let mut tabs = Tabs::new("agent-picker")
      .aria_label(LABEL)
      .when_some(self.selected_agent(), |tabs, agent| {
        tabs.selected(agent.kind().binary_name())
      });
    for kind in AgentKind::ALL {
      let value = kind.binary_name();
      let ready = self.launchable.iter().any(|agent| agent.kind() == kind);
      tabs = tabs
        .item(Tab::new(format!("agent-tab-{value}"), value, kind.display_name()).disabled(!ready));
    }
    div()
      .flex()
      .flex_col()
      .items_start()
      .gap_2()
      .child(heading("agent-picker-label", LABEL))
      .child(
        tabs.on_change(cx.listener(|this, value: &SharedString, _, cx| {
          if let Some(agent) = this
            .launchable
            .iter()
            .find(|agent| agent.kind().binary_name() == value.as_ref())
          {
            this.picked_agent = Some(agent.kind());
            cx.notify();
          }
        })),
      )
  }

  fn agent_row(&self, kind: AgentKind, detection: &Detection, cx: &Context<Self>) -> Stateful<Div> {
    let name = kind.display_name();
    let id = kind.binary_name();
    let (status, color) = if self.installs.active == Some(kind) {
      ("Installing…", self.theme.warning)
    } else if is_ready(detection) {
      ("Ready", self.theme.success)
    } else if matches!(detection, Detection::Missing) {
      ("Not installed", self.theme.muted_foreground)
    } else {
      ("Needs adapter", self.theme.warning)
    };

    let mut group = div()
      .id(id)
      .role(Role::Group)
      .aria_label(format!("{name}, {status}"))
      .flex()
      .flex_col()
      .gap_1()
      .py_1p5();
    let row = div()
      .flex()
      .items_center()
      .gap_2()
      .child(div().size_2().flex_shrink_0().rounded_full().bg(color))
      .child(
        div()
          .flex_shrink_0()
          .font_weight(FontWeight::MEDIUM)
          .child(name),
      );
    let label = self.detail(status).flex_shrink_0();
    let Detection::Installed { version, path, .. } = detection else {
      let command = match kind {
        AgentKind::Codex => "bun add -g @openai/codex",
        AgentKind::ClaudeCode => "curl -fsSL https://claude.ai/install.sh | bash",
        AgentKind::OpenCode => "curl -fsSL https://opencode.ai/install | bash",
      };
      return group
        .child(row.child(div().flex_1()).child(label))
        .child(self.install_hint(command));
    };

    let version = version.as_deref().unwrap_or("Version unavailable");
    let mut row = row
      .child(self.detail(version.to_owned()).flex_1())
      .child(label);
    let adapter = kind.adapter().filter(|_| needs_adapter(detection));
    let failed = self.installs.failed.contains(&kind);
    if adapter.is_some() {
      row = row.child(
        Button::new(format!("install-{id}"))
          .variant(ButtonVariant::Outline)
          .size(ButtonSize::Xs)
          .label(if failed { "Retry" } else { "Install" })
          .aria_label(format!("Install {name} adapter"))
          .disabled(self.installs.disabled())
          .on_click(cx.listener(move |this, _, _, cx| this.install(kind, cx))),
      );
    }
    group = group
      .aria_description(format!("{version}, {}", path.display()))
      .child(Tooltip::new(format!("{id}-path"), path.display().to_string()).child(row));
    if let Some(adapter) = adapter {
      if self.installs.bun.is_none() {
        group = group.child(self.install_hint(format!(
          "Install bun, then run `bun add -g {}`",
          adapter.package
        )));
      } else if failed {
        group = group.child(self.error(
          format!("install-error-{id}"),
          format!("Couldn't install the {name} adapter."),
        ));
      }
    }
    group
  }

  fn install_hint(&self, text: impl Into<SharedString>) -> Div {
    div()
      .text_sm()
      .text_color(self.theme.muted_foreground)
      .child(text.into())
  }

  fn render_projects(&self, cx: &Context<Self>) -> Div {
    let mut section = self
      .card()
      .child(heading("projects", "Projects"))
      .when(self.save_failed, |section| {
        section.child(self.error("save-error", "Couldn’t save recent projects."))
      })
      .when_some(self.project_error, |section, message| {
        section.child(self.error("project-error", message))
      });

    let mut open = Button::new("open-folder")
      .label("Open folder")
      .w_full()
      .disabled(self.picking || self.recent.is_none())
      .on_click(cx.listener(|this, _, _, cx| this.open_folder(cx)));

    section = match &self.recent {
      None => section.child(self.status("loading", "Loading recent projects…")),
      Some(Err(_)) => section.child(self.error(
        "load-error",
        "Couldn’t load recent projects. History won’t be updated.",
      )),
      Some(Ok(recent)) if recent.paths().is_empty() => {
        section.child(self.status("empty", "No recent projects yet."))
      }
      Some(Ok(recent)) => {
        open = open.variant(ButtonVariant::Outline);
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
              .py_1p5()
              .justify_start()
              .child(self.project_label(path, format!("path-{}", path.display())))
              .on_click(
                cx.listener(move |this, _, _, cx| this.select_project(project.clone(), cx)),
              ),
          );
        }
        section
      }
    };
    section.child(open)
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
    let display = display_path(path, self.home.as_deref());
    Tooltip::new(id, path.display().to_string()).child(self.detail(display).text_ellipsis_middle())
  }

  fn detail(&self, text: impl Into<SharedString>) -> Div {
    div()
      .min_w_0()
      .truncate()
      .text_sm()
      .font_weight(FontWeight::NORMAL)
      .text_color(self.theme.muted_foreground)
      .child(text.into())
  }

  fn status(&self, id: &'static str, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    self
      .detail(text.clone())
      .id(id)
      .role(Role::Status)
      .aria_label(text)
  }

  fn error(&self, id: impl Into<ElementId>, message: impl Into<SharedString>) -> Stateful<Div> {
    let message = message.into();
    div()
      .id(id)
      .role(Role::Status)
      .aria_label(message.clone())
      .text_sm()
      .text_color(self.theme.destructive)
      .child(message)
  }
}

fn display_path(path: &Path, home: Option<&Path>) -> String {
  match home.and_then(|home| path.strip_prefix(home).ok()) {
    Some(relative) if relative.as_os_str().is_empty() => "~".to_owned(),
    Some(relative) => Path::new("~").join(relative).display().to_string(),
    None => path.display().to_string(),
  }
}

fn needs_adapter(detection: &Detection) -> bool {
  matches!(
    detection,
    Detection::Installed {
      adapter: AdapterStatus::Missing,
      ..
    }
  )
}

fn is_ready(detection: &Detection) -> bool {
  matches!(
    detection,
    Detection::Installed {
      adapter: AdapterStatus::Installed { .. } | AdapterStatus::NotNeeded,
      ..
    }
  )
}

fn heading(id: &'static str, text: &'static str) -> Stateful<Div> {
  div()
    .id(id)
    .role(Role::Heading)
    .aria_label(text)
    .text_sm()
    .font_weight(FontWeight::MEDIUM)
    .child(text)
}

impl Render for StartScreen {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let header = div()
      .flex()
      .flex_col()
      .gap_1()
      .child(self.detail("Plintel").font_weight(FontWeight::MEDIUM))
      .child(
        heading("title", "Open a project to start")
          .text_2xl()
          .font_weight(FontWeight::SEMIBOLD),
      );
    let column = div()
      .flex()
      .flex_col()
      .w_full()
      .max_w(rems(36.))
      .min_w_0()
      .gap_6()
      .child(header)
      .child(self.render_projects(cx))
      .child(self.render_agents(cx));

    ScrollArea::new("start-screen", "Plintel")
      .size_full()
      .bg(self.theme.background)
      .text_color(self.theme.foreground)
      .text_sm()
      .child(
        div()
          .flex()
          .items_center()
          .justify_center()
          .min_h(window.viewport_size().height)
          .p_6()
          .child(column),
      )
  }
}

#[cfg(test)]
mod tests {
  use std::path::Path;

  use plintel_agents::{AdapterStatus, Detection};

  use plintel_agents::AgentKind::{ClaudeCode, Codex};

  use super::{AdapterInstalls, display_path, is_ready};

  #[test]
  fn installs_require_bun_and_block_other_installs_until_finished() {
    let mut installs = AdapterInstalls::default();
    assert!(installs.begin(Codex).is_none());
    installs.scanned(Some("bun".into()), &[]);
    assert!(installs.begin(Codex).is_some());
    assert!(installs.begin(ClaudeCode).is_none());
    installs.fail();
    assert!(installs.failed.contains(&Codex));
    assert!(installs.begin(Codex).is_some());
    assert!(!installs.failed.contains(&Codex));
  }

  #[test]
  fn rescan_confirms_each_adapter_before_clearing_its_error() {
    let mut installs = AdapterInstalls::default();
    let installed = |adapter| Detection::Installed {
      path: "agent".into(),
      version: None,
      adapter,
    };
    let missing = installed(AdapterStatus::Missing);
    let ready = installed(AdapterStatus::Installed {
      path: "adapter".into(),
    });
    installs.scanned(Some("bun".into()), &[(Codex, missing.clone())]);
    installs.begin(Codex).unwrap();
    installs.scanned(
      Some("bun".into()),
      &[(Codex, missing.clone()), (ClaudeCode, missing.clone())],
    );
    assert!(installs.failed.contains(&Codex));
    installs.begin(ClaudeCode).unwrap();
    installs.scanned(Some("bun".into()), &[(Codex, missing), (ClaudeCode, ready)]);
    assert!(installs.failed.contains(&Codex));
    assert!(!installs.failed.contains(&ClaudeCode));
    assert!(!installs.disabled());
  }

  #[test]
  fn shortens_only_the_home_directory_and_its_descendants() {
    let home = Path::new("/home/sam");
    let project = home.join("project");
    let sibling = Path::new("/home/samuel/project");
    assert_eq!(display_path(home, Some(home)), "~");
    assert_eq!(
      display_path(&project, Some(home)),
      Path::new("~").join("project").to_string_lossy()
    );
    assert_eq!(display_path(sibling, Some(home)), sibling.to_string_lossy());
    assert_eq!(display_path(&project, None), project.to_string_lossy());
  }

  #[test]
  fn readiness_requires_an_installed_agent_with_native_or_adapter_support() {
    let installed = |adapter| Detection::Installed {
      path: "agent".into(),
      version: None,
      adapter,
    };
    assert!(!is_ready(&Detection::Missing));
    assert!(!is_ready(&installed(AdapterStatus::Missing)));
    assert!(is_ready(&installed(AdapterStatus::NotNeeded)));
    assert!(is_ready(&installed(AdapterStatus::Installed {
      path: "adapter".into()
    })));
  }
}
