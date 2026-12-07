use std::{
    fmt,
    path::{Component, Path, PathBuf},
};

use tempest_project::resolve_path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub(super) String);

impl Refusal {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refusal {}

/// Resolve an absolute file path under the canonical project root, including a
/// missing destination. The returned path is the one the host may access.
pub fn confine(root: &Path, path: &Path) -> Result<PathBuf, Refusal> {
    if !path.is_absolute() {
        return Err(Refusal::new("An absolute file path is required."));
    }
    confine_path(root, path, false)
}

/// Resolve a Claude read or search, which can name the project directory.
pub(crate) fn confine_project_read(root: &Path, path: &Path) -> Result<PathBuf, Refusal> {
    confine_path(root, path, true)
}

fn confine_path(root: &Path, path: &Path, allow_root: bool) -> Result<PathBuf, Refusal> {
    let outside = || Refusal::new("The file is outside this project or could not be resolved.");
    let root = root.canonicalize().map_err(|_| outside())?;
    let path = root.join(path);
    let mut normalized = PathBuf::new();
    let mut traversed_parent = false;
    for component in path.components() {
        match component {
            Component::ParentDir => {
                traversed_parent = true;
                normalized.pop();
            }
            Component::CurDir => {}
            _ => normalized.push(component.as_os_str()),
        }
    }
    let resolved = resolve_path(&normalized).map_err(|_| outside())?;
    // The original spelling may also be used by a CLI. Reject a parent
    // traversal whose meaning changes when a preceding symlink is resolved.
    if (!allow_root && resolved == root)
        || !resolved.starts_with(&root)
        || (traversed_parent && resolve_path(&path).map_err(|_| outside())? != resolved)
    {
        return Err(outside());
    }
    Ok(resolved)
}
