use std::{ffi::OsStr, fmt, path::Path};

use tempest_process::{ProcessError, Running, Spec, find_executable_in, spawn};
use tempest_project::TrustStore;

use crate::{
    PackageManager, command_line,
    manager::detect_within_project,
    scripts::{read_package, with_manifest},
};

pub struct RunRequest<'a> {
    pub project_root: &'a Path,
    pub package_dir: &'a Path,
    pub script: &'a str,
    pub path_env: &'a OsStr,
}

#[derive(Debug)]
pub enum RunError {
    Untrusted,
    UnknownScript,
    ManagerNotFound(PackageManager),
    Process(ProcessError),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Project is not trusted"),
            Self::UnknownScript => f.write_str("Unknown package script"),
            Self::ManagerNotFound(manager) => {
                write!(f, "Package manager {manager:?} is not on PATH")
            }
            Self::Process(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for RunError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Process(error) => Some(error),
            _ => None,
        }
    }
}

/// Run a declared script from a package inside a trusted project.
pub fn run_script(request: &RunRequest<'_>, trust: &TrustStore) -> Result<Running, RunError> {
    let project_root = request
        .project_root
        .canonicalize()
        .map_err(|_| RunError::Untrusted)?;
    if !TrustStore::load(trust.directory()).is_trusted(&project_root) {
        return Err(RunError::Untrusted);
    }
    let package_dir = request
        .package_dir
        .canonicalize()
        .map_err(|_| RunError::UnknownScript)?;
    if !package_dir.starts_with(&project_root) {
        return Err(RunError::UnknownScript);
    }
    let declared = with_manifest(&package_dir, |manifest| {
        read_package(&package_dir, manifest)
    })
    .is_some_and(|package| {
        package
            .scripts
            .iter()
            .any(|script| script.name == request.script)
    });
    if !declared {
        return Err(RunError::UnknownScript);
    }
    let manager = detect_within_project(&package_dir, &project_root);
    let (program, args) = command_line(manager, request.script).ok_or(RunError::UnknownScript)?;
    let program = find_executable_in(OsStr::new(program), request.path_env, &package_dir)
        .ok_or(RunError::ManagerNotFound(manager))?;
    let spec = Spec {
        program,
        args,
        cwd: package_dir,
        env: vec![("PATH".into(), request.path_env.to_owned())],
        env_remove: Vec::new(),
    };
    if !TrustStore::load(trust.directory()).is_trusted(&project_root) {
        return Err(RunError::Untrusted);
    }
    spawn(&spec).map_err(RunError::Process)
}
