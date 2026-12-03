use crate::{
    foundation::{Foundation, read_settings},
    state::{
        actions::{ActionId, ActionSpec},
        dialog::Dialog,
        lsp::Session,
        recent_projects::Store,
        settings::Settings,
    },
    tree::ProjectTree,
};
use futures::{
    FutureExt,
    channel::oneshot,
    future::{BoxFuture, Shared, join_all, select},
};
use gpui::{Action, App, AppContext, Context, Entity, PathPromptOptions, Window};
use gpui_component::Root;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tempest_project::jsonc::ConfigError;

#[derive(Clone, PartialEq, Action)]
#[action(namespace = tempest, no_json)]
pub struct OpenRecentProject {
    pub path: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SwitchTarget {
    Folder(PathBuf),
    Welcome,
}

pub(crate) type Shutdown = Shared<BoxFuture<'static, ()>>;
pub(crate) const EXIT_LIMIT: Duration = Duration::from_secs(3);

struct ProjectSwitch {
    recent: Store,
    refresh_menus: fn(&mut App),
    shutdowns: Vec<Shutdown>,
}
impl gpui::Global for ProjectSwitch {}

pub fn install(directory: PathBuf, project: &Path, refresh_menus: fn(&mut App), cx: &mut App) {
    install_for_launch(directory, Some(project), refresh_menus, cx);
}

pub fn install_for_launch(
    directory: PathBuf,
    project: Option<&Path>,
    refresh_menus: fn(&mut App),
    cx: &mut App,
) {
    let mut recent = Store::load(directory);
    if let Some(project) = project
        && let Err(error) = recent.record(project)
    {
        eprintln!("Could not record recent project: {error}");
    }
    cx.set_global(ProjectSwitch {
        recent,
        refresh_menus,
        shutdowns: Vec::new(),
    });
    cx.on_app_quit(|cx| {
        let shutdowns = std::mem::take(&mut cx.global_mut::<ProjectSwitch>().shutdowns);
        // GPUI only polls returned quit futures for 200 ms. A server can take
        // longer to exit. These sessions run on their own threads and can be
        // reaped here without driving GPUI's event loop.
        // Tracked process exits already have their own deadline. Let each
        // language server finish its shutdown and kill sequence.
        futures::executor::block_on(join_all(shutdowns));
        async {}
    })
    .detach();
}

pub fn recent_projects(cx: &App) -> &[PathBuf] {
    cx.try_global::<ProjectSwitch>()
        .map_or(&[], |state| state.recent.paths())
}

pub fn recent_menu_projects(cx: &App) -> &[PathBuf] {
    crate::state::recent_projects::menu_paths(recent_projects(cx))
}

pub fn window_title(project: &Path) -> String {
    let name = project.file_name().unwrap_or(project.as_os_str());
    format!("Tempest — {}", name.to_string_lossy())
}

pub fn build_root(
    window: &mut Window,
    cx: &mut App,
    project: PathBuf,
    tree: Option<Entity<ProjectTree>>,
    directory: PathBuf,
    settings: Result<Settings, ConfigError>,
) -> Entity<Foundation> {
    cx.new(|cx| {
        let mut view = Foundation::with_settings(window, cx, directory.clone(), settings);
        if let Some(tree) = tree {
            view.attach_project(project, tree, cx);
        } else {
            view.open_project(project, cx);
        }
        view.begin_folder_trust(directory, cx);
        view
    })
}

pub fn build_welcome_root(
    window: &mut Window,
    cx: &mut App,
    directory: PathBuf,
    settings: Result<Settings, ConfigError>,
) -> Entity<Foundation> {
    cx.new(|cx| {
        let mut view = Foundation::with_settings(window, cx, directory, settings);
        view.welcome = Some(crate::welcome::Welcome::new());
        crate::analysis::set_menu_power_save(false, cx);
        view
    })
}

pub(crate) fn track_shutdown(session: Session, cx: &mut App) -> Shutdown {
    let shutdown = session.shutdown().boxed().shared();
    track(shutdown, cx)
}

pub(crate) fn track_exit(exit: BoxFuture<'static, ()>, cx: &mut App) -> Shutdown {
    track(bounded_exit(exit), cx)
}

fn track(shutdown: Shutdown, cx: &mut App) -> Shutdown {
    if cx.has_global::<ProjectSwitch>() {
        let state = cx.global_mut::<ProjectSwitch>();
        state.shutdowns.retain(|task| task.peek().is_none());
        state.shutdowns.push(shutdown.clone());
    }
    shutdown
}

pub(crate) fn deadline(limit: Duration) -> oneshot::Receiver<()> {
    let (send, receive) = oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(limit);
        let _ = send.send(());
    });
    receive
}

pub(crate) fn bounded_exit(exit: BoxFuture<'static, ()>) -> Shutdown {
    let timeout = deadline(EXIT_LIMIT);
    async move { drop(select(exit, timeout).await) }
        .boxed()
        .shared()
}

pub(crate) fn block_on_exits<F: Future<Output = ()>>(
    exits: impl IntoIterator<Item = F>,
    limit: Duration,
) {
    let mut exits = exits.into_iter().peekable();
    if exits.peek().is_some() {
        futures::executor::block_on(async move {
            drop(select(std::pin::pin!(join_all(exits)), deadline(limit)).await);
        });
    }
}

impl Foundation {
    pub(crate) fn can_switch_project(&self, spec: &ActionSpec, cx: &App) -> bool {
        cx.has_global::<ProjectSwitch>()
            && self.project_switch_idle()
            && spec.enabled(&self.action_context(), true)
    }

    pub(crate) fn project_switch_idle(&self) -> bool {
        !self.file_operation
            && self.pending_project.is_none()
            && !self.project_switch_waiting
            && !self.project_prompt_open
            && self.dialog.is_none()
            && self.run_dialog.is_none()
            && self.save_batch.is_none()
            && self.close_targets.is_none()
            && !self.quit_started
    }

    pub(crate) fn prompt_for_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_switch_project(ActionId::OpenFolder.spec(), cx) {
            return;
        }
        self.clear_menu(cx);
        self.project_prompt_open = true;
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let selected = selection.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.project_prompt_open = false;
                match selected {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            this.request_project_switch(path, window, cx);
                        }
                    }
                    Ok(Err(error)) => {
                        this.replace_dialog(Some(Dialog::notice(
                            "Could not choose a project folder".into(),
                            error.to_string(),
                        )));
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn request_project_switch(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.can_switch_project(ActionId::OpenRecent.spec(), cx) {
            self.pending_opened_folder = None;
            self.switch_to_project_folder(path, window, cx);
        }
    }

    pub(crate) fn sync_opened_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_opened_folder.is_some()
            && self.can_switch_project(ActionId::OpenRecent.spec(), cx)
            && let Some(path) = self.pending_opened_folder.take()
        {
            self.switch_to_project_folder(path, window, cx);
        }
    }

    pub(crate) fn replay_opened_folder_when_idle(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_opened_folder.is_none()
            || !self.can_switch_project(ActionId::OpenRecent.spec(), cx)
        {
            return;
        }
        // A switch started after drawing can invalidate the window for its next frame.
        let view = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = view.update(cx, |view, cx| view.sync_opened_folder(window, cx));
        });
    }

    fn switch_to_project_folder(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_menu(cx);
        let project = match path.canonicalize() {
            Ok(project) if project.is_dir() => project,
            _ => {
                let state = cx.global_mut::<ProjectSwitch>();
                if let Err(error) = state.recent.remove(&path) {
                    eprintln!("Could not remove recent project: {error}");
                }
                (state.refresh_menus)(cx);
                self.dialog = Some(Dialog::notice(
                    "Project folder is unavailable".into(),
                    path.display().to_string(),
                ));
                cx.notify();
                return;
            }
        };
        if self.project_root.as_ref() != Some(&project) {
            self.queue_project_switch(SwitchTarget::Folder(project), window, cx);
        }
    }

    pub(crate) fn request_close_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_switch_project(ActionId::CloseProject.spec(), cx) {
            self.pending_opened_folder = None;
            self.clear_menu(cx);
            self.queue_project_switch(SwitchTarget::Welcome, window, cx);
        }
    }

    fn queue_project_switch(
        &mut self,
        target: SwitchTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.cancel_tree_edit(cx);
        self.break_edit_run();
        self.pending_project = Some(target);
        self.request_close_targets(self.documents.close_targets(None), cx);
    }

    pub(crate) fn sync_project_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_project.is_none()
            || self.dialog.is_some()
            || self.save_batch.is_some()
            || self.close_targets.is_some()
            || self.lsp_restart_running
            || self.quit_started
            || self.web_language_restart_running()
        {
            return;
        }
        let target = self.pending_project.take().unwrap();
        if !self.documents.tabs.is_empty() {
            return;
        }
        if let Some(session) = self.take_language_server_for_shutdown() {
            let shutdown = track_shutdown(session, cx);
            cx.background_spawn(shutdown).detach();
        }
        let web_exits: Vec<_> = self
            .take_web_language_servers_for_shutdown()
            .into_iter()
            .map(|session| track_shutdown(session, cx))
            .collect();
        let outgoing = cx.weak_entity();
        let environment = self.terminal_environment.clone();
        let replace = move |window: &mut Window, cx: &mut App| {
            let Ok((dock_layout, pending_opened_folder, native_fullscreen, outgoing_mode)) =
                outgoing.update(cx, |view, _| {
                    view.flush_dock_layout();
                    view.flush_analysis();
                    (
                        (!view.is_projectless_workbench()).then(|| view.dock_layout()),
                        view.pending_opened_folder.take(),
                        std::mem::take(&mut view.native_fullscreen),
                        view.view_mode.mode(),
                    )
                })
            else {
                return;
            };
            let state = cx.global_mut::<ProjectSwitch>();
            if let SwitchTarget::Folder(project) = &target
                && let Err(error) = state.recent.record(project)
            {
                eprintln!("Could not record recent project: {error}");
            }
            let directory = state.recent.directory.clone();
            let refresh_menus = state.refresh_menus;
            let settings = read_settings(&directory);
            let (view, title) = match target {
                SwitchTarget::Folder(project) => {
                    let title = window_title(&project);
                    (
                        build_root(window, cx, project, None, directory, settings),
                        title,
                    )
                }
                SwitchTarget::Welcome => (
                    build_welcome_root(window, cx, directory, settings),
                    "Tempest".into(),
                ),
            };
            view.update(cx, |view, cx| {
                if let Some(dock_layout) = dock_layout
                    && view.project_root.is_some()
                    && !view.has_saved_dock_layout()
                {
                    view.restore_dock_layout(dock_layout);
                    view.mark_dock_layout_dirty(cx);
                }
                view.terminal_environment = environment;
                view.pending_opened_folder = pending_opened_folder;
                view.transfer_view_mode_window(native_fullscreen, outgoing_mode);
            });
            window.replace_root(cx, |window, cx| Root::new(view, window, cx));
            window.set_window_title(&title);
            refresh_menus(cx);
        };
        let exits: Vec<_> = self
            .kill_child_processes(cx)
            .into_iter()
            .map(|exit| track_exit(exit, cx))
            .chain(web_exits)
            .collect();
        self.project_switch_waiting = true;
        if exits.is_empty() {
            window.defer(cx, replace);
        } else {
            cx.spawn_in(window, async move |this, cx| {
                join_all(exits).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if !this.quit_started {
                        window.defer(cx, replace);
                    }
                });
            })
            .detach();
        }
    }
}

#[cfg(test)]
#[path = "project_switch_tests.rs"]
mod tests;
