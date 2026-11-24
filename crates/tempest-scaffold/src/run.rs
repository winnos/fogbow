use std::{
    env,
    ffi::{OsStr, OsString},
    fmt,
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
};

use tempest_process::{
    Event, ExitStatus, Killer, ProcessError, Running, Spec, find_executable_in, spawn,
};
use tempest_project::TrustStore;

use crate::{Language, Summary, Template, TemplateInfo, catalogue, catalogue::generator};

const EVENT_CAPACITY: usize = 64;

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
    Untrusted,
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
            Self::Untrusted => f.write_str("The target is no longer trusted"),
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
    Install,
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
    /// Read regularly to let the child continue writing when the queue fills.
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
    Running(Option<Killer>),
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
        if let Some(killer) = killer {
            killer.kill();
        }
        *state = State::Cancelled;
        true
    }

    fn finish_phase(
        &self,
        phase: Phase,
        result: Result<(), ScaffoldError>,
        has_next_phase: bool,
    ) -> Result<(), ScaffoldError> {
        let mut state = self.state.lock().unwrap();
        let result = match *state {
            State::Cancelled => Err(ScaffoldError::Cancelled { phase }),
            _ => result,
        };
        *state = if has_next_phase && result.is_ok() {
            State::Running(None)
        } else {
            State::Finished
        };
        result
    }

    fn start_install(
        &self,
        spec: &Spec,
        trust_dir: &Path,
        sender: &SyncSender<ScaffoldEvent>,
    ) -> Result<Running, ScaffoldError> {
        let phase = Phase::Install;
        let cancelled = matches!(*self.state.lock().unwrap(), State::Cancelled);
        if cancelled || sender.send(ScaffoldEvent::Phase(phase)).is_err() {
            return Err(ScaffoldError::Cancelled { phase });
        }
        // Recheck cancellation after sending, which may wait for the caller to drain events.
        let mut state = self.state.lock().unwrap();
        if matches!(*state, State::Cancelled) {
            return Err(ScaffoldError::Cancelled { phase });
        }
        if !TrustStore::load(trust_dir).is_trusted(&spec.cwd) {
            return Err(ScaffoldError::Untrusted);
        }
        let running = spawn(spec).map_err(ScaffoldError::Process)?;
        *state = State::Running(Some(running.killer()));
        Ok(running)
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
    let target_exists = match fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.is_symlink() => return Err(ScaffoldError::TargetIsSymlink),
        Ok(metadata)
            if !metadata.is_dir() || fs::read_dir(&target)?.next().transpose()?.is_some() =>
        {
            return Err(ScaffoldError::TargetNotEmpty);
        }
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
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
    let prefix = trusted_prefix(&parent, trust)?.unwrap_or(&target);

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
    let mut env_remove: Vec<_> = env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| {
            name.eq_ignore_ascii_case("npm_config_prefix")
                || name.eq_ignore_ascii_case("npm_config_local_prefix")
        })
        .collect();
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
        prefix_argument(prefix),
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
    let reservation = reserve_target(&target, target_exists)?;
    let running = spawn(&spec).map_err(ScaffoldError::Process)?;
    let (sender, events) = mpsc::sync_channel(EVENT_CAPACITY);
    let killer = ScaffoldKiller {
        state: Arc::new(Mutex::new(State::Running(Some(running.killer())))),
    };
    let worker_killer = killer.clone();
    let trust_dir = trust.directory().to_owned();
    thread::Builder::new().spawn(move || {
        let result = complete(
            running,
            spec,
            target,
            info,
            &trust_dir,
            &worker_killer,
            &sender,
        );
        drop(reservation);
        let _ = sender.send(ScaffoldEvent::Finished(result));
    })?;
    Ok(Scaffold { events, killer })
}

fn reserve_target(target: &Path, exists: bool) -> Result<File, ScaffoldError> {
    if !exists {
        match fs::create_dir(target) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Err(ScaffoldError::TargetNotEmpty);
            }
            Err(error) => return Err(error.into()),
        }
    }
    if fs::symlink_metadata(target)?.is_symlink() {
        return Err(ScaffoldError::TargetIsSymlink);
    }
    // Lock the directory itself so generators still see an empty target.
    let directory = File::open(target)?;
    match directory.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(ScaffoldError::TargetNotEmpty),
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }
    if fs::read_dir(target)?.next().transpose()?.is_some() {
        return Err(ScaffoldError::TargetNotEmpty);
    }
    Ok(directory)
}

fn complete(
    generator: Running,
    mut spec: Spec,
    target: PathBuf,
    info: &TemplateInfo,
    trust_dir: &Path,
    killer: &ScaffoldKiller,
    sender: &SyncSender<ScaffoldEvent>,
) -> Result<Summary, ScaffoldError> {
    let _ = sender.send(ScaffoldEvent::Phase(Phase::Generate));
    let generated = forward(generator, Phase::Generate, sender);
    killer.finish_phase(Phase::Generate, generated, info.installs)?;

    let trusted = (|| {
        if fs::symlink_metadata(&target)?.is_symlink() {
            return Err(ScaffoldError::TargetIsSymlink);
        }
        TrustStore::load(trust_dir).trust(&target)?;
        Ok(())
    })();
    if info.installs {
        spec.cwd = target.clone();
        spec.args = vec![
            "install".into(),
            prefix_argument(&target),
            "--no-audit".into(),
            "--no-fund".into(),
        ];
        let installed = trusted
            .and_then(|()| killer.start_install(&spec, trust_dir, sender))
            .and_then(|running| forward(running, Phase::Install, sender));
        killer.finish_phase(Phase::Install, installed, false)?;
    } else {
        trusted?;
    }
    Summary::read(target, info)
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

fn prefix_argument(path: &Path) -> OsString {
    let mut argument = OsString::from("--prefix=");
    argument.push(path);
    argument
}

fn trusted_prefix<'a>(
    parent: &'a Path,
    trust: &TrustStore,
) -> Result<Option<&'a Path>, ScaffoldError> {
    for dir in parent.ancestors() {
        for (marker, is_dir) in [("package.json", false), ("node_modules", true)] {
            match fs::metadata(dir.join(marker)) {
                Ok(metadata)
                    if if is_dir {
                        metadata.is_dir()
                    } else {
                        metadata.is_file()
                    } =>
                {
                    return if TrustStore::load(trust.directory()).is_trusted(dir) {
                        Ok(Some(dir))
                    } else {
                        Err(ScaffoldError::ParentUntrusted)
                    };
                }
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(None)
}

fn forward(
    running: Running,
    phase: Phase,
    sender: &SyncSender<ScaffoldEvent>,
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
