use std::{
    fs,
    io::{self, Write},
    path::Path,
};

/// Stage beside the destination so publication is a single filesystem rename.
/// Publish at `path`, replacing a destination symlink with a private file.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let permissions = if fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink()) {
        None
    } else {
        match fs::OpenOptions::new().write(true).open(path) {
            Ok(file) => Some(file.metadata()?.permissions()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        }
    };
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing parent directory"))?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(bytes)?;
    if let Some(permissions) = permissions {
        staged.as_file().set_permissions(permissions)?;
    }
    staged.as_file().sync_all()?;
    staged.persist(path).map_err(|error| error.error)?;
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}
