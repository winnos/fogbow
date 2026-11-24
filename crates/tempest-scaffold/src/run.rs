use std::{
    env,
    ffi::OsStr,
    fmt, fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

use tempest_process::{
    Event, ExitStatus, Killer, ProcessError, Running, Spec, find_executable_in, spawn,
};
use tempest_project::TrustStore;

use crate::{Language, Template, catalogue, catalogue::generator};

pub struct ScaffoldRequest<'a> {
    pub template: Template,
    pub language: Language,
    pub target: &'a Path,
    pub path_env: &'a OsStr,
    pub network: bool,
    pub confirmed_trust: bool,
}

#[derive(Debug)]
pub enum ScaffoldError {
    TrustNotConfirmed,
    TargetNotAbsolute,
    ParentMissing,
    TargetIsSymlink,
    TargetNotEmpty,
    InvalidName,
    UnsupportedLanguage,
    ParentUntrusted,
    NpmNotFound,
    Failed {
        phase: Phase,
        code: Option<i32>,
        signal: Option<i32>,
    },
    Cancelled {
        phase: Phase,
    },
    Io(io::Error),
    Process(ProcessError),
}

impl fmt::Display for ScaffoldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TrustNotConfirmed => f.write_str("Trust for the target folder was not confirmed"),
            Self::TargetNotAbsolute => f.write_str("The target path must be absolute"),
            Self::ParentMissing => f.write_str("The target must have an existing parent directory"),
            Self::TargetIsSymlink => f.write_str("The target must not be a symlink"),
            Self::TargetNotEmpty => f.write_str("The target must be a new or empty directory"),
            Self::InvalidName => {
                f.write_str("The target name is invalid for the selected template")
            }
            Self::UnsupportedLanguage => f.write_str("The template does not support this language"),
            Self::ParentUntrusted => f.write_str("The enclosing npm project is not trusted"),
            Self::NpmNotFound => f.write_str("npm was not found on an absolute PATH entry"),
            Self::Failed {
                phase,
                code: Some(code),
                ..
            } => write!(f, "{phase:?} exited with code {code}"),
            Self::Failed {
                phase,
                signal: Some(signal),
                ..
            } => write!(f, "{phase:?} exited on signal {signal}"),
            Self::Failed { phase, .. } => write!(f, "{phase:?} failed"),
            Self::Cancelled { phase } => write!(f, "{phase:?} was cancelled"),
            Self::Io(error) => error.fmt(f),
            Self::Process(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ScaffoldError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Process(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for ScaffoldError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Generate,
}

#[derive(Debug)]
pub struct Summary {
    pub project_dir: PathBuf,
    pub template: Template,
    pub files: Vec<PathBuf>,
}

#[derive(Debug)]
pub enum ScaffoldEvent {
    Phase(Phase),
    Output { stderr: bool, bytes: Vec<u8> },
    Finished(Result<Summary, ScaffoldError>),
}

pub struct Scaffold {
    events: Receiver<ScaffoldEvent>,
    killer: ScaffoldKiller,
}

impl Scaffold {
    pub fn events(&self) -> &Receiver<ScaffoldEvent> {
        &self.events
    }

    pub fn killer(&self) -> ScaffoldKiller {
        self.killer.clone()
    }
}

impl Drop for Scaffold {
    fn drop(&mut self) {
        self.killer.kill();
    }
}

#[derive(Clone)]
pub struct ScaffoldKiller {
    state: Arc<Mutex<State>>,
}

enum State {
    Running(Killer),
    Cancelled,
    Finished,
}

impl ScaffoldKiller {
    /// Request cancellation. Returns true only for the first accepted request.
    pub fn kill(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        let State::Running(killer) = &*state else {
            return false;
        };
        killer.kill();
        *state = State::Cancelled;
        true
    }

    fn finish(&self, phase: Phase, result: Result<(), ScaffoldError>) -> Result<(), ScaffoldError> {
        let previous = std::mem::replace(&mut *self.state.lock().unwrap(), State::Finished);
        if matches!(previous, State::Cancelled) {
            return Err(ScaffoldError::Cancelled { phase });
        }
        result
    }
}

/// Start a generator in the parent of an explicitly confirmed, empty target.
pub fn start(request: &ScaffoldRequest<'_>, trust: &TrustStore) -> Result<Scaffold, ScaffoldError> {
    if !request.confirmed_trust {
        return Err(ScaffoldError::TrustNotConfirmed);
    }
    if !request.target.is_absolute() {
        return Err(ScaffoldError::TargetNotAbsolute);
    }
    let parent = request
        .target
        .parent()
        .ok_or(ScaffoldError::ParentMissing)?;
    let parent = match parent.canonicalize() {
        Ok(parent) if parent.is_dir() => parent,
        Ok(_) => return Err(ScaffoldError::ParentMissing),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(ScaffoldError::ParentMissing);
        }
        Err(error) => return Err(error.into()),
    };
    let name = request.target.file_name();
    // Rejoin the final component so trailing slashes cannot hide a symlink.
    let target = name.map_or_else(|| request.target.to_owned(), |name| parent.join(name));
    match fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.is_symlink() => return Err(ScaffoldError::TargetIsSymlink),
        Ok(metadata)
            if !metadata.is_dir() || fs::read_dir(&target)?.next().transpose()?.is_some() =>
        {
            return Err(ScaffoldError::TargetNotEmpty);
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let name = name
        .and_then(OsStr::to_str)
        .filter(|name| valid_name(name, request.template))
        .ok_or(ScaffoldError::InvalidName)?;
    let info = catalogue()
        .iter()
        .find(|info| info.template == request.template)
        .expect("every template is in the catalogue");
    if !info.languages.contains(&request.language) {
        return Err(ScaffoldError::UnsupportedLanguage);
    }
    check_parent_trust(&parent, trust)?;

    let mut entries = env::split_paths(request.path_env)
        .filter(|path| path.is_absolute())
        .peekable();
    if entries.peek().is_none() {
        return Err(ScaffoldError::NpmNotFound);
    }
    let path = env::join_paths(entries).expect("absolute components came from split_paths");
    let program =
        find_executable_in(OsStr::new("npm"), &path, &parent).ok_or(ScaffoldError::NpmNotFound)?;
    let mut env = vec![("PATH".into(), path)];
    let mut env_remove = Vec::new();
    if request.network {
        env_remove.push("npm_config_offline".into());
    } else {
        env.push(("npm_config_offline".into(), "true".into()));
    }
    if request.template == Template::Angular {
        env.push(("NG_CLI_ANALYTICS".into(), "false".into()));
    }
    let mut args = vec![
        "exec".into(),
        "--yes".into(),
        format!("--package={}", info.package).into(),
        "--".into(),
    ];
    args.extend(
        generator(request.template, request.language, name)
            .into_iter()
            .map(Into::into),
    );
    let spec = Spec {
        program,
        args,
        cwd: parent,
        env,
        env_remove,
    };
    let running = spawn(&spec).map_err(ScaffoldError::Process)?;
    let (sender, events) = mpsc::channel();
    let killer = ScaffoldKiller {
        state: Arc::new(Mutex::new(State::Running(running.killer()))),
    };
    let worker_killer = killer.clone();
    let template = request.template;
    thread::Builder::new().spawn(move || {
        let phase = Phase::Generate;
        let _ = sender.send(ScaffoldEvent::Phase(phase));
        let result = worker_killer
            .finish(phase, forward(running, phase, &sender))
            .and_then(|()| {
                let files = project_files(&target)?;
                Ok(Summary {
                    project_dir: target,
                    template,
                    files,
                })
            });
        let _ = sender.send(ScaffoldEvent::Finished(result));
    })?;
    Ok(Scaffold { events, killer })
}

fn valid_name(name: &str, template: Template) -> bool {
    let is_lower_or_digit = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    name.len() <= 214
        && name.bytes().next().is_some_and(is_lower_or_digit)
        && name
            .bytes()
            .all(|byte| is_lower_or_digit(byte) || b"._~-".contains(&byte))
        && (template != Template::Angular
            || (name.as_bytes()[0].is_ascii_lowercase() && !name.contains(['_', '~'])))
}

fn check_parent_trust(parent: &Path, trust: &TrustStore) -> Result<(), ScaffoldError> {
    for dir in parent.ancestors() {
        for marker in ["package.json", "node_modules", ".npmrc"] {
            match fs::symlink_metadata(dir.join(marker)) {
                Ok(_) if TrustStore::load(trust.directory()).is_trusted(dir) => return Ok(()),
                Ok(_) => return Err(ScaffoldError::ParentUntrusted),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(())
}

fn forward(
    running: Running,
    phase: Phase,
    sender: &Sender<ScaffoldEvent>,
) -> Result<(), ScaffoldError> {
    for event in running.events() {
        let (stderr, bytes) = match event {
            Event::Stdout(bytes) => (false, bytes),
            Event::Stderr(bytes) => (true, bytes),
            Event::Exited(ExitStatus::Code(0)) => return Ok(()),
            Event::Exited(ExitStatus::Code(code)) => {
                return Err(ScaffoldError::Failed {
                    phase,
                    code: Some(code),
                    signal: None,
                });
            }
            Event::Exited(ExitStatus::Signal(signal)) => {
                return Err(ScaffoldError::Failed {
                    phase,
                    code: None,
                    signal: Some(signal),
                });
            }
        };
        if sender
            .send(ScaffoldEvent::Output { stderr, bytes })
            .is_err()
        {
            return Err(ScaffoldError::Cancelled { phase });
        }
    }
    Err(ScaffoldError::Failed {
        phase,
        code: None,
        signal: None,
    })
}

fn project_files(target: &Path) -> Result<Vec<PathBuf>, ScaffoldError> {
    const ENTRY_LIMIT: usize = 10_000;
    if fs::symlink_metadata(target)?.is_symlink() {
        return Err(ScaffoldError::TargetIsSymlink);
    }
    let mut dirs = vec![PathBuf::new()];
    let mut files = Vec::new();
    let mut remaining = ENTRY_LIMIT;
    while remaining > 0 {
        let Some(dir) = dirs.pop() else { break };
        for entry in fs::read_dir(target.join(&dir))?.take(remaining) {
            remaining -= 1;
            let entry = entry?;
            let name = entry.file_name();
            if name == "node_modules" || name == ".git" {
                continue;
            }
            let relative = dir.join(name);
            if entry.file_type()?.is_dir() {
                dirs.push(relative);
            } else {
                files.push(relative);
            }
        }
    }
    files.sort_unstable();
    Ok(files)
}
