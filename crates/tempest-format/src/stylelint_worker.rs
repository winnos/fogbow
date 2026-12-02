use std::{
    env,
    ffi::{OsStr, OsString},
    fmt,
    io::{self, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tempest_process::{Spec, find_executable_in};

use crate::{
    Tool, Unavailable,
    discovery::{discover_in_project, project_file},
    eslint_worker::transport::{Reply, Transport, wait_for_wake},
    stylelint_config::config_in_project,
};

const SCRIPT: &str = include_str!("stylelint_worker.js");
const WATCHDOG: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub struct StylelintPosition {
    pub line: usize,
    pub column: usize,
}

/// Coordinates are zero-based with UTF-16 columns.
#[derive(Debug, Deserialize, Eq, PartialEq)]
pub struct StylelintDiagnostic {
    pub start: StylelintPosition,
    pub end: StylelintPosition,
    pub severity: StylelintSeverity,
    pub message: String,
    pub rule: Option<String>,
    pub fix: Option<StylelintFix>,
}

/// A half-open range of document-global UTF-16 code units in the submitted text.
#[derive(Debug, Deserialize, Eq, PartialEq)]
pub struct StylelintFix {
    pub text: String,
    pub range: [usize; 2],
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum StylelintSeverity {
    Warning,
    Error,
}

#[derive(Debug)]
pub enum StylelintWorkerError {
    Unavailable(Unavailable),
    Failed(io::Error),
    Stopped,
}

impl fmt::Display for StylelintWorkerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => reason.fmt(f),
            Self::Failed(error) => write!(f, "Stylelint worker failed: {error}"),
            Self::Stopped => f.write_str("Stylelint worker stopped"),
        }
    }
}

impl std::error::Error for StylelintWorkerError {}

type LintResult = Result<Vec<StylelintDiagnostic>, StylelintWorkerError>;

/// Lint snapshots on a single worker thread. Node is launched on the first
/// request that has both a project configuration and a local installation.
pub struct StylelintWorker {
    jobs: mpsc::Sender<Job>,
    wake: Arc<UnixStream>,
    state: Arc<State>,
}

/// Dropping this handle cancels just its fix, even if it is still queued.
pub struct StylelintFixCancellation {
    cancelled: Arc<AtomicBool>,
    wake: Arc<UnixStream>,
}

impl Drop for StylelintFixCancellation {
    fn drop(&mut self) {
        self.cancelled.store(true, Relaxed);
        let _ = (&*self.wake).write(&[1]);
    }
}

#[derive(Default)]
struct State {
    stop: AtomicBool,
    pid: AtomicU32,
}

struct Job {
    file: PathBuf,
    text: String,
    mode: Mode,
    cancelled: Option<Arc<AtomicBool>>,
    done: Box<dyn FnOnce(Result<Response, StylelintWorkerError>) + Send>,
}

impl Job {
    fn cancelled(&self) -> bool {
        self.cancelled
            .as_ref()
            .is_some_and(|flag| flag.load(Relaxed))
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Lint,
    Inspect,
    Fix,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Request<'a> {
    id: u64,
    file: &'a Path,
    text: &'a str,
    root: &'a Path,
    opened_root: &'a Path,
    cwd: &'a Path,
    modules: &'a Path,
    config_file: &'a Path,
    mode: Mode,
}

#[derive(Default, Deserialize)]
struct Response {
    id: u64,
    diagnostics: Vec<StylelintDiagnostic>,
    code: Option<String>,
    error: Option<String>,
}

impl Reply for Response {
    const TOOL: &str = "Stylelint";

    fn id(&self) -> u64 {
        self.id
    }
}

impl StylelintWorker {
    /// `exited` runs after the worker's process group has been killed and reaped.
    pub fn spawn(
        project_root: &Path,
        trusted: bool,
        path_env: Option<&OsStr>,
        exited: impl FnOnce() + Send + 'static,
    ) -> Result<Self, StylelintWorkerError> {
        Self::start(project_root, trusted, path_env, None, WATCHDOG, exited)
    }

    /// Inject a protocol peer while retaining normal discovery and trust checks.
    pub fn spawn_with_command(
        project_root: &Path,
        trusted: bool,
        command: Spec,
        exited: impl FnOnce() + Send + 'static,
    ) -> Result<Self, StylelintWorkerError> {
        let path = command
            .env
            .iter()
            .rfind(|(name, _)| name == "PATH")
            .map(|(_, path)| path.clone());
        Self::start(
            project_root,
            trusted,
            path.as_deref(),
            Some(command),
            WATCHDOG,
            exited,
        )
    }

    fn start(
        project_root: &Path,
        trusted: bool,
        path_env: Option<&OsStr>,
        command: Option<Spec>,
        watchdog: Duration,
        exited: impl FnOnce() + Send + 'static,
    ) -> Result<Self, StylelintWorkerError> {
        if !trusted {
            return Err(StylelintWorkerError::Unavailable(Unavailable::Untrusted));
        }
        let root = project_root
            .canonicalize()
            .map_err(|_| StylelintWorkerError::Unavailable(Unavailable::OutsideProject))?;
        let opened_root = std::path::absolute(project_root)
            .map_err(|_| StylelintWorkerError::Unavailable(Unavailable::OutsideProject))?;
        let (wake, signal) = UnixStream::pair().map_err(StylelintWorkerError::Failed)?;
        wake.set_nonblocking(true)
            .map_err(StylelintWorkerError::Failed)?;
        signal
            .set_nonblocking(true)
            .map_err(StylelintWorkerError::Failed)?;
        let (jobs, receive) = mpsc::channel();
        let state = Arc::new(State::default());
        let worker = Driver {
            root,
            opened_root,
            path_env: path_env
                .map(OsStr::to_owned)
                .or_else(|| env::var_os("PATH"))
                .unwrap_or_default(),
            command,
            watchdog,
            wake: signal,
            state: Arc::clone(&state),
            child: None,
            failures: 0,
            next_id: 1,
        };
        thread::Builder::new()
            .name("tempest-stylelint".into())
            .spawn(move || {
                worker.serve(receive);
                exited();
            })
            .map_err(StylelintWorkerError::Failed)?;
        Ok(Self {
            jobs,
            wake: Arc::new(wake),
            state,
        })
    }

    pub fn pid(&self) -> Option<u32> {
        let pid = self.state.pid.load(Relaxed);
        (pid != 0).then_some(pid)
    }

    pub fn lint(
        &self,
        file: PathBuf,
        text: String,
        done: impl FnOnce(LintResult) + Send + 'static,
    ) {
        self.submit(file, text, Mode::Lint, None, |result| {
            done(result.map(|response| response.diagnostics));
        });
    }

    pub fn inspect(
        &self,
        file: PathBuf,
        text: String,
        done: impl FnOnce(LintResult) + Send + 'static,
    ) {
        self.submit(file, text, Mode::Inspect, None, |result| {
            done(result.map(|response| response.diagnostics));
        });
    }

    pub fn fix(
        &self,
        file: PathBuf,
        text: String,
        done: impl FnOnce(Result<Option<String>, StylelintWorkerError>) + Send + 'static,
    ) {
        self.submit_fix(file, text, None, done);
    }

    pub fn fix_cancellable(
        &self,
        file: PathBuf,
        text: String,
        done: impl FnOnce(Result<Option<String>, StylelintWorkerError>) + Send + 'static,
    ) -> StylelintFixCancellation {
        let cancelled = Arc::new(AtomicBool::new(false));
        self.submit_fix(file, text, Some(cancelled.clone()), done);
        StylelintFixCancellation {
            cancelled,
            wake: self.wake.clone(),
        }
    }

    fn submit_fix(
        &self,
        file: PathBuf,
        text: String,
        cancelled: Option<Arc<AtomicBool>>,
        done: impl FnOnce(Result<Option<String>, StylelintWorkerError>) + Send + 'static,
    ) {
        self.submit(file, text, Mode::Fix, cancelled, |result| {
            done(result.and_then(|response| {
                if let Some(error) = response.error {
                    Err(StylelintWorkerError::Failed(io::Error::other(error)))
                } else {
                    Ok(response.code)
                }
            }));
        });
    }

    fn submit(
        &self,
        file: PathBuf,
        text: String,
        mode: Mode,
        cancelled: Option<Arc<AtomicBool>>,
        done: impl FnOnce(Result<Response, StylelintWorkerError>) + Send + 'static,
    ) {
        let job = Job {
            file,
            text,
            mode,
            cancelled,
            done: Box::new(done),
        };
        match self.jobs.send(job) {
            Ok(()) => self.notify(),
            Err(error) => (error.0.done)(Err(StylelintWorkerError::Stopped)),
        }
    }

    fn notify(&self) {
        // A full socket already has a pending wake.
        let _ = (&*self.wake).write(&[1]);
    }
}

impl Drop for StylelintWorker {
    fn drop(&mut self) {
        self.state.stop.store(true, Relaxed);
        self.notify();
    }
}

struct Driver {
    root: PathBuf,
    opened_root: PathBuf,
    path_env: OsString,
    command: Option<Spec>,
    watchdog: Duration,
    wake: UnixStream,
    state: Arc<State>,
    child: Option<Transport<Response>>,
    failures: u8,
    next_id: u64,
}

impl Driver {
    fn serve(mut self, jobs: mpsc::Receiver<Job>) {
        while !self.state.stop.load(Relaxed) {
            match jobs.try_recv() {
                Ok(job) => {
                    let result = self.request(&job);
                    (job.done)(result);
                }
                Err(mpsc::TryRecvError::Empty) => {
                    let waited = match self.child.as_mut() {
                        Some(child) => child
                            .poll(&mut self.wake, &mut &[][..], None, None)
                            .and_then(|_| child_has_exited(child)),
                        None => wait_for_wake(&mut self.wake),
                    };
                    if let Err(error) = waited {
                        self.child_failed(&error);
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        self.finish_child(true);
        for job in jobs.try_iter() {
            (job.done)(Err(StylelintWorkerError::Stopped));
        }
    }

    fn request(&mut self, job: &Job) -> Result<Response, StylelintWorkerError> {
        if job.cancelled() {
            return Err(StylelintWorkerError::Stopped);
        }
        let unavailable = StylelintWorkerError::Unavailable;
        let file = project_file(&self.root, &job.file).map_err(unavailable)?;
        let Some(config_file) = config_in_project(&self.root, &file) else {
            return Ok(Response::default());
        };
        let (tool, modules) = discover_in_project(
            Tool::Stylelint,
            &self.root,
            &file,
            true,
            Some(&self.path_env),
        )
        .map_err(unavailable)?;
        if self.failures >= 2 {
            return Err(StylelintWorkerError::Stopped);
        }
        let id = self.next_id;
        self.next_id += 1;
        let request = Request {
            id,
            file: &file,
            text: &job.text,
            root: &self.root,
            opened_root: &self.opened_root,
            cwd: &tool.cwd,
            modules: &modules,
            config_file: &config_file,
            mode: job.mode,
        };
        let mut bytes = serde_json::to_vec(&request)
            .map_err(|error| StylelintWorkerError::Failed(error.into()))?;
        bytes.push(b'\n');
        loop {
            if self.state.stop.load(Relaxed) || job.cancelled() {
                return Err(StylelintWorkerError::Stopped);
            }
            match self.exchange(id, &bytes, job) {
                Ok(response) => return Ok(response),
                Err(_) if self.state.stop.load(Relaxed) => {
                    return Err(StylelintWorkerError::Stopped);
                }
                Err(_) if job.cancelled() => {
                    // Reap the blocked child before running the next queued job.
                    self.finish_child(false);
                    return Err(StylelintWorkerError::Stopped);
                }
                Err(error) => {
                    self.child_failed(&error);
                    if self.failures >= 2 {
                        return Err(StylelintWorkerError::Failed(error));
                    }
                }
            }
        }
    }

    fn exchange(&mut self, id: u64, mut bytes: &[u8], job: &Job) -> io::Result<Response> {
        if self.child.is_none() {
            let default_command;
            let command = if let Some(command) = &self.command {
                command
            } else {
                default_command = Spec {
                    program: find_executable_in(OsStr::new("node"), &self.path_env, &self.root)
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::NotFound,
                                Unavailable::NodeMissing.to_string(),
                            )
                        })?,
                    args: vec!["-e".into(), SCRIPT.into()],
                    cwd: self.root.clone(),
                    env: vec![("PATH".into(), self.path_env.clone())],
                    env_remove: vec![],
                };
                &default_command
            };
            let child = Transport::spawn(command)?;
            self.state.pid.store(child.pid(), Relaxed);
            self.child = Some(child);
        }
        let child = self
            .child
            .as_mut()
            .expect("Stylelint transport initialized");
        let started = Instant::now();
        while !self.state.stop.load(Relaxed) && !job.cancelled() {
            let remaining = self.watchdog.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "hang watchdog expired",
                ));
            }
            if let Some(response) =
                child.poll(&mut self.wake, &mut bytes, Some(id), Some(remaining))?
            {
                return Ok(response);
            }
            child_has_exited(child)?;
        }
        Err(io::ErrorKind::Interrupted.into())
    }

    fn child_failed(&mut self, error: &io::Error) {
        self.failures = self.failures.saturating_add(1);
        eprintln!("tempest-stylelint: {error}");
        self.finish_child(false);
    }

    fn finish_child(&mut self, graceful: bool) {
        if let Some(mut child) = self.child.take() {
            child.finish(&mut self.wake, graceful);
            self.state.pid.store(0, Relaxed);
        }
    }
}

fn child_has_exited(child: &Transport<Response>) -> io::Result<()> {
    if child.exited()? {
        Err(io::Error::other("worker exited unexpectedly"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
