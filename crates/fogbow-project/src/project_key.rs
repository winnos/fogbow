use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

#[derive(Debug)]
pub enum ProjectKeyError {
    Io { path: PathBuf, source: io::Error },
    InvalidGitMarker(PathBuf),
}

impl fmt::Display for ProjectKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::InvalidGitMarker(path) => write!(f, "{}: invalid Git marker", path.display()),
        }
    }
}

impl std::error::Error for ProjectKeyError {}

/// Hash the encoded bytes of a canonical path with SHA-256.
pub fn path_key(canonical: &Path) -> String {
    format!(
        "{:x}",
        Sha256::digest(canonical.as_os_str().as_encoded_bytes())
    )
}

/// Key a project by its nearest Git ancestor's canonical common directory for ordinary
/// checkouts and linked worktrees, or by the project's canonical root if there is no Git ancestor.
pub fn project_key(canonical_root: &Path) -> Result<String, ProjectKeyError> {
    let common = git_common_dir(canonical_root)?;
    Ok(path_key(common.as_deref().unwrap_or(canonical_root)))
}

fn canonical(path: &Path) -> Result<PathBuf, ProjectKeyError> {
    path.canonicalize().map_err(|source| ProjectKeyError::Io {
        path: path.to_owned(),
        source,
    })
}

fn optional_read(path: &Path) -> Result<Option<Vec<u8>>, ProjectKeyError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ProjectKeyError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

fn git_common_dir(root: &Path) -> Result<Option<PathBuf>, ProjectKeyError> {
    for directory in root.ancestors() {
        let marker = directory.join(".git");
        match fs::metadata(&marker) {
            Ok(metadata) if metadata.is_dir() => return canonical(&marker).map(Some),
            Ok(metadata) if metadata.is_file() => {
                let text = fs::read_to_string(&marker).map_err(|source| ProjectKeyError::Io {
                    path: marker.clone(),
                    source,
                })?;
                let git_dir = text
                    .trim_end()
                    .strip_prefix("gitdir: ")
                    .filter(|path| !path.is_empty())
                    .ok_or_else(|| ProjectKeyError::InvalidGitMarker(marker.clone()))?;
                let git_dir = canonical(&directory.join(git_dir))?;
                let common = git_dir.join("commondir");
                if let Some(bytes) = optional_read(&common)? {
                    let relative = std::str::from_utf8(&bytes)
                        .ok()
                        .map(str::trim_end)
                        .filter(|path| !path.is_empty())
                        .ok_or(ProjectKeyError::InvalidGitMarker(common))?;
                    return canonical(&git_dir.join(relative)).map(Some);
                }
                return Ok(Some(git_dir));
            }
            Ok(_) => return Err(ProjectKeyError::InvalidGitMarker(marker)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(ProjectKeyError::Io {
                    path: marker,
                    source,
                });
            }
        }
    }
    Ok(None)
}
