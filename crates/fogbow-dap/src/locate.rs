use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf, absolute};

pub const JS_DEBUG_ENV: &str = "FOGBOW_JS_DEBUG";
const LEGACY_JS_DEBUG_ENV: &str = "TEMPEST_JS_DEBUG";
const SERVER: &str = "src/dapDebugServer.js";

pub fn js_debug_env() -> Option<OsString> {
    js_debug_env_with(|name| std::env::var_os(name))
}

fn js_debug_env_with(lookup: impl Fn(&str) -> Option<OsString>) -> Option<OsString> {
    fogbow_project::legacy::env_or_legacy(lookup, JS_DEBUG_ENV, LEGACY_JS_DEBUG_ENV)
}

#[cfg(test)]
#[path = "legacy_debug_env_tests.rs"]
mod legacy_debug_env_tests;

#[derive(Clone, Debug, PartialEq)]
pub struct JsDebug {
    pub directory: PathBuf,
    pub server: PathBuf,
}

#[derive(Debug)]
pub enum LocateError {
    NotFound { checked: Vec<PathBuf> },
}

impl fmt::Display for LocateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::NotFound { checked } = self;
        let paths: Vec<_> = checked.iter().map(|path| path.to_string_lossy()).collect();
        write!(
            f,
            "vscode-js-debug was not found (checked: {}). Open Fogbow once to import data from the former app before installing js-debug. Extract js-debug-dap-v1.140.1.tar.gz from https://github.com/microsoft/vscode-js-debug/releases into the Fogbow app-support folder, or set {JS_DEBUG_ENV}.",
            paths.join(", ")
        )
    }
}

impl std::error::Error for LocateError {}

pub fn locate(
    explicit: Option<&Path>,
    env: Option<&OsStr>,
    app_support: &Path,
) -> Result<JsDebug, LocateError> {
    let fallback = app_support.join("js-debug");
    let env = env.filter(|value| !value.is_empty()).map(Path::new);
    let mut checked = Vec::new();
    for candidate in [explicit, env, Some(fallback.as_path())]
        .into_iter()
        .flatten()
    {
        let server = candidate.join(SERVER);
        if server.is_file()
            && let Ok(directory) = absolute(candidate)
        {
            return Ok(JsDebug {
                server: directory.join(SERVER),
                directory,
            });
        }
        checked.push(server);
    }
    Err(LocateError::NotFound { checked })
}
