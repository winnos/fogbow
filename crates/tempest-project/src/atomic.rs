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
    stage(path, bytes)?.publish()?;
    sync_parent(path)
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
