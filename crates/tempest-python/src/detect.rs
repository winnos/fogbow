use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, SystemTime},
};
use tempest_process::{
    Limits, ProcessError, Spec, Termination, collect_cancellable, find_executable,
};
use tempest_project::read_bounded;

use crate::tools::{Manager, UV_SYNC, manager, shell_word};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Selected,
    DotVenv,
    Venv,
    Uv,
    Poetry,
    Conda,
    System,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Selected => "Selected",
            Self::DotVenv => ".venv",
            Self::Venv => "venv",
            Self::Uv => "uv",
            Self::Poetry => "poetry",
            Self::Conda => "conda",
            Self::System => "System",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Unavailable {
    pub reason: &'static str,
    pub repair: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Interpreter {
    pub source: Source,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub unavailable: Option<Unavailable>,
}

impl Interpreter {
    pub fn selectable(&self) -> Option<&Path> {
        self.path.as_deref().filter(|_| self.unavailable.is_none())
    }
}

/// List candidates in preference order. Choose the first selectable row as the default.
/// The interpreter path retains its spelling, including a virtualenv's Python symlink.
pub fn interpreters(
    root: &Path,
    selected: Option<&Path>,
    poetry_environment: Option<&Path>,
    conda_environment: Option<&Path>,
    path: &OsStr,
) -> Vec<Interpreter> {
    let mut rows = Vec::new();
    let dot_venv = root.join(".venv");
    let source = match manager(root) {
        Manager::Uv => Source::Uv,
        Manager::Poetry => Source::Poetry,
        Manager::Pip => Source::DotVenv,
    };
    if let Some(row) = local_venv(root, &dot_venv, source) {
        rows.push(row);
    } else if source == Source::Uv
        && fs::symlink_metadata(&dot_venv)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        rows.push(Interpreter {
            source: Source::Uv,
            path: None,
            version: None,
            unavailable: Some(Unavailable {
                reason: "uv environment not created",
                repair: UV_SYNC.to_owned(),
            }),
        });
    }
    if let Some(row) = local_venv(root, &root.join("venv"), Source::Venv) {
        rows.push(row);
    }
    let candidates = [
        (
            Source::Poetry,
            poetry_environment.map(|path| path.join("bin/python")),
        ),
        (
            Source::Conda,
            conda_environment.map(|path| path.join("bin/python")),
        ),
        (Source::System, find_executable(OsStr::new("python3"), path)),
    ];
    for (source, path) in candidates {
        if let Some(path) = path.filter(|path| path.is_file())
            && !rows.iter().any(|row| same_path(root, row, &path))
        {
            rows.push(available(source, path));
        }
    }
    if let Some(path) = selected.filter(|path| path.is_file()) {
        let mut row = rows
            .iter()
            .position(|row| same_path(root, row, path))
            .map(|index| rows.remove(index))
            .unwrap_or_else(|| available(Source::Selected, path.to_owned()));
        row.path = Some(path.to_owned());
        rows.insert(0, row);
    }
    rows
}

fn same_path(root: &Path, entry: &Interpreter, path: &Path) -> bool {
    entry.path.as_deref().is_some_and(|existing| {
        existing == path || project_relative(root, existing) == project_relative(root, path)
    })
}

fn available(source: Source, path: PathBuf) -> Interpreter {
    Interpreter {
        source,
        version: version(&path),
        path: Some(path),
        unavailable: None,
    }
}

fn local_venv(root: &Path, directory: &Path, source: Source) -> Option<Interpreter> {
    let path = directory.join("bin/python");
    let link = fs::symlink_metadata(&path).ok()?;
    match path.metadata() {
        Ok(metadata) if metadata.is_file() => Some(available(source, path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && link.is_symlink() => {
            let repair = if source == Source::Uv || venv_value(directory, "uv").is_some() {
                UV_SYNC.to_owned()
            } else {
                format!(
                    "python3 -m venv --clear {}",
                    shell_word(project_relative(root, directory))
                )
            };
            Some(Interpreter {
                source,
                version: version(&path),
                path: Some(path),
                unavailable: Some(Unavailable {
                    reason: "broken: interpreter link missing",
                    repair,
                }),
            })
        }
        _ => None,
    }
}

/// Keep the interpreter name intact even when the opened root uses a different alias.
pub fn project_relative<'a>(root: &Path, path: &'a Path) -> &'a Path {
    if let Ok(relative) = path.strip_prefix(root) {
        return relative;
    }
    if let Ok(root) = root.canonicalize()
        && let Some(alias) = path.ancestors().skip(1).find(|ancestor| {
            ancestor
                .canonicalize()
                .is_ok_and(|physical| physical == root)
        })
        && let Ok(relative) = path.strip_prefix(alias)
    {
        return relative;
    }
    path
}

pub(crate) fn venv_value(directory: &Path, key: &str) -> Option<String> {
    let bytes = read_bounded(&directory.join("pyvenv.cfg"), 64 * 1024).ok()?;
    std::str::from_utf8(&bytes).ok()?.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == key).then(|| value.trim().to_owned())
    })
}

fn version(interpreter: &Path) -> Option<String> {
    let bin = interpreter.parent()?;
    let directory = bin.parent()?;
    for key in ["version", "version_info"] {
        if let Some(version) = venv_value(directory, key).filter(|value| !value.is_empty()) {
            return Some(version);
        }
    }
    fs::read_dir(bin)
        .ok()?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name();
            let minor = name
                .to_str()?
                .strip_prefix("python3.")?
                .parse::<u32>()
                .ok()?;
            entry.path().is_file().then_some(minor)
        })
        .max()
        .map(|minor| format!("3.{minor}"))
}

#[derive(Default)]
pub struct PoetryProbe {
    cached: Option<(PoetryRevision, Option<PathBuf>)>,
}

#[derive(PartialEq, Eq)]
struct PoetryRevision {
    root: PathBuf,
    program: PathBuf,
    path: std::ffi::OsString,
    marker: PathBuf,
    modified: SystemTime,
}

impl PoetryProbe {
    /// Call off the UI thread. Trust and cancellation are checked before returning a cached value.
    pub fn environment(
        &mut self,
        root: &Path,
        trusted: bool,
        path: &OsStr,
        cancelled: &AtomicBool,
    ) -> Result<Option<PathBuf>, ProcessError> {
        if !trusted {
            return Ok(None);
        }
        if cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return Err(ProcessError::Io(std::io::ErrorKind::Interrupted.into()));
        }
        let Some(marker) = poetry_marker(root) else {
            self.cached = None;
            return Ok(None);
        };
        let Some(program) = find_executable(OsStr::new("poetry"), path) else {
            self.cached = None;
            return Ok(None);
        };
        let revision = fs::metadata(&marker)
            .and_then(|metadata| metadata.modified())
            .ok()
            .map(|modified| PoetryRevision {
                root: root.to_owned(),
                program: program.clone(),
                path: path.to_owned(),
                marker,
                modified,
            });
        if let Some((cached, value)) = &self.cached
            && Some(cached) == revision.as_ref()
        {
            return Ok(value.clone());
        }
        let output = collect_cancellable(
            &Spec {
                program,
                args: ["env", "info", "--path"].map(Into::into).to_vec(),
                cwd: root.to_owned(),
                env: vec![("PATH".into(), path.to_owned())],
                env_remove: Vec::new(),
            },
            b"",
            Duration::from_secs(5),
            Limits {
                stdout: 16 * 1024,
                stderr: 16 * 1024,
            },
            Termination::Immediate,
            cancelled,
        )?;
        let environment = (output.code == Some(0))
            .then(|| {
                let output = std::str::from_utf8(&output.stdout)
                    .ok()?
                    .trim_end_matches(['\r', '\n']);
                let candidate = PathBuf::from(output);
                (output.lines().count() == 1 && candidate.is_absolute()).then_some(candidate)
            })
            .flatten();
        self.cached = revision.map(|revision| (revision, environment.clone()));
        Ok(environment)
    }
}

fn poetry_marker(root: &Path) -> Option<PathBuf> {
    let lock = root.join("poetry.lock");
    if lock.is_file() {
        return Some(lock);
    }
    let path = root.join("pyproject.toml");
    let bytes = read_bounded(&path, 1024 * 1024).ok()?;
    let config = toml::from_str::<toml::Table>(std::str::from_utf8(&bytes).ok()?).ok()?;
    config
        .get("tool")?
        .get("poetry")?
        .is_table()
        .then_some(path)
}

pub fn is_poetry_project(root: &Path) -> bool {
    poetry_marker(root).is_some()
}
