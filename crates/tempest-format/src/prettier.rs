use std::{ffi::OsStr, ops::Range, sync::atomic::AtomicBool, time::Duration};

use crate::{Document, Formatted, Tool, ToolError, process, trimmed_edit};

/// Format on the calling thread. Run on a background executor.
pub fn prettier_format(document: &Document<'_>, timeout: Duration) -> Result<Formatted, ToolError> {
    prettier_format_cancellable(document, None, timeout, &AtomicBool::new(false))
}

/// Format the whole document or a UTF-8 byte range in the exact stdin text.
/// Prettier receives UTF-16 range offsets and returns the whole document.
pub fn prettier_format_cancellable(
    document: &Document<'_>,
    range: Option<Range<usize>>,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<Formatted, ToolError> {
    let (tool, path) = document.resolve(Tool::Prettier)?;
    let mut args = vec![OsStr::new("--stdin-filepath"), path.as_os_str()];
    let (start, end);
    if let Some(range) = range {
        let selected = document
            .text
            .get(range.clone())
            .ok_or_else(|| ToolError::Unsupported("Invalid Prettier range".into()))?;
        let start_units = document.text[..range.start].encode_utf16().count();
        start = start_units.to_string();
        end = (start_units + selected.encode_utf16().count()).to_string();
        args.extend([
            OsStr::new("--range-start"),
            OsStr::new(&start),
            OsStr::new("--range-end"),
            OsStr::new(&end),
        ]);
    }
    let output =
        process::run_cancellable(&tool, &args, document.text.as_bytes(), timeout, cancelled)?;
    if output.code != Some(0) {
        if output.code.is_none() && output.stderr.iter().all(u8::is_ascii_whitespace) {
            return Err(ToolError::Failed {
                code: None,
                message: "Prettier exited without output.".into(),
            });
        }
        return Err(output.failure());
    }
    let formatted =
        String::from_utf8(output.stdout).map_err(|error| ToolError::Output(error.to_string()))?;
    Ok(trimmed_edit(document.text, &formatted))
}
