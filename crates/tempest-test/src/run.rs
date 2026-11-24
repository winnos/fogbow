use std::{
    collections::{HashMap, HashSet},
    env,
    ffi::OsStr,
    fmt::{self, Write as _},
    fs::{self, File, Permissions},
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

use tempest_process::{
    Event, ExitStatus, Killer, ProcessError, Running, Spec, find_executable_in, spawn,
};
use tempest_project::TrustStore;

use crate::{
    DetectError, MARKER_ENV, Report, RunnerKind, Scope, StreamSplitter, TestEvent, TestReport,
    arguments, detect, parse_report, reporter_source,
};

const MAX_REPORT_BYTES: u64 = 64 * 1024 * 1024;

pub struct TestRequest<'a> {
    pub project_root: &'a Path,
    pub package_dir: &'a Path,
    pub scope: Scope,
    pub path_env: &'a OsStr,
}

#[derive(Debug)]
pub enum TestError {
    Untrusted,
    OutsideProject,
    NoRunner,
    RunnerNotInstalled(RunnerKind),
    NodeNotFound,
    Io(io::Error),
    Process(ProcessError),
}

impl fmt::Display for TestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Project is not trusted"),
            Self::OutsideProject => f.write_str("Test scope or package is outside the project"),
            Self::NoRunner => f.write_str("No Jest or Vitest runner found"),
            Self::RunnerNotInstalled(kind) => write!(f, "{} is not installed", kind.name()),
            Self::NodeNotFound => f.write_str("Node is not on PATH"),
            Self::Io(error) => error.fmt(f),
            Self::Process(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for TestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Process(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for TestError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub struct TestRun {
    events: Receiver<TestEvent>,
    killer: Killer,
}

impl TestRun {
    pub fn events(&self) -> &Receiver<TestEvent> {
        &self.events
    }

    pub fn killer(&self) -> Killer {
        self.killer.clone()
    }
}

impl Drop for TestRun {
    fn drop(&mut self) {
        self.killer.kill();
    }
}

/// Start the currently detected runner for a trusted package.
pub fn run(request: &TestRequest<'_>, trust: &TrustStore) -> Result<TestRun, TestError> {
    let root = request
        .project_root
        .canonicalize()
        .map_err(|_| TestError::Untrusted)?;
    require_trust(trust, &root)?;
    let runner = detect(&root, request.package_dir)
        .map_err(|error| match error {
            DetectError::OutsideProject => TestError::OutsideProject,
            DetectError::Io(error) => TestError::Io(error),
        })?
        .ok_or(TestError::NoRunner)?;
    let program = runner
        .bin
        .ok_or(TestError::RunnerNotInstalled(runner.kind))?;
    if find_executable_in(OsStr::new("node"), request.path_env, &runner.package_dir).is_none() {
        return Err(TestError::NodeNotFound);
    }
    let scope = scoped_paths(request.scope.clone(), &runner.package_dir, &root)?;
    let temp_root = env::temp_dir().canonicalize()?;
    if temp_root.starts_with(&root) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "System temp directory is inside the project",
        )
        .into());
    }
    let directory = tempfile::Builder::new()
        .prefix("tempest-test-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(temp_root)?;
    let (filename, source) = reporter_source(runner.kind);
    let reporter = directory.path().join(filename);
    fs::write(&reporter, source)?;
    let output = directory.path().join("result.json");
    let marker = new_marker()?;
    let spec = Spec {
        program,
        args: arguments(runner.kind, &scope, &reporter, &output),
        cwd: runner.package_dir,
        env: vec![
            ("PATH".into(), request.path_env.to_owned()),
            (MARKER_ENV.into(), marker.clone().into()),
        ],
        env_remove: Vec::new(),
    };
    require_trust(trust, &root)?;
    let running = spawn(&spec).map_err(TestError::Process)?;
    let killer = running.killer();
    let (sender, events) = mpsc::channel();
    thread::spawn(move || {
        pump(
            &running,
            &sender,
            &marker,
            &output,
            Selection::for_scope(scope),
        );
        drop(directory);
    });
    Ok(TestRun { events, killer })
}

fn require_trust(trust: &TrustStore, root: &Path) -> Result<(), TestError> {
    if TrustStore::load(trust.directory()).is_trusted(root) {
        Ok(())
    } else {
        Err(TestError::Untrusted)
    }
}

fn scoped_paths(mut scope: Scope, package: &Path, root: &Path) -> Result<Scope, TestError> {
    let resolve = |path: &mut PathBuf| -> Result<(), TestError> {
        let resolved = resolve_path(&package.join(&*path), 40)?;
        if !resolved.starts_with(root) {
            return Err(TestError::OutsideProject);
        }
        *path = resolved;
        Ok(())
    };
    match &mut scope {
        Scope::All => {}
        Scope::File(file) | Scope::Test { file, .. } => resolve(file)?,
        Scope::Failed(tests) => {
            for (file, _) in tests {
                resolve(file)?;
            }
        }
    }
    Ok(scope)
}

fn resolve_path(path: &Path, links_left: u8) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(path) => return Ok(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    // A scope can name a missing test file. Still resolve symlinks in its path,
    // including a dangling symlink whose target is outside the project.
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => resolved.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match resolved.canonicalize() {
                    Ok(path) => resolved = path,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        match fs::read_link(&resolved) {
                            Ok(target) if links_left > 0 => {
                                resolved.pop();
                                resolved = resolve_path(&resolved.join(target), links_left - 1)?;
                            }
                            Ok(_) => {
                                return Err(io::Error::other("Too many symlinks in test scope"));
                            }
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                            Err(error) => return Err(error),
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(resolved)
}

fn new_marker() -> io::Result<String> {
    let mut random = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    let mut marker = String::from("@@tempest:");
    for byte in random {
        write!(marker, "{byte:02x}").expect("writing to a String cannot fail");
    }
    marker.push_str("@@");
    Ok(marker)
}

fn pump(
    running: &Running,
    sender: &Sender<TestEvent>,
    marker: &str,
    output: &Path,
    selection: Option<Selection>,
) {
    let mut splitter = StreamSplitter::new(marker);
    for event in running.events() {
        let (events, exit) = match event {
            Event::Stdout(bytes) => (splitter.push(&bytes), None),
            Event::Stderr(bytes) => (
                vec![TestEvent::Output {
                    stderr: true,
                    bytes,
                }],
                None,
            ),
            Event::Exited(status) => (splitter.finish(), Some(status)),
        };
        for mut event in events {
            if normalize_event(&mut event, selection.as_ref()) && sender.send(event).is_err() {
                running.killer().kill();
                return;
            }
        }
        if let Some(status) = exit {
            let (code, signal) = match status {
                ExitStatus::Code(code) => (Some(code), None),
                ExitStatus::Signal(signal) => (None, Some(signal)),
            };
            let report = read_report(output, selection.as_ref());
            if sender
                .send(TestEvent::Completed {
                    report,
                    code,
                    signal,
                })
                .is_err()
            {
                running.killer().kill();
            }
            return;
        }
    }
}

fn normalize_event(event: &mut TestEvent, selection: Option<&Selection>) -> bool {
    match event {
        TestEvent::Started { file, names } => {
            canonicalize(file);
            selection.is_none_or(|selection| selection.includes(file, names))
        }
        TestEvent::Finished { file, test } => {
            canonicalize(file);
            normalize_locations(file, test);
            selection.is_none_or(|selection| selection.includes(file, &test.names))
        }
        TestEvent::FileFinished { file, .. } => {
            canonicalize(file);
            selection.is_none_or(|selection| {
                selection.whole_files.contains(file) || selection.tests.contains_key(file)
            })
        }
        _ => true,
    }
}

fn read_report(output: &Path, selection: Option<&Selection>) -> Option<Report> {
    let metadata = fs::metadata(output).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_REPORT_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(output)
        .ok()?
        .take(MAX_REPORT_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_REPORT_BYTES {
        return None;
    }
    let mut report = parse_report(&bytes).ok()?;
    report.partial = selection.is_some_and(|selection| selection.partial);
    report.all_files = selection.is_none();
    report.files.retain_mut(|file| {
        canonicalize(&mut file.path);
        let load_failed = file.failed && file.tests.is_empty();
        file.tests.retain_mut(|test| {
            normalize_locations(&file.path, test);
            selection.is_none_or(|selection| selection.includes(&file.path, &test.names))
        });
        selection.is_none_or(|selection| {
            !file.tests.is_empty()
                || selection.whole_files.contains(&file.path)
                || (load_failed && selection.tests.contains_key(&file.path))
        })
    });
    Some(report)
}

fn canonicalize(file: &mut PathBuf) {
    if let Ok(canonical) = file.canonicalize() {
        *file = canonical;
    }
}

fn normalize_locations(file: &Path, test: &mut TestReport) {
    for failure in &mut test.failures {
        if let Some(location) = &mut failure.location {
            // The report parser only returns locations within the test file.
            location.file = file.to_owned();
        }
    }
}

#[derive(Default)]
struct Selection {
    partial: bool,
    whole_files: HashSet<PathBuf>,
    tests: HashMap<PathBuf, HashSet<Vec<String>>>,
}

impl Selection {
    fn for_scope(scope: Scope) -> Option<Self> {
        let mut selection = Self {
            partial: !matches!(scope, Scope::File(_)),
            ..Self::default()
        };
        match scope {
            Scope::All => return None,
            Scope::File(file) => {
                selection.whole_files.insert(file);
            }
            Scope::Test { file, names } => {
                selection.tests.entry(file).or_default().insert(names);
            }
            Scope::Failed(tests) => {
                for (file, names) in tests {
                    if names.is_empty() {
                        selection.whole_files.insert(file);
                    } else {
                        selection.tests.entry(file).or_default().insert(names);
                    }
                }
            }
        }
        Some(selection)
    }

    fn includes(&self, file: &Path, names: &[String]) -> bool {
        self.whole_files.contains(file)
            || self
                .tests
                .get(file)
                .is_some_and(|tests| tests.contains(names))
    }
}
