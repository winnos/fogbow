use std::{ffi::OsStr, ops::Range, path::Path, sync::atomic::AtomicBool, time::Duration};

use crate::{
    Document, Formatted, Tool, ToolError, Unavailable,
    discovery::{discover_in_project, installed_major, project_file},
    process, trimmed_edit,
};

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
    if !document.trusted {
        return Err(Unavailable::Untrusted.into());
    }
    prettier_format_if_declared(document, range, timeout, cancelled)
}

/// Resolve the declaration once before applying the trust gate. Call off the UI thread.
pub fn prettier_format_if_declared(
    document: &Document<'_>,
    range: Option<Range<usize>>,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<Formatted, ToolError> {
    let root = document
        .project_root
        .canonicalize()
        .map_err(|_| Unavailable::OutsideProject)?;
    let path = project_file(&root, document.path)?;
    let (tool, modules) = discover_in_project(
        Tool::Prettier,
        &root,
        &path,
        document.trusted,
        document.path_env,
    )?;
    let mut args = vec![OsStr::new("--stdin-filepath"), path.as_os_str()];
    let ignore_paths = ancestor_ignores(
        &root,
        &path,
        &tool.cwd,
        installed_major(&modules, Tool::Prettier),
    );
    for ignore in &ignore_paths {
        args.extend([OsStr::new("--ignore-path"), ignore.as_os_str()]);
    }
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

fn ancestor_ignores(
    root: &Path,
    file: &Path,
    cwd: &Path,
    major: Option<u32>,
) -> Vec<std::path::PathBuf> {
    let directories = file
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root));
    if major == Some(2) {
        let root_ignore = root.join(".prettierignore");
        return root_ignore
            .is_file()
            .then_some(root_ignore)
            .or_else(|| {
                directories
                    .map(|dir| dir.join(".prettierignore"))
                    .find(|path| path.is_file())
            })
            .into_iter()
            .collect();
    }
    let mut paths: Vec<_> = directories
        .filter(|dir| *dir != cwd)
        .map(|dir| dir.join(".prettierignore"))
        .filter(|path| path.is_file())
        .collect();
    if !paths.is_empty() {
        // Passing --ignore-path replaces Prettier's defaults.
        paths.extend([cwd.join(".gitignore"), cwd.join(".prettierignore")]);
    }
    paths
}
