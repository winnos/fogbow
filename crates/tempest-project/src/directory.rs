use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectoryEntry {
    pub name: OsString,
    pub path: PathBuf,
    pub is_dir: bool,
}

/// Read only the requested directory, without filtering or following symlinks.
/// This blocking filesystem operation belongs on the caller's background executor.
pub fn list_dir(path: impl AsRef<Path>) -> io::Result<Vec<DirectoryEntry>> {
    let mut entries = fs::read_dir(path)?
        .map(|entry| {
            let entry = entry?;
            Ok(DirectoryEntry {
                name: entry.file_name(),
                path: entry.path(),
                is_dir: entry.file_type()?.is_dir(),
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    Ok(entries)
}
