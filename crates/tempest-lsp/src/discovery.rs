//! Read-only server discovery; the caller supplies trust and PATH explicitly.
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub command: PathBuf,
    pub tsserver_path: Option<PathBuf>,
    pub forced_tsserver_path: Option<PathBuf>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discovery {
    Found(Found),
    NotFound(String),
}

pub fn discover(project: &Path, trusted: bool, path: &OsStr, tsdk: Option<&Path>) -> Discovery {
    discover_with_tsdk_warning(project, trusted, path, tsdk).0
}

/// Returns discovery and any warning about a skipped TypeScript setting.
pub fn discover_with_tsdk_warning(
    project: &Path,
    trusted: bool,
    path: &OsStr,
    tsdk: Option<&Path>,
) -> (Discovery, Option<String>) {
    let Ok(root) = project.canonicalize() else {
        return (
            Discovery::NotFound("Project folder is unavailable".into()),
            None,
        );
    };
    let mut warning = None;
    let tsserver_path = match tsdk
        .filter(|path| !path.as_os_str().is_empty())
        .map(|tsdk| resolve_tsdk(project, &root, trusted, tsdk, &mut warning))
        .transpose()
    {
        Ok(path) => path.flatten(),
        Err(reason) => return (Discovery::NotFound(reason), None),
    };
    (
        discover_launcher(&root, trusted, path, tsserver_path),
        warning,
    )
}

fn discover_launcher(
    root: &Path,
    trusted: bool,
    path: &OsStr,
    mut tsserver_path: Option<PathBuf>,
) -> Discovery {
    let safe_path = if trusted {
        path.to_owned()
    } else {
        external_path(root, path)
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
        || (!trusted && external_node(root, &safe_path).is_none())
    {
        return Discovery::NotFound("Node.js is not on PATH".into());
    }
    if trusted
        && let Some(command) =
            executable(&root.join("node_modules/.bin/typescript-language-server"))
    {
        return Discovery::Found(Found {
            command,
            tsserver_path,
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
                tsserver_path,
                forced_tsserver_path: None,
            });
        }
        if command.starts_with(root) {
            reason = "The PATH language server is inside the untrusted folder";
            continue;
        }
        if let Some(tsserver) = tsserver_path
            .take()
            .or_else(|| adjacent_typescript(&command, Some(root)))
        {
            return Discovery::Found(Found {
                command,
                tsserver_path: None,
                forced_tsserver_path: Some(tsserver),
            });
        }
        reason = "The PATH language server has no usable TypeScript of its own";
    }
    Discovery::NotFound(reason.into())
}

/// Find the TypeScript installed with the launcher used for this folder.
pub fn launcher_tsserver_path(project: &Path, trusted: bool, path: &OsStr) -> Option<PathBuf> {
    let Discovery::Found(found) = discover(project, trusted, path, None) else {
        return None;
    };
    found
        .forced_tsserver_path
        .or_else(|| adjacent_typescript(&found.command, None))
}

fn resolve_tsdk(
    project: &Path,
    root: &Path,
    trusted: bool,
    tsdk: &Path,
    warning: &mut Option<String>,
) -> Result<Option<PathBuf>, String> {
    const TRUST_REQUIRED: &str = "Project-local TypeScript requires a trusted folder";
    let relative = tsdk.is_relative();
    if !trusted
        && (relative
            || tsdk.starts_with(root)
            || tsdk.starts_with(project)
            || tsdk.canonicalize().is_ok_and(|dir| dir.starts_with(root)))
    {
        *warning = Some(TRUST_REQUIRED.into());
        return Ok(None);
    }
    let path = root.join(tsdk).join("tsserver.js");
    let Some(canonical) = path.canonicalize().ok().filter(|path| path.is_file()) else {
        let reason = format!("typescript.tsdk has no tsserver.js: {}", path.display());
        if relative {
            *warning = Some(format!("{reason} · Using Automatic"));
            return Ok(None);
        }
        return Err(reason);
    };
    if !trusted && canonical.starts_with(root) {
        *warning = Some(TRUST_REQUIRED.into());
        return Ok(None);
    }
    if relative && !canonical.starts_with(root) {
        return Err(format!(
            "typescript.tsdk resolves outside the project folder: {}",
            path.display()
        ));
    }
    Ok(Some(canonical))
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
fn adjacent_typescript(command: &Path, excluded_root: Option<&Path>) -> Option<PathBuf> {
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
        .find(|path| path.is_file() && excluded_root.is_none_or(|root| !path.starts_with(root)))
}

#[cfg(test)]
mod tests;
