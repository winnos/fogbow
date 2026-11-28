use std::{
    env,
    ffi::{OsStr, OsString},
    fmt, fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tool {
    Prettier,
    Eslint,
}

impl Tool {
    fn name(self) -> &'static str {
        match self {
            Self::Prettier => "prettier",
            Self::Eslint => "eslint",
        }
    }
}

#[derive(Debug)]
pub struct ResolvedTool {
    pub bin: PathBuf,
    pub cwd: PathBuf,
    pub path_env: OsString,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Unavailable {
    Untrusted,
    NodeMissing,
    ToolMissing(Tool),
    OutsideProject,
    NotDeclared,
}

impl fmt::Display for Unavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Folder is not trusted"),
            Self::NodeMissing => f.write_str("Node.js is not on PATH"),
            Self::ToolMissing(tool) => write!(f, "Project-local {} was not found", tool.name()),
            Self::OutsideProject => f.write_str("Document is outside the project"),
            Self::NotDeclared => f.write_str("No owning package declares the tool"),
        }
    }
}

/// Resolve a declared tool and its package directory without running project code.
pub fn discover(
    tool: Tool,
    project_root: &Path,
    file: &Path,
    trusted: bool,
    path_env: Option<&OsStr>,
) -> Result<ResolvedTool, Unavailable> {
    if !trusted {
        return Err(Unavailable::Untrusted);
    }
    let root = project_root
        .canonicalize()
        .map_err(|_| Unavailable::OutsideProject)?;
    let file = project_file(&root, file)?;
    discover_in_project(tool, &root, &file, trusted, path_env)
}

/// The routing caller needs to distinguish a missing declaration from lack of trust.
pub(crate) fn discover_in_project(
    tool: Tool,
    root: &Path,
    file: &Path,
    trusted: bool,
    path_env: Option<&OsStr>,
) -> Result<ResolvedTool, Unavailable> {
    let ancestors = || {
        file.ancestors()
            .skip(1)
            .take_while(|path| path.starts_with(root))
    };
    let cwd = ancestors()
        .find(|path| path.join("package.json").is_file())
        .unwrap_or(root);
    if !ancestors().any(|path| declares_tool(path, tool)) {
        return Err(Unavailable::NotDeclared);
    }
    if !trusted {
        return Err(Unavailable::Untrusted);
    }
    let path_env = path_env
        .map(OsStr::to_owned)
        .or_else(|| env::var_os("PATH"))
        .unwrap_or_default();
    if !env::split_paths(&path_env).any(|dir| executable(&cwd.join(dir).join("node")).is_some()) {
        return Err(Unavailable::NodeMissing);
    }
    let bin = cwd
        .ancestors()
        .take_while(|path| path.starts_with(root))
        .find_map(|path| executable(&path.join("node_modules/.bin").join(tool.name())))
        .ok_or(Unavailable::ToolMissing(tool))?;
    Ok(ResolvedTool {
        bin,
        cwd: cwd.to_owned(),
        path_env,
    })
}

/// Resolve existing ancestors so a new document can still have an absolute path.
pub(crate) fn project_file(root: &Path, file: &Path) -> Result<PathBuf, Unavailable> {
    let absolute = root.join(file);
    for ancestor in absolute.ancestors() {
        let Ok(directory) = ancestor.canonicalize() else {
            continue;
        };
        let suffix = absolute
            .strip_prefix(ancestor)
            .expect("ancestor is a prefix");
        if directory.starts_with(root) && !suffix.components().any(|c| c == Component::ParentDir) {
            if suffix.as_os_str().is_empty() {
                return Ok(directory);
            }
            return Ok(directory.join(suffix));
        }
        break;
    }
    Err(Unavailable::OutsideProject)
}

fn declares_tool(directory: &Path, tool: Tool) -> bool {
    use std::io::Read;

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let Ok(mut file) = options.open(directory.join("package.json")) else {
        return false;
    };
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return false;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .ok()
        .and_then(|_| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|manifest| {
            ["dependencies", "devDependencies"].into_iter().any(|key| {
                manifest[key]
                    .get(tool.name())
                    .is_some_and(|version| version.is_string())
            })
        })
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

/// Check for a Prettier dependency inside the project without resolving or running it.
pub fn prettier_declared(project_root: &Path, file: &Path) -> bool {
    let Ok(root) = project_root.canonicalize() else {
        return false;
    };
    let Ok(file) = project_file(&root, file) else {
        return false;
    };
    file.ancestors()
        .skip(1)
        .take_while(|path| path.starts_with(&root))
        .any(|path| declares_tool(path, Tool::Prettier))
}
