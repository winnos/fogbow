use std::path::PathBuf;

use tempest_run::command_line;

use crate::Catalog;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Input {
    Empty,
    Script {
        package_dir: PathBuf,
        script: String,
    },
    Command {
        line: String,
    },
}

pub fn parse(line: &str, catalog: &Catalog) -> Input {
    let line = line.trim();
    if line.is_empty() {
        return Input::Empty;
    }

    if let Some(words) = shlex::split(line)
        && let [manager, run, script] = words.as_slice()
        && run == "run"
        && command_line(catalog.root_manager, script).is_some_and(|(program, _)| manager == program)
        && catalog
            .scripts()
            .iter()
            .any(|entry| entry.package_dir == catalog.root() && entry.script == *script)
    {
        return Input::Script {
            package_dir: catalog.root().to_owned(),
            script: script.clone(),
        };
    }

    Input::Command { line: line.into() }
}
