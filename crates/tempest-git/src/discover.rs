use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discovered {
    pub worktree: PathBuf,
    pub git_dir: PathBuf,
}

/// Find the nearest worktree marker without launching Git.
pub fn discover(path: &Path) -> Option<Discovered> {
    let path = path.canonicalize().ok()?;
    for worktree in path.ancestors() {
        let marker = worktree.join(".git");
        let git_dir = if marker.is_dir() {
            marker.canonicalize().ok()?
        } else if marker.is_file() {
            let bytes = fs::read(marker).ok()?;
            let line = bytes.split(|&byte| byte == b'\n').next()?;
            let target = line.strip_suffix(b"\r").unwrap_or(line);
            let target = target.strip_prefix(b"gitdir: ")?;
            if target.is_empty() {
                return None;
            }
            let target = crate::path_from_bytes(target.to_vec()).ok()?;
            worktree.join(target).canonicalize().ok()?
        } else {
            continue;
        };
        return git_dir.is_dir().then(|| Discovered {
            worktree: worktree.to_owned(),
            git_dir,
        });
    }
    None
}
