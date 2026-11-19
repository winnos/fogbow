use std::{
    fs,
    io::{self, Write},
    path::Path,
};

/// Stage beside the destination so publication is a single filesystem rename.
/// Resolve symlinks before replacing, preserving the link and updating its target.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let destination = match path.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => path.to_owned(),
        Err(error) => return Err(error),
    };
    let permissions = match fs::OpenOptions::new().write(true).open(&destination) {
        Ok(file) => Some(file.metadata()?.permissions()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("Missing parent directory"))?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(bytes)?;
    if let Some(permissions) = permissions {
        staged.as_file().set_permissions(permissions)?;
    }
    staged.as_file().sync_all()?;
    staged.persist(&destination).map_err(|error| error.error)?;
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}
