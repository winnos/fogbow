use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub struct StagedWrite {
    file: tempfile::NamedTempFile,
    path: PathBuf,
}

impl StagedWrite {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Publish bytes that were already written and synced by the caller.
    pub fn publish(self) -> io::Result<()> {
        self.file.persist(self.path).map_err(|error| error.error)?;
        Ok(())
    }
}

/// Stage beside the destination so publication is a single filesystem rename.
/// Publish at `path`, replacing a destination symlink with a private file.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_checked(path, bytes, || Ok(()))
}

/// Revalidate the destination after staging and before publishing the replacement.
pub fn write_checked(
    path: &Path,
    bytes: &[u8],
    check: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    match write_checked_outcome(path, bytes, check)? {
        WriteOutcome::Synced => Ok(()),
        WriteOutcome::DirectorySyncFailed(error) => Err(error),
    }
}

#[derive(Debug)]
pub enum WriteOutcome {
    Synced,
    DirectorySyncFailed(io::Error),
}

/// Report errors after publication separately from failures to publish.
pub fn write_checked_outcome(
    path: &Path,
    bytes: &[u8],
    check: impl FnOnce() -> io::Result<()>,
) -> io::Result<WriteOutcome> {
    let staged = stage(path, bytes)?;
    check()?;
    staged.publish()?;
    Ok(match sync_parent(path) {
        Ok(()) => WriteOutcome::Synced,
        Err(error) => WriteOutcome::DirectorySyncFailed(error),
    })
}

pub(crate) fn stage(path: &Path, bytes: &[u8]) -> io::Result<StagedWrite> {
    let permissions = if fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink()) {
        None
    } else {
        match fs::OpenOptions::new().write(true).open(path) {
            Ok(file) => Some(file.metadata()?.permissions()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        }
    };
    let mut staged = tempfile::NamedTempFile::new_in(parent(path)?)?;
    staged.write_all(bytes)?;
    if let Some(permissions) = permissions {
        staged.as_file().set_permissions(permissions)?;
    }
    staged.as_file().sync_all()?;
    Ok(StagedWrite {
        file: staged,
        path: path.to_owned(),
    })
}

pub(crate) fn sync_parent(path: &Path) -> io::Result<()> {
    fs::File::open(parent(path)?)?.sync_all()
}

fn parent(path: &Path) -> io::Result<&Path> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing parent directory"))?;
    Ok(if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_publish_check_preserves_the_newer_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file.txt");
        fs::write(&path, "base").unwrap();

        let result = write_checked(&path, b"proposal", || {
            assert_eq!(fs::read_dir(root.path())?.count(), 2);
            fs::write(&path, "newer")?;
            Err(io::Error::other("The base changed"))
        });

        assert_eq!(result.unwrap_err().to_string(), "The base changed");
        assert_eq!(fs::read_to_string(&path).unwrap(), "newer");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}
