//! Owns interpreter discovery and joins the cancellable probe during shutdown.
use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use futures::future::BoxFuture;
use gpui::Context;
use tempest_python::{
    detect::{PoetryProbe, interpreters, is_poetry_project},
    store,
};
use tokio::sync::oneshot;

use crate::{foundation::Foundation, state::python::Model};

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) model: Model,
    pub(crate) widget: crate::python_status::Widget,
    pub(crate) server_trust: Option<bool>,
    trusted_detection: bool,
    requested: Option<Request>,
    job: Option<Job>,
    probe: Arc<Mutex<PoetryProbe>>,
    poetry_environment: Option<PathBuf>,
    stopped: bool,
    pub(crate) debugpy: HashMap<PathBuf, bool>,
    pub(crate) tools: Option<crate::python_settings_page::Tools>,
}

#[derive(Clone, PartialEq, Eq)]
struct Request {
    root: PathBuf,
    directory: Option<PathBuf>,
    conda: Option<PathBuf>,
    path: OsString,
    probe: bool,
    trusted: bool,
    check_debugpy: bool,
    check_tools: bool,
}

struct Job {
    cancelled: Arc<AtomicBool>,
    done: Option<oneshot::Receiver<()>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Host {
    pub(crate) fn trusted_detection_ready(&self) -> bool {
        self.trusted_detection
    }
}

impl Foundation {
    pub(crate) fn python_trust(&self) -> Option<bool> {
        self.folder_trust
            .as_ref()?
            .answer_for(self.project_root.as_deref()?)
    }

    pub(crate) fn sync_python_interpreters(&mut self, refresh: bool, cx: &mut Context<Self>) {
        if self.web_lsp.seeded_features || self.python.stopped {
            return;
        }
        let Some(root) = self.project_root.as_ref() else {
            return;
        };
        let trusted = self.python_trust() == Some(true);
        let request = Request {
            root: root.clone(),
            directory: self.config_directory.clone(),
            conda: conda_path(root, &self.settings.python_conda_environment_path),
            path: self.lsp_environment.path.clone(),
            probe: trusted && !self.power_save(),
            trusted,
            check_debugpy: !self.power_save(),
            check_tools: !self.power_save()
                && self.settings_dialog.as_ref().is_some_and(|dialog| {
                    dialog.page == crate::state::settings_dialog::Page::Python
                }),
        };
        if !refresh && self.python.requested.as_ref() == Some(&request) {
            return;
        }
        if let Some(previous) = &self.python.requested {
            if previous.root != request.root {
                self.python.model = Model::default();
                self.python.debugpy.clear();
                self.python.tools = None;
            }
            if previous.root != request.root || !trusted {
                self.python.trusted_detection = false;
            }
            if previous.root != request.root || previous.path != request.path || !trusted {
                self.python.poetry_environment = None;
            }
        }
        self.python.requested = Some(request.clone());
        if let Some(job) = &self.python.job {
            job.cancelled.store(true, Ordering::Release);
            return;
        }
        self.start_python_detection(request, cx);
    }

    fn start_python_detection(&mut self, request: Request, cx: &mut Context<Self>) {
        let cancelled = Arc::new(AtomicBool::new(false));
        let (done, wait) = oneshot::channel();
        self.python.job = Some(Job {
            cancelled: cancelled.clone(),
            done: Some(wait),
        });
        let probe = self.python.probe.clone();
        let previous_poetry = self.python.poetry_environment.clone();
        let worker_cancelled = cancelled.clone();
        let (result, task) = oneshot::channel();
        let probe_root = request.probe.then(|| request.root.clone());
        let trusted = request.trusted;
        let detect = move |probe_project| {
            let selected = request
                .directory
                .as_ref()
                .and_then(|directory| store::load(directory, &request.root).ok().flatten());
            let poetry = if probe_project {
                probe
                    .lock()
                    .unwrap()
                    .environment(&request.root, true, &request.path, &worker_cancelled)
                    .ok()
                    .flatten()
            } else if !request.probe {
                previous_poetry
            } else {
                None
            };
            let entries = (!worker_cancelled.load(Ordering::Acquire)).then(|| {
                interpreters(
                    &request.root,
                    selected.as_deref(),
                    poetry.as_deref(),
                    request.conda.as_deref(),
                    &request.path,
                )
            });
            let debugpy = entries
                .as_ref()
                .filter(|_| request.check_debugpy)
                .map(|entries| {
                    entries
                        .iter()
                        .filter(|entry| entry.source != tempest_python::detect::Source::System)
                        .filter_map(|entry| entry.selectable())
                        .map(|path| {
                            (
                                path.to_owned(),
                                tempest_python::tools::has_module(path, "debugpy"),
                            )
                        })
                        .collect()
                });
            let tools = entries
                .as_ref()
                .filter(|_| request.check_tools && !worker_cancelled.load(Ordering::Acquire))
                .map(|entries| {
                    crate::python_settings_page::Tools::discover(
                        &request.root,
                        entries.iter().find_map(|entry| entry.selectable()),
                        trusted,
                        &request.path,
                    )
                });
            let _ = done.send(());
            let _ = result.send((entries, poetry, debugpy, tools));
        };
        cx.background_executor()
            .spawn(async move {
                if probe_root.as_deref().is_some_and(is_poetry_project) {
                    // The process runner blocks until Poetry exits or cancellation reaps it.
                    std::thread::spawn(move || detect(true));
                } else {
                    detect(false);
                }
            })
            .detach();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.python.stopped {
                    return;
                }
                let cancelled = cancelled.load(Ordering::Acquire);
                this.python.job = None;
                if let Ok((Some(entries), poetry, debugpy, tools)) = result
                    && !cancelled
                    && !this.web_lsp.seeded_features
                {
                    this.python.poetry_environment = poetry;
                    this.python.model.replace(entries);
                    if let Some(debugpy) = debugpy {
                        this.python.debugpy = debugpy;
                    }
                    if let Some(tools) = tools {
                        this.python.tools = Some(tools);
                    }
                    this.python.trusted_detection = trusted;
                    this.sync_python_language_server(cx);
                    this.recheck_run_selection();
                    if trusted
                        && this.settings.ruff_enabled
                        && this
                            .documents
                            .tabs
                            .iter()
                            .any(|doc| crate::python_status::is_python(&doc.path))
                    {
                        this.sync_web_language_servers(trusted, cx);
                    }
                    this.refresh_python_interpreter_menu(cx);
                    cx.notify();
                } else if cancelled
                    && !this.web_lsp.seeded_features
                    && let Some(request) = this.python.requested.clone()
                {
                    this.start_python_detection(request, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn select_python_interpreter(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(root) = self.project_root.as_deref() else {
            return;
        };
        if let Some(directory) = self.config_directory.as_deref()
            && let Err(error) = store::save(directory, root, path)
        {
            self.replace_dialog(Some(crate::state::dialog::Dialog::notice(
                "Could not save Python interpreter".into(),
                error.to_string(),
            )));
            cx.notify();
            return;
        }
        self.python.model.selected = Some(path.to_owned());
        if let Some(environment) = &mut self.tests.pytest {
            environment.invalidate();
        }
        self.sync_python_language_server(cx);
        self.recheck_run_selection();
        self.sync_python_interpreters(true, cx);
        cx.notify();
    }

    pub(crate) fn shutdown_python_detection(&mut self) -> Option<BoxFuture<'static, ()>> {
        self.python.stopped = true;
        let wait = self.python.job.take()?.done.take()?;
        Some(Box::pin(async move {
            let _ = wait.await;
        }))
    }
}

fn conda_path(root: &Path, setting: &str) -> Option<PathBuf> {
    if setting.trim().is_empty() {
        return None;
    }
    let path = Path::new(setting);
    if let Ok(tail) = path.strip_prefix("~")
        && let Some(home) = std::env::var_os("HOME")
    {
        return Some(PathBuf::from(home).join(tail));
    }
    Some(root.join(path))
}
