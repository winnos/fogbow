//! Static Angular CLI target discovery for Run configurations.

use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use tempest_project::jsonc;

use crate::{Package, RunConfiguration, Target};

const ANGULAR_JSON: &str = "angular.json";
const MAX_BYTES: u64 = 1024 * 1024;
const NG: &str = "node_modules/.bin/ng";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AngularTarget {
    pub project: String,
    pub target: String,
    pub directory: PathBuf,
    program: PathBuf,
}

impl AngularTarget {
    pub fn configuration(&self) -> Option<RunConfiguration> {
        let argument = format!("{}:{}", self.project, self.target);
        let line = shlex::try_join([self.program.to_str()?, "run", argument.as_str()]).ok()?;
        Some(RunConfiguration {
            name: format!("ng: {argument}"),
            target: Target::Command {
                line,
                cwd: self.directory.clone(),
            },
        })
    }
}

/// Read the root workspace and each discovered package in document order.
pub fn discover_angular_targets(project_root: &Path, packages: &[Package]) -> Vec<AngularTarget> {
    let Ok(root) = project_root.canonicalize() else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for directory in std::iter::once(&root).chain(packages.iter().map(|package| &package.dir)) {
        let Ok(directory) = directory.canonicalize() else {
            continue;
        };
        if !directory.starts_with(&root) || !seen.insert(directory.clone()) {
            continue;
        }
        discover_workspace(&root, &directory, &mut targets);
    }
    targets
}

fn discover_workspace(root: &Path, directory: &Path, targets: &mut Vec<AngularTarget>) {
    let Some(source) = read_workspace(root, directory) else {
        return;
    };
    let Ok(workspace) = jsonc::parse(ANGULAR_JSON, &source) else {
        return;
    };
    let Some(projects) = workspace
        .as_object()
        .and_then(|object| object.get_object("projects"))
    else {
        return;
    };
    let mut program = PathBuf::from(NG);
    if !executable(&program, directory) && executable(&program, root) {
        let depth = directory.strip_prefix(root).unwrap().components().count();
        program = std::iter::repeat_n("..", depth)
            .collect::<PathBuf>()
            .join(NG);
    }
    for project in &projects.properties {
        let name = project.name.as_str();
        if !valid_name(name) {
            continue;
        }
        let Some(targets_object) = project.value.as_object().and_then(|project| {
            project
                .get_object("architect")
                .or_else(|| project.get_object("targets"))
        }) else {
            continue;
        };
        for target in &targets_object.properties {
            let target = target.name.as_str();
            if valid_name(target) {
                targets.push(AngularTarget {
                    project: name.to_owned(),
                    target: target.to_owned(),
                    directory: directory.to_owned(),
                    program: program.clone(),
                });
            }
        }
    }
}

fn read_workspace(root: &Path, directory: &Path) -> Option<String> {
    let path = directory.join(ANGULAR_JSON).canonicalize().ok()?;
    if !path.starts_with(root) {
        return None;
    }
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    let mut source = String::new();
    File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut source)
        .ok()?;
    (source.len() as u64 <= MAX_BYTES).then_some(source)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"@/_.-".contains(&byte))
}

fn executable(program: &Path, cwd: &Path) -> bool {
    tempest_process::find_executable_in(program.as_os_str(), OsStr::new(""), cwd).is_some()
}

/// Recheck the CLI for both a detected entry and a saved copy of that command.
pub fn angular_cli_missing(target: &Target) -> bool {
    let Target::Command { line, cwd } = target else {
        return false;
    };
    let Some(args) = shlex::split(line) else {
        return false;
    };
    let [program, verb, target] = args.as_slice() else {
        return false;
    };
    let program = Path::new(program);
    verb == "run"
        && program.ends_with(NG)
        && target
            .split_once(':')
            .is_some_and(|(project, target)| valid_name(project) && valid_name(target))
        && !executable(program, cwd)
}
