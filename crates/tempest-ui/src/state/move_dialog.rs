//! Destination validation for moving a project item into an existing directory.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transfer {
    Rename,
    Move,
    Copy,
}

impl Transfer {
    pub(crate) fn verb(self) -> &'static str {
        match self {
            Self::Rename => "Rename",
            Self::Move => "Move",
            Self::Copy => "Copy",
        }
    }
}

pub(crate) fn destination(root: &Path, source: &Path, value: &str) -> io::Result<PathBuf> {
    transfer_destination(root, source, value, None)
}

pub(crate) fn transfer_destination(
    root: &Path,
    source: &Path,
    value: &str,
    copy_name: Option<&str>,
) -> io::Result<PathBuf> {
    let value = value.trim();
    if value.is_empty() || value.contains(['\0', '\r', '\n']) {
        return Err(io::Error::other("Enter a destination folder"));
    }
    let folder = root.join(value).canonicalize()?;
    if !folder.is_dir() || !folder.starts_with(root) {
        return Err(io::Error::other("Choose a folder inside the project"));
    }
    let name = source
        .file_name()
        .ok_or_else(|| io::Error::other("Choose a project item"))?;
    let parent = source
        .parent()
        .ok_or_else(|| io::Error::other("The item has no parent"))?
        .canonicalize()?;
    let source = parent.join(name);
    if !source.starts_with(root) {
        return Err(io::Error::other("Choose a source inside the project"));
    }
    if folder.starts_with(&source) {
        return Err(io::Error::other(if copy_name.is_some() {
            "Cannot copy this item into itself"
        } else {
            "Cannot move this item into itself"
        }));
    }
    if copy_name.is_none() && folder == parent {
        return Err(io::Error::other("The item is already in this folder"));
    }
    if let Some(copy_name) = copy_name {
        use super::file_ops::{case_insensitive, validate_name};
        let entries = tempest_project::list_dir(&folder).map_err(io::Error::other)?;
        let name = validate_name(copy_name, None, &entries, case_insensitive(&folder))
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::other("Enter a name"))?;
        return vacant_target(folder.join(name));
    }
    vacant_target(folder.join(name))
}

fn vacant_target(target: PathBuf) -> io::Result<PathBuf> {
    match fs::symlink_metadata(&target) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(target),
        Err(error) => Err(error),
        Ok(_) => Err(io::Error::other(super::file_ops::NAME_COLLISION)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_stays_in_the_project_and_outside_the_source() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let source = root.join("source");
        fs::create_dir_all(source.join("child")).unwrap();
        fs::create_dir(root.join("destination")).unwrap();
        assert_eq!(
            destination(&root, &source, "destination").unwrap(),
            root.join("destination/source")
        );
        assert!(destination(&root, &source, "source/child").is_err());
        assert!(destination(&root, &source, outside.path().to_str().unwrap()).is_err());
        assert!(destination(&root, &source, ".").is_err());
    }
}
