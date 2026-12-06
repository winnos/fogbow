use std::{
    collections::HashSet,
    env,
    ffi::OsStr,
    fmt::{self, Write as _},
    fs::{self, DirBuilder, File, Permissions},
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::AtomicBool,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use tempest_interpreter::{
    InterpreterError, PathMap, Remote, RemoteCommand, RemoteKiller, RemoteRunning,
};
use tempest_process::{
    Event, ExitStatus, Limits, ProcessError, Spec, Termination, collect_cancellable,
    find_executable_in, spawn,
};
use tempest_project::{TrustStore, read_bounded, resolve_path};

use crate::{
    Coverage, DetectError, FileReport, MARKER_ENV, REPORT_ENV, Report, RunnerKind, RunnerOptions,
    Scope, Status, StreamSplitter, TestEvent, TestReport,
    command::{Invocation, MochaCoverage, invocations, playwright_arguments},
    coverage::MAX_COVERAGE_BYTES,
    cypress::{self, Mode},
    detect,
    detect::{ancestry, binary},
    detect_all, karma, parse_istanbul, parse_report, reporter_source,
};

const PLAYWRIGHT_PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(60);
const REMOTE_KILL_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REPORT_BYTES: u64 = 64 * 1024 * 1024;

#[path = "pytest/run.rs"]
mod pytest_run;

pub struct TestRequest<'a> {
    pub project_root: &'a Path,
    pub package_dir: &'a Path,
    pub scope: Scope,
    pub runner: Option<RunnerKind>,
    pub coverage: bool,
    pub options: RunnerOptions,
    /// Emit invocation boundaries around process output. Set to false for the standard stream.
    pub invocation_events: bool,
    pub path_env: &'a OsStr,
}

#[derive(Debug)]
pub enum TestError {
    Untrusted,
    OutsideProject,
    UnselectablePath(PathBuf),
    EmptyFailedSelection,
    NoCypressSpecs,
    NoRunner,
    RunnerNotInstalled(RunnerKind),
    ConfigNotFound(RunnerKind),
    CoverageUnavailable(RunnerKind),
    NodeNotFound,
    PlaywrightListFailed(Option<i32>),
    PlaywrightFailedSelectionUnavailable,
    Io(io::Error),
    Process(ProcessError),
    CargoWorkspaceUnavailable,
    CargoUnselectablePath(PathBuf),
}

impl fmt::Display for TestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Project is not trusted"),
            Self::OutsideProject => f.write_str("Test scope or package is outside the project"),
            Self::UnselectablePath(path) => {
                write!(
                    f,
                    "Cypress cannot select this spec path: {}",
                    path.display()
                )
            }
            Self::EmptyFailedSelection => f.write_str("No failed tests selected"),
            Self::NoCypressSpecs => f.write_str("No specs matched the declared Cypress modes"),
            Self::NoRunner => f.write_str("No test runner found"),
            Self::RunnerNotInstalled(kind) => write!(f, "{} is not installed", kind.name()),
            Self::ConfigNotFound(kind) => write!(f, "Config not found for {}", kind.name()),
            Self::CoverageUnavailable(kind) => {
                write!(f, "Coverage is unavailable for {}", kind.name())
            }
            Self::NodeNotFound => f.write_str("Node is not on PATH"),
            Self::PlaywrightListFailed(Some(code)) => {
                write!(f, "Playwright --list exited with code {code}")
            }
            Self::PlaywrightListFailed(None) => f.write_str("Playwright --list was terminated"),
            Self::PlaywrightFailedSelectionUnavailable => f.write_str(
                "Playwright could not select the failed files. Run the desired files directly.",
            ),
            Self::Io(error) => error.fmt(f),
            Self::Process(error) => error.fmt(f),
            Self::CargoWorkspaceUnavailable => f.write_str("Could not locate the Cargo workspace"),
            Self::CargoUnselectablePath(path) => {
                write!(f, "No Cargo test target contains {}", path.display())
            }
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

impl From<DetectError> for TestError {
    fn from(error: DetectError) -> Self {
        match error {
            DetectError::OutsideProject => Self::OutsideProject,
            DetectError::Io(error) => Self::Io(error),
        }
    }
}

#[derive(Debug)]
pub enum RemoteTestError {
    Test(TestError),
    CoverageUnsupported,
    RunnerUnsupported(RunnerKind),
    Interpreter(InterpreterError),
}

impl fmt::Display for RemoteTestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Test(error) => error.fmt(f),
            Self::CoverageUnsupported => f.write_str("Remote test coverage is unavailable"),
            Self::RunnerUnsupported(kind) => write!(f, "{} cannot run remotely", kind.name()),
            Self::Interpreter(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for RemoteTestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Test(error) => Some(error),
            Self::Interpreter(error) => Some(error),
            _ => None,
        }
    }
}

impl From<TestError> for RemoteTestError {
    fn from(error: TestError) -> Self {
        Self::Test(error)
    }
}

impl From<InterpreterError> for RemoteTestError {
    fn from(error: InterpreterError) -> Self {
        Self::Interpreter(error)
    }
}

pub(super) enum RunState {
    Running(RemoteKiller),
    Cancelled,
    Finished,
    Starting,
}

/// Cancel the current process and any remaining invocations in a test run.
#[derive(Clone)]
pub struct TestKiller {
    state: Arc<Mutex<RunState>>,
}

impl TestKiller {
    /// Returns whether this call accepted cancellation of an active run.
    pub fn kill(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        match &*state {
            RunState::Running(killer) => {
                killer.kill();
            }
            RunState::Starting => {}
            RunState::Cancelled | RunState::Finished => return false,
        }
        *state = RunState::Cancelled;
        true
    }

    /// Return the local PID of the current invocation while the run is active.
    pub fn pid(&self) -> Option<u32> {
        match &*self.state.lock().unwrap() {
            RunState::Running(killer) => Some(killer.local_pid()),
            RunState::Cancelled | RunState::Finished => None,
            RunState::Starting => None,
        }
    }
}

pub struct TestRun {
    events: Receiver<TestEvent>,
    killer: TestKiller,
}

impl TestRun {
    pub(super) fn start_cargo(
        work: impl FnOnce(Sender<TestEvent>, Arc<Mutex<RunState>>) + Send + 'static,
    ) -> Self {
        let state = Arc::new(Mutex::new(RunState::Starting));
        let killer = TestKiller {
            state: state.clone(),
        };
        let (sender, events) = mpsc::channel();
        thread::spawn(move || work(sender, state));
        Self { events, killer }
    }

    pub fn events(&self) -> &Receiver<TestEvent> {
        &self.events
    }

    pub fn killer(&self) -> TestKiller {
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
    run_local(request, trust, None)
}

/// Run pytest with the selected interpreter while keeping PATH available to pytest's children.
pub fn run_pytest_with_interpreter(
    request: &TestRequest<'_>,
    trust: &TrustStore,
    interpreter: &Path,
) -> Result<TestRun, TestError> {
    run_local(request, trust, Some(interpreter))
}

fn run_local(
    request: &TestRequest<'_>,
    trust: &TrustStore,
    pytest_interpreter: Option<&Path>,
) -> Result<TestRun, TestError> {
    run_inner(request, trust, None, pytest_interpreter).map_err(|error| match error {
        RemoteTestError::Test(error) => error,
        _ => unreachable!("local run returned a remote error: {error}"),
    })
}

/// List configured Playwright projects in a trusted package without running tests.
pub fn playwright_projects(
    request: &TestRequest<'_>,
    trust: &TrustStore,
    cancelled: &AtomicBool,
) -> Result<Vec<String>, TestError> {
    let root = request
        .project_root
        .canonicalize()
        .map_err(|_| TestError::Untrusted)?;
    let trust_directory = trust.directory();
    require_trust(trust_directory, &root)?;
    let runner = detect_all(&root, request.package_dir)?
        .into_iter()
        .find(|runner| runner.kind == RunnerKind::Playwright)
        .ok_or(TestError::NoRunner)?;
    let program = runner
        .bin
        .ok_or(TestError::RunnerNotInstalled(RunnerKind::Playwright))?;
    if find_executable_in(OsStr::new("node"), request.path_env, &runner.package_dir).is_none() {
        return Err(TestError::NodeNotFound);
    }
    let directory = RunDirectory::new(&root, false)?;
    let (filename, source) = reporter_source(RunnerKind::Playwright).expect("Playwright reporter");
    let reporter = directory.path().join(filename);
    fs::write(&reporter, source)?;
    let marker = new_marker()?;
    let mut spec = Spec {
        program,
        args: Vec::new(),
        cwd: runner.package_dir,
        env: vec![
            ("PATH".into(), request.path_env.to_owned()),
            (MARKER_ENV.into(), marker.clone().into()),
        ],
        env_remove: Vec::new(),
    };
    prepare_playwright_preflight(
        &mut spec,
        &reporter,
        &directory.path().join("preflight.json"),
        &RunnerOptions::default(),
    );
    require_trust(trust_directory, &root)?;
    let output = collect_cancellable(
        &spec,
        b"",
        PLAYWRIGHT_PREFLIGHT_TIMEOUT,
        Limits {
            stdout: MAX_REPORT_BYTES,
            stderr: 1024 * 1024,
        },
        Termination::Immediate,
        cancelled,
    )
    .map_err(TestError::Process)?;
    if output.code != Some(0) {
        return Err(TestError::PlaywrightListFailed(output.code));
    }
    let mut splitter = StreamSplitter::new(&marker);
    let mut projects = Vec::new();
    // Bound the events retained while splitting ordinary CLI output.
    for chunk in output.stdout.chunks(8192) {
        for event in splitter.push(chunk) {
            if let TestEvent::Projects(names) = event {
                projects = names;
            }
        }
    }
    Ok(projects)
}

/// Start the detected runner for a trusted package on the selected interpreter.
pub fn run_on(
    request: &TestRequest<'_>,
    remote: &Remote,
    trust: &TrustStore,
) -> Result<TestRun, RemoteTestError> {
    if remote.is_local() {
        return Ok(run(request, trust)?);
    }
    run_inner(request, trust, Some(remote), None)
}

fn run_inner(
    request: &TestRequest<'_>,
    trust: &TrustStore,
    remote: Option<&Remote>,
    pytest_interpreter: Option<&Path>,
) -> Result<TestRun, RemoteTestError> {
    let root = request
        .project_root
        .canonicalize()
        .map_err(|_| TestError::Untrusted)?;
    let trust_directory = trust.directory().to_owned();
    require_trust(&trust_directory, &root)?;
    let paths = remote.and_then(Remote::paths);
    if let Some(paths) = paths {
        if request.coverage {
            return Err(RemoteTestError::CoverageUnsupported);
        }
        if let Some(kind) = request.runner {
            require_remote_runner(kind)?;
        }
        paths.to_remote(&root).map_err(InterpreterError::Path)?;
    }
    if match &request.scope {
        Scope::Failed(tests) => tests.is_empty(),
        Scope::PlaywrightFailed(groups) => groups.iter().all(|group| group.tests.is_empty()),
        _ => false,
    } {
        return Err(TestError::EmptyFailedSelection.into());
    }
    if pytest_interpreter.is_some() || request.runner == Some(RunnerKind::Pytest) {
        if remote.is_some() {
            return Err(RemoteTestError::RunnerUnsupported(RunnerKind::Pytest));
        }
        return pytest_run::run_pytest(request, root, trust_directory, pytest_interpreter);
    }
    if request.runner == Some(RunnerKind::Cargo) {
        return Ok(crate::cargo::run(request, root, trust_directory)?);
    }
    let runner = match request.runner {
        None => detect(&root, request.package_dir),
        Some(kind) => detect_all(&root, request.package_dir)
            .map(|runners| runners.into_iter().find(|runner| runner.kind == kind)),
    }
    .map_err(TestError::from)?
    .ok_or(TestError::NoRunner)?;
    if matches!(&request.scope, Scope::PlaywrightFailed(_)) && runner.kind != RunnerKind::Playwright
    {
        return Err(TestError::PlaywrightFailedSelectionUnavailable.into());
    }
    if paths.is_some() && request.runner.is_none() {
        require_remote_runner(runner.kind)?;
    }
    let karma_config = (runner.kind == RunnerKind::Karma)
        .then(|| {
            karma::config_path(&runner.package_dir).ok_or(TestError::ConfigNotFound(runner.kind))
        })
        .transpose()?;
    let (wrapper, vitest_istanbul) = if request.coverage {
        match runner.kind {
            RunnerKind::Jest => (None, false),
            RunnerKind::Vitest => (None, vitest_uses_istanbul(&runner.package_dir, &root)?),
            RunnerKind::Mocha => (
                Some(mocha_coverage_wrapper(&runner.package_dir, &root)?),
                false,
            ),
            RunnerKind::Karma if karma::has_coverage(&root, &runner.package_dir) => (None, false),
            RunnerKind::Karma | RunnerKind::Playwright | RunnerKind::Cypress => {
                return Err(TestError::CoverageUnavailable(runner.kind).into());
            }
            RunnerKind::Pytest => return Err(TestError::CoverageUnavailable(runner.kind).into()),
            RunnerKind::Cargo => return Err(TestError::CoverageUnavailable(runner.kind).into()),
        }
    } else {
        (None, false)
    };
    let program = runner
        .bin
        .ok_or(TestError::RunnerNotInstalled(runner.kind))?;
    let (program, mocha) = match wrapper {
        Some((wrapper, tool)) => (tool, Some((wrapper, program))),
        None => (program, None),
    };
    if paths.is_none()
        && find_executable_in(OsStr::new("node"), request.path_env, &runner.package_dir).is_none()
    {
        return Err(TestError::NodeNotFound.into());
    }
    let scope = scoped_paths(
        request.scope.clone(),
        &runner.package_dir,
        &root,
        runner.kind,
    )?;
    let planned = planned_invocations(runner.kind, &runner.package_dir, &scope);
    if planned.is_empty() {
        return Err(TestError::NoCypressSpecs.into());
    }
    let directory = RunDirectory::new(&root, paths.is_some()).map_err(TestError::Io)?;
    let (filename, source) = reporter_source(runner.kind).ok_or(TestError::NoRunner)?;
    let reporter = directory.path().join(filename);
    fs::write(&reporter, source).map_err(TestError::Io)?;
    let marker = new_marker().map_err(TestError::Io)?;
    let report_directory = directory.path().to_owned();
    let coverage_requested = request.coverage;
    let invocation_events = request.invocation_events;
    let options = Arc::new(request.options.clone());
    let mut jobs = planned
        .into_iter()
        .enumerate()
        .map(move |(index, (invocation, mode))| {
            let filename = if index == 0 {
                "result.json".into()
            } else {
                format!("result-{index}.json")
            };
            Job {
                invocation,
                mode,
                output: report_directory.join(filename),
                vitest_istanbul,
                options: options.clone(),
                coverage: coverage_requested
                    .then(|| report_directory.join(format!("coverage-{index}"))),
            }
        });
    let mut job = jobs.next().expect("validated nonempty scope");
    let mut preflight = runner.kind == RunnerKind::Playwright && !matches!(scope, Scope::All);
    let mut aggregate = Some(Report {
        files: Vec::new(),
        partial: matches!(
            scope,
            Scope::Test { .. } | Scope::Failed(_) | Scope::PlaywrightFailed(_)
        ),
        all_files: matches!(scope, Scope::All),
    });
    let mut spec = Spec {
        program,
        args: Vec::new(),
        cwd: runner.package_dir,
        env: vec![
            ("PATH".into(), request.path_env.to_owned()),
            (MARKER_ENV.into(), marker.clone().into()),
        ],
        env_remove: Vec::new(),
    };
    if let Some(config) = &karma_config {
        fs::write(
            reporter.with_file_name("karma.conf.cjs"),
            karma::CONFIG_SOURCE,
        )
        .map_err(TestError::Io)?;
        spec.env
            .push((karma::CONFIG_ENV.into(), config.as_os_str().to_owned()));
        if let Scope::File(file) = &scope {
            spec.env
                .push((karma::FILE_ENV.into(), file.as_os_str().to_owned()));
        } else {
            spec.env_remove.push(karma::FILE_ENV.into());
        }
        if let Some(grep) = karma::grep(&scope) {
            spec.env.push((karma::GREP_ENV.into(), grep.into()));
        } else {
            spec.env_remove.push(karma::GREP_ENV.into());
        }
        if let Some(coverage) = &job.coverage {
            spec.env
                .push((karma::COVERAGE_ENV.into(), coverage.as_os_str().to_owned()));
        } else {
            spec.env_remove.push(karma::COVERAGE_ENV.into());
        }
    }
    if preflight {
        prepare_playwright_preflight(
            &mut spec,
            &reporter,
            &job.output.with_file_name("preflight.json"),
            &request.options,
        );
    } else {
        prepare_invocation(
            &mut spec,
            &mut job,
            runner.kind,
            &reporter,
            None,
            mocha.as_ref(),
            paths,
        )?;
    }
    let running = match spawn_checked(&spec, &trust_directory, &root, remote) {
        Err(RemoteTestError::Test(TestError::Process(_))) if preflight => {
            preflight = false;
            prepare_invocation(
                &mut spec,
                &mut job,
                runner.kind,
                &reporter,
                None,
                mocha.as_ref(),
                paths,
            )?;
            spawn_checked(&spec, &trust_directory, &root, remote)?
        }
        result => result?,
    };
    let mut active = ActiveRun {
        running,
        directory: Some(directory),
    };
    let mut preflight_deadline = preflight.then(|| Instant::now() + PLAYWRIGHT_PREFLIGHT_TIMEOUT);
    let state = Arc::new(Mutex::new(RunState::Running(active.running.killer())));
    let killer = TestKiller {
        state: Arc::clone(&state),
    };
    let (sender, events) = mpsc::channel();
    let remote = remote.cloned();
    thread::spawn(move || {
        let paths = remote.as_ref().and_then(Remote::paths);
        let mut unmapped = HashSet::new();
        let mut normalize_path = |file: &mut PathBuf| {
            if let Some(paths) = paths {
                if let Some(mut local) = paths.to_local(file) {
                    canonicalize(&mut local);
                    if local.starts_with(paths.local_root()) {
                        *file = local;
                        return true;
                    }
                }
                if unmapped.insert(file.clone()) {
                    let _ = sender.send(TestEvent::Output {
                        stderr: true,
                        bytes: format!("Test result outside the mapped root: {}\n", file.display())
                            .into_bytes(),
                    });
                }
                return false;
            }
            canonicalize(file);
            true
        };
        let mut code = Some(0);
        let mut signal = None;
        let mut playwright_root = None;
        let mut karma = karma_config
            .as_deref()
            .map(|config| karma::Results::new(&root, config, &scope));
        let mut coverage = coverage_requested.then(|| Coverage {
            files: Vec::new(),
            complete: true,
        });
        loop {
            if invocation_events {
                let files = if preflight {
                    Vec::new()
                } else {
                    job.invocation.file.iter().cloned().collect()
                };
                let _ = sender.send(TestEvent::InvocationStarted { files });
            }
            let pumped = pump(
                &active.running,
                &sender,
                &marker,
                (!preflight).then_some(&job.invocation),
                preflight_deadline.take(),
                karma.as_mut(),
                (
                    paths
                        .is_none()
                        .then_some((root.as_path(), spec.cwd.as_path())),
                    &mut normalize_path,
                ),
            );
            if invocation_events {
                let _ = sender.send(TestEvent::InvocationEnded);
            }
            let Some(Pumped {
                status,
                playwright_root: discovered_root,
                named_file,
                saw_file_results,
            }) = pumped
            else {
                *state.lock().unwrap() = RunState::Finished;
                aggregate = None;
                coverage = None;
                code = None;
                break;
            };
            if !preflight {
                match status {
                    ExitStatus::Code(status) if code == Some(0) => code = Some(status),
                    ExitStatus::Code(_) => {}
                    ExitStatus::Signal(status) => {
                        code = None;
                        signal = Some(status);
                    }
                }
                let files = if let Some(karma) = &mut karma {
                    let discarded = karma.discarded_every_result();
                    if discarded && code == Some(0) {
                        code = Some(1);
                        let _ = sender.send(TestEvent::Output {
                            stderr: true,
                            bytes: b"Karma produced results outside the selected scope\n".to_vec(),
                        });
                    }
                    let files = karma.take_files();
                    for file in &files {
                        let _ = sender.send(TestEvent::FileFinished {
                            file: file.path.clone(),
                            failed: file.failed,
                            message: file.message.clone(),
                        });
                    }
                    (!discarded && signal.is_none() && (code == Some(0) || !files.is_empty()))
                        .then_some(files)
                } else {
                    let files = if paths.is_some() {
                        read_report_with_paths(
                            &job.output,
                            &job.invocation,
                            runner.kind,
                            None,
                            &mut normalize_path,
                        )
                    } else {
                        read_report(
                            &job.output,
                            &job.invocation,
                            runner.kind,
                            (&root, &spec.cwd),
                        )
                    };
                    if let Some(TestEvent::FileFinished {
                        file,
                        failed,
                        message,
                    }) = named_file
                    {
                        let event = match &files {
                            Some(files) => {
                                files.iter().find(|entry| entry.path == file).map(|entry| {
                                    TestEvent::FileFinished {
                                        file,
                                        failed: entry.failed,
                                        message: entry.message.clone(),
                                    }
                                })
                            }
                            None if failed && !saw_file_results => Some(TestEvent::FileFinished {
                                file,
                                failed,
                                message,
                            }),
                            None => None,
                        };
                        if let Some(event) = event {
                            let _ = sender.send(event);
                        }
                    }
                    files
                };
                match (&mut aggregate, files) {
                    (Some(report), Some(files)) => report.files.extend(files),
                    _ => aggregate = None,
                }
                if let Some(coverage) = &mut coverage {
                    let incoming = job
                        .coverage
                        .as_ref()
                        .and_then(|directory| {
                            read_bounded(&directory.join("coverage-final.json"), MAX_COVERAGE_BYTES)
                                .ok()
                        })
                        .and_then(|bytes| parse_istanbul(&bytes, &spec.cwd, &root).ok());
                    if let Some(incoming) = incoming {
                        coverage.merge(incoming);
                    } else {
                        coverage.complete = false;
                    }
                    coverage.complete &= signal.is_none();
                }
            }

            let mut state = state.lock().unwrap();
            if matches!(*state, RunState::Cancelled) {
                coverage = None;
                if karma.is_some() {
                    // Karma traps SIGTERM and can exit with a successful code.
                    aggregate = None;
                }
            }
            if preflight {
                preflight = false;
                if matches!(*state, RunState::Cancelled) {
                    code = None;
                    aggregate = None;
                    if let ExitStatus::Signal(status) = status {
                        signal = Some(status);
                    }
                    *state = RunState::Finished;
                    break;
                }
                if status == ExitStatus::Code(0) {
                    playwright_root = discovered_root
                        .filter(|path| path.is_absolute())
                        .and_then(|path| path.canonicalize().ok());
                }
            } else {
                let Some(next) = jobs.next() else {
                    *state = RunState::Finished;
                    break;
                };
                if signal.is_some() || matches!(*state, RunState::Cancelled) {
                    aggregate = None;
                    code = None;
                    *state = RunState::Finished;
                    break;
                }
                job = next;
            }

            match prepare_invocation(
                &mut spec,
                &mut job,
                runner.kind,
                &reporter,
                playwright_root.as_deref(),
                mocha.as_ref(),
                paths,
            )
            .and_then(|()| spawn_checked(&spec, &trust_directory, &root, remote.as_ref()))
            {
                Ok(next) => {
                    *state = RunState::Running(next.killer());
                    active.running = next;
                }
                Err(error) => {
                    *state = RunState::Finished;
                    aggregate = None;
                    if let Some(coverage) = &mut coverage {
                        coverage.complete = false;
                    }
                    code = None;
                    let _ = sender.send(TestEvent::Output {
                        stderr: true,
                        bytes: format!("{error}\n").into_bytes(),
                    });
                    break;
                }
            }
        }
        if !active.remove_remote_staging(Some(&sender)) {
            let _ = sender.send(TestEvent::Output {
                stderr: true,
                bytes: b"remote process may still be running\n".to_vec(),
            });
        }
        if let Some(coverage) = coverage {
            let _ = sender.send(TestEvent::Coverage(coverage));
        }
        let _ = sender.send(TestEvent::Completed {
            report: aggregate,
            code,
            signal,
        });
        drop(active);
    });
    Ok(TestRun { events, killer })
}

fn require_remote_runner(kind: RunnerKind) -> Result<(), RemoteTestError> {
    match kind {
        RunnerKind::Jest | RunnerKind::Vitest | RunnerKind::Mocha => Ok(()),
        _ => Err(RemoteTestError::RunnerUnsupported(kind)),
    }
}

enum RunDirectory {
    Local(tempfile::TempDir),
    Remote(StagingDirectory),
}

impl RunDirectory {
    fn new(root: &Path, remote: bool) -> io::Result<Self> {
        if remote {
            loop {
                let path = root.join(format!(".tempest-{}", new_token()?));
                match DirBuilder::new().mode(0o700).create(&path) {
                    Ok(()) => {
                        let staging = StagingDirectory(path);
                        fs::write(staging.0.join(".gitignore"), "*\n")?;
                        return Ok(Self::Remote(staging));
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error),
                }
            }
        }
        let temp_root = env::temp_dir().canonicalize()?;
        if temp_root.starts_with(root) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "System temp directory is inside the project",
            ));
        }
        tempfile::Builder::new()
            .prefix("tempest-test-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(temp_root)
            .map(Self::Local)
    }

    fn path(&self) -> &Path {
        match self {
            Self::Local(directory) => directory.path(),
            Self::Remote(directory) => &directory.0,
        }
    }
}

struct StagingDirectory(PathBuf);

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ActiveRun {
    running: RemoteRunning,
    directory: Option<RunDirectory>,
}

impl ActiveRun {
    fn remove_remote_staging(&mut self, sender: Option<&Sender<TestEvent>>) -> bool {
        let Some(RunDirectory::Remote(directory)) = &self.directory else {
            return true;
        };
        // Also stop the process if the event receiver was dropped or the worker unwinds.
        self.running.killer().kill();
        let stopped = self.running.wait_remote_kill(REMOTE_KILL_TIMEOUT);
        if let Err(error) = fs::remove_dir_all(&directory.0)
            && error.kind() != io::ErrorKind::NotFound
            && let Some(sender) = sender
        {
            let _ = sender.send(TestEvent::Output {
                stderr: true,
                bytes: format!(
                    "Could not remove remote test staging directory {}: {error}\n",
                    directory.0.display()
                )
                .into_bytes(),
            });
        }
        drop(self.directory.take());
        stopped
    }
}

impl Drop for ActiveRun {
    fn drop(&mut self) {
        self.remove_remote_staging(None);
    }
}

struct Job {
    invocation: Invocation,
    mode: Option<Mode>,
    output: PathBuf,
    coverage: Option<PathBuf>,
    vitest_istanbul: bool,
    options: Arc<RunnerOptions>,
}

fn prepare_playwright_preflight(
    spec: &mut Spec,
    reporter: &Path,
    output: &Path,
    options: &RunnerOptions,
) {
    spec.args = playwright_arguments(reporter, options.headed, &options.projects);
    spec.args.push("--list".into());
    set_report_path(spec, output);
}

fn planned_invocations(
    kind: RunnerKind,
    package: &Path,
    scope: &Scope,
) -> Vec<(Invocation, Option<Mode>)> {
    if kind != RunnerKind::Cypress {
        let scope = if kind == RunnerKind::Karma {
            &Scope::All
        } else {
            scope
        };
        return invocations(scope)
            .into_iter()
            .map(|invocation| (invocation, None))
            .collect();
    }
    let config = cypress::Config::read(package);
    if matches!(scope, Scope::All) {
        return config
            .all_modes(package)
            .into_iter()
            .map(|mode| {
                (
                    Invocation {
                        file: None,
                        names: Vec::new(),
                        projects: None,
                    },
                    Some(mode),
                )
            })
            .collect();
    }
    invocations(scope)
        .into_iter()
        .map(|invocation| {
            let mode = invocation
                .file
                .as_deref()
                .map(|file| config.mode_for(package, file));
            (invocation, mode)
        })
        .collect()
}

fn prepare_invocation(
    spec: &mut Spec,
    job: &mut Job,
    kind: RunnerKind,
    reporter: &Path,
    playwright_root: Option<&Path>,
    mocha: Option<&(MochaCoverage, PathBuf)>,
    paths: Option<&PathMap>,
) -> Result<(), RemoteTestError> {
    if let Some(paths) = paths {
        let map = |path| paths.to_remote(path).map_err(InterpreterError::Path);
        let invocation = Invocation {
            file: job.invocation.file.as_deref().map(map).transpose()?,
            names: job.invocation.names.clone(),
            projects: None,
        };
        let output = map(&job.output)?;
        spec.args = invocation.arguments(kind, &map(reporter)?, &output, None, None, &job.options);
        if kind == RunnerKind::Mocha {
            set_report_path(spec, &output);
        }
        return Ok(());
    }
    let list = if kind == RunnerKind::Playwright {
        playwright_root
            .and_then(|root| job.invocation.playwright_list(root))
            .map(|contents| {
                let list = job.output.with_extension("test-list");
                fs::write(&list, contents)?;
                Ok::<_, io::Error>(list)
            })
            .transpose()
            .map_err(TestError::Io)?
    } else {
        None
    };
    if list.is_none() && job.invocation.projects.is_some() {
        if job.invocation.playwright_file_pattern().is_none() {
            return Err(TestError::PlaywrightFailedSelectionUnavailable.into());
        }
        job.invocation.names.clear();
    }
    if let Some(directory) = &job.coverage {
        fs::create_dir(directory).map_err(TestError::Io)?;
    }
    spec.args = match job.mode {
        Some(mode) => job.invocation.cypress_arguments(reporter, mode),
        None => job.invocation.arguments(
            kind,
            reporter,
            &job.output,
            list.as_deref(),
            job.coverage.as_deref(),
            &job.options,
        ),
    };
    if job.vitest_istanbul {
        spec.args.push("--coverage.provider=istanbul".into());
    }
    if let (Some((wrapper, program)), Some(directory)) = (mocha, &job.coverage) {
        spec.args = wrapper.wrap(program, directory, std::mem::take(&mut spec.args));
    }
    if matches!(
        kind,
        RunnerKind::Mocha | RunnerKind::Playwright | RunnerKind::Cypress
    ) {
        set_report_path(spec, &job.output);
    }
    Ok(())
}

fn mocha_coverage_wrapper(
    package: &Path,
    root: &Path,
) -> Result<(MochaCoverage, PathBuf), TestError> {
    [MochaCoverage::C8, MochaCoverage::Nyc]
        .into_iter()
        .find_map(|tool| {
            ancestry(root, package)
                .find_map(|directory| binary(directory, tool.name()))
                .map(|program| (tool, program))
        })
        .ok_or(TestError::CoverageUnavailable(RunnerKind::Mocha))
}

fn vitest_uses_istanbul(package: &Path, root: &Path) -> Result<bool, TestError> {
    let installed = |provider: &str| {
        ancestry(root, package).any(|directory| {
            directory
                .join("node_modules/@vitest")
                .join(provider)
                .is_dir()
        })
    };
    if installed("coverage-v8") {
        Ok(false)
    } else if installed("coverage-istanbul") {
        Ok(true)
    } else {
        Err(TestError::CoverageUnavailable(RunnerKind::Vitest))
    }
}

fn set_report_path(spec: &mut Spec, output: &Path) {
    let path = output.as_os_str().to_owned();
    if let Some((_, value)) = spec.env.iter_mut().find(|(name, _)| name == REPORT_ENV) {
        *value = path;
    } else {
        spec.env.push((REPORT_ENV.into(), path));
    }
}

fn spawn_checked(
    spec: &Spec,
    trust_directory: &Path,
    root: &Path,
    remote: Option<&Remote>,
) -> Result<RemoteRunning, RemoteTestError> {
    require_trust(trust_directory, root)?;
    if let Some((remote, paths)) = remote.and_then(|remote| Some((remote, remote.paths()?))) {
        let map = |path| paths.to_remote(path).map_err(InterpreterError::Path);
        return Ok(remote.spawn(&RemoteCommand {
            program: map(Path::new(&spec.program))?.into_os_string(),
            args: spec.args.clone(),
            cwd: map(&spec.cwd)?,
            env: spec
                .env
                .iter()
                .filter(|(name, _)| name == MARKER_ENV || name == REPORT_ENV)
                .cloned()
                .collect(),
        })?);
    }
    Ok(spawn(spec).map_err(TestError::Process)?.into())
}

pub(super) fn require_trust(directory: &Path, root: &Path) -> Result<(), TestError> {
    if TrustStore::load(directory).is_trusted(root) {
        Ok(())
    } else {
        Err(TestError::Untrusted)
    }
}

pub(super) fn scoped_paths(
    mut scope: Scope,
    package: &Path,
    root: &Path,
    kind: RunnerKind,
) -> Result<Scope, TestError> {
    let resolve = |path: &mut PathBuf| -> Result<(), TestError> {
        let cypress_glob = |path: &Path| {
            kind == RunnerKind::Cypress
                && path
                    .as_os_str()
                    .as_encoded_bytes()
                    .iter()
                    .any(|byte| b"*?[]{}!(),\\".contains(byte))
        };
        if cypress_glob(path) {
            return Err(TestError::UnselectablePath(path.clone()));
        }
        let resolved = resolve_path(&package.join(&*path))?;
        if !resolved.starts_with(root) {
            return Err(TestError::OutsideProject);
        }
        if cypress_glob(&resolved) {
            return Err(TestError::UnselectablePath(resolved));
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
        Scope::PlaywrightFailed(groups) => {
            for group in groups {
                for (file, _) in &mut group.tests {
                    resolve(file)?;
                }
            }
        }
    }
    Ok(scope)
}

fn new_marker() -> io::Result<String> {
    Ok(format!("@@tempest:{}@@", new_token()?))
}

fn new_token() -> io::Result<String> {
    let mut random = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    let mut token = String::with_capacity(32);
    for byte in random {
        write!(token, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(token)
}

struct Pumped {
    status: ExitStatus,
    playwright_root: Option<PathBuf>,
    named_file: Option<TestEvent>,
    saw_file_results: bool,
}

fn pump(
    running: &RemoteRunning,
    sender: &Sender<TestEvent>,
    marker: &str,
    invocation: Option<&Invocation>,
    mut deadline: Option<Instant>,
    mut karma: Option<&mut karma::Results<'_>>,
    (local, normalize_path): (
        Option<(&Path, &Path)>,
        &mut impl FnMut(&mut PathBuf) -> bool,
    ),
) -> Option<Pumped> {
    let mut splitter = StreamSplitter::new(marker);
    if let Some(results) = &karma {
        let scoped_file = match results.scope {
            Scope::File(file) => Some(file.as_path()),
            _ => None,
        };
        splitter = splitter.with_karma(results.root, results.config, scoped_file);
    }
    let mut timed_out = false;
    let named = invocation.filter(|invocation| !invocation.names.is_empty());
    let mut named_file = None;
    let mut saw_file_results = false;
    loop {
        let events = running.events();
        let next = match deadline {
            Some(at) => match at.checked_duration_since(Instant::now()) {
                Some(remaining) => events.recv_timeout(remaining),
                None => Err(RecvTimeoutError::Timeout),
            },
            None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let event = match next {
            Ok(event) => event,
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => {
                running.killer().kill();
                timed_out = true;
                deadline = None;
                continue;
            }
        };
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
            let include = match (&mut karma, invocation) {
                (Some(results), _) => results.record(&event),
                (_, Some(invocation)) => {
                    normalize_event(&mut event, invocation, local, normalize_path)
                }
                _ => matches!(event, TestEvent::Output { .. }),
            };
            if let Some(invocation) = named {
                match &event {
                    TestEvent::Finished { file, .. } if invocation.includes_file(file) => {
                        saw_file_results = true;
                    }
                    TestEvent::FileFinished { .. } if include => {
                        // Use final results for the file state, including Playwright retries/projects.
                        named_file = Some(event);
                        continue;
                    }
                    _ => {}
                }
            }
            if include && sender.send(event).is_err() {
                return None;
            }
        }
        if let Some(status) = exit {
            return Some(Pumped {
                status,
                playwright_root: (!timed_out)
                    .then(|| splitter.take_playwright_root())
                    .flatten(),
                named_file,
                saw_file_results,
            });
        }
    }
}

fn normalize_event(
    event: &mut TestEvent,
    invocation: &Invocation,
    local: Option<(&Path, &Path)>,
    normalize_path: &mut impl FnMut(&mut PathBuf) -> bool,
) -> bool {
    match event {
        TestEvent::Started { file, names } | TestEvent::TestOutput { file, names, .. } => {
            normalize_path(file) && invocation.includes(file, names)
        }
        TestEvent::Finished { file, test } => {
            if !normalize_path(file) || !invocation.includes(file, &test.names) {
                return false;
            }
            normalize_test(file, test, local);
            true
        }
        TestEvent::FileFinished { file, .. } => {
            normalize_path(file) && invocation.includes_file(file)
        }
        _ => true,
    }
}

fn read_report(
    output: &Path,
    invocation: &Invocation,
    kind: RunnerKind,
    local: (&Path, &Path),
) -> Option<Vec<FileReport>> {
    read_report_with_paths(output, invocation, kind, Some(local), |file| {
        canonicalize(file);
        true
    })
}

fn read_report_with_paths(
    output: &Path,
    invocation: &Invocation,
    kind: RunnerKind,
    local: Option<(&Path, &Path)>,
    mut normalize_path: impl FnMut(&mut PathBuf) -> bool,
) -> Option<Vec<FileReport>> {
    let bytes = read_bounded(output, MAX_REPORT_BYTES).ok()?;
    let mut files = if kind == RunnerKind::Cypress {
        let mut files = Vec::new();
        for line in bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            files.extend(parse_report(line).ok()?.files);
        }
        files
    } else {
        parse_report(&bytes).ok()?.files
    };
    files.retain_mut(|file| {
        if !normalize_path(&mut file.path) || !invocation.includes_file(&file.path) {
            return false;
        }
        let load_failed = file.failed && file.tests.is_empty();
        file.tests.retain_mut(|test| {
            let included = invocation.includes(&file.path, &test.names);
            if included {
                normalize_test(&file.path, test, local);
            }
            included
        });
        if invocation.names.is_empty() || load_failed {
            return true;
        }
        file.failed = file.tests.iter().any(|test| test.status == Status::Failed);
        if !file.failed {
            file.message = None;
        }
        !file.tests.is_empty()
    });
    Some(files)
}

fn canonicalize(file: &mut PathBuf) {
    if let Ok(canonical) = file.canonicalize() {
        *file = canonical;
    }
}

fn normalize_locations(file: &Path, test: &mut TestReport, local: bool) {
    for failure in test.failures.iter_mut().chain(
        test.projects
            .iter_mut()
            .flat_map(|project| &mut project.failures),
    ) {
        if let Some(location) = &mut failure.location {
            // The fallback and the primary stack location refer to the test file.
            location.file = file.to_owned();
        }
        if local {
            for location in failure
                .stack
                .iter_mut()
                .filter_map(|frame| frame.location.as_mut())
            {
                // A dependency remains a library frame when its path contains a symlink.
                if !location
                    .file
                    .components()
                    .any(|part| part.as_os_str() == "node_modules")
                {
                    canonicalize(&mut location.file);
                }
            }
        }
    }
}

fn normalize_test(file: &Path, test: &mut TestReport, local: Option<(&Path, &Path)>) {
    normalize_locations(file, test, local.is_some());
    for project in &mut test.projects {
        project.attachments.retain_mut(|attachment| {
            let Some((root, cwd)) = local else {
                return false;
            };
            let Ok(path) = cwd.join(&attachment.path).canonicalize() else {
                return false;
            };
            if !path.starts_with(root) || !path.is_file() {
                return false;
            }
            attachment.path = path;
            true
        });
    }
}

impl Invocation {
    fn includes_file(&self, file: &Path) -> bool {
        self.file.as_deref().is_none_or(|path| path == file)
    }

    fn includes(&self, file: &Path, names: &[String]) -> bool {
        self.includes_file(file)
            && (self.names.is_empty() || self.names.iter().any(|chain| chain == names))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_named_report_derives_file_failure_from_retained_tests() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("spec.js");
        let output = temp.path().join("result.json");
        fs::write(
            &output,
            json!({
                "testResults": [{
                    "name": file, "status": "failed",
                    "assertionResults": [
                        {"title": "passing", "status": "passed"},
                        {"title": "failing", "status": "failed"}
                    ]
                }]
            })
            .to_string(),
        )
        .unwrap();
        for (title, expected) in [("passing", false), ("failing", true)] {
            let files = read_report(
                &output,
                &Invocation {
                    file: Some(file.clone()),
                    names: vec![vec![title.into()]],
                    projects: None,
                },
                RunnerKind::Playwright,
                (temp.path(), temp.path()),
            )
            .unwrap();
            assert_eq!(files[0].tests.len(), 1);
            assert_eq!(files[0].tests[0].names, [title]);
            assert_eq!(files[0].failed, expected, "{title}: {files:?}");
        }
    }

    #[test]
    fn local_stack_paths_follow_symlinks_and_remote_stack_paths_keep_their_spelling() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("project");
        fs::create_dir(&root).unwrap();
        let helper = root.join("helper.js");
        fs::write(&helper, "throw new Error();").unwrap();
        let alias = root.with_file_name("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let reported = alias.join("helper.js");
        let file = root.join("example.test.js");
        let output = json!({
            "testResults": [{
                "name": file,
                "status": "failed",
                "assertionResults": [{
                    "title": "fails",
                    "status": "failed",
                    "failureMessages": [format!("failed\n    at {}:1:1", reported.display())],
                }],
            }]
        });

        for (local, expected) in [(true, helper), (false, reported)] {
            let mut report = parse_report(output.to_string().as_bytes()).unwrap();
            let test = &mut report.files[0].tests[0];
            normalize_locations(&file, test, local);
            assert_eq!(
                test.failures[0].stack[0].location.as_ref().unwrap().file,
                expected
            );
        }
    }
}
