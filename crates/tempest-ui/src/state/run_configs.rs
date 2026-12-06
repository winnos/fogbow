use std::path::{Component, Path, PathBuf};

use tempest_run::{BrowserDebug, DebugRequest, Package, RunConfiguration, Target};

use super::label::single_line;

const TEMPORARY_LIMIT: usize = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Selection {
    Saved(usize),
    Temporary(usize),
}

#[derive(Clone, Default)]
pub struct Configs {
    pub saved: Vec<RunConfiguration>,
    pub temporary: Vec<RunConfiguration>,
    pub selected: Option<Selection>,
    pub load_error: Option<String>,
}

impl Configs {
    pub fn selected(&self) -> Option<&RunConfiguration> {
        match self.selected? {
            Selection::Saved(index) => self.saved.get(index),
            Selection::Temporary(index) => self.temporary.get(index),
        }
    }

    pub fn record_script(&mut self, target: Target) {
        let Target::Script { script, .. } = &target else {
            return;
        };
        if self.select_target(&target) {
            return;
        }
        let label = single_line(script);
        self.push_temporary(
            if label.trim().is_empty() {
                "Script"
            } else {
                &label
            },
            target,
        );
    }

    pub fn record_temporary(&mut self, name: &str, target: Target) {
        if matches!(target, Target::Command { .. }) && !self.select_target(&target) {
            self.push_temporary(name, target);
        }
    }

    fn select_target(&mut self, target: &Target) -> bool {
        self.select_matching(|entry| &entry.target == target)
    }

    pub(crate) fn select_matching(&mut self, matches: impl Fn(&RunConfiguration) -> bool) -> bool {
        if let Some(index) = self.saved.iter().position(&matches) {
            self.selected = Some(Selection::Saved(index));
            return true;
        }
        if let Some(index) = self.temporary.iter().position(matches) {
            self.selected = Some(Selection::Temporary(index));
            return true;
        }
        false
    }

    fn push_temporary(&mut self, name: &str, target: Target) {
        if self.temporary.len() == TEMPORARY_LIMIT {
            self.temporary.remove(0);
        }
        let name = self.unique_name(&single_line(name));
        self.selected = Some(Selection::Temporary(self.temporary.len()));
        self.temporary.push(RunConfiguration { name, target });
    }

    pub fn promote_selected(&mut self) -> Option<()> {
        let Selection::Temporary(index) = self.selected? else {
            return None;
        };
        self.temporary.get(index)?;
        let entry = self.temporary.remove(index);
        let name = self.unique_name(&entry.name);
        self.selected = Some(Selection::Saved(self.saved.len()));
        self.saved.push(RunConfiguration { name, ..entry });
        Some(())
    }

    fn unique_name(&self, name: &str) -> String {
        let names = self.saved.iter().chain(&self.temporary);
        unused_name(name, |candidate| {
            names.clone().any(|entry| entry.name == candidate)
        })
    }
}

pub(super) fn unused_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut candidate = name.to_owned();
    let mut suffix = 2;
    while taken(&candidate) {
        candidate = format!("{name} {suffix}");
        suffix += 1;
    }
    candidate
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalid {
    Name,
    DuplicateName,
    Package,
    Script,
    Command,
    WorkingDirectory,
    Url,
    Port,
    BeforeLaunch,
    AngularCli,
    PythonScript,
    PythonInterpreter,
    PythonModule,
    PythonArguments,
}

impl Invalid {
    pub fn message(self) -> &'static str {
        match self {
            Self::Name => "Enter a valid configuration name",
            Self::DuplicateName => "Configuration names must be unique",
            Self::Package => "Select a package inside the project",
            Self::Script => "Select a script from this package",
            Self::Command => "Command line is required",
            Self::WorkingDirectory => "Enter a working directory inside the project",
            Self::Url => BrowserDebug::URL_ERROR,
            Self::Port => BrowserDebug::PORT_ERROR,
            Self::BeforeLaunch => "Select a Script or Command configuration",
            Self::AngularCli => "Angular CLI is not installed. Run `npm i -D @angular/cli`",
            Self::PythonScript => "Select a Python script inside the project",
            Self::PythonInterpreter => "Select a Python interpreter",
            Self::PythonModule => "Enter a module name with dotted Python identifiers",
            Self::PythonArguments => "Enter valid arguments with balanced quotes",
        }
    }
}

pub fn validity(
    entry: &RunConfiguration,
    packages: &[Package],
    root: &Path,
    before_launch_exists: impl FnOnce(&str) -> bool,
) -> Result<(), Invalid> {
    if entry.name.trim().is_empty() || entry.name != single_line(&entry.name) {
        return Err(Invalid::Name);
    }
    match &entry.target {
        Target::Script {
            package_dir,
            script,
        } => {
            let package_dir = contained(root, package_dir).ok_or(Invalid::Package)?;
            if script.is_empty() || script.starts_with('-') || script.contains('\0') {
                return Err(Invalid::Script);
            }
            packages
                .iter()
                .find(|package| package.dir == package_dir)
                .and_then(|package| package.scripts.iter().find(|item| &item.name == script))
                .ok_or(Invalid::Script)?;
        }
        Target::Command { line, cwd } => {
            if line.trim().is_empty() || line.contains(['\0', '\r', '\n']) {
                return Err(Invalid::Command);
            }
            contained(root, cwd).ok_or(Invalid::WorkingDirectory)?;
        }
        Target::JavaScriptDebug(debug) => {
            if debug
                .before_launch
                .as_deref()
                .is_some_and(|name| !before_launch_exists(name))
            {
                return Err(Invalid::BeforeLaunch);
            }
            if match debug.url.as_deref() {
                Some(url) => BrowserDebug::url_authority(url).is_none(),
                None => debug.request == DebugRequest::Launch && debug.before_launch.is_none(),
            } {
                return Err(Invalid::Url);
            }
            if debug.request == (DebugRequest::Attach { port: 0 }) {
                return Err(Invalid::Port);
            }
        }
        Target::Python(run) => {
            contained(root, &run.cwd)
                .filter(|path| path.is_dir())
                .ok_or(Invalid::WorkingDirectory)?;
            match &run.entry {
                tempest_run::PythonEntry::Script(path) => {
                    contained(root, path)
                        .filter(|path| path.is_file())
                        .ok_or(Invalid::PythonScript)?;
                }
                tempest_run::PythonEntry::Module(module)
                    if !tempest_run::valid_python_module(module) =>
                {
                    return Err(Invalid::PythonModule);
                }
                tempest_run::PythonEntry::Module(_) => {}
            }
            if run.args.iter().any(|arg| arg.contains('\0')) {
                return Err(Invalid::PythonArguments);
            }
        }
    }
    Ok(())
}

fn contained(root: &Path, path: &Path) -> Option<PathBuf> {
    let relative = path.strip_prefix(root).ok()?;
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let resolved = tempest_project::resolve_path(path).ok()?;
    resolved.starts_with(root).then_some(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(name: &str) -> Target {
        Target::Script {
            package_dir: "/project".into(),
            script: name.into(),
        }
    }

    #[test]
    fn a_missing_script_marks_the_entry_invalid() {
        let root = Path::new("/project");
        let entry = RunConfiguration {
            name: "dev".into(),
            target: script("dev"),
        };
        let package = Package {
            dir: root.into(),
            name: None,
            scripts: vec![],
        };
        assert_eq!(
            validity(&entry, &[package], root, |_| false),
            Err(Invalid::Script)
        );
    }

    #[test]
    fn an_empty_command_line_is_invalid() {
        let root = Path::new("/project");
        let entry = RunConfiguration {
            name: "test".into(),
            target: Target::Command {
                line: " ".into(),
                cwd: root.into(),
            },
        };
        assert_eq!(
            validity(&entry, &[], root, |_| false),
            Err(Invalid::Command)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_outside_the_project_is_invalid() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let cwd = root.join("outside");
        std::os::unix::fs::symlink(outside.path(), &cwd).unwrap();
        let entry = RunConfiguration {
            name: "test".into(),
            target: Target::Command {
                line: "echo hello".into(),
                cwd,
            },
        };
        assert_eq!(
            validity(&entry, &[], &root, |_| false),
            Err(Invalid::WorkingDirectory)
        );
    }

    #[test]
    fn the_sixth_temporary_entry_evicts_the_oldest() {
        let mut configs = Configs::default();
        for i in 1..=6 {
            configs.record_script(script(&i.to_string()));
        }
        assert_eq!(
            configs
                .temporary
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["2", "3", "4", "5", "6"]
        );
        assert_eq!(configs.selected().unwrap().name, "6");
    }

    #[test]
    fn saving_a_temporary_entry_moves_it_to_saved() {
        let mut configs = Configs::default();
        configs.record_script(script("dev\nserver"));
        assert_eq!(configs.promote_selected(), Some(()));
        assert!(configs.temporary.is_empty());
        assert_eq!(configs.selected, Some(Selection::Saved(0)));
        assert_eq!(configs.saved[0].name, "dev�server");
        assert_eq!(configs.saved[0].target, script("dev\nserver"));
    }

    fn command(line: &str) -> Target {
        Target::Command {
            line: line.into(),
            cwd: "/project".into(),
        }
    }

    #[test]
    fn a_temporary_command_is_added_and_selected() {
        let mut configs = Configs::default();
        configs.record_temporary("main.ts", command("node main.ts"));
        let entry = configs.selected().unwrap();
        assert_eq!(configs.selected, Some(Selection::Temporary(0)));
        assert_eq!(entry.name, "main.ts");
        assert_eq!(entry.target, command("node main.ts"));
    }

    #[test]
    fn the_same_command_target_selects_the_existing_entry() {
        let mut configs = Configs::default();
        configs.record_temporary("main.ts", command("node main.ts"));
        configs.record_temporary("other.ts", command("node other.ts"));
        configs.record_temporary("main.ts again", command("node main.ts"));
        assert_eq!(configs.temporary.len(), 2);
        assert_eq!(configs.selected().unwrap().name, "main.ts");
    }

    #[test]
    fn the_sixth_temporary_command_evicts_the_oldest() {
        let mut configs = Configs::default();
        for i in 1..=6 {
            let file = format!("{i}.ts");
            configs.record_temporary(&file, command(&format!("node {file}")));
        }
        assert_eq!(configs.temporary.len(), 5);
        assert_eq!(configs.temporary[0].name, "2.ts");
        assert_eq!(configs.selected().unwrap().name, "6.ts");
    }
}
