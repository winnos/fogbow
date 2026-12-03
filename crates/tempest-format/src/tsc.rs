use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsStr,
    fmt,
    path::{Component, Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

use tempest_process::{Limits, ProcessError, Spec, Termination, collect_cancellable};

const READ_ONLY_TSC: &str = include_str!("tsc-read-only.js");
type AliasPaths = BTreeMap<String, Vec<PathBuf>>;

pub enum ProjectPaths<'a> {
    Root(&'a AliasPaths),
    ByConfig(&'a BTreeMap<PathBuf, AliasPaths>),
}

impl<'a> From<&'a AliasPaths> for ProjectPaths<'a> {
    fn from(paths: &'a AliasPaths) -> Self {
        Self::Root(paths)
    }
}

impl<'a> From<&'a BTreeMap<PathBuf, AliasPaths>> for ProjectPaths<'a> {
    fn from(paths: &'a BTreeMap<PathBuf, AliasPaths>) -> Self {
        Self::ByConfig(paths)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TscDiagnostic {
    pub location: Option<TscLocation>,
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TscLocation {
    pub path: PathBuf,
    /// The compiler reports one-based lines and UTF-16 columns.
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TscError {
    Untrusted,
    MissingConfig,
    MissingCompiler,
    MissingNode,
    TimedOut,
    Cancelled,
    Failed(String),
}

impl fmt::Display for TscError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Folder is not trusted"),
            Self::MissingConfig => f.write_str("No tsconfig.json at the project root"),
            Self::MissingCompiler => f.write_str("TypeScript was not found in this project"),
            Self::MissingNode => f.write_str("Node.js is not on PATH"),
            Self::TimedOut => f.write_str("Project check stopped: it took longer than 2 minutes"),
            Self::Cancelled => f.write_str("Project check cancelled"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for TscError {}

pub fn check_typescript_project(
    root: &Path,
    tsconfig: &Path,
    tsdk: Option<&Path>,
    trusted: bool,
    path_env: &OsStr,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<Vec<TscDiagnostic>, TscError> {
    run_check(
        root,
        tsconfig,
        tsdk,
        trusted,
        path_env,
        timeout,
        cancelled,
        ProjectPaths::Root(&BTreeMap::new()),
    )
}

fn run_check(
    root: &Path,
    tsconfig: &Path,
    tsdk: Option<&Path>,
    trusted: bool,
    path_env: &OsStr,
    timeout: Duration,
    cancelled: &AtomicBool,
    paths: ProjectPaths<'_>,
) -> Result<Vec<TscDiagnostic>, TscError> {
    if !trusted {
        return Err(TscError::Untrusted);
    }
    let cwd = root
        .canonicalize()
        .map_err(|error| TscError::Failed(error.to_string()))?;
    let compiler = typescript_compiler(&cwd, tsconfig, tsdk)?;
    let node = tempest_process::find_executable_in(OsStr::new("node"), path_env, &cwd)
        .ok_or(TscError::MissingNode)?;
    let args = vec![
        "-e".into(),
        READ_ONLY_TSC.into(),
        "--".into(),
        compiler.into_os_string(),
        tsconfig.as_os_str().to_owned(),
    ];
    let input = match paths {
        ProjectPaths::ByConfig(paths) if !paths.is_empty() => serde_json::to_vec(paths),
        ProjectPaths::Root(paths) if !paths.is_empty() => {
            let config = cwd
                .join(tsconfig)
                .canonicalize()
                .map_err(|error| TscError::Failed(error.to_string()))?;
            serde_json::to_vec(&BTreeMap::from([(config, paths)]))
        }
        _ => Ok(Vec::new()),
    }
    .map_err(|error| TscError::Failed(error.to_string()))?;
    let output = collect_cancellable(
        &Spec {
            program: node,
            args,
            cwd: cwd.clone(),
            env: vec![("PATH".into(), path_env.to_owned())],
            env_remove: vec![],
        },
        &input,
        timeout,
        Limits {
            stdout: 16 * 1024 * 1024,
            stderr: 1024 * 1024,
        },
        Termination::Immediate,
        cancelled,
    )
    .map_err(|error| match error {
        ProcessError::TimedOut => TscError::TimedOut,
        ProcessError::Io(error) if error.kind() == std::io::ErrorKind::Interrupted => {
            TscError::Cancelled
        }
        error => TscError::Failed(error.to_string()),
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let rows = parse_tsc_output(&cwd, &stdout);
    if output.code == Some(0)
        || matches!(output.code, Some(1 | 2)) && stdout.lines().any(|line| header(line).is_some())
    {
        return Ok(rows);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr
        .lines()
        .chain(stdout.lines())
        .filter(|line| !line.trim().is_empty())
        .take(5)
        .collect::<Vec<_>>()
        .join("\n");
    Err(TscError::Failed(format!(
        "TypeScript compiler exited {}{}",
        output
            .code
            .map_or_else(|| "by signal".into(), |code| format!("with code {code}")),
        if detail.is_empty() {
            detail
        } else {
            format!(": {detail}")
        },
    )))
}

pub fn parse_tsc_output(canonical_root: &Path, output: &str) -> Vec<TscDiagnostic> {
    let mut rows = Vec::new();
    let mut current: Option<TscDiagnostic> = None;
    let root_prefix = canonical_root.display().to_string() + "/";
    let mut resolved = HashMap::new();
    for line in output.lines() {
        if line.starts_with(char::is_whitespace) {
            if let Some(row) = &mut current {
                row.message.push('\n');
                row.message
                    .push_str(&line.trim_end().replace(&root_prefix, ""));
            }
            continue;
        }
        rows.extend(current.take());
        let Some((location, code, message)) = header(line) else {
            continue;
        };
        let location = match location {
            Some((path, line, column)) => {
                // A file removed during the check no longer has a navigation target.
                let Some(path) = resolved
                    .entry(path)
                    .or_insert_with(|| canonical_root.join(path).canonicalize().ok())
                else {
                    continue;
                };
                Some(TscLocation {
                    path: path.clone(),
                    line,
                    column,
                })
            }
            None => None,
        };
        current = Some(TscDiagnostic {
            location,
            code: code.to_owned(),
            message: message.replace(&root_prefix, ""),
        });
    }
    rows.extend(current);
    rows
}

type Header<'a> = (Option<(&'a str, usize, usize)>, &'a str, &'a str);

fn header(line: &str) -> Option<Header<'_>> {
    let (location, detail) = if let Some(detail) = line.strip_prefix("error ") {
        (None, detail)
    } else {
        let (position, detail) = line.split_once("): error ")?;
        let (path, position) = position.rsplit_once('(')?;
        let (line, column) = position.split_once(',')?;
        let (line, column) = (line.parse().ok()?, column.parse().ok()?);
        if line == 0 || column == 0 {
            return None;
        }
        (Some((path, line, column)), detail)
    };
    let (code, message) = detail.split_once(": ")?;
    let digits = code.strip_prefix("TS")?;
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some((location, code, message))
}

/// Resolve the compiler for a project-relative configuration under a canonical root.
pub fn typescript_compiler(
    root: &Path,
    tsconfig: &Path,
    tsdk: Option<&Path>,
) -> Result<PathBuf, TscError> {
    if !tsconfig
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
        || !root.join(tsconfig).is_file()
    {
        return Err(TscError::MissingConfig);
    }
    let compiler = if let Some(lib) = tsdk {
        root.join(lib)
            .parent()
            .map(|dir| dir.join("bin/tsc"))
            .filter(|path| path.is_file())
    } else {
        root.join(tsconfig)
            .ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(root))
            .map(|dir| dir.join("node_modules/typescript/bin/tsc"))
            .find(|path| path.is_file())
    };
    compiler.ok_or(TscError::MissingCompiler)
}

/// Run the read-only TypeScript check with fallback alias targets per canonical config.
pub fn check_typescript_project_with_paths<'a>(
    root: &Path,
    tsconfig: &Path,
    tsdk: Option<&Path>,
    trusted: bool,
    path_env: &OsStr,
    timeout: Duration,
    cancelled: &AtomicBool,
    paths: impl Into<ProjectPaths<'a>>,
) -> Result<Vec<TscDiagnostic>, TscError> {
    run_check(
        root,
        tsconfig,
        tsdk,
        trusted,
        path_env,
        timeout,
        cancelled,
        paths.into(),
    )
}
