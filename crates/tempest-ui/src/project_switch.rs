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
    future::{BoxFuture, Shared, join_all},
};
use gpui::{Action, App, AppContext, Context, Entity, PathPromptOptions, Window};
use gpui_component::Root;
use std::path::{Path, PathBuf};
use tempest_project::jsonc::ConfigError;

#[derive(Clone, PartialEq, Action)]
#[action(namespace = tempest, no_json)]
pub struct OpenRecentProject {
    pub path: PathBuf,
}

type Shutdown = Shared<BoxFuture<'static, ()>>;

struct ProjectSwitch {
    recent: Store,
    refresh_menus: fn(&mut App),
    shutdowns: Vec<Shutdown>,
}
impl gpui::Global for ProjectSwitch {}

pub fn install(directory: PathBuf, project: &Path, refresh_menus: fn(&mut App), cx: &mut App) {
    let mut recent = Store::load(directory);
    if let Err(error) = recent.record(project) {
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
        futures::executor::block_on(join_all(shutdowns));
        async {}
    })
    .detach();
}

pub fn recent_projects(cx: &App) -> &[PathBuf] {
    cx.try_global::<ProjectSwitch>()
        .map_or(&[], |state| state.recent.paths())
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

pub(crate) fn track_shutdown(session: Session, cx: &mut App) -> Shutdown {
    let shutdown = session.shutdown().boxed().shared();
    if cx.has_global::<ProjectSwitch>() {
        let state = cx.global_mut::<ProjectSwitch>();
        state.shutdowns.retain(|task| task.peek().is_none());
        state.shutdowns.push(shutdown.clone());
    }
    shutdown
}

impl Foundation {
    pub(crate) fn can_switch_project(&self, spec: &ActionSpec, cx: &App) -> bool {
        cx.has_global::<ProjectSwitch>()
            && !self.file_operation
            && self.pending_project.is_none()
            && !self.project_prompt_open
            && self.dialog.is_none()
            && self.save_batch.is_none()
            && self.close_targets.is_none()
            && !self.quit_started
            && spec.enabled(&self.action_context(), true)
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
        if !self.can_switch_project(ActionId::OpenRecent.spec(), cx) {
            return;
        }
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
        if self.project_root.as_ref() == Some(&project) {
            return;
        }
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.cancel_tree_edit(cx);
        self.break_edit_run();
        self.pending_project = Some(project);
        self.request_close_targets(self.documents.close_targets(None), cx);
    }

    pub(crate) fn sync_project_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_project.is_none()
            || self.dialog.is_some()
            || self.save_batch.is_some()
            || self.close_targets.is_some()
            || self.lsp_restart_running
            || self.quit_started
        {
            return;
        }
        let project = self.pending_project.take().unwrap();
        if !self.documents.tabs.is_empty() {
            return;
        }
        if let Some(session) = self.take_language_server_for_shutdown() {
            let shutdown = track_shutdown(session, cx);
            cx.background_spawn(shutdown).detach();
        }
        let dock_layout = self.dock.layout();
        window.defer(cx, move |window, cx| {
            let state = cx.global_mut::<ProjectSwitch>();
            if let Err(error) = state.recent.record(&project) {
                eprintln!("Could not record recent project: {error}");
            }
            let directory = state.recent.directory.clone();
            let refresh_menus = state.refresh_menus;
            let settings = read_settings(&directory);
            let title = window_title(&project);
            let view = build_root(window, cx, project, None, directory, settings);
            view.update(cx, |view, _| view.dock.restore(dock_layout));
            window.replace_root(cx, |window, cx| Root::new(view, window, cx));
            window.set_window_title(&title);
            refresh_menus(cx);
        });
    }
}

#[cfg(test)]
#[path = "project_switch_tests.rs"]
mod tests;
