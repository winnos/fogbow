use std::{ffi::OsStr, path::PathBuf, sync::atomic::AtomicBool, time::Duration};

use serde::Deserialize;
use serde_json::Value;
use tempest_process::find_executable_in;

use crate::{
    Document, Tool, ToolError, Unavailable,
    discovery::{discover_in_project, project_file},
    process,
};

const PRETTIER_CONFIG: &str = include_str!("prettier_config.js");

#[derive(Debug, Deserialize)]
pub struct PrettierStyle {
    pub with_editorconfig: Value,
    pub without_editorconfig: Value,
    pub config_file: Option<PathBuf>,
}

/// Resolve the trusted project's Prettier options on a background thread.
pub fn prettier_style(
    document: &Document<'_>,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<PrettierStyle, ToolError> {
    let root = document
        .project_root
        .canonicalize()
        .map_err(|_| Unavailable::OutsideProject)?;
    let file = project_file(&root, document.path)?;
    let (mut tool, modules) = discover_in_project(
        Tool::Prettier,
        &root,
        &file,
        document.trusted,
        document.path_env,
    )?;
    tool.bin = find_executable_in(OsStr::new("node"), &tool.path_env, &tool.cwd)
        .ok_or(Unavailable::NodeMissing)?;
    let module = modules.join("prettier");
    let args = [
        OsStr::new("-e"),
        OsStr::new(PRETTIER_CONFIG),
        OsStr::new("--"),
        file.as_os_str(),
        module.as_os_str(),
    ];
    let output = process::run_cancellable(&tool, &args, &[], timeout, cancelled)?;
    if output.code != Some(0) {
        return Err(output.failure());
    }
    serde_json::from_slice(&output.stdout).map_err(|error| ToolError::Output(error.to_string()))
}

#[cfg(all(test, unix))]
mod tests;
