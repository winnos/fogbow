use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures::channel::oneshot;
use gpui::{Context, Task, Window};
use tempest_format::{TscDiagnostic, TscError, TscLocation, check_typescript_project_with_paths};
use tempest_text::Utf16Point;

use crate::{
    document_view::ConfiguredOpen,
    foundation::Foundation,
    state::{
        analysis::Passive,
        dialog::Dialog,
        documents::DocumentId,
        project_problems::{DiagnosticGroups, ProjectProblems, Source, Status},
        typescript::expand_tsdk,
    },
};

const DEBOUNCE: Duration = Duration::from_secs(1);
const LIMIT: Duration = Duration::from_secs(120);

#[derive(PartialEq, Eq)]
struct Scope {
    root: Option<PathBuf>,
    enabled: bool,
    trusted: bool,
}

#[derive(Default)]
pub(crate) struct ProjectCheck {
    pub(crate) problems: ProjectProblems,
    pub(crate) tsconfig: Option<PathBuf>,
    scope: Option<Scope>,
    observed_save: u64,
    pending: bool,
    debounce: Option<Task<()>>,
    running: Option<Arc<AtomicBool>>,
    timed_out: bool,
    #[cfg(test)]
    pub(crate) timeout: Option<Duration>,
    pub(crate) raw_problems: DiagnosticGroups,
    refresh_pending: bool,
    pub(crate) alias_notice: Option<String>,
}

impl ProjectCheck {
    pub(crate) fn stop(&mut self) {
        self.pending = false;
        self.refresh_pending = false;
        self.debounce = None;
        if let Some(cancel) = &self.running {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Foundation {
    fn project_check_scope(&self) -> Scope {
        Scope {
            root: self.canonical_file_operation_root.clone(),
            enabled: self.settings.project_errors,
            trusted: self.server_trust() == Some(true),
        }
    }

    pub(crate) fn project_errors_available(&self) -> bool {
        self.canonical_file_operation_root.is_some()
            && self.settings.project_errors
            && self.server_trust() == Some(true)
            && !self.code_quality.is_shutting_down()
    }

    pub(crate) fn can_refresh_project_errors(&self) -> bool {
        self.project_errors_available() && self.runs.hooks.active_compile.is_none()
    }

    pub(crate) fn sync_project_errors(&mut self, cx: &mut Context<Self>) {
        self.update_project_errors(false, cx);
    }

    fn update_project_errors(&mut self, refresh: bool, cx: &mut Context<Self>) {
        self.sync_install_notice(cx);
        if self.code_quality.is_shutting_down() {
            return;
        }
        let automatic = self.analysis_allows_project(Passive::ProjectErrors);
        let automatic = automatic && !self.web_lsp.seeded_features;
        let scope = self.project_check_scope();
        let save = self.documents.successful_save_revision();
        let check = &mut self.code_quality.project;
        if check.scope.as_ref() != Some(&scope) {
            if check
                .scope
                .as_ref()
                .is_some_and(|previous| previous.root != scope.root)
            {
                check.tsconfig = None;
            }
            if check.scope.as_ref().is_none_or(|previous| {
                previous.root != scope.root || previous.enabled != scope.enabled
            }) {
                check.timed_out = false;
            }
            check.stop();
            check.problems.clear();
            check.problems.source = Source::Check;
            check.observed_save = save;
            check.problems.status = if scope.root.is_none() {
                Status::Done
            } else if !scope.enabled {
                Status::Off
            } else if !scope.trusted {
                Status::Untrusted
            } else if check.timed_out {
                Status::Failed(TscError::TimedOut.to_string())
            } else {
                check.pending = true;
                if automatic {
                    Status::Checking
                } else {
                    Status::Done
                }
            };
            check.scope = Some(scope);
            check.raw_problems.clear();
            check.alias_notice = None;
        }

        if let Some(config) = self.runs.hooks.started_compile.take() {
            check.stop();
            check.tsconfig = Some(config);
            check.observed_save = save;
            if check.problems.status == Status::Checking {
                check.problems.status = Status::Done;
            }
        }
        if self.runs.hooks.active_compile.is_some() {
            return;
        }

        let scope = check.scope.as_ref().unwrap();
        let Some(root) = scope
            .root
            .as_ref()
            .filter(|_| scope.enabled && scope.trusted)
        else {
            return;
        };
        check.refresh_pending |= refresh;
        if check.refresh_pending && check.running.is_none() {
            let root = root.clone();
            check.refresh_pending = false;
            check.debounce = None;
            check.observed_save = save;
            self.start_project_check(root, cx);
            return;
        }
        if check.timed_out {
            return;
        }
        let saved = check.observed_save != save;
        if saved {
            check.observed_save = save;
            check.pending = true;
        }
        if !automatic {
            check.debounce = None;
            return;
        }
        if saved {
            let delay = cx.background_executor().timer(DEBOUNCE);
            check.debounce = Some(cx.spawn(async move |this, cx| {
                delay.await;
                let _ = this.update(cx, |this, cx| {
                    this.code_quality.project.debounce = None;
                    this.sync_project_errors(cx);
                    cx.notify();
                });
            }));
        }
        if check.pending && check.debounce.is_none() && check.running.is_none() {
            let root = root.clone();
            self.start_project_check(root, cx);
        }
    }

    pub(crate) fn refresh_project_errors(&mut self, cx: &mut Context<Self>) {
        if !self.can_refresh_project_errors() {
            return;
        }
        self.update_project_errors(true, cx);
        cx.notify();
    }

    fn start_project_check(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let tsdk = expand_tsdk(&self.settings.typescript_tsdk);
        let trusted = self.server_trust() == Some(true);
        let project = self.alias_project();
        let path = self.lsp_environment.path.clone();
        let (cancel, finished) = self.code_quality.register();
        let check = &mut self.code_quality.project;
        check.pending = false;
        check.running = Some(cancel.clone());
        check.problems.status = Status::Checking;
        check.alias_notice = None;
        let tsconfig = check
            .tsconfig
            .clone()
            .unwrap_or_else(|| Path::new("tsconfig.json").into());
        #[cfg(test)]
        let limit = check.timeout.unwrap_or(LIMIT);
        #[cfg(not(test))]
        let limit = LIMIT;

        // The app quit hook can await reaping without polling the UI executor.
        let (send, receive) = oneshot::channel();
        let worker_cancel = cancel.clone();
        let worker = std::thread::Builder::new()
            .name("tempest-tsc".into())
            .spawn(move || {
                let (paths, notice) =
                    crate::aliases::project_alias_overlays(project, &tsconfig, &worker_cancel);
                let result = check_typescript_project_with_paths(
                    &root,
                    &tsconfig,
                    tsdk.as_deref(),
                    trusted,
                    &path,
                    limit,
                    &worker_cancel,
                    &paths,
                );
                let _ = finished.send(());
                let _ = send.send((result, notice));
            });
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => {
                self.finish_project_check(
                    cancel,
                    Err(TscError::Failed(error.to_string())),
                    None,
                    cx,
                );
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let (result, notice) = receive.await.unwrap_or_else(|_| {
                (
                    Err(TscError::Failed("Compiler worker stopped".into())),
                    None,
                )
            });
            let _ = worker.join();
            let _ = this.update(cx, |this, cx| {
                this.finish_project_check(cancel, result, notice, cx)
            });
        })
        .detach();
    }

    fn finish_project_check(
        &mut self,
        cancel: Arc<AtomicBool>,
        outcome: Result<Vec<TscDiagnostic>, TscError>,
        alias_notice: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // Apply any scope changes first while the old check still owns the run slot.
        self.sync_project_errors(cx);
        let check = &mut self.code_quality.project;
        check.running = None;
        if !cancel.load(Ordering::Relaxed) {
            check.alias_notice = alias_notice;
            check.problems.status = match outcome {
                Ok(rows) => {
                    check.problems.source = Source::Check;
                    check.raw_problems = ProjectProblems::group(rows);
                    check
                        .problems
                        .replace_grouped(self.analysis.visible_project_problems(
                            &check.raw_problems,
                            self.canonical_file_operation_root.as_deref(),
                        ));
                    Status::Done
                }
                Err(TscError::Untrusted) => Status::Untrusted,
                Err(
                    error @ (TscError::MissingConfig
                    | TscError::MissingCompiler
                    | TscError::MissingNode),
                ) => Status::Unavailable(error.to_string()),
                Err(error) => {
                    if error == TscError::TimedOut {
                        check.pending = false;
                        check.debounce = None;
                        check.timed_out = true;
                    }
                    eprintln!("tempest-tsc-failed: {error}");
                    Status::Failed(error.to_string())
                }
            };
        }
        self.sync_project_errors(cx);
        cx.notify();
    }

    pub(crate) fn activate_project_problem(
        &mut self,
        location: TscLocation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_command(cx);
        self.focus_editor(window, cx);
        window.notify_text_input_changed(&self.focus_handle);
        if let Some(key) = self
            .documents
            .tabs
            .iter()
            .find(|doc| doc.view.is_none() && doc.matches_file_path(&location.path))
            .and_then(|doc| doc.key())
            .cloned()
            && let Some(id) = self.activate_configured_navigation(&key, None)
        {
            self.place_project_problem(id, &location, cx);
            return;
        }

        let request = self.navigation.checkpoint(&self.documents, 0);
        let root = self.project_root.clone();
        let path = location.path.clone();
        let task = cx.background_executor().spawn({
            let root = root.clone();
            async move { crate::document_view::read_document(path, root) }
        });
        cx.spawn(async move |this, cx| {
            let opened = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.project_root != root
                    || !this.navigation.origin_current(&request, &this.documents)
                    || this.quit_started
                    || this.dialog.is_some()
                {
                    return;
                }
                match opened {
                    Ok(opened) => this.finish_project_problem(opened, &location, cx),
                    Err(error) => {
                        this.replace_dialog(Some(Dialog::notice(
                            "Could not open problem location".into(),
                            error.to_string(),
                        )));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn finish_project_problem(
        &mut self,
        opened: ConfiguredOpen,
        location: &TscLocation,
        cx: &mut Context<Self>,
    ) {
        let key = opened.0.disk.key().clone();
        if let Some(id) = self.activate_configured_navigation(&key, Some(opened)) {
            self.place_project_problem(id, location, cx);
        }
    }

    fn place_project_problem(
        &mut self,
        id: DocumentId,
        location: &TscLocation,
        cx: &mut Context<Self>,
    ) {
        if let Some(buffer) = self.documents.get(id).and_then(|doc| doc.buffer.as_ref()) {
            let byte = buffer.utf16_position_to_byte(Utf16Point {
                row: location.line - 1,
                column: location.column - 1,
            });
            self.place_navigation(id, byte, cx);
            self.notify_selection_changed(cx);
        }
    }
}
