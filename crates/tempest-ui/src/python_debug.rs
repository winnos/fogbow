use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::mpsc::Receiver,
};

use tempest_dap::{PythonConfig, PythonTarget, Session, SessionError, SessionEvent};
use tempest_project::TrustStore;
use tempest_python::detect::{Source, project_relative};
use tempest_run::{PythonEntry, PythonLauncher, Target};

use crate::{
    foundation::Foundation,
    state::{
        debug::{LaunchKind, LaunchRequest},
        python::{Hint, debugpy_hint},
        run_configs::Invalid,
    },
};

pub(crate) const MISSING: &str = "debugpy is not installed in the selected environment";

#[derive(PartialEq, Eq)]
pub(crate) struct Interpreter {
    pub(crate) path: PathBuf,
    pub(crate) source: Source,
}

#[cfg(test)]
#[path = "python_debug_tests.rs"]
mod tests;

impl Foundation {
    pub(crate) fn python_debug_interpreter(&self, target: &Target) -> Option<Interpreter> {
        let Target::Python(run) = target else {
            return None;
        };
        let entry = match run.launcher {
            PythonLauncher::Interpreter => self.python.model.current()?,
            PythonLauncher::Uv => {
                let root = self.project_root.as_deref()?;
                self.python.model.entries.iter().find(|row| {
                    row.selectable().is_some_and(|path| {
                        project_relative(root, path) == Path::new(".venv/bin/python")
                    })
                })?
            }
        };
        Some(Interpreter {
            path: entry.selectable()?.to_owned(),
            source: entry.source,
        })
    }

    pub(crate) fn python_debug_disabled_reason(&self, target: &Target) -> Option<&'static str> {
        if let Some(error) = self.run_config_error {
            return Some(error.message());
        }
        let Some(interpreter) = self.python_debug_interpreter(target) else {
            return Some(Invalid::PythonInterpreter.message());
        };
        match self.python.debugpy.get(&interpreter.path) {
            Some(false) => Some(MISSING),
            Some(true) => None,
            None if interpreter.source == Source::System || self.power_save() => None,
            None => Some("Checking debugpy availability"),
        }
    }

    pub(crate) fn python_debug_hint(&self) -> Option<Hint> {
        let root = self.project_root.as_deref()?;
        let interpreter = self.python_debug_interpreter(&self.run_configs.selected()?.target)?;
        (self.python.debugpy.get(&interpreter.path) == Some(&false))
            .then(|| debugpy_hint(root, &interpreter.path, interpreter.source.label()))
    }
}

pub(crate) fn resolve(mut target: Target, interpreter: Option<&Interpreter>) -> Target {
    if let Target::Python(run) = &mut target {
        run.interpreter = interpreter.map(|interpreter| interpreter.path.clone());
    }
    target
}

pub(crate) fn launch(
    request: LaunchRequest,
    path_env: &OsStr,
    trust: &TrustStore,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Session, Receiver<SessionEvent>), String> {
    let LaunchKind::Python {
        interpreter,
        entry,
        probe,
    } = &request.target
    else {
        unreachable!("a Python launch needs a Python target");
    };
    let installed = if *probe {
        tempest_dap::probe_debugpy(&request.root, interpreter, trust, cancelled)
            .map_err(|error| error.to_string())?
    } else {
        tempest_python::tools::has_module(interpreter, "debugpy")
    };
    if !installed {
        return Err(MISSING.into());
    }
    let target = match entry {
        PythonEntry::Script(path) => PythonTarget::Program(path),
        PythonEntry::Module(module) => PythonTarget::Module(module),
    };
    Session::launch_python_cancellable(
        PythonConfig {
            project_root: &request.root,
            target,
            interpreter,
            args: &request.args,
            cwd: &request.cwd,
            path_env,
            breakpoints: request.breakpoints,
            exception_filters: request.exception_filters,
        },
        trust,
        cancelled,
    )
    .map_err(|error| match error {
        SessionError::Adapter(message)
            if message.contains("No module named 'debugpy'")
                || message.contains("No module named 'debugpy.adapter'") =>
        {
            MISSING.into()
        }
        error => error.to_string(),
    })
}
