use std::{
    borrow::Cow,
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures::{
    FutureExt,
    channel::oneshot,
    future::{BoxFuture, Shared},
};
use gpui::{Context, Task};
use tempest_process::{Limits, Spec, Termination, collect_cancellable};
use tempest_project::TrustStore;
use tempest_python::tools;
use tempest_test::{Runner, RunnerKind, Scope, TestNode, pytest};

use crate::{
    foundation::Foundation,
    state::{
        python::{Hint, pytest_hint},
        test_runs::{ResultRow, TestRuns},
    },
};

pub(crate) use pytest::is_test_file as is_test_path;

pub(crate) const DEBUG_UNAVAILABLE: &str = "Debugging pytest tests is not supported yet";
const SELECT_INTERPRETER: &str = "Select a Python interpreter";
const PYTEST_MISSING: &str = "pytest is not installed in the selected interpreter";

pub(crate) struct Environment {
    interpreter: PathBuf,
    availability: Availability,
    cancelled: Arc<AtomicBool>,
    done: Shared<BoxFuture<'static, ()>>,
    _task: Task<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Availability {
    Checking,
    Installed,
    Missing,
    Unknown,
}

impl Environment {
    pub(crate) fn stop(self) -> Shared<BoxFuture<'static, ()>> {
        self.cancelled.store(true, Ordering::Release);
        self.done.clone()
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

pub(crate) fn discover(root: &Path, file: &Path, source: &str) -> (Option<Runner>, Vec<TestNode>) {
    let nodes = pytest::list_tests(file, source);
    let runner = pytest::detect(root, false).or_else(|| {
        // A file can follow pytest conventions without a project config or an installed runner.
        (!nodes.is_empty()).then(|| Runner {
            kind: RunnerKind::Pytest,
            package_dir: root.to_owned(),
            bin: None,
        })
    });
    (runner, nodes)
}

pub(crate) fn activate<'a>(
    path: &'a OsStr,
    interpreter: Option<&Path>,
) -> Result<Cow<'a, OsStr>, &'static str> {
    let Some(bin) = interpreter.and_then(Path::parent) else {
        return Ok(Cow::Borrowed(path));
    };
    env::join_paths(std::iter::once(bin.to_owned()).chain(env::split_paths(path)))
        .map(Cow::Owned)
        .map_err(|_| "Cannot add the selected Python environment to PATH")
}

pub(crate) fn result_scope(state: &TestRuns, file: &Path, row: &ResultRow) -> Option<Scope> {
    let names = state.source_chain(row)?;
    Some(if names.is_empty() {
        Scope::File(file.to_owned())
    } else {
        Scope::Test {
            file: file.to_owned(),
            names,
        }
    })
}

impl Foundation {
    pub(crate) fn pause_pytest_discovery(&self) -> bool {
        self.power_save()
            || self.web_lsp.seeded_features
            || self.quit_started
            || self.project_switch_waiting
    }

    pub(crate) fn sync_pytest_environment(&mut self, cx: &mut Context<Self>) {
        let Some((root, trust)) = self
            .project_root
            .as_ref()
            .zip(self.folder_trust.as_ref())
            .filter(|(_, trust)| trust.answer() == Some(true))
        else {
            self.tests.retire_pytest_environment();
            return;
        };
        let Some(interpreter) = self.python.model.selected.as_ref() else {
            self.tests.retire_pytest_environment();
            return;
        };
        let paused = self.pause_pytest_discovery();
        if self.tests.pytest.as_ref().is_some_and(|current| {
            &current.interpreter == interpreter
                && (current.availability != Availability::Checking
                    || (!paused && !current._task.is_ready()))
        }) {
            return;
        }
        let needed = self.tests.pytest.is_some()
            || self.tests.last_runner == Some(RunnerKind::Pytest)
            || self
                .documents
                .tabs
                .iter()
                .any(|doc| is_test_path(&doc.path));
        self.tests.retire_pytest_environment();
        if paused || !needed {
            return;
        }
        let root = root.clone();
        let directory = trust.store().directory().to_owned();
        let interpreter = interpreter.clone();
        let checked = interpreter.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let (send_result, result) = oneshot::channel();
        let (finished, done) = oneshot::channel();
        std::thread::spawn(move || {
            let availability = if tools::has_module(&checked, "pytest") {
                Availability::Installed
            } else if is_venv(&checked) {
                Availability::Missing
            } else if probe_pytest(&root, &directory, &checked, &worker_cancelled) {
                Availability::Installed
            } else {
                // Isolated mode excludes the user site. The actual run can still import pytest.
                Availability::Unknown
            };
            let _ = send_result.send(availability);
            let _ = finished.send(());
        });
        let checked = interpreter.clone();
        let task_cancelled = cancelled.clone();
        let task = cx.spawn(async move |this, cx| {
            let Ok(availability) = result.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if !task_cancelled.load(Ordering::Acquire)
                    && this.server_trust() == Some(true)
                    && !this.pause_pytest_discovery()
                    && this.python.model.selected.as_ref() == Some(&checked)
                    && let Some(current) = this
                        .tests
                        .pytest
                        .as_mut()
                        .filter(|current| current.interpreter == checked)
                {
                    current.availability = availability;
                    this.refresh_python_interpreter_menu(cx);
                    cx.notify();
                }
            });
        });
        self.tests.pytest = Some(Environment {
            interpreter,
            availability: Availability::Checking,
            cancelled,
            done: async move {
                let _ = done.await;
            }
            .boxed()
            .shared(),
            _task: task,
        });
    }

    pub(crate) fn pytest_problem(&self) -> Option<&'static str> {
        let Some(interpreter) = self.python.model.selected.as_ref() else {
            return Some(SELECT_INTERPRETER);
        };
        match self
            .tests
            .pytest
            .as_ref()
            .filter(|entry| &entry.interpreter == interpreter)
            .map(|entry| entry.availability)
        {
            Some(Availability::Missing) => Some(PYTEST_MISSING),
            Some(Availability::Installed | Availability::Unknown) => None,
            _ if is_venv(interpreter) => Some("Checking pytest availability"),
            _ => None,
        }
    }

    pub(crate) fn pytest_confirmed(&self, interpreter: &Path) -> bool {
        self.tests.pytest.as_ref().is_some_and(|entry| {
            entry.interpreter == interpreter && entry.availability == Availability::Installed
        })
    }

    pub(crate) fn pytest_hint(&self) -> Option<Hint> {
        if self.server_trust() != Some(true) || self.pytest_problem() != Some(PYTEST_MISSING) {
            return None;
        }
        Some(pytest_hint(
            self.project_root.as_deref()?,
            self.python.model.selected.as_deref()?,
            PYTEST_MISSING,
        ))
    }
}

pub(crate) fn is_venv(interpreter: &Path) -> bool {
    interpreter
        .parent()
        .and_then(Path::parent)
        .is_some_and(|prefix| prefix.join("pyvenv.cfg").is_file())
}

fn probe_pytest(root: &Path, directory: &Path, interpreter: &Path, cancelled: &AtomicBool) -> bool {
    // The pytest runner uses the canonical package directory, which is the
    // project root for Python runs started by the IDE.
    let Ok(package) = root.canonicalize() else {
        return false;
    };
    if !TrustStore::load(directory).is_trusted(&package) {
        return false;
    }
    collect_cancellable(
        &Spec {
            program: interpreter.to_owned(),
            args: [
                "-I",
                "-c",
                "import importlib.util; print(int(importlib.util.find_spec('pytest') is not None))",
            ]
            .map(Into::into)
            .to_vec(),
            cwd: package,
            env: Vec::new(),
            env_remove: Vec::new(),
        },
        b"",
        Duration::from_secs(5),
        Limits {
            stdout: 16 * 1024,
            stderr: 16 * 1024,
        },
        Termination::Immediate,
        cancelled,
    )
    .is_ok_and(|output| output.code == Some(0) && output.stdout.trim_ascii() == b"1")
}

#[cfg(test)]
#[path = "python_tests_tests.rs"]
pub(crate) mod tests;
