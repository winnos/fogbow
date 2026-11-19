//! Read-only server discovery; the caller supplies trust and PATH explicitly.
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub command: PathBuf,
    pub forced_tsserver_path: Option<PathBuf>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discovery {
    Found(Found),
    NotFound(String),
}

pub fn discover(project: &Path, trusted: bool, path: &OsStr) -> Discovery {
    let Ok(root) = project.canonicalize() else {
        return Discovery::NotFound("Project folder is unavailable".into());
    };
    let safe_path = if trusted {
        path.to_owned()
    } else {
        external_path(&root, path)
    };
    let directories: Vec<_> = std::env::split_paths(&safe_path)
        .filter(|path| trusted || path.is_absolute())
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                root.join(path)
            }
        })
        .collect();
    if (trusted
        && !directories
            .iter()
            .any(|dir| executable(&dir.join("node")).is_some()))
        || (!trusted && external_node(&root, &safe_path).is_none())
    {
        return Discovery::NotFound("Node.js is not on PATH".into());
    }
    if trusted
        && let Some(command) =
            executable(&root.join("node_modules/.bin/typescript-language-server"))
    {
        return Discovery::Found(Found {
            command,
            forced_tsserver_path: None,
        });
    }
    let mut reason = "TypeScript language server is not installed";
    for directory in directories {
        let Some(command) = executable(&directory.join("typescript-language-server")) else {
            continue;
        };
        if trusted {
            return Discovery::Found(Found {
                command,
                forced_tsserver_path: None,
            });
        }
        if command.starts_with(&root) {
            reason = "The PATH language server is inside the untrusted folder";
            continue;
        }
        if let Some(tsserver) = adjacent_typescript(&command, &root) {
            return Discovery::Found(Found {
                command,
                forced_tsserver_path: Some(tsserver),
            });
        }
        reason = "The PATH language server has no usable TypeScript of its own";
    }
    Discovery::NotFound(reason.into())
}

pub(crate) fn external_path(root: &Path, path: &OsStr) -> std::ffi::OsString {
    std::env::join_paths(
        std::env::split_paths(path)
            .filter(|p| p.is_absolute())
            .filter_map(|p| p.canonicalize().ok())
            .filter(|p| p.is_dir() && !p.starts_with(root)),
    )
    .unwrap_or_default()
}

pub(crate) fn external_node(root: &Path, path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .filter_map(|dir| executable(&dir.join("node")))
        .find(|node| !node.starts_with(root))
}

fn executable(path: &Path) -> Option<PathBuf> {
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    path.canonicalize().ok()
}
fn adjacent_typescript(command: &Path, root: &Path) -> Option<PathBuf> {
    // Package metadata locates the package even with a nested CLI or an npm alias.
    let package = command
        .ancestors()
        .skip(1)
        .find(|directory| {
            std::fs::read(directory.join("package.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .is_some_and(|json| json["name"] == "typescript-language-server")
        })
        .or_else(|| command.parent())?;
    let candidates = [
        package.join("node_modules/typescript/lib/tsserver.js"),
        package.parent()?.join("typescript/lib/tsserver.js"),
    ];
    candidates
        .into_iter()
        .filter_map(|path| path.canonicalize().ok())
        .find(|path| path.is_file() && !path.starts_with(root))
}

#[cfg(test)]
mod tests;
