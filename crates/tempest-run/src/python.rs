use std::path::PathBuf;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PythonRun {
    pub entry: PythonEntry,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub launcher: PythonLauncher,
    /// Resolved for a single launch. The configuration file never stores it.
    pub interpreter: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PythonEntry {
    Script(PathBuf),
    Module(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PythonLauncher {
    Interpreter,
    Uv,
}

pub fn valid_module(module: &str) -> bool {
    module.split('.').all(|part| {
        let mut chars = part.chars();
        chars
            .next()
            .is_some_and(|ch| ch == '_' || unicode_ident::is_xid_start(ch))
            && chars.all(unicode_ident::is_xid_continue)
    })
}

#[cfg(unix)]
pub use launch::run_python;

#[cfg(unix)]
mod launch {
    use super::{PythonEntry, PythonLauncher, PythonRun, valid_module};
    use crate::run::{require_trust, trusted_root};
    use std::{
        ffi::{OsStr, OsString},
        path::Path,
    };
    use tempest_process::{Running, Spec, find_executable_in, spawn};
    use tempest_project::TrustStore;

    /// Start a Python configuration without shell expansion.
    pub fn run_python(
        run: &PythonRun,
        project_root: &Path,
        path_env: &OsStr,
        extra_env: &[(OsString, OsString)],
        trust: &TrustStore,
    ) -> Result<Running, String> {
        let root = trusted_root(project_root, trust).map_err(|error| error.to_string())?;
        let cwd = run
            .cwd
            .canonicalize()
            .ok()
            .filter(|cwd| cwd.starts_with(&root) && cwd.is_dir())
            .ok_or("Invalid Python 'cwd'")?;
        let mut args = Vec::new();
        let program = match run.launcher {
            PythonLauncher::Interpreter => run
                .interpreter
                .clone()
                .filter(|path| path.is_absolute())
                .ok_or("Select a Python interpreter")?,
            PythonLauncher::Uv => {
                args.push("run".into());
                find_executable_in(OsStr::new("uv"), path_env, &cwd).ok_or("uv is not on PATH")?
            }
        };
        match &run.entry {
            PythonEntry::Script(script) => {
                let script = std::path::absolute(script).map_err(|_| "Invalid Python 'script'")?;
                let script = if let Ok(relative) = script.strip_prefix(&root) {
                    std::path::absolute(project_root)
                        .map_err(|_| "Invalid Python 'script'")?
                        .join(relative)
                } else {
                    script
                };
                script
                    .canonicalize()
                    .ok()
                    .filter(|script| script.starts_with(&root) && script.is_file())
                    .ok_or("Invalid Python 'script'")?;
                args.push(script.into_os_string());
            }
            PythonEntry::Module(module) if valid_module(module) => {
                args.extend([OsString::from("-m"), module.into()]);
            }
            PythonEntry::Module(_) => return Err("Invalid Python 'module'".into()),
        }
        args.extend(run.args.iter().map(OsString::from));
        let mut env = extra_env.to_vec();
        env.push(("PATH".into(), path_env.to_owned()));
        require_trust(trust, &root).map_err(|error| error.to_string())?;
        spawn(&Spec {
            program,
            args,
            cwd,
            env,
            env_remove: Vec::new(),
        })
        .map_err(|error| error.to_string())
    }
}
