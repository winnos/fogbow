use std::{
    io,
    path::{Path, PathBuf},
};

/// List project files as sorted paths relative to the root, respecting .gitignore.
/// This blocking filesystem operation belongs on the caller's background executor.
/// Symlinks, .git and node_modules are excluded at every depth.
pub fn index_files(root: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
    let root = root.as_ref();
    if !std::fs::symlink_metadata(root)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "project root must be a directory, not a symlink",
        ));
    }
    let mut files = Vec::new();
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .parents(false)
        .ignore(false)
        .git_global(false)
        .git_exclude(false)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|entry| {
            entry.depth() == 0
                || (entry.file_name() != ".git" && entry.file_name() != "node_modules")
        })
        .build();
    for entry in walker {
        let entry = entry.map_err(io::Error::other)?;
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
    Ok(files)
}
