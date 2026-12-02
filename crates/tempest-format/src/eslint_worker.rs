use std::{
    collections::{HashMap, VecDeque},
    env,
    ffi::{OsStr, OsString},
    fmt,
    io::{self, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tempest_process::{Spec, find_executable_in};

use crate::{
    EslintConfig, Formatted, Severity, Tool, Unavailable, discover,
    discovery::project_file,
    eslint::{LintReport, Message, lint_report},
    eslint_config::{ConfigSources, config_sources},
    trimmed_edit,
};

pub(crate) mod transport;
use transport::Transport;

const SCRIPT: &str = include_str!("eslint_worker.js");
const WATCHDOGS: Watchdogs = Watchdogs {
    cold: Duration::from_secs(60),
    warm: Duration::from_secs(30),
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub struct EslintPosition {
    pub line: usize,
    pub column: usize,
}

/// Diagnostic coordinates are zero-based, with columns in UTF-16 code units.
#[derive(Debug, Deserialize, Eq, PartialEq)]
pub struct EslintDiagnostic {
    pub start: EslintPosition,
    pub end: EslintPosition,
    #[serde(deserialize_with = "severity")]
    pub severity: Severity,
    pub message: String,
    pub rule: Option<String>,
    pub fatal: bool,
}

fn severity<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Severity, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum WireSeverity {
        Warning,
        Error,
    }
    Ok(match WireSeverity::deserialize(input)? {
        WireSeverity::Warning => Severity::Warning,
        WireSeverity::Error => Severity::Error,
    })
}

#[derive(Debug, Deserialize, Eq, PartialEq)]
pub struct EslintReport {
    pub ignored: bool,
    pub diagnostics: Vec<EslintDiagnostic>,
}

#[derive(Debug)]
pub struct EslintFix {
    pub formatted: Formatted,
    pub remaining: EslintReport,
}

#[derive(Debug)]
pub enum EslintWorkerError {
    Unavailable(Unavailable),
    NotConfigured,
    TimedOut,
    Superseded,
    Failed(String),
    Stopped(String),
}

impl fmt::Display for EslintWorkerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => reason.fmt(f),
            Self::NotConfigured => f.write_str("ESLint is not configured"),
            Self::TimedOut => f.write_str("ESLint timed out"),
            Self::Superseded => f.write_str("A newer ESLint request replaced this lint"),
            Self::Failed(reason) => f.write_str(reason),
            Self::Stopped(reason) => write!(f, "ESLint stopped: {reason}"),
        }
    }
}

impl std::error::Error for EslintWorkerError {}

/// One ESLint worker per trusted project. Run synchronous requests off the UI thread.
pub struct EslintWorker {
    root: PathBuf,
    shared: Arc<Mutex<Mailbox>>,
    wake: UnixStream,
    driver: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Default)]
struct Mailbox {
    queue: VecDeque<Job>,
    shutdown: Option<bool>,
    stopped: Option<String>,
    pid: Option<u32>,
    config_revision: u64,
    on_stop: Option<Box<dyn FnOnce(String) + Send>>,
    #[cfg(test)]
    idle_waits: usize,
}

struct Job {
    operation: Operation,
    file: PathBuf,
    text: String,
    queued: Instant,
    timeout: Duration,
    result: mpsc::Sender<Result<WireReply, EslintWorkerError>>,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Operation {
    Lint,
    Actions,
    Fix,
    Style,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireRequest<'a> {
    id: u64,
    op: Operation,
    root: &'a Path,
    file: &'a Path,
    text: &'a str,
    cwd: &'a Path,
    config: EslintConfig,
    config_file: &'a Path,
    reset: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct WireReply {
    id: u64,
    #[serde(default)]
    ready: bool,
    report: EslintReport,
    output: Option<String>,
    messages: Option<Vec<Message>>,
    style: Option<EslintStyle>,
}

impl transport::Reply for WireReply {
    const TOOL: &str = "ESLint";

    fn id(&self) -> u64 {
        self.id
    }
}

#[derive(Clone, Copy)]
struct Watchdogs {
    cold: Duration,
    warm: Duration,
}

impl EslintWorker {
    pub fn spawn(
        project_root: &Path,
        trusted: bool,
        path_env: Option<&OsStr>,
    ) -> Result<Self, EslintWorkerError> {
        let root = trusted_root(project_root, trusted)?;
        let path_env = path_env
            .map(OsStr::to_owned)
            .or_else(|| env::var_os("PATH"))
            .unwrap_or_default();
        let program = find_executable_in(OsStr::new("node"), &path_env, &root)
            .ok_or(EslintWorkerError::Unavailable(Unavailable::NodeMissing))?;
        let spec = Spec {
            program,
            args: vec!["-e".into(), SCRIPT.into()],
            cwd: root.clone(),
            env: vec![("PATH".into(), path_env)],
            env_remove: vec![],
        };
        Self::start(root, spec, WATCHDOGS)
    }

    /// Inject the program, arguments, cwd and environment for a protocol peer.
    pub fn spawn_with_command(
        project_root: &Path,
        trusted: bool,
        command: Spec,
    ) -> Result<Self, EslintWorkerError> {
        Self::start(trusted_root(project_root, trusted)?, command, WATCHDOGS)
    }

    fn start(root: PathBuf, spec: Spec, watchdogs: Watchdogs) -> Result<Self, EslintWorkerError> {
        let failed = |error| EslintWorkerError::Failed(format!("Could not start ESLint: {error}"));
        let (wake, signal) = UnixStream::pair().map_err(failed)?;
        wake.set_nonblocking(true).map_err(failed)?;
        signal.set_nonblocking(true).map_err(failed)?;
        let child = Transport::spawn(&spec).map_err(failed)?;
        let shared = Arc::new(Mutex::new(Mailbox {
            pid: Some(child.pid()),
            ..Mailbox::default()
        }));
        let service = Driver {
            root: root.clone(),
            path_env: spec
                .env
                .iter()
                .rfind(|(key, _)| key == "PATH")
                .map(|(_, path)| path.clone()),
            shared: Arc::clone(&shared),
            wake: signal,
            child,
            watchdogs,
            warmed: HashMap::new(),
            next_id: 1,
        };
        let driver = thread::Builder::new()
            .name("tempest-eslint".into())
            .spawn(move || service.supervise(&spec))
            .map_err(failed)?;
        Ok(Self {
            root,
            shared,
            wake,
            driver: Mutex::new(Some(driver)),
        })
    }

    pub fn pid(&self) -> Option<u32> {
        self.shared.lock().unwrap().pid
    }

    pub fn stopped_reason(&self) -> Option<String> {
        self.shared.lock().unwrap().stopped.clone()
    }

    /// Subscribe to the terminal failure of this worker after restart attempts.
    pub fn on_stop(&self, notify: impl FnOnce(String) + Send + 'static) {
        let mut shared = self.shared.lock().unwrap();
        if let Some(reason) = shared.stopped.clone() {
            drop(shared);
            notify(reason);
        } else {
            shared.on_stop = Some(Box::new(notify));
        }
    }

    /// Invalidate cached config on the next request after an editor save.
    pub fn invalidate_config(&self) {
        let mut shared = self.shared.lock().unwrap();
        shared.config_revision = shared.config_revision.wrapping_add(1);
    }

    /// The timeout bounds the caller's wait. The worker continues an in-flight lint.
    pub fn lint(
        &self,
        file: &Path,
        text: &str,
        timeout: Duration,
    ) -> Result<EslintReport, EslintWorkerError> {
        self.request(Operation::Lint, file, text, timeout)
            .map(|reply| reply.report)
    }

    /// Lint the picker snapshot and retain the fixes and suggestions ESLint provides.
    pub fn lint_actions(
        &self,
        file: &Path,
        text: &str,
        timeout: Duration,
    ) -> Result<LintReport, EslintWorkerError> {
        let reply = self.request(Operation::Actions, file, text, timeout)?;
        if reply.report.ignored {
            return Ok(LintReport {
                ignored: true,
                ..LintReport::default()
            });
        }
        let messages = reply.messages.ok_or_else(|| {
            EslintWorkerError::Failed(reply.report.diagnostics.into_iter().next().map_or_else(
                || "ESLint worker did not return action messages".into(),
                |diagnostic| diagnostic.message,
            ))
        })?;
        lint_report(messages, text).map_err(|error| EslintWorkerError::Failed(error.to_string()))
    }

    /// Diagnostics are positioned in the returned text. Apply its snapshot as line
    /// hunks if unchanged lines carry editor state such as breakpoints.
    pub fn fix(
        &self,
        file: &Path,
        text: &str,
        timeout: Duration,
    ) -> Result<EslintFix, EslintWorkerError> {
        let reply = self.request(Operation::Fix, file, text, timeout)?;
        Ok(EslintFix {
            formatted: trimmed_edit(text, reply.output.as_deref().unwrap_or(text)),
            remaining: reply.report,
        })
    }

    fn request(
        &self,
        operation: Operation,
        file: &Path,
        text: &str,
        timeout: Duration,
    ) -> Result<WireReply, EslintWorkerError> {
        let started = Instant::now();
        let file = project_file(&self.root, file).map_err(EslintWorkerError::Unavailable)?;
        let (result, reply) = mpsc::channel();
        self.enqueue(Job {
            operation,
            file,
            text: text.into(),
            queued: started,
            timeout,
            result,
        })?;
        reply
            .recv_timeout(timeout.saturating_sub(started.elapsed()))
            .unwrap_or_else(|error| {
                Err(match error {
                    mpsc::RecvTimeoutError::Timeout => EslintWorkerError::TimedOut,
                    mpsc::RecvTimeoutError::Disconnected => {
                        EslintWorkerError::Stopped("worker disconnected".into())
                    }
                })
            })
    }

    fn enqueue(&self, job: Job) -> Result<(), EslintWorkerError> {
        let mut shared = self.shared.lock().unwrap();
        if let Some(reason) = &shared.stopped {
            return Err(EslintWorkerError::Stopped(reason.clone()));
        }
        if shared.shutdown.is_some() {
            return Err(shut_down());
        }
        if job.operation == Operation::Lint {
            shared.queue.retain(|pending| {
                let replaced = pending.operation == Operation::Lint && pending.file == job.file;
                if replaced {
                    let _ = pending.result.send(Err(EslintWorkerError::Superseded));
                }
                !replaced
            });
        }
        shared.queue.push_back(job);
        drop(shared);
        self.notify();
        Ok(())
    }

    /// Close stdin, allow a short grace period, then kill and reap the group.
    pub fn shutdown(&self) {
        self.stop(true);
    }

    fn stop(&self, graceful: bool) {
        self.shared.lock().unwrap().shutdown.get_or_insert(graceful);
        self.notify();
        if let Some(driver) = self.driver.lock().unwrap().take() {
            let _ = driver.join();
        }
    }

    fn notify(&self) {
        // A full socket already has a pending wake.
        let _ = (&self.wake).write(&[1]);
    }

    /// Read the trusted document's effective rules without linting its text.
    pub fn style(
        &self,
        document: &crate::Document<'_>,
        timeout: Duration,
    ) -> Result<EslintStyle, EslintWorkerError> {
        let root = trusted_root(document.project_root, document.trusted)?;
        if root != self.root {
            return Err(EslintWorkerError::Unavailable(Unavailable::OutsideProject));
        }
        let file = project_file(&root, document.path).map_err(EslintWorkerError::Unavailable)?;
        crate::discovery::discover_in_project(
            Tool::Eslint,
            &root,
            &file,
            document.trusted,
            document.path_env,
        )
        .map_err(EslintWorkerError::Unavailable)?;
        let reply = self.request(Operation::Style, &file, "", timeout)?;
        reply.style.ok_or_else(|| {
            EslintWorkerError::Failed(reply.report.diagnostics.into_iter().next().map_or_else(
                || "ESLint worker did not return style rules".into(),
                |diagnostic| diagnostic.message,
            ))
        })
    }
}

impl Drop for EslintWorker {
    fn drop(&mut self) {
        self.stop(false);
    }
}

fn trusted_root(root: &Path, trusted: bool) -> Result<PathBuf, EslintWorkerError> {
    if !trusted {
        return Err(EslintWorkerError::Unavailable(Unavailable::Untrusted));
    }
    root.canonicalize()
        .map_err(|_| EslintWorkerError::Unavailable(Unavailable::OutsideProject))
}

fn shut_down() -> EslintWorkerError {
    EslintWorkerError::Stopped("worker shut down".into())
}

fn worker_log(message: fmt::Arguments<'_>) {
    let _ = writeln!(io::stderr().lock(), "tempest-eslint: {message}");
}

struct Driver {
    root: PathBuf,
    path_env: Option<OsString>,
    shared: Arc<Mutex<Mailbox>>,
    wake: UnixStream,
    child: Transport,
    watchdogs: Watchdogs,
    warmed: HashMap<(PathBuf, EslintConfig), (u64, ConfigSources)>,
    next_id: u64,
}

enum Exit {
    Shutdown(bool),
    Failed(String, Option<Job>),
}

impl Driver {
    fn supervise(mut self, spec: &Spec) {
        let mut restarted = false;
        let stop_reason = loop {
            let (reason, job) = match self.serve() {
                Exit::Shutdown(graceful) => {
                    self.child.finish(&mut self.wake, graceful);
                    break None;
                }
                Exit::Failed(reason, job) => (reason, job),
            };
            let pid = self.child.pid();
            let status = self.child.finish(&mut self.wake, false);
            self.shared.lock().unwrap().pid = None;
            if restarted {
                worker_log(format_args!(
                    "worker {pid} stopped after restarting: {reason} ({status:?})"
                ));
                if let Some(job) = job {
                    let _ = job
                        .result
                        .send(Err(EslintWorkerError::Stopped(reason.clone())));
                }
                break Some(reason);
            }
            let idle = job.is_none();
            if let Some(job) = job {
                let _ = job
                    .result
                    .send(Err(EslintWorkerError::Failed(reason.clone())));
            }
            if idle {
                match self.wait_for_request() {
                    Ok(true) => {}
                    Ok(false) => break None,
                    Err(error) => break Some(format!("Could not wait to restart ESLint: {error}")),
                }
            } else if self.shared.lock().unwrap().shutdown.is_some() {
                break None;
            }
            worker_log(format_args!(
                "restarting worker {pid}: {reason} ({status:?})"
            ));
            match Transport::spawn(spec) {
                Ok(child) => {
                    self.shared.lock().unwrap().pid = Some(child.pid());
                    self.child = child;
                    self.warmed.clear();
                    restarted = true;
                }
                Err(error) => {
                    let reason = format!("Could not restart ESLint after {reason}: {error}");
                    worker_log(format_args!("{reason}"));
                    break Some(reason);
                }
            }
        };
        let mut shared = self.shared.lock().unwrap();
        shared.pid = None;
        shared.stopped = stop_reason.clone();
        while let Some(job) = shared.queue.pop_front() {
            let error = shared.stopped.as_ref().map_or_else(shut_down, |reason| {
                EslintWorkerError::Stopped(reason.clone())
            });
            let _ = job.result.send(Err(error));
        }
        if let (Some(reason), Some(notify)) = (stop_reason, shared.on_stop.take()) {
            drop(shared);
            notify(reason);
        }
    }

    fn wait_for_request(&mut self) -> io::Result<bool> {
        loop {
            {
                let shared = self.shared.lock().unwrap();
                if shared.shutdown.is_some() {
                    return Ok(false);
                }
                if !shared.queue.is_empty() {
                    return Ok(true);
                }
            }
            transport::wait_for_wake(&mut self.wake)?;
        }
    }

    fn serve(&mut self) -> Exit {
        loop {
            let (job, revision) = {
                let mut shared = self.shared.lock().unwrap();
                if let Some(graceful) = shared.shutdown {
                    return Exit::Shutdown(graceful);
                }
                (shared.queue.pop_front(), shared.config_revision)
            };
            if let Some(job) = job {
                if let Some(exit) = self.run(job, revision) {
                    return exit;
                }
            } else {
                #[cfg(test)]
                {
                    self.shared.lock().unwrap().idle_waits += 1;
                }
                if let Err(reason) = self.poll(&mut &[][..], None, None) {
                    return Exit::Failed(reason, None);
                }
            }
        }
    }

    fn run(&mut self, job: Job, revision: u64) -> Option<Exit> {
        if job.queued.elapsed() >= job.timeout {
            let _ = job.result.send(Err(EslintWorkerError::TimedOut));
            return None;
        }
        let Some(config) = config_sources(&self.root, &job.file) else {
            let _ = job.result.send(Err(EslintWorkerError::NotConfigured));
            return None;
        };
        let tool = match discover(
            Tool::Eslint,
            &self.root,
            &job.file,
            true,
            self.path_env.as_deref(),
        ) {
            Ok(tool) => tool,
            Err(reason) => {
                let _ = job.result.send(Err(EslintWorkerError::Unavailable(reason)));
                return None;
            }
        };
        let key = (tool.cwd, config.kind);
        let warm = self
            .warmed
            .get(&key)
            .is_some_and(|(previous_revision, previous)| {
                *previous_revision == revision && previous == &config
            });
        let id = self.next_id;
        self.next_id += 1;
        let request = WireRequest {
            id,
            op: job.operation,
            root: &self.root,
            file: &job.file,
            text: &job.text,
            cwd: &key.0,
            config: config.kind,
            config_file: &config.config_file,
            reset: !warm,
        };
        let mut bytes = match serde_json::to_vec(&request) {
            Ok(bytes) => bytes,
            Err(error) => {
                let _ = job
                    .result
                    .send(Err(EslintWorkerError::Failed(error.to_string())));
                return None;
            }
        };
        bytes.push(b'\n');
        if job.queued.elapsed() >= job.timeout {
            let _ = job.result.send(Err(EslintWorkerError::TimedOut));
            return None;
        }
        let mut bytes = bytes.as_slice();
        let watchdog = if warm {
            self.watchdogs.warm
        } else {
            self.watchdogs.cold
        };
        let started = Instant::now();
        loop {
            if let Some(graceful) = self.shared.lock().unwrap().shutdown {
                let _ = job.result.send(Err(shut_down()));
                return Some(Exit::Shutdown(graceful));
            }
            let remaining = watchdog.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Some(Exit::Failed(
                    "ESLint hang watchdog expired".into(),
                    Some(job),
                ));
            }
            match self.poll(&mut bytes, Some(id), Some(remaining)) {
                Ok(Some(reply)) => {
                    if reply.ready {
                        self.warmed.insert(key, (revision, config));
                    } else {
                        self.warmed.remove(&key);
                    }
                    let _ = job.result.send(Ok(reply));
                    return None;
                }
                Ok(None) => {}
                Err(reason) => return Some(Exit::Failed(reason, Some(job))),
            }
        }
    }

    fn poll(
        &mut self,
        send: &mut &[u8],
        id: Option<u64>,
        wait: Option<Duration>,
    ) -> Result<Option<WireReply>, String> {
        let reply = self
            .child
            .poll(&mut self.wake, send, id, wait)
            .map_err(|e| e.to_string())?;
        if reply.is_none() && self.child.exited().map_err(|e| e.to_string())? {
            return Err("ESLint worker exited unexpectedly".into());
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests;

#[derive(Debug, Deserialize)]
pub struct EslintStyle {
    pub rules: serde_json::Value,
    pub config_file: Option<PathBuf>,
}
