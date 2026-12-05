use std::{
    borrow::Cow,
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

use gpui::{Context, Task};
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
    installed: Option<bool>,
    _task: Task<()>,
}

impl Environment {
    pub(crate) fn invalidate(&mut self) {
        self.installed = None;
        self._task = Task::ready(());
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
        if self.server_trust() != Some(true) {
            self.tests.pytest = None;
            return;
        }
        let Some(interpreter) = self.python.model.selected.as_ref() else {
            self.tests.pytest = None;
            return;
        };
        let paused = self.pause_pytest_discovery();
        if self.tests.pytest.as_ref().is_some_and(|current| {
            &current.interpreter == interpreter
                && (current.installed.is_some() || (!paused && !current._task.is_ready()))
        }) {
            return;
        }
        let needed = self.tests.pytest.take().is_some()
            || self.tests.last_runner == Some(RunnerKind::Pytest)
            || self
                .documents
                .tabs
                .iter()
                .any(|doc| is_test_path(&doc.path));
        if paused || !needed {
            return;
        }
        let interpreter = interpreter.clone();
        let checked = interpreter.clone();
        let task = cx.spawn(async move |this, cx| {
            let path = checked.clone();
            let installed = cx
                .background_executor()
                .spawn(async move { tools::has_module(&path, "pytest") })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.server_trust() == Some(true)
                    && !this.pause_pytest_discovery()
                    && this.python.model.selected.as_ref() == Some(&checked)
                    && let Some(current) = this
                        .tests
                        .pytest
                        .as_mut()
                        .filter(|current| current.interpreter == checked)
                {
                    current.installed = Some(installed);
                    this.refresh_python_interpreter_menu(cx);
                    cx.notify();
                }
            });
        });
        self.tests.pytest = Some(Environment {
            interpreter,
            installed: None,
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
            .and_then(|entry| entry.installed)
        {
            Some(true) => None,
            Some(false) => Some(PYTEST_MISSING),
            None => Some("Checking pytest availability"),
        }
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

#[cfg(test)]
#[path = "python_tests_tests.rs"]
pub(crate) mod tests;
