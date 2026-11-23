use std::{ffi::OsStr, time::Duration};

use crate::{Document, Formatted, Tool, ToolError, process, trimmed_edit};

/// Format on the calling thread. Run on a background executor.
pub fn prettier_format(document: &Document<'_>, timeout: Duration) -> Result<Formatted, ToolError> {
    let (tool, path) = document.resolve(Tool::Prettier)?;
    let output = process::run(
        &tool,
        &[OsStr::new("--stdin-filepath"), path.as_os_str()],
        document.text.as_bytes(),
        timeout,
    )?;
    if output.code != Some(0) {
        return Err(output.failure());
    }
    let formatted =
        String::from_utf8(output.stdout).map_err(|error| ToolError::Output(error.to_string()))?;
    Ok(trimmed_edit(document.text, &formatted))
}
