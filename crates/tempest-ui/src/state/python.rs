use std::path::{Path, PathBuf};
use tempest_python::detect::{Interpreter, Source, project_relative};

#[derive(Default)]
pub(crate) struct Model {
    pub(crate) entries: Vec<Interpreter>,
    pub(crate) selected: Option<PathBuf>,
}

pub(crate) struct Hint {
    pub(crate) reason: String,
    pub(crate) command: String,
}

impl Model {
    pub(crate) fn replace(&mut self, entries: Vec<Interpreter>) {
        self.selected = entries
            .iter()
            .find_map(Interpreter::selectable)
            .map(Path::to_owned);
        self.entries = entries;
    }

    pub(crate) fn current(&self) -> Option<&Interpreter> {
        let path = self.selected.as_deref()?;
        self.entries
            .iter()
            .find(|entry| entry.selectable() == Some(path))
    }

    pub(crate) fn has_project_environment(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.source != Source::System)
    }

    pub(crate) fn hints(&self) -> impl Iterator<Item = Hint> + '_ {
        self.entries.iter().filter_map(|entry| {
            let unavailable = entry.unavailable.as_ref()?;
            Some(Hint {
                reason: unavailable.reason.into(),
                command: unavailable.repair.clone(),
            })
        })
    }
}

pub(crate) fn label(entry: &Interpreter) -> String {
    let version = entry.version.as_deref().map_or_else(
        || "Python".to_string(),
        |version| format!("Python {version}"),
    );
    format!("{version} ({})", entry.source.label())
}

pub(crate) fn requires_trust(root: &Path, entry: &Interpreter) -> bool {
    entry.source != Source::System
        || entry
            .path
            .as_deref()
            .is_some_and(|path| project_relative(root, path).is_relative())
}

pub(crate) fn pytest_hint(root: &Path, interpreter: &Path, reason: &str) -> Hint {
    use tempest_python::tools;
    Hint {
        reason: reason.into(),
        command: tools::install_command(tools::manager(root), "pytest", root, interpreter),
    }
}

pub(crate) fn debugpy_hint(root: &Path, interpreter: &Path, environment: &str) -> Hint {
    use tempest_python::tools;
    Hint {
        reason: format!("debugpy is not installed in {environment}"),
        command: tools::install_command(tools::manager(root), "debugpy", root, interpreter),
    }
}

pub(crate) fn basedpyright_install_command(root: &Path, interpreter: Option<&Path>) -> String {
    use tempest_python::tools;
    let manager = tools::manager(root);
    if interpreter.is_none() && manager == tools::Manager::Pip {
        return "pipx install basedpyright".into();
    }
    tools::install_command(
        manager,
        "basedpyright",
        root,
        interpreter.unwrap_or_else(|| Path::new("python3")),
    )
}
