use std::{
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

/// Resolve a path, including a missing leaf, through its existing parents.
pub fn resolve_path(path: &Path) -> io::Result<PathBuf> {
    resolve_path_with_links(path, 40)
}

fn resolve_path_with_links(path: &Path, links_left: u8) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(path) => return Ok(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    // Canonicalize the existing prefix even for paths to unsaved files. A
    // dangling symlink still has a destination that must be checked for escape.
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => resolved.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match resolved.canonicalize() {
                    Ok(path) => resolved = path,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        match fs::read_link(&resolved) {
                            Ok(target) if links_left > 0 => {
                                resolved.pop();
                                resolved = resolve_path_with_links(
                                    &resolved.join(target),
                                    links_left - 1,
                                )?;
                            }
                            Ok(_) => return Err(io::Error::other("Too many symlinks in path")),
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                            Err(error) => return Err(error),
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(resolved)
}

/// Read a regular file up to the supplied byte limit.
pub fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let metadata = path.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a file",
        ));
    }
    let too_large = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("File exceeds {limit} bytes"),
        )
    };
    if metadata.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(bytes)
}
