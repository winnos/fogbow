//! Discover local Cargo workspaces and turn their runnable targets into commands.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::mpsc::RecvTimeoutError,
    time::{Duration, Instant},
};

use serde::Deserialize;
use tempest_process::{Event, ExitStatus, Spec, find_executable_in, spawn};

use crate::{RunConfiguration, Target};

const TIMEOUT: Duration = Duration::from_secs(10);
const STDOUT_LIMIT: usize = 32 * 1024 * 1024;
const STDERR_LIMIT: usize = 256 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct CargoWorkspace {
    pub workspace_root: PathBuf,
    pub packages: Vec<CargoPackage>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct CargoPackage {
    pub name: String,
    pub manifest_path: PathBuf,
    pub targets: Vec<CargoTarget>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct CargoTarget {
    pub kind: Vec<String>,
    pub name: String,
    pub src_path: PathBuf,
}

impl CargoTarget {
    pub fn run_flag(&self) -> Option<&'static str> {
        match self.kind.as_slice() {
            [kind] if kind == "bin" => Some("--bin"),
            [kind] if kind == "example" => Some("--example"),
            _ => None,
        }
    }
}

impl CargoWorkspace {
    pub fn configurations(&self, features: &[String]) -> Vec<RunConfiguration> {
        let feature_list = features.join(",");
        let feature_args = feature_args(features, &feature_list);
        let mut rows = Vec::new();
        for verb in ["run", "build", "test", "check"] {
            rows.extend(self.configuration(
                format!("cargo {verb}"),
                &["cargo", verb],
                &feature_args,
            ));
        }
        for package in &self.packages {
            for target in &package.targets {
                rows.extend(self.target_configuration(package, target, &feature_args));
            }
        }
        rows
    }

    pub fn run_configuration(
        &self,
        package: &CargoPackage,
        target: &CargoTarget,
        features: &[String],
    ) -> Option<RunConfiguration> {
        self.target_configuration(
            package,
            target,
            &feature_args(features, &features.join(",")),
        )
    }

    fn target_configuration(
        &self,
        package: &CargoPackage,
        target: &CargoTarget,
        features: &[&str],
    ) -> Option<RunConfiguration> {
        let flag = target.run_flag()?;
        let kind = &target.kind[0];
        self.configuration(
            format!("cargo run: {} ({kind} {})", target.name, package.name),
            &["cargo", "run", "-p", &package.name, flag, &target.name],
            features,
        )
    }

    fn configuration(
        &self,
        name: String,
        args: &[&str],
        features: &[&str],
    ) -> Option<RunConfiguration> {
        let line = shlex::try_join(args.iter().chain(features).copied()).ok()?;
        Some(RunConfiguration {
            name,
            target: Target::Command {
                line,
                cwd: self.workspace_root.clone(),
            },
        })
    }
}

fn feature_args<'a>(features: &[String], joined: &'a str) -> Vec<&'a str> {
    match features {
        [] => vec![],
        [all] if all == "all" => vec!["--all-features"],
        _ => vec!["--features", joined],
    }
}

/// Read metadata without resolving dependencies. The cancellation callback is
/// polled from the caller's worker thread and returns only after the probe is stopped.
pub fn discover_cargo(
    project_root: &Path,
    manifest: &Path,
    path_env: &OsStr,
    trusted: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<CargoWorkspace, String> {
    if !trusted {
        return Err("Trust the project before discovering Cargo targets".into());
    }
    if cancelled() {
        return Err("Cargo metadata cancelled".into());
    }
    let root = project_root
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let manifest = root
        .join(manifest)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let cwd = manifest
        .parent()
        .filter(|dir| dir.starts_with(&root))
        .ok_or("Cargo manifest is outside the project")?;
    let program = find_executable_in(OsStr::new("cargo"), path_env, cwd)
        .ok_or("Cargo was not found on PATH")?;
    let mut args = [
        "metadata",
        "--format-version",
        "1",
        "--no-deps",
        "--offline",
        "--manifest-path",
    ]
    .map(OsString::from)
    .to_vec();
    args.push(manifest.as_os_str().to_owned());
    let running = spawn(&Spec {
        program,
        args,
        cwd: cwd.to_owned(),
        env: vec![
            ("PATH".into(), path_env.to_owned()),
            ("CARGO_TERM_COLOR".into(), "never".into()),
            ("RUSTUP_AUTO_INSTALL".into(), "0".into()),
        ],
        env_remove: Vec::new(),
    })
    .map_err(|error| error.to_string())?;
    let result = read_metadata(&running, cancelled);
    if result.is_err() {
        running.killer().kill_now_and_wait(Duration::from_secs(2));
    }
    let mut workspace = result?;
    workspace.workspace_root = workspace
        .workspace_root
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !workspace.workspace_root.starts_with(&root) {
        return Err("Cargo workspace is outside the project".into());
    }
    Ok(workspace)
}

fn read_metadata(
    running: &tempest_process::Running,
    cancelled: &dyn Fn() -> bool,
) -> Result<CargoWorkspace, String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    while !cancelled() {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("Cargo metadata timed out")?;
        match running
            .events()
            .recv_timeout(remaining.min(Duration::from_millis(20)))
        {
            Ok(Event::Stdout(bytes)) if stdout.len() + bytes.len() <= STDOUT_LIMIT => {
                stdout.extend(bytes);
            }
            Ok(Event::Stdout(_)) => return Err("Cargo metadata stdout exceeded 32 MiB".into()),
            Ok(Event::Stderr(bytes)) => {
                stderr.extend(bytes.into_iter().take(STDERR_LIMIT - stderr.len()));
            }
            Ok(Event::Exited(ExitStatus::Code(0))) => {
                return serde_json::from_slice(&stdout).map_err(|error| error.to_string());
            }
            Ok(Event::Exited(status)) => {
                let text = String::from_utf8_lossy(&stderr);
                return Err(text
                    .lines()
                    .find(|line| line.starts_with("error:"))
                    .or_else(|| text.lines().next())
                    .map_or_else(
                        || format!("Cargo metadata failed ({status:?})"),
                        str::to_owned,
                    ));
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err("Cargo metadata exited without a status".into());
            }
        }
    }
    Err("Cargo metadata cancelled".into())
}
