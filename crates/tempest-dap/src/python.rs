use super::{dap_path, project_path, socket_directory, trusted_root, wait_until_listening};
use crate::protocol::SourceBreakpoint;
use crate::session::{Start, Transport, check_cancelled, finish_debugpy};
use crate::{RequestError, Session, SessionError, SessionEvent};
use serde_json::json;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;
use tempest_process::{Limits, Spec, Termination, collect_with_cancel_check, spawn};
use tempest_project::TrustStore;

const BRIDGE: &str = include_str!("bridge/tempest_debugpy_bridge.py");
const LOG_LIMIT: u64 = 16 * 1024;

pub enum PythonTarget<'a> {
    Program(&'a Path),
    Module(&'a str),
}

pub struct PythonConfig<'a> {
    pub project_root: &'a Path,
    pub target: PythonTarget<'a>,
    pub interpreter: &'a Path,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub path_env: &'a OsStr,
    pub breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
    pub exception_filters: Vec<String>,
}

/// Check an interpreter whose site-packages cannot be inspected statically.
/// Run from a worker, after local environment detection.
pub fn probe_debugpy(
    project_root: &Path,
    interpreter: &Path,
    trust: &TrustStore,
    cancelled: &dyn Fn() -> bool,
) -> Result<bool, SessionError> {
    trusted_root(project_root, trust)?;
    check_cancelled(cancelled)?;
    let (directory, _) = socket_directory()?;
    let output = collect_with_cancel_check(
        &Spec {
            program: interpreter.to_owned(),
            args: [
                "-I",
                "-c",
                "import importlib.util; print(int(importlib.util.find_spec('debugpy') is not None))",
            ]
            .map(Into::into)
            .to_vec(),
            cwd: directory.path().to_owned(),
            env: Vec::new(),
            env_remove: Vec::new(),
        },
        b"",
        Duration::from_secs(5),
        Limits { stdout: LOG_LIMIT, stderr: LOG_LIMIT },
        Termination::Immediate,
        cancelled,
    );
    check_cancelled(cancelled)?;
    let output = output.map_err(SessionError::Process)?;
    Ok(output.code == Some(0)
        && output
            .stdout
            .trim_ascii_end()
            .rsplit(|&byte| byte == b'\n')
            .next()
            == Some(b"1"))
}

impl Session {
    pub fn launch_python_cancellable(
        config: PythonConfig<'_>,
        trust: &TrustStore,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Self, Receiver<SessionEvent>), SessionError> {
        let root = trusted_root(config.project_root, trust)?;
        check_cancelled(cancelled)?;
        let opened_root = std::path::absolute(config.project_root).map_err(SessionError::Io)?;
        let cwd = opened_project_path(config.cwd, &root, &opened_root)?;
        let mut arguments = json!({
            "args": config.args, "cwd": dap_path(&cwd)?,
            "python": [dap_path(config.interpreter)?],
            "console": "internalConsole", "justMyCode": true, "subProcess": false,
        });
        match config.target {
            PythonTarget::Program(program) => {
                arguments["program"] = json!(dap_path(&opened_project_path(
                    program,
                    &root,
                    &opened_root
                )?)?);
            }
            PythonTarget::Module(module) => arguments["module"] = json!(module),
        }
        let (directory, socket) = socket_directory()?;
        let bridge = directory.path().join("tempest_debugpy_bridge.py");
        fs::write(&bridge, BRIDGE).map_err(SessionError::Io)?;
        // Keep a reader open even if the session removes the socket directory on error.
        let log_path = directory.path().join("adapter-startup.log");
        File::create(&log_path).map_err(SessionError::Io)?;
        let log = File::open(&log_path).map_err(SessionError::Io)?;
        trusted_root(&root, trust)?;
        check_cancelled(cancelled)?;
        let running = spawn(&Spec {
            program: config.interpreter.to_owned(),
            args: vec![
                "-I".into(),
                bridge.into_os_string(),
                socket.clone().into_os_string(),
                config.interpreter.as_os_str().to_owned(),
            ],
            cwd: directory.path().to_owned(),
            env: vec![("PATH".into(), config.path_env.to_owned())],
            env_remove: Vec::new(),
        })
        .map_err(SessionError::Process)?;
        wait_until_listening(&running, Duration::from_secs(10), Some(cancelled))
            .inspect_err(|_| finish_debugpy(&running.killer()))?;
        let result = Self::start_cancellable(
            Transport {
                connect: Box::new(move || UnixStream::connect(&socket)),
                process: Some(running),
                socket_dir: Some(directory),
                js_debug: false,
                browser: None,
            },
            Start {
                adapter_id: "debugpy",
                request: "launch",
                arguments,
                breakpoints: config.breakpoints,
                exception_filters: config.exception_filters,
                project_root: root,
                trust_directory: trust.directory().to_owned(),
            },
            Some(cancelled),
        );
        if matches!(result, Err(SessionError::Request(RequestError::Closed))) {
            let mut stderr = Vec::new();
            if log.take(LOG_LIMIT).read_to_end(&mut stderr).is_ok() && !stderr.is_empty() {
                return Err(SessionError::Adapter(
                    String::from_utf8_lossy(&stderr).trim().to_owned(),
                ));
            }
        }
        result
    }
}

fn opened_project_path(
    path: &Path,
    root: &Path,
    opened_root: &Path,
) -> Result<PathBuf, SessionError> {
    let path = std::path::absolute(path).map_err(SessionError::Io)?;
    let path = if let Ok(relative) = path.strip_prefix(root) {
        let mut opened = opened_root.to_owned();
        opened.extend(relative.iter());
        opened
    } else {
        path
    };
    project_path(&path, root)?;
    Ok(path)
}

#[cfg(test)]
#[path = "python_tests.rs"]
mod tests;
