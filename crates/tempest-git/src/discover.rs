use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discovered {
    pub worktree: PathBuf,
    pub git_dir: PathBuf,
}

/// Find the nearest worktree marker without launching Git.
pub fn discover(path: &Path) -> Option<Discovered> {
    let mut canonical = None;
    for ancestor in path.ancestors() {
        let ancestor = if ancestor.as_os_str().is_empty() {
            Path::new(".")
        } else {
            ancestor
        };
        match ancestor.canonicalize() {
            Ok(path) => {
                canonical = Some(path);
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        }
    }
    let path = canonical?;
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
