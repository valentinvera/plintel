//! The desktop entry point for choosing a project and checking local agents.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::{FutureExt, channel::oneshot};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use plintel_agents::{
  AdapterStatus, AgentKind, DetectEnv, Detection, LoginStatus, detect_all, find_bun,
  install_adapter, login_status, start_login,
};
use plintel_client::hosts::{
  HostStatus, SavedHost, SavedHosts, failure_message, host_status, probe,
};
use plintel_client::{
  ClientError, HostAddress, PairingToken, is_absolute_path, project_error_message, projects_create,
  projects_list, projects_open,
};
use plintel_core::agent_launch::{AgentLaunch, choose_agent, launchable_agents};
use plintel_core::protocol::{ProjectInfo, ResponsePayload};
use plintel_core::recent_projects::RecentProjects;
use plintel_ui::components::button::{Button, ButtonSize, ButtonVariant};
use plintel_ui::components::dialog::{
  Dialog, DialogHandle, dialog, dialog_close, dialog_description, dialog_footer, dialog_header,
  dialog_popup, dialog_title,
};
use plintel_ui::components::input::{Input, InputState};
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

#[derive(Default)]
struct AgentLogins {
  statuses: HashMap<AgentKind, LoginStatus>,
  checks: HashMap<AgentKind, Task<()>>,
  failed: HashSet<AgentKind>,
  active: Option<BrowserLogin>,
  recheck_on_return: HashMap<AgentKind, Subscription>,
}

impl AgentLogins {
  fn can_start(&self, kind: AgentKind) -> bool {
    kind != AgentKind::OpenCode
      && self.active.is_none()
      && self.statuses.get(&kind) == Some(&LoginStatus::SignedOut)
  }

  fn finish(&mut self, signed_in: bool) {
    let Some(login) = self.active.take() else {
      return;
    };
    // An adapter rescan may have started a probe during the browser login.
    self.checks.remove(&login.kind);
    let status = if login.cancel.is_none() {
      LoginStatus::SignedOut
    } else if signed_in {
      LoginStatus::SignedIn
    } else {
      self.failed.insert(login.kind);
      LoginStatus::SignedOut
    };
    self.statuses.insert(login.kind, status);
  }
}

struct BrowserLogin {
  kind: AgentKind,
  cancel: Option<oneshot::Sender<()>>,
  task: Task<()>,
}

/// The recent-projects list for one online host, split into display states.
#[derive(Clone, Debug, PartialEq)]
enum ProjectsState {
  Loading,
  Loaded(Vec<ProjectInfo>),
  Error(&'static str),
}

/// A remote project the user selected, shown as a placeholder until step 3d.
#[derive(Clone, Debug)]
struct RemoteSelection {
  host_id: String,
  host_name: String,
  project: ProjectInfo,
}

impl BrowserLogin {
  fn cancel(&mut self) {
    if let Some(cancel) = self.cancel.take() {
      let _ = cancel.send(());
    }
  }
}

async fn browser_login(kind: AgentKind, cli: PathBuf, executor: BackgroundExecutor) -> bool {
  const POLL_INTERVAL: Duration = Duration::from_secs(2);
  let Ok(mut process) = start_login(kind, &cli) else {
    return false;
  };
  let mut next_poll = executor.timer(POLL_INTERVAL);
  loop {
    next_poll.await;
    next_poll = executor.timer(POLL_INTERVAL);
    let exited = !matches!(process.try_wait(), Ok(None));
    // A separate worker keeps cancellation responsive during a slow status probe.
    let path = cli.clone();
    let status = executor
      .spawn(async move { login_status(kind, &path) })
      .await;
    if status == LoginStatus::SignedIn || exited {
      return status == LoginStatus::SignedIn;
    }
  }
}

pub(super) struct StartScreen {
  theme: ThemeTokens,
  home: Option<PathBuf>,
  agents: Option<Vec<(AgentKind, Detection)>>,
  launchable: Vec<AgentLaunch>,
  picked_agent: Option<AgentKind>,
  installs: AdapterInstalls,
  logins: AgentLogins,
  recent: Option<io::Result<RecentProjects>>,
  current: Option<PathBuf>,
  pending_open: Option<PathBuf>,
  picking: bool,
  project_error: Option<&'static str>,
  pending_save: Option<Task<()>>,
  save_failed: bool,
  hosts: Option<io::Result<SavedHosts>>,
  host_statuses: HashMap<String, HostStatus>,
  host_checks: HashMap<String, Task<()>>,
  host_save_failed: bool,
  pending_host_save: Option<Task<()>>,
  add_dialog: DialogHandle,
  add_name: Entity<InputState>,
  add_address: Entity<InputState>,
  add_token: Entity<InputState>,
  add_error: Option<&'static str>,
  add_connecting: bool,
  remove_dialog: DialogHandle,
  remove_target: Option<String>,
  host_projects: HashMap<String, ProjectsState>,
  host_generations: HashMap<String, u64>,
  selected_remote: Option<RemoteSelection>,
  open_path_dialog: DialogHandle,
  open_path_input: Entity<InputState>,
  open_path_target: Option<String>,
  open_error: Option<&'static str>,
  open_connecting: bool,
  new_project_dialog: DialogHandle,
  new_project_input: Entity<InputState>,
  new_project_target: Option<String>,
  create_error: Option<&'static str>,
  create_connecting: bool,
}

impl StartScreen {
  pub(super) fn new(mode: ThemeMode, window: &mut Window, cx: &mut Context<Self>) -> Self {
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

    let load_hosts = cx.background_spawn(async { SavedHosts::load() });
    cx.spawn(async move |view, cx| {
      let hosts = load_hosts.await;
      let _ = view.update(cx, |this, cx| {
        this.hosts = Some(hosts);
        this.check_hosts(cx);
        cx.notify();
      });
    })
    .detach();

    cx.on_app_quit(|this, _| {
      let pending = this.pending_save.take();
      let host_save = this.pending_host_save.take();
      let login = this.logins.active.take();
      async move {
        if let Some(mut login) = login {
          login.cancel();
          login.task.await;
        }
        if let Some(save) = pending {
          save.await;
        }
        if let Some(save) = host_save {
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
      logins: AgentLogins::default(),
      recent: None,
      current: None,
      pending_open: None,
      picking: false,
      project_error: None,
      pending_save: None,
      save_failed: false,
      hosts: None,
      host_statuses: HashMap::new(),
      host_checks: HashMap::new(),
      host_save_failed: false,
      pending_host_save: None,
      add_dialog: DialogHandle::new(false),
      add_name: cx
        .new(|cx| InputState::new(window, cx).placeholder("Optional, defaults to the host’s name")),
      add_address: cx.new(|cx| InputState::new(window, cx).placeholder("host or host:port")),
      add_token: cx.new(|cx| {
        InputState::new(window, cx)
          .placeholder("plt_…")
          .masked(true)
      }),
      add_error: None,
      add_connecting: false,
      remove_dialog: DialogHandle::new(false),
      remove_target: None,
      host_projects: HashMap::new(),
      host_generations: HashMap::new(),
      selected_remote: None,
      open_path_dialog: DialogHandle::new(false),
      open_path_input: cx
        .new(|cx| InputState::new(window, cx).placeholder("/absolute/path/on/host")),
      open_path_target: None,
      open_error: None,
      open_connecting: false,
      new_project_dialog: DialogHandle::new(false),
      new_project_input: cx.new(|cx| InputState::new(window, cx).placeholder("project-name")),
      new_project_target: None,
      create_error: None,
      create_connecting: false,
    }
  }

  fn scan_agents(cx: &mut Context<Self>) {
    let scan = cx.background_spawn(async { (detect_all(&DetectEnv::from_system()), find_bun()) });
    cx.spawn(async move |view, cx| {
      let (agents, bun) = scan.await;
      let _ = view.update(cx, |this, cx| {
        this.installs.scanned(bun, &agents);
        this.logins.checks.clear();
        this.logins.statuses.clear();
        this.logins.recheck_on_return.clear();
        for (kind, detection) in &agents {
          if let Detection::Installed { path, .. } = detection {
            this.check_login(*kind, path.clone(), cx);
          }
        }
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

  fn check_login(&mut self, kind: AgentKind, path: PathBuf, cx: &mut Context<Self>) {
    let probe = cx.background_spawn(async move { login_status(kind, &path) });
    let check = cx.spawn(async move |view, cx| {
      let status = probe.await;
      let _ = view.update(cx, |this, cx| {
        if status == LoginStatus::SignedIn {
          this.logins.failed.remove(&kind);
        }
        this.logins.statuses.insert(kind, status);
        cx.notify();
      });
    });
    // Replacing the task prevents an older scan from overwriting a newer result.
    self.logins.checks.insert(kind, check);
  }

  fn sign_in(&mut self, kind: AgentKind, cli: PathBuf, cx: &mut Context<Self>) {
    if !self.logins.can_start(kind) {
      return;
    }
    self.logins.failed.remove(&kind);
    self.logins.recheck_on_return.remove(&kind);
    let (cancel, cancelled) = oneshot::channel();
    let executor = cx.background_executor().clone();
    let worker = cx.background_spawn(async move {
      // Dropping the losing future cancels and reaps the process on this worker.
      futures::select_biased! {
        _ = cancelled.fuse() => false,
        _ = executor.timer(Duration::from_secs(300)).fuse() => false,
        success = browser_login(kind, cli, executor).fuse() => success,
      }
    });
    let task = cx.spawn(async move |view, cx| {
      let success = worker.await;
      let _ = view.update(cx, |this, cx| {
        this.logins.finish(success);
        cx.notify();
      });
    });
    self.logins.active = Some(BrowserLogin {
      kind,
      cancel: Some(cancel),
      task,
    });
    cx.notify();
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

  fn check_hosts(&mut self, cx: &mut Context<Self>) {
    let hosts = match &self.hosts {
      Some(Ok(hosts)) => hosts.clone(),
      _ => return,
    };
    for host in hosts.hosts() {
      self.check_host(host.clone(), cx);
    }
  }

  fn check_host(&mut self, host: SavedHost, cx: &mut Context<Self>) {
    let id = host.id().to_owned();
    let generation = self.begin_check(&id);
    let address = host.address().clone();
    let token = host.token().clone();
    const TIMEOUT: Duration = Duration::from_secs(5);

    let probe_task = cx.background_spawn({
      let address = address.clone();
      let token = token.clone();
      async move { probe(address, token, TIMEOUT) }
    });

    let key = id.clone();
    let check = cx.spawn(async move |view, cx| {
      let result = probe_task.await;
      let status = host_status(&result);
      let online = status == HostStatus::Online;
      let _ = view.update(cx, |this, cx| {
        if !this.is_current_host(&id, generation) {
          return;
        }
        this.host_statuses.insert(id.clone(), status);
        if online {
          this
            .host_projects
            .insert(id.clone(), ProjectsState::Loading);
        } else {
          this.host_projects.remove(&id);
          // Offline hosts have no project list to load, so the check is done.
          this.host_checks.remove(&id);
        }
        cx.notify();
      });
      if !online {
        return;
      }
      let list_task = cx.background_spawn({
        let address = address.clone();
        let token = token.clone();
        async move { projects_list(address, token, TIMEOUT) }
      });
      let list = list_task.await;
      let _ = view.update(cx, |this, cx| {
        if !this.is_current_host(&id, generation) {
          return;
        }
        this.host_projects.insert(id.clone(), projects_state(list));
        // Remove only after the list is applied: dropping the stored task here
        // is safe because the load has already finished.
        this.host_checks.remove(&id);
        cx.notify();
      });
    });
    self.host_checks.insert(key, check);
  }

  /// Bumps and returns the current refresh epoch for a host. A background task
  /// captures its epoch at start and only applies results while it is current.
  fn begin_check(&mut self, id: &str) -> u64 {
    let generation = self.host_generations.entry(id.to_owned()).or_insert(0);
    *generation += 1;
    *generation
  }

  fn is_current_host(&self, id: &str, generation: u64) -> bool {
    self.host_generations.get(id) == Some(&generation)
  }

  fn load_host_projects(&mut self, host: SavedHost, cx: &mut Context<Self>) {
    let id = host.id().to_owned();
    let generation = self.begin_check(&id);
    let address = host.address().clone();
    let token = host.token().clone();
    const TIMEOUT: Duration = Duration::from_secs(5);

    self
      .host_projects
      .insert(id.clone(), ProjectsState::Loading);
    cx.notify();

    let task = cx.background_spawn(async move { projects_list(address, token, TIMEOUT) });
    cx.spawn(async move |view, cx| {
      let result = task.await;
      let _ = view.update(cx, |this, cx| {
        if !this.is_current_host(&id, generation) {
          return;
        }
        this
          .host_projects
          .insert(id.clone(), projects_state(result));
        cx.notify();
      });
    })
    .detach();
  }

  fn open_add_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.add_error = None;
    self.add_connecting = false;
    self
      .add_name
      .update(cx, |name, cx| name.set_value("", window, cx));
    self
      .add_address
      .update(cx, |address, cx| address.set_value("", window, cx));
    self
      .add_token
      .update(cx, |token, cx| token.set_value("", window, cx));
    self.add_dialog.open(window, cx);
  }

  fn submit_add_host(&mut self, cx: &mut Context<Self>) {
    let name = self.add_name.read(cx).value().trim().to_owned();
    let address_text = self.add_address.read(cx).value().trim().to_owned();
    let token_text = self.add_token.read(cx).value().trim().to_owned();

    let address = match address_text.parse::<HostAddress>() {
      Ok(address) => address,
      Err(_) => {
        self.add_error = Some("Enter a valid host address.");
        cx.notify();
        return;
      }
    };
    let token = match token_text.parse::<PairingToken>() {
      Ok(token) => token,
      Err(_) => {
        self.add_error = Some("Enter a valid pairing token.");
        cx.notify();
        return;
      }
    };

    self.add_connecting = true;
    self.add_error = None;
    cx.notify();

    const TIMEOUT: Duration = Duration::from_secs(5);
    let probe_task = cx.background_spawn({
      let address = address.clone();
      let token = token.clone();
      async move { probe(address, token, TIMEOUT) }
    });
    cx.spawn(async move |view, cx| {
      let result = probe_task.await;
      let _ = view.update(cx, |this, cx| match result {
        Ok(ResponsePayload::HostInfo { host_name, .. }) => {
          let name = if name.is_empty() { host_name } else { name };
          this.begin_add_host(name, address_text, token, cx);
        }
        Ok(_) => {
          this.add_connecting = false;
          this.add_error = Some("Unexpected response from host.");
          cx.notify();
        }
        Err(error) => {
          this.add_connecting = false;
          this.add_error = Some(failure_message(&error));
          cx.notify();
        }
      });
    })
    .detach();
  }

  fn begin_add_host(
    &mut self,
    name: String,
    address: String,
    token: PairingToken,
    cx: &mut Context<Self>,
  ) {
    let mut next = match &self.hosts {
      Some(Ok(hosts)) => hosts.clone(),
      _ => SavedHosts::default(),
    };
    if let Err(error) = next.add(name, address, token) {
      tracing::warn!(%error, "failed to add host");
      self.add_connecting = false;
      self.add_error = Some("Couldn't add this host.");
      cx.notify();
      return;
    }
    let previous = self.pending_host_save.take();
    let save = cx.spawn(async move |view, cx| {
      if let Some(previous) = previous {
        previous.await;
      }
      let saved = cx.background_spawn(async move { next.save() }).await;
      let _ = view.update_in(cx, |this, window, cx| {
        this.add_connecting = false;
        match saved {
          Ok(()) => {
            this.host_save_failed = false;
            this.reset_add_dialog(window, cx);
            this.add_dialog.close(window, cx);
            this.reload_hosts(cx);
          }
          Err(error) => {
            tracing::warn!(%error, "failed to save hosts");
            this.host_save_failed = true;
            this.add_error = Some("Couldn't save this host.");
            cx.notify();
          }
        }
      });
    });
    self.pending_host_save = Some(save);
  }

  fn reset_add_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.add_error = None;
    self.add_connecting = false;
    self
      .add_name
      .update(cx, |name, cx| name.set_value("", window, cx));
    self
      .add_address
      .update(cx, |address, cx| address.set_value("", window, cx));
    self
      .add_token
      .update(cx, |token, cx| token.set_value("", window, cx));
  }

  fn reload_hosts(&mut self, cx: &mut Context<Self>) {
    let load = cx.background_spawn(async { SavedHosts::load() });
    cx.spawn(async move |view, cx| {
      let hosts = load.await;
      let _ = view.update(cx, |this, cx| {
        this.hosts = Some(hosts);
        this.host_statuses.clear();
        this.host_checks.clear();
        this.host_generations.clear();
        this.host_projects.clear();
        this.check_hosts(cx);
        cx.notify();
      });
    })
    .detach();
  }

  fn request_remove_host(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
    self.remove_target = Some(id);
    self.remove_dialog.open(window, cx);
  }

  fn confirm_remove_host(&mut self, cx: &mut Context<Self>) {
    let Some(id) = self.remove_target.take() else {
      return;
    };
    if self
      .selected_remote
      .as_ref()
      .is_some_and(|s| s.host_id == id)
    {
      self.selected_remote = None;
    }
    let mut next = match &self.hosts {
      Some(Ok(hosts)) => hosts.clone(),
      _ => SavedHosts::default(),
    };
    next.remove(&id);
    let previous = self.pending_host_save.take();
    let save = cx.spawn(async move |view, cx| {
      if let Some(previous) = previous {
        previous.await;
      }
      let saved = cx.background_spawn(async move { next.save() }).await;
      let _ = view.update_in(cx, |this, window, cx| {
        match saved {
          Ok(()) => {
            this.host_save_failed = false;
            this.reload_hosts(cx);
          }
          Err(error) => {
            tracing::warn!(%error, "failed to save hosts");
            this.host_save_failed = true;
          }
        }
        this.remove_dialog.close(window, cx);
        cx.notify();
      });
    });
    self.pending_host_save = Some(save);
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
    let row = row
      .flex_wrap()
      .child(self.detail(version.to_owned()).flex_1())
      .when_some(self.login_controls(kind, path, cx), |row, controls| {
        row.child(controls)
      });
    let mut readiness = div()
      .flex()
      .items_center()
      .gap_2()
      .flex_shrink_0()
      .child(label);
    let adapter = kind.adapter().filter(|_| needs_adapter(detection));
    let failed = self.installs.failed.contains(&kind);
    if adapter.is_some() {
      readiness = readiness.child(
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
      .child(
        Tooltip::new(format!("{id}-path"), path.display().to_string()).child(row.child(readiness)),
      );
    if self.logins.failed.contains(&kind)
      && self.logins.statuses.get(&kind) == Some(&LoginStatus::SignedOut)
    {
      group = group
        .child(self.error(
          format!("login-error-{id}"),
          format!("Couldn't sign in to {name}."),
        ))
        .child(self.login_hint(kind, path, cx));
    }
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

  fn login_controls(&self, kind: AgentKind, path: &Path, cx: &Context<Self>) -> Option<AnyElement> {
    let id = kind.binary_name();
    let name = kind.display_name();
    let status = |text| {
      self
        .status(format!("login-status-{id}"), text)
        .flex_shrink_0()
        .into_any_element()
    };
    if self
      .logins
      .active
      .as_ref()
      .is_some_and(|login| login.kind == kind)
    {
      return Some(
        div()
          .flex()
          .items_center()
          .gap_2()
          .flex_shrink_0()
          .child(status("Waiting for browser…"))
          .child(
            Button::new(format!("cancel-login-{id}"))
              .variant(ButtonVariant::Outline)
              .size(ButtonSize::Xs)
              .label("Cancel")
              .aria_label(format!("Cancel sign in to {name}"))
              .on_click(cx.listener(move |this, _, _, _| {
                if let Some(login) = &mut this.logins.active
                  && login.kind == kind
                {
                  login.cancel();
                }
              })),
          )
          .into_any_element(),
      );
    }
    match self.logins.statuses.get(&kind) {
      None => Some(status("Checking…")),
      Some(LoginStatus::Unknown) => None,
      Some(LoginStatus::SignedIn) => Some(status("Signed in")),
      Some(LoginStatus::SignedOut) if kind == AgentKind::OpenCode => {
        Some(self.login_hint(kind, path, cx).into_any_element())
      }
      Some(LoginStatus::SignedOut) => {
        let cli = path.to_owned();
        Some(
          Button::new(format!("login-{id}"))
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Xs)
            .label(if self.logins.failed.contains(&kind) {
              "Retry"
            } else {
              "Sign in"
            })
            .aria_label(format!("Sign in to {name}"))
            .disabled(!self.logins.can_start(kind))
            .on_click(cx.listener(move |this, _, _, cx| this.sign_in(kind, cli.clone(), cx)))
            .into_any_element(),
        )
      }
    }
  }

  fn login_hint(&self, kind: AgentKind, path: &Path, cx: &Context<Self>) -> Div {
    let command = match kind {
      AgentKind::Codex => "codex login",
      AgentKind::ClaudeCode => "claude auth login",
      AgentKind::OpenCode => "opencode auth login",
    };
    let cli = path.to_owned();
    div()
      .flex()
      .items_center()
      .gap_2()
      .flex_shrink_0()
      .child(self.install_hint(command))
      .child(
        Button::new(format!("copy-login-{}", kind.binary_name()))
          .variant(ButtonVariant::Outline)
          .size(ButtonSize::Xs)
          .label("Copy")
          .aria_label(format!("Copy {} login command", kind.display_name()))
          .on_click(cx.listener(move |this, _, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(command.to_owned()));
            // A terminal login has no process to watch. Recheck on return to Plintel.
            let cli = cli.clone();
            let subscription = cx.observe_window_activation(window, move |this, window, cx| {
              if window.is_window_active() {
                this.logins.recheck_on_return.remove(&kind);
                this.logins.statuses.remove(&kind);
                this.check_login(kind, cli.clone(), cx);
                cx.notify();
              }
            });
            this.logins.recheck_on_return.insert(kind, subscription);
          })),
      )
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

  fn render_hosts(&self, cx: &Context<Self>) -> Div {
    let add = Button::new("add-host")
      .label("Add host")
      .disabled(self.hosts.is_none())
      .on_click(cx.listener(|this, _, window, cx| this.open_add_host(window, cx)));

    let mut section = self
      .card()
      .child(
        div()
          .flex()
          .items_center()
          .justify_between()
          .child(heading("hosts", "Hosts"))
          .child(add),
      )
      .when(self.host_save_failed, |section| {
        section.child(self.error("hosts-save-error", "Couldn’t save hosts."))
      });

    section = match &self.hosts {
      None => section.child(self.status("hosts-loading", "Loading saved hosts…")),
      Some(Err(_)) => section.child(self.error("hosts-load-error", "Couldn’t load saved hosts.")),
      Some(Ok(hosts)) if hosts.hosts().is_empty() => {
        section.child(self.status("hosts-empty", "No saved hosts yet."))
      }
      Some(Ok(hosts)) => {
        for host in hosts.hosts() {
          section = section.child(self.host_section(host, cx));
        }
        section
      }
    };
    section
  }

  fn host_row(&self, host: &SavedHost, cx: &Context<Self>) -> Stateful<Div> {
    let id = host.id().to_owned();
    let name = host.name().to_owned();
    let address = host.address_text().to_owned();
    let connecting = self.host_checks.contains_key(&id);
    let status = self.host_statuses.get(&id).copied();
    let (label, color) = if connecting {
      ("Connecting…", self.theme.warning)
    } else {
      match status {
        Some(HostStatus::Online) => ("Online", self.theme.success),
        Some(HostStatus::Unauthorized) => ("Unauthorized", self.theme.destructive),
        Some(HostStatus::ProtocolMismatch) => ("Incompatible protocol", self.theme.destructive),
        Some(HostStatus::Offline) => ("Offline", self.theme.muted_foreground),
        None => ("Checking…", self.theme.muted_foreground),
      }
    };
    let retry = host.clone();
    let remove_id = id.clone();

    div()
      .id(format!("host-row-{id}"))
      .role(Role::Group)
      .aria_label(format!("{name}, {address}, {label}"))
      .flex()
      .flex_col()
      .gap_1()
      .py_1p5()
      .child(
        div()
          .flex()
          .items_center()
          .gap_2()
          .child(div().size_2().flex_shrink_0().rounded_full().bg(color))
          .child(
            div()
              .flex()
              .flex_col()
              .min_w_0()
              .flex_1()
              .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
              .child(self.detail(address)),
          )
          .child(
            self
              .status(format!("host-status-{id}"), label)
              .flex_shrink_0(),
          )
          .child(
            Button::new(format!("host-retry-{id}"))
              .variant(ButtonVariant::Outline)
              .size(ButtonSize::Xs)
              .label("Retry")
              .disabled(connecting)
              .on_click(cx.listener(move |this, _, _, cx| this.check_host(retry.clone(), cx))),
          )
          .child(
            Button::new(format!("host-remove-{id}"))
              .variant(ButtonVariant::Ghost)
              .size(ButtonSize::Xs)
              .label("Remove")
              .disabled(connecting)
              .on_click(cx.listener(move |this, _, window, cx| {
                this.request_remove_host(remove_id.clone(), window, cx);
              })),
          ),
      )
  }

  fn host_section(&self, host: &SavedHost, cx: &Context<Self>) -> Stateful<Div> {
    let mut section = self.host_row(host, cx);
    if self.host_statuses.get(host.id()) == Some(&HostStatus::Online) {
      section = section.child(self.host_projects_block(host, cx));
    }
    section
  }

  fn host_projects_block(&self, host: &SavedHost, cx: &Context<Self>) -> Div {
    let id = host.id().to_owned();
    let name = host.name().to_owned();

    let open_id = id.clone();
    let new_id = id.clone();

    let toolbar = div()
      .flex()
      .flex_wrap()
      .items_center()
      .gap_2()
      .child(
        Button::new(format!("host-open-path-{id}"))
          .variant(ButtonVariant::Outline)
          .size(ButtonSize::Xs)
          .label("Open path")
          .on_click(cx.listener(move |this, _, window, cx| {
            this.open_open_path_dialog(open_id.clone(), window, cx);
          })),
      )
      .child(
        Button::new(format!("host-new-project-{id}"))
          .variant(ButtonVariant::Outline)
          .size(ButtonSize::Xs)
          .label("New project")
          .on_click(cx.listener(move |this, _, window, cx| {
            this.open_new_project_dialog(new_id.clone(), window, cx);
          })),
      );

    let selection = self.selected_remote.as_ref().filter(|s| s.host_id == id);

    let mut block = div().flex().flex_col().gap_1().pl_6().pb_2().child(toolbar);

    block = match self.host_projects.get(&id) {
      Some(ProjectsState::Loaded(projects)) if projects.is_empty() => block.child(self.status(
        format!("host-projects-empty-{id}"),
        "No recent projects on this host.",
      )),
      Some(ProjectsState::Loaded(projects)) => {
        for project in projects {
          let project = project.clone();
          let selected = selection.is_some_and(|s| s.project.path == project.path);
          let variant = if selected {
            ButtonVariant::Secondary
          } else {
            ButtonVariant::Ghost
          };
          let path = project.path.clone();
          let host_id = id.clone();
          let host_name = name.clone();
          block = block.child(
            Button::new(format!("remote-project-{id}-{path}"))
              .variant(variant)
              .aria_label(format!("Select {} on {}", project.name, name))
              .w_full()
              .h_auto()
              .py_1p5()
              .justify_start()
              .child(self.remote_project_label(&project))
              .on_click(cx.listener(move |this, _, _, cx| {
                this.select_remote_project(host_id.clone(), host_name.clone(), project.clone(), cx);
              })),
          );
        }
        block
      }
      Some(ProjectsState::Error(message)) => {
        block.child(self.error(format!("host-projects-error-{id}"), *message))
      }
      _ => block.child(self.status(format!("host-projects-loading-{id}"), "Loading projects…")),
    };

    if let Some(selection) = selection {
      block = block.child(self.remote_selection_note(selection));
    }
    block
  }

  fn remote_project_label(&self, project: &ProjectInfo) -> Div {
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
          .child(project.name.clone()),
      )
      .child(
        Tooltip::new(
          format!("remote-path-{}", project.path),
          project.path.clone(),
        )
        .child(self.detail(project.path.clone()).text_ellipsis_middle()),
      )
  }

  fn remote_selection_note(&self, selection: &RemoteSelection) -> Stateful<Div> {
    div()
      .id(format!("remote-selection-{}", selection.host_id))
      .role(Role::Status)
      .aria_label(format!(
        "{} on {}, selected",
        selection.project.name, selection.host_name
      ))
      .flex()
      .flex_col()
      .gap_1()
      .py_1()
      .child(
        div()
          .font_weight(FontWeight::MEDIUM)
          .child(selection.project.name.clone()),
      )
      .child(self.detail(format!("on {}", selection.host_name)))
      .child(self.install_hint("Remote sessions arrive in the next update."))
  }

  fn select_remote_project(
    &mut self,
    host_id: String,
    host_name: String,
    project: ProjectInfo,
    cx: &mut Context<Self>,
  ) {
    self.selected_remote = Some(RemoteSelection {
      host_id,
      host_name,
      project,
    });
    cx.notify();
  }

  fn host_by_id(&self, id: &str) -> Option<&SavedHost> {
    match &self.hosts {
      Some(Ok(hosts)) => hosts.hosts().iter().find(|host| host.id() == id),
      _ => None,
    }
  }

  fn open_open_path_dialog(
    &mut self,
    host_id: String,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    self.open_path_target = Some(host_id);
    self.open_error = None;
    self.open_connecting = false;
    self
      .open_path_input
      .update(cx, |input, cx| input.set_value("", window, cx));
    self.open_path_dialog.open(window, cx);
  }

  fn submit_open_path(&mut self, cx: &mut Context<Self>) {
    let Some(host_id) = self.open_path_target.clone() else {
      return;
    };
    let Some(host) = self.host_by_id(&host_id).cloned() else {
      return;
    };
    let path = self.open_path_input.read(cx).value().trim().to_owned();
    if let Some(message) = invalid_project_path(&path) {
      self.open_error = Some(message);
      cx.notify();
      return;
    }

    self.open_connecting = true;
    self.open_error = None;
    cx.notify();

    let address = host.address().clone();
    let token = host.token().clone();
    const TIMEOUT: Duration = Duration::from_secs(5);
    let task = cx.background_spawn(async move { projects_open(address, token, TIMEOUT, &path) });
    cx.spawn(async move |view, cx| {
      let result = task.await;
      let _ = view.update_in(cx, |this, window, cx| {
        this.open_connecting = false;
        match result {
          Ok(ResponsePayload::ProjectOpened { project }) => {
            this.selected_remote = Some(RemoteSelection {
              host_id: host_id.clone(),
              host_name: host.name().to_owned(),
              project,
            });
            this.reset_open_path_dialog(window, cx);
            this.open_path_dialog.close(window, cx);
            this.load_host_projects(host.clone(), cx);
          }
          Ok(_) => {
            this.open_error = Some("Unexpected response from host.");
            cx.notify();
          }
          Err(error) => {
            this.open_error = Some(project_error_message(&error));
            cx.notify();
          }
        }
      });
    })
    .detach();
  }

  fn reset_open_path_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.open_error = None;
    self.open_connecting = false;
    self
      .open_path_input
      .update(cx, |input, cx| input.set_value("", window, cx));
  }

  fn open_new_project_dialog(
    &mut self,
    host_id: String,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    self.new_project_target = Some(host_id);
    self.create_error = None;
    self.create_connecting = false;
    self
      .new_project_input
      .update(cx, |input, cx| input.set_value("", window, cx));
    self.new_project_dialog.open(window, cx);
  }

  fn submit_new_project(&mut self, cx: &mut Context<Self>) {
    let Some(host_id) = self.new_project_target.clone() else {
      return;
    };
    let Some(host) = self.host_by_id(&host_id).cloned() else {
      return;
    };
    let name = self.new_project_input.read(cx).value().trim().to_owned();

    self.create_connecting = true;
    self.create_error = None;
    cx.notify();

    let address = host.address().clone();
    let token = host.token().clone();
    const TIMEOUT: Duration = Duration::from_secs(5);
    let task = cx.background_spawn(async move { projects_create(address, token, TIMEOUT, &name) });
    cx.spawn(async move |view, cx| {
      let result = task.await;
      let _ = view.update_in(cx, |this, window, cx| {
        this.create_connecting = false;
        match result {
          Ok(ResponsePayload::ProjectCreated { project }) => {
            this.selected_remote = Some(RemoteSelection {
              host_id: host_id.clone(),
              host_name: host.name().to_owned(),
              project,
            });
            this.reset_new_project_dialog(window, cx);
            this.new_project_dialog.close(window, cx);
            this.load_host_projects(host.clone(), cx);
          }
          Ok(_) => {
            this.create_error = Some("Unexpected response from host.");
            cx.notify();
          }
          Err(error) => {
            this.create_error = Some(project_error_message(&error));
            cx.notify();
          }
        }
      });
    })
    .detach();
  }

  fn reset_new_project_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.create_error = None;
    self.create_connecting = false;
    self
      .new_project_input
      .update(cx, |input, cx| input.set_value("", window, cx));
  }

  fn render_add_host_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Dialog {
    let popup = dialog_popup("add-host-dialog-popup", "Add host", cx)
      .child(dialog_close("add-host-dialog-close", cx))
      .child(
        dialog_header(cx)
          .child(dialog_title("add-host-dialog-title", cx).child("Add host"))
          .child(
            dialog_description("add-host-dialog-description", cx)
              .child("Connect to a remote Plintel host to use its projects."),
          ),
      )
      .child(self.dialog_field("add-host-name", "Name", &self.add_name, "Host name"))
      .child(self.dialog_field(
        "add-host-address",
        "Address",
        &self.add_address,
        "Host address",
      ))
      .child(self.dialog_field(
        "add-host-token",
        "Pairing token",
        &self.add_token,
        "Pairing token",
      ))
      .when_some(self.add_error, |popup, message| {
        popup.child(self.error("add-host-error", message))
      })
      .child(
        dialog_footer(cx)
          .child(
            Button::new("add-host-cancel")
              .variant(ButtonVariant::Outline)
              .label("Cancel")
              .disabled(self.add_connecting)
              .on_click(cx.listener(|this, _, window, cx| {
                this.add_error = None;
                this.add_dialog.close(window, cx);
              })),
          )
          .child(
            Button::new("add-host-submit")
              .label(if self.add_connecting {
                "Connecting…"
              } else {
                "Add host"
              })
              .disabled(self.add_connecting)
              .on_click(cx.listener(|this, _, _, cx| this.submit_add_host(cx))),
          ),
      );

    dialog("add-host-dialog", &self.add_dialog, popup, window, cx)
  }

  fn render_remove_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Dialog {
    let name = self
      .remove_target
      .as_deref()
      .and_then(|id| match &self.hosts {
        Some(Ok(hosts)) => hosts.hosts().iter().find(|host| host.id() == id),
        _ => None,
      })
      .map(|host| host.name().to_owned())
      .unwrap_or_default();

    let popup = dialog_popup("remove-host-dialog-popup", "Remove host", cx)
      .child(dialog_close("remove-host-dialog-close", cx))
      .child(
        dialog_header(cx)
          .child(dialog_title("remove-host-dialog-title", cx).child("Remove host"))
          .child(
            dialog_description("remove-host-dialog-description", cx)
              .child(format!("Remove {name}? You can add it again later.")),
          ),
      )
      .child(
        dialog_footer(cx)
          .child(
            Button::new("remove-host-cancel")
              .variant(ButtonVariant::Outline)
              .label("Cancel")
              .on_click(cx.listener(|this, _, window, cx| {
                this.remove_target = None;
                this.remove_dialog.close(window, cx);
              })),
          )
          .child(
            Button::new("remove-host-confirm")
              .variant(ButtonVariant::Destructive)
              .label("Remove")
              .on_click(cx.listener(|this, _, _, cx| this.confirm_remove_host(cx))),
          ),
      );

    dialog("remove-host-dialog", &self.remove_dialog, popup, window, cx)
  }

  fn render_open_path_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Dialog {
    let popup = dialog_popup("open-path-dialog-popup", "Open a project", cx)
      .child(dialog_close("open-path-dialog-close", cx))
      .child(
        dialog_header(cx)
          .child(dialog_title("open-path-dialog-title", cx).child("Open a project"))
          .child(
            dialog_description("open-path-dialog-description", cx)
              .child("Open an existing project by its absolute path on this host."),
          ),
      )
      .child(self.dialog_field(
        "open-path-input",
        "Path on this host",
        &self.open_path_input,
        "Absolute path on this host",
      ))
      .when_some(self.open_error, |popup, message| {
        popup.child(self.error("open-path-error", message))
      })
      .child(
        dialog_footer(cx)
          .child(
            Button::new("open-path-cancel")
              .variant(ButtonVariant::Outline)
              .label("Cancel")
              .disabled(self.open_connecting)
              .on_click(cx.listener(|this, _, window, cx| {
                this.open_error = None;
                this.open_path_dialog.close(window, cx);
              })),
          )
          .child(
            Button::new("open-path-submit")
              .label(if self.open_connecting {
                "Opening…"
              } else {
                "Open"
              })
              .disabled(self.open_connecting)
              .on_click(cx.listener(|this, _, _, cx| this.submit_open_path(cx))),
          ),
      );

    dialog(
      "open-path-dialog",
      &self.open_path_dialog,
      popup,
      window,
      cx,
    )
  }

  fn render_new_project_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Dialog {
    let popup = dialog_popup("new-project-dialog-popup", "New project", cx)
      .child(dialog_close("new-project-dialog-close", cx))
      .child(
        dialog_header(cx)
          .child(dialog_title("new-project-dialog-title", cx).child("New project"))
          .child(
            dialog_description("new-project-dialog-description", cx)
              .child("Create a new project under this host’s projects folder."),
          ),
      )
      .child(self.dialog_field(
        "new-project-name-input",
        "Name",
        &self.new_project_input,
        "Project name",
      ))
      .when_some(self.create_error, |popup, message| {
        popup.child(self.error("new-project-error", message))
      })
      .child(
        dialog_footer(cx)
          .child(
            Button::new("new-project-cancel")
              .variant(ButtonVariant::Outline)
              .label("Cancel")
              .disabled(self.create_connecting)
              .on_click(cx.listener(|this, _, window, cx| {
                this.create_error = None;
                this.new_project_dialog.close(window, cx);
              })),
          )
          .child(
            Button::new("new-project-submit")
              .label(if self.create_connecting {
                "Creating…"
              } else {
                "Create"
              })
              .disabled(self.create_connecting)
              .on_click(cx.listener(|this, _, _, cx| this.submit_new_project(cx))),
          ),
      );

    dialog(
      "new-project-dialog",
      &self.new_project_dialog,
      popup,
      window,
      cx,
    )
  }

  fn dialog_field(
    &self,
    id: &'static str,
    label: &'static str,
    state: &Entity<InputState>,
    aria_label: &'static str,
  ) -> Div {
    div()
      .flex()
      .flex_col()
      .gap_1()
      .child(
        div()
          .id(id)
          .text_sm()
          .font_weight(FontWeight::MEDIUM)
          .child(label),
      )
      .child(Input::new(state).aria_label(aria_label))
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

  fn status(&self, id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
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

/// Maps a `projects_list` result to the display state for one host.
fn projects_state(result: Result<ResponsePayload, ClientError>) -> ProjectsState {
  match result {
    Ok(ResponsePayload::ProjectsList { projects, .. }) => ProjectsState::Loaded(projects),
    Ok(_) => ProjectsState::Error("Unexpected response from host."),
    Err(error) => ProjectsState::Error(project_error_message(&error)),
  }
}

/// Validates a user-entered path for a remote host before any request is made.
fn invalid_project_path(path: &str) -> Option<&'static str> {
  let path = path.trim();
  if path.is_empty() || !is_absolute_path(path) {
    return Some("Enter an absolute path to a folder on this host.");
  }
  None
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
      .child(self.render_hosts(cx))
      .child(self.render_agents(cx));

    let scroll = ScrollArea::new("start-screen", "Plintel")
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
      );

    div()
      .size_full()
      .child(scroll)
      .child(self.render_add_host_dialog(window, cx))
      .child(self.render_remove_dialog(window, cx))
      .child(self.render_open_path_dialog(window, cx))
      .child(self.render_new_project_dialog(window, cx))
  }
}

#[cfg(test)]
mod tests {
  use std::path::Path;

  use futures::channel::oneshot;
  use gpui_kit::Task;
  use plintel_agents::AgentKind::{ClaudeCode, Codex, OpenCode};
  use plintel_agents::{AdapterStatus, Detection, LoginStatus};

  use super::{
    AdapterInstalls, AgentLogins, BrowserLogin, ProjectsState, display_path, invalid_project_path,
    is_ready, projects_state,
  };

  fn pending_login() -> AgentLogins {
    let (cancel, _) = oneshot::channel();
    AgentLogins {
      statuses: [
        (Codex, LoginStatus::SignedOut),
        (ClaudeCode, LoginStatus::SignedOut),
      ]
      .into(),
      active: Some(BrowserLogin {
        kind: Codex,
        cancel: Some(cancel),
        task: Task::ready(()),
      }),
      ..AgentLogins::default()
    }
  }

  #[test]
  fn only_one_signed_out_browser_agent_can_start_at_a_time() {
    let mut logins = pending_login();
    assert!(!logins.can_start(ClaudeCode));
    logins.finish(true);
    assert_eq!(logins.statuses[&Codex], LoginStatus::SignedIn);
    assert!(!logins.can_start(Codex));
    assert!(logins.can_start(ClaudeCode));
    logins.statuses.insert(OpenCode, LoginStatus::SignedOut);
    assert!(!logins.can_start(OpenCode));
  }

  #[test]
  fn failed_login_allows_retry_and_cancellation_ignores_late_results() {
    let mut failed = pending_login();
    failed.finish(false);
    assert!(failed.failed.contains(&Codex));
    assert!(failed.can_start(Codex));

    let mut cancelled = pending_login();
    cancelled.active.as_mut().unwrap().cancel();
    cancelled.finish(true);
    assert!(cancelled.failed.is_empty());
    assert!(cancelled.can_start(Codex));
  }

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

  #[test]
  fn remote_path_validation_rejects_empty_or_relative_paths() {
    const INVALID: Option<&str> = Some("Enter an absolute path to a folder on this host.");
    assert_eq!(invalid_project_path(""), INVALID);
    assert_eq!(invalid_project_path("   "), INVALID);
    assert_eq!(invalid_project_path("relative/path"), INVALID);
    assert_eq!(invalid_project_path("relative"), INVALID);
    assert!(invalid_project_path("/projects/app").is_none());
    assert!(invalid_project_path("C:\\work\\app").is_none());
  }

  #[test]
  fn projects_state_maps_responses_and_errors() {
    use plintel_client::ClientError;
    use plintel_core::protocol::{ErrorCode, ProjectInfo, ResponsePayload};

    let project = ProjectInfo {
      path: "/projects/app".into(),
      name: "app".into(),
    };
    assert_eq!(
      projects_state(Ok(ResponsePayload::ProjectsList {
        projects_dir: "/projects".into(),
        projects: vec![project.clone()],
      })),
      ProjectsState::Loaded(vec![project])
    );
    assert_eq!(
      projects_state(Ok(ResponsePayload::Pong)),
      ProjectsState::Error("Unexpected response from host.")
    );
    assert_eq!(
      projects_state(Err(ClientError::Host {
        code: ErrorCode::AlreadyExists,
        message: "boom".into(),
      })),
      ProjectsState::Error("A project with this name already exists.")
    );
  }
}
