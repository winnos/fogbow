//! rust-analyzer discovery and session configuration.

use crate::{
    discovery::{Discovery, Found},
    lifecycle::Options,
};
use serde_json::{Value, json};
use std::{
    ffi::{OsStr, OsString},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempest_process::{Event, ExitStatus, Spec, find_executable_in, spawn};

const EXECUTABLE: &str = "rust-analyzer";
pub(crate) const MISSING: &str =
    "rust-analyzer is not installed. Run `rustup component add rust-analyzer`";
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
const REAP_TIMEOUT: Duration = Duration::from_millis(500);
const OUTPUT_LIMIT: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct Settings {
    pub path: Option<PathBuf>,
    pub args: Vec<OsString>,
    pub check_command: String,
    pub features: Vec<String>,
    pub linked_projects: Vec<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            path: None,
            args: Vec::new(),
            check_command: "check".into(),
            features: Vec::new(),
            linked_projects: Vec::new(),
        }
    }
}

pub fn discover(root: &Path, trusted: bool, path: &OsStr, settings: &Settings) -> Discovery {
    discover_cancellable(root, trusted, path, settings, &|| false)
}

/// Resolve the server with the login-shell PATH supplied by the caller.
pub fn discover_cancellable(
    root: &Path,
    trusted: bool,
    path: &OsStr,
    settings: &Settings,
    cancelled: &dyn Fn() -> bool,
) -> Discovery {
    let cargo_home = std::env::var_os("CARGO_HOME").filter(|home| !home.is_empty());
    let home = std::env::home_dir();
    discover_in(
        root,
        trusted,
        path,
        settings,
        cargo_home.as_deref().map(Path::new),
        home.as_deref(),
        cancelled,
    )
}

fn discover_in(
    root: &Path,
    trusted: bool,
    path: &OsStr,
    settings: &Settings,
    cargo_home: Option<&Path>,
    home: Option<&Path>,
    cancelled: &dyn Fn() -> bool,
) -> Discovery {
    if !trusted {
        return Discovery::NotFound("rust-analyzer requires a trusted folder".into());
    }
    if let Some(configured) = &settings.path
        && !configured.as_os_str().is_empty()
    {
        return executable(configured, root).map_or_else(
            || {
                Discovery::NotFound(format!(
                    "Configured rust-analyzer path is not an executable file: {}",
                    configured.display()
                ))
            },
            found,
        );
    }
    if let Some(command) = std::env::split_paths(path)
        .filter_map(|dir| executable(Path::new(EXECUTABLE), &root.join(dir)))
        .find(|command| !is_rustup_proxy(command))
    {
        return found(command);
    }
    let rustup = find_executable_in(OsStr::new("rustup"), path, root).or_else(|| {
        cargo_home
            .map(|dir| dir.join("bin/rustup"))
            .into_iter()
            .chain(home.map(|dir| dir.join(".cargo/bin/rustup")))
            .find_map(|program| executable(&program, root))
    });
    if let Some(rustup) = rustup
        && let Some((status, stdout, stderr)) = rustup_which(root, path, rustup, cancelled)
    {
        if status == ExitStatus::Code(0) {
            let command = Path::new(OsStr::from_bytes(
                stdout.strip_suffix(b"\n").unwrap_or(&stdout),
            ));
            if command.is_absolute() && executable(command, root).is_some() {
                return found(command.to_owned());
            }
        } else if let Some(toolchain) = missing_toolchain(&stderr) {
            return Discovery::NotFound(format!(
                "rust-analyzer is not installed for {toolchain}. Run `rustup component add rust-analyzer --toolchain {toolchain}`"
            ));
        }
    }
    Discovery::NotFound(MISSING.into())
}

fn executable(path: &Path, directory: &Path) -> Option<PathBuf> {
    find_executable_in(path.as_os_str(), OsStr::new(""), directory)
}

fn found(command: PathBuf) -> Discovery {
    Discovery::Found(Found {
        command,
        tsserver_path: None,
        forced_tsserver_path: None,
    })
}

fn is_rustup_proxy(command: &Path) -> bool {
    if let Ok(target) = command.canonicalize()
        && matches!(
            target.file_name().and_then(OsStr::to_str),
            Some("rustup" | "rustup-init")
        )
    {
        return true;
    }
    let sibling = command.with_file_name("rustup");
    match (command.metadata(), sibling.metadata()) {
        (Ok(command), Ok(sibling)) => {
            command.dev() == sibling.dev() && command.ino() == sibling.ino()
        }
        _ => false,
    }
}

fn missing_toolchain(stderr: &[u8]) -> Option<&str> {
    std::str::from_utf8(stderr).ok()?.lines().find_map(|line| {
        let name = line
            .strip_prefix("error: unknown binary 'rust-analyzer' in toolchain '")?
            .strip_suffix('\'')?;
        (!name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)))
        .then_some(name)
    })
}

fn rustup_which(
    root: &Path,
    path: &OsStr,
    program: PathBuf,
    cancelled: &dyn Fn() -> bool,
) -> Option<(ExitStatus, Vec<u8>, Vec<u8>)> {
    if cancelled() {
        return None;
    }
    let running = spawn(&Spec {
        program,
        args: ["which", EXECUTABLE].map(OsString::from).into(),
        cwd: root.to_owned(),
        env: vec![
            ("PATH".into(), path.to_owned()),
            ("RUSTUP_AUTO_INSTALL".into(), "0".into()),
        ],
        env_remove: Vec::new(),
    })
    .ok()?;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    while !cancelled()
        && let Some(remaining) = deadline.checked_duration_since(Instant::now())
    {
        let (buffer, bytes) = match running
            .events()
            .recv_timeout(remaining.min(Duration::from_millis(20)))
        {
            Ok(Event::Stdout(bytes)) => (&mut stdout, bytes),
            Ok(Event::Stderr(bytes)) => (&mut stderr, bytes),
            Ok(Event::Exited(status)) => return Some((status, stdout, stderr)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if buffer.len() + bytes.len() > OUTPUT_LIMIT {
            break;
        }
        buffer.extend(bytes);
    }
    running.killer().kill_now_and_wait(REAP_TIMEOUT);
    None
}

/// The nearest manifest that needs an explicit link for this document.
pub fn linked_manifest(root: &Path, file: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let file = file.canonicalize().ok()?;
    let mut ancestors = file
        .parent()?
        .ancestors()
        .take_while(|dir| dir.starts_with(&root));
    let manifest = ancestors.find_map(|dir| {
        let path = dir.join("Cargo.toml");
        path.is_file().then_some(path)
    })?;
    let deep = |path: &Path| {
        path.strip_prefix(&root)
            .is_ok_and(|relative| relative.components().nth(2).is_some())
    };
    if !deep(&manifest) {
        return None;
    }
    if declares_workspace(&manifest) {
        return Some(manifest);
    }
    let workspace = ancestors
        .map(|dir| dir.join("Cargo.toml"))
        .find(|path| declares_workspace(path));
    match workspace {
        Some(workspace) => deep(&workspace).then_some(workspace),
        None => Some(manifest),
    }
}

/// Manifests that rust-analyzer discovers before explicit links are supplied.
pub fn discovered_manifests(root: &Path) -> Vec<PathBuf> {
    let mut manifests = Vec::new();
    let manifest = root.join("Cargo.toml");
    if manifest.is_file() {
        let workspace = declares_workspace(&manifest);
        manifests.push(manifest);
        if workspace {
            return manifests;
        }
    }
    manifests.extend(
        std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("Cargo.toml"))
            .filter(|path| path.is_file()),
    );
    manifests
}

fn declares_workspace(manifest: &Path) -> bool {
    std::fs::read_to_string(manifest)
        .ok()
        .and_then(|source| source.parse::<toml::Table>().ok())
        .is_some_and(|table| table.get("workspace").is_some_and(toml::Value::is_table))
}

pub fn configuration(settings: &Settings, diagnostics: bool) -> Value {
    let features = if settings.features == ["all"] {
        json!("all")
    } else {
        json!(settings.features)
    };
    let mut configuration = json!({
        "checkOnSave": diagnostics,
        "check": {"command": settings.check_command},
        "cargo": {"features": features},
        "diagnostics": {"enable": diagnostics},
    });
    let paths = settings
        .linked_projects
        .iter()
        .filter_map(|path| path.to_str())
        .collect::<Vec<_>>();
    if !paths.is_empty() {
        configuration["linkedProjects"] = json!(paths);
    }
    configuration
}

pub fn settings(settings: &Settings, diagnostics: bool) -> Value {
    json!({"rust-analyzer": configuration(settings, diagnostics)})
}

pub fn options(root: PathBuf, root_uri: String, settings: &Settings, diagnostics: bool) -> Options {
    let mut options = Options::new(root, root_uri);
    options.stdio_flag = false;
    options.separate_child_groups = true;
    options.launch_args.clone_from(&settings.args);
    options
        .launch_env
        .push(("RUSTUP_AUTO_INSTALL".into(), "0".into()));
    options.initialization_options = Some(configuration(settings, diagnostics));
    options.settings = Some(self::settings(settings, diagnostics));
    options.client_capabilities = Some(json!({
        "workspace": {"configuration": true},
        "textDocument": {
            "completion": {"completionItem": {"resolveSupport": {
                "properties": ["documentation", "detail", "additionalTextEdits"]
            }}},
            "codeAction": {"resolveSupport": {"properties": ["edit", "command"]}}
        },
        "experimental": {"commands": {"commands": [
            crate::code_action::RUST_RENAME, crate::code_action::RUST_PARAMETER_HINTS
        ]}}
    }));
    options
}

#[cfg(test)]
mod tests;
