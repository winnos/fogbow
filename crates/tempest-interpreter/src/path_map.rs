use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub enum PathError {
    Invalid(PathBuf),
    Outside(PathBuf),
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(path) => write!(f, "invalid absolute path: {}", path.display()),
            Self::Outside(path) => write!(f, "path outside mapped root: {}", path.display()),
        }
    }
}

impl std::error::Error for PathError {}

/// A lexical mapping between two absolute project roots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathMap {
    local_root: PathBuf,
    remote_root: PathBuf,
}

impl PathMap {
    pub fn new(local_root: &Path, remote_root: &Path) -> Result<Self, PathError> {
        Ok(Self {
            local_root: normalize_root(local_root)?,
            remote_root: normalize_root(remote_root)?,
        })
    }

    pub fn local_root(&self) -> &Path {
        &self.local_root
    }

    pub fn remote_root(&self) -> &Path {
        &self.remote_root
    }

    pub fn to_remote(&self, local: &Path) -> Result<PathBuf, PathError> {
        let normalized = normalize(local)?;
        let suffix = normalized
            .strip_prefix(&self.local_root)
            .map_err(|_| PathError::Outside(local.to_owned()))?;
        Ok(self.remote_root.join(suffix).components().collect())
    }

    pub fn to_local(&self, remote: &Path) -> Option<PathBuf> {
        let normalized = normalize(remote).ok()?;
        let suffix = normalized.strip_prefix(&self.remote_root).ok()?;
        Some(self.local_root.join(suffix).components().collect())
    }
}

pub(crate) fn normalize_root(path: &Path) -> Result<PathBuf, PathError> {
    let root = normalize(path)?;
    if root == Path::new("/") {
        return Err(PathError::Invalid(path.to_owned()));
    }
    Ok(root)
}

pub(crate) fn normalize(path: &Path) -> Result<PathBuf, PathError> {
    if !path.is_absolute() || path.as_os_str().as_bytes().contains(&0) {
        return Err(PathError::Invalid(path.to_owned()));
    }

    let mut result = PathBuf::from("/");
    for component in path.components() {
        match component {
            Component::ParentDir => {
                result.pop();
            }
            Component::Normal(name) => result.push(name),
            _ => {}
        }
    }
    Ok(result)
}
