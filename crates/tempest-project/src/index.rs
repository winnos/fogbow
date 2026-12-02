use std::{
    io,
    path::{Path, PathBuf},
};

/// List project files as sorted paths relative to the root, respecting .gitignore.
/// This blocking filesystem operation belongs on the caller's background executor.
/// Symlinks, .git and node_modules are excluded at every depth.
pub fn index_files(root: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
    index_files_with_skipped(root).map(|(files, _)| files)
}

/// Returns the listing and number of entries that could not be read.
pub fn index_files_with_skipped(root: impl AsRef<Path>) -> io::Result<(Vec<PathBuf>, usize)> {
    let root = root.as_ref();
    if !std::fs::symlink_metadata(root)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "project root must be a directory, not a symlink",
        ));
    }
    // Validate opening the root separately: only descendant failures are recoverable.
    std::fs::read_dir(root)?;
    let mut files = Vec::new();
    let mut skipped = 0;
    for entry in crate::walk::builder(root, false).build() {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        if entry.file_type().is_some_and(|kind| kind.is_file()) {
            files.push(
                entry
                    .path()
                    .strip_prefix(root)
                    .map_err(io::Error::other)?
                    .to_path_buf(),
            );
        }
    }
    files.sort();
    Ok((files, skipped))
}

/// Visit regular project files with the project tree's ignore rules.
/// Extra directories are pruned before descent.
pub fn visit_project_files(
    root: &Path,
    excluded_directories: &'static [&'static str],
    cancelled: impl Fn() -> bool,
    mut visit: impl FnMut(&Path),
) -> io::Result<()> {
    if !std::fs::symlink_metadata(root)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a project directory",
        ));
    }
    std::fs::read_dir(root)?;
    let mut walker = crate::walk::builder(root, false);
    walker.filter_entry(move |entry| {
        entry.depth() == 0
            || (entry.file_name() != ".git"
                && entry.file_name() != "node_modules"
                && (!entry.file_type().is_some_and(|kind| kind.is_dir())
                    || !excluded_directories
                        .iter()
                        .any(|name| entry.file_name() == *name)))
    });
    for entry in walker.build() {
        if cancelled() {
            break;
        }
        if let Ok(entry) = entry
            && entry.file_type().is_some_and(|kind| kind.is_file())
        {
            visit(entry.path().strip_prefix(root).map_err(io::Error::other)?);
        }
    }
    Ok(())
}
