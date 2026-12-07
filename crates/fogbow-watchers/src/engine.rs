use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

use fogbow_process::{Event, ExitStatus, Running, Spec, Stream};
use fogbow_project::{
    ChangeKind, ProjectChange, ProjectEvent, ProjectWatcher, TrustStore, jsonc::ConfigError,
};
use sha2::{Digest, Sha256};

use crate::{
    Problem, WatchersError,
    config::{self, CONFIG_PATH, CompiledRule},
    filter::Filter,
    lines::Lines,
    macros,
};

const POLL: Duration = Duration::from_millis(10);
const MAX_PROBLEMS: usize = 512;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Failure {
    ProgramNotFound,
    Spawn(String),
    BadCwd(PathBuf),
    UnresolvedMacro(String),
}

#[derive(Debug)]
pub enum WatcherEvent {
    Started {
        rule: String,
        file: Option<PathBuf>,
        paths: Vec<PathBuf>,
    },
    Output {
        rule: String,
        stream: Stream,
        bytes: Vec<u8>,
    },
    Finished {
        rule: String,
        status: Option<ExitStatus>,
        problems: Vec<Problem>,
    },
    Stopped {
        rule: String,
    },
    Disabled {
        rule: String,
        failure: Failure,
    },
    Refused {
        rule: String,
    },
    RulesReloaded(Result<usize, ConfigError>),
}

type Disabled = Arc<Mutex<BTreeSet<String>>>;
type JobPids = Arc<Mutex<BTreeMap<String, u32>>>;
type Notify = Box<dyn Fn() + Send>;

struct Events {
    sender: Sender<WatcherEvent>,
    notify: Option<Notify>,
}

impl Events {
    fn send(&self, event: WatcherEvent) {
        if self.sender.send(event).is_ok()
            && let Some(notify) = &self.notify
        {
            notify();
        }
    }
}

pub struct Watchers {
    _watcher: Option<ProjectWatcher>,
    stopped: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    disabled: Disabled,
    job_pids: JobPids,
    events: Receiver<WatcherEvent>,
}

impl Watchers {
    /// Creates its own ProjectWatcher and waits for its registration.
    pub fn start(root: &Path, trust: &TrustStore, path_env: &OsStr) -> Result<Self, WatchersError> {
        let rules = config::read(root, trust.directory())?;
        let root = std::path::absolute(root).map_err(WatchersError::Io)?;
        let (sender, changes) = mpsc::channel();
        let (setup, ready) = mpsc::channel();
        let mut setup = Some(setup);
        let watcher = ProjectWatcher::new(&root, move |result| {
            if let Some(setup) = setup.take() {
                // ProjectWatcher publishes an empty batch after registration.
                let _ = setup.send(result.map(|_| ()));
            } else if let Ok(event) = result {
                let _ = sender.send(event);
            }
        })
        .map_err(WatchersError::Watch)?;
        ready
            .recv()
            .map_err(|error| WatchersError::Io(io::Error::other(error)))?
            .map_err(WatchersError::Watch)?;
        Self::launch(root, trust, path_env, changes, rules, Some(watcher), None)
    }

    /// The caller supplies the change feed.
    pub fn with_events(
        root: &Path,
        trust: &TrustStore,
        path_env: &OsStr,
        changes: Receiver<ProjectEvent>,
    ) -> Result<Self, WatchersError> {
        Self::from_change_feed(root, trust, path_env, changes, None)
    }

    /// Notify the caller after each event is ready to receive.
    pub fn with_events_notifying(
        root: &Path,
        trust: &TrustStore,
        path_env: &OsStr,
        changes: Receiver<ProjectEvent>,
        notify: impl Fn() + Send + 'static,
    ) -> Result<Self, WatchersError> {
        Self::from_change_feed(root, trust, path_env, changes, Some(Box::new(notify)))
    }

    fn from_change_feed(
        root: &Path,
        trust: &TrustStore,
        path_env: &OsStr,
        changes: Receiver<ProjectEvent>,
        notify: Option<Notify>,
    ) -> Result<Self, WatchersError> {
        let rules = config::read(root, trust.directory())?;
        let root = std::path::absolute(root).map_err(WatchersError::Io)?;
        Self::launch(root, trust, path_env, changes, rules, None, notify)
    }

    fn launch(
        root: PathBuf,
        trust: &TrustStore,
        path_env: &OsStr,
        changes: Receiver<ProjectEvent>,
        rules: Vec<CompiledRule>,
        watcher: Option<ProjectWatcher>,
        notify: Option<Notify>,
    ) -> Result<Self, WatchersError> {
        let (sender, events) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopped);
        let paused = Arc::new(AtomicBool::new(false));
        let pause = Arc::clone(&paused);
        let disabled = Disabled::default();
        let job_pids = JobPids::default();
        let mut engine = Engine {
            root,
            trust_dir: std::path::absolute(trust.directory()).map_err(WatchersError::Io)?,
            path_env: path_env.to_owned(),
            rules: rules.into_iter().map(RuleState::new).collect(),
            disabled: Arc::clone(&disabled),
            job_pids: Arc::clone(&job_pids),
            events: Events { sender, notify },
        };
        let worker = thread::Builder::new()
            .name("tool-watchers".into())
            .spawn(move || engine.run(changes, &stop, &pause))
            .map_err(WatchersError::Io)?;
        Ok(Self {
            _watcher: watcher,
            stopped,
            paused,
            worker: Some(worker),
            disabled,
            job_pids,
            events,
        })
    }

    pub fn events(&self) -> &Receiver<WatcherEvent> {
        &self.events
    }

    pub fn enable(&self, rule: &str) {
        self.disabled.lock().unwrap().remove(rule);
    }

    pub fn disabled(&self) -> Vec<String> {
        self.disabled.lock().unwrap().iter().cloned().collect()
    }

    /// Snapshot the process group leaders of jobs tracked by the engine.
    pub fn job_pids(&self) -> BTreeMap<String, u32> {
        self.job_pids.lock().unwrap().clone()
    }

    /// Hold new launches while continuing to collect changes and poll running tools.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    /// Begin termination without waiting for the engine to reap its tools.
    pub fn request_stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

impl Drop for Watchers {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Engine {
    root: PathBuf,
    trust_dir: PathBuf,
    path_env: OsString,
    rules: Vec<RuleState>,
    disabled: Disabled,
    job_pids: JobPids,
    events: Events,
}

impl Engine {
    fn run(&mut self, changes: Receiver<ProjectEvent>, stopped: &AtomicBool, paused: &AtomicBool) {
        // Both upstream APIs expose std receivers. Wait on project changes and
        // service the process receivers and debounce deadlines between waits.
        'running: while !stopped.load(Ordering::Relaxed) {
            match changes.recv_timeout(POLL) {
                Ok(event) => self.change(event, stopped),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => thread::sleep(POLL),
            }
            for rule in &mut self.rules {
                if stopped.load(Ordering::Relaxed) {
                    break 'running;
                }
                rule.poll(&self.root, &self.events, &self.job_pids);
                if paused.load(Ordering::Relaxed) {
                    continue;
                }
                let Some(job) = rule.next() else { continue };
                let name = || rule.config.rule.name.clone();
                let spec = rule.spec(&job, &self.root, &self.path_env);
                if !TrustStore::load(&self.trust_dir).is_trusted(&self.root) {
                    self.events.send(WatcherEvent::Refused { rule: name() });
                    continue;
                }
                match spec.and_then(|spec| {
                    fogbow_process::spawn(&spec)
                        .map(|process| (process, spec.cwd))
                        .map_err(|error| Failure::Spawn(error.to_string()))
                }) {
                    Ok((process, cwd)) => {
                        let file = job.file.as_ref().map(|path| self.root.join(path));
                        self.job_pids
                            .lock()
                            .unwrap()
                            .insert(name(), process.killer().pid());
                        self.events.send(WatcherEvent::Started {
                            rule: name(),
                            file,
                            paths: job.paths.iter().cloned().collect(),
                        });
                        rule.running = Some(ActiveRun {
                            process,
                            cwd,
                            filter: rule.config.filter.clone(),
                            lines: Lines::default(),
                            problems: Vec::new(),
                            paths: job.paths,
                            rerun: job.rerun,
                        });
                    }
                    Err(failure) => {
                        let name = name();
                        rule.clear_queue();
                        self.disabled.lock().unwrap().insert(name.clone());
                        self.events.send(WatcherEvent::Disabled {
                            rule: name,
                            failure,
                        });
                    }
                }
            }
        }
        self.stop_runs(std::iter::empty(), stopped);
    }

    fn change(&mut self, event: ProjectEvent, stopped: &AtomicBool) {
        let ProjectEvent::Changes(changes) = event else {
            self.reload(stopped);
            return;
        };
        if changes
            .iter()
            .any(|change| fogbow_project::legacy::is_config_path(&change.path, CONFIG_PATH))
        {
            self.reload(stopped);
        }
        let disabled = self.disabled.lock().unwrap().clone();
        for rule in &mut self.rules {
            if rule.config.rule.enabled && !disabled.contains(&rule.config.rule.name) {
                rule.changes(&self.root, &changes);
            }
        }
    }

    fn reload(&mut self, stopped: &AtomicBool) {
        let result = match config::read(&self.root, &self.trust_dir) {
            Ok(configs) => {
                let mut old: BTreeMap<_, _> = std::mem::take(&mut self.rules)
                    .into_iter()
                    .map(|state| (state.config.rule.name.clone(), state))
                    .collect();
                let mut disabled = self.disabled.lock().unwrap();
                for config in configs {
                    let state = match old.remove(&config.rule.name) {
                        Some(state) if state.config.rule == config.rule => state,
                        Some(mut state) => {
                            disabled.remove(&config.rule.name);
                            state.clear_queue();
                            state.fingerprints.clear();
                            if let Some(run) = &mut state.running {
                                run.paths.clear();
                            }
                            state.config = config;
                            state
                        }
                        None => RuleState::new(config),
                    };
                    self.rules.push(state);
                }
                disabled.retain(|name| !old.contains_key(name));
                drop(disabled);
                self.stop_runs(old.values_mut(), stopped);
                Ok(self.rules.len())
            }
            Err(WatchersError::Config(error)) => Err(error),
            Err(error) => Err(ConfigError {
                file: fogbow_project::legacy::config_file(&self.root, CONFIG_PATH)
                    .to_string_lossy()
                    .into_owned(),
                line: 1,
                column: 1,
                message: error.to_string(),
            }),
        };
        self.events.send(WatcherEvent::RulesReloaded(result));
    }

    fn stop_runs<'a>(
        &mut self,
        retired: impl Iterator<Item = &'a mut RuleState>,
        stopped: &AtomicBool,
    ) {
        let mut runs: VecDeque<_> = request_termination(retired).collect();
        let mut shutting_down = stopped.load(Ordering::Relaxed);
        if shutting_down {
            runs.extend(request_termination(self.rules.iter_mut()));
        }
        // Drain the bounded process channels through their reap acknowledgements.
        while let Some((rule, process)) = runs.pop_front() {
            loop {
                if !shutting_down && stopped.load(Ordering::Relaxed) {
                    // A shutdown during reload shares the same termination grace period.
                    shutting_down = true;
                    runs.extend(request_termination(self.rules.iter_mut()));
                }
                let event = if shutting_down {
                    process
                        .events()
                        .recv()
                        .map_err(|_| RecvTimeoutError::Disconnected)
                } else {
                    process.events().recv_timeout(POLL)
                };
                if matches!(
                    event,
                    Ok(Event::Exited(_)) | Err(RecvTimeoutError::Disconnected)
                ) {
                    break;
                }
            }
            self.job_pids.lock().unwrap().remove(&rule);
            self.events.send(WatcherEvent::Stopped { rule });
        }
    }
}

fn request_termination<'a>(
    rules: impl Iterator<Item = &'a mut RuleState>,
) -> impl Iterator<Item = (String, Running)> {
    rules.filter_map(|rule| {
        let process = rule.running.take()?.process;
        process.killer().kill();
        Some((rule.config.rule.name.clone(), process))
    })
}

#[derive(Default)]
struct Pending {
    paths: BTreeSet<PathBuf>,
    last_change: Option<Instant>,
    rerun: bool,
}

struct Job {
    file: Option<PathBuf>,
    paths: BTreeSet<PathBuf>,
    rerun: bool,
}

struct RuleState {
    config: CompiledRule,
    running: Option<ActiveRun>,
    pending: Pending,
    ready: VecDeque<Job>,
    fingerprints: BTreeMap<PathBuf, Fingerprint>,
}

impl RuleState {
    fn new(config: CompiledRule) -> Self {
        Self {
            config,
            running: None,
            pending: Pending::default(),
            ready: VecDeque::new(),
            fingerprints: BTreeMap::new(),
        }
    }

    fn clear_queue(&mut self) {
        self.pending = Pending::default();
        self.ready.clear();
    }

    fn changes(&mut self, root: &Path, changes: &[ProjectChange]) {
        for change in changes {
            let path = &change.path;
            if path.as_os_str().is_empty()
                || !path
                    .components()
                    .all(|component| matches!(component, Component::Normal(_)))
            {
                continue;
            }
            if change.kind == ChangeKind::Removed {
                let removed: Vec<_> = self
                    .fingerprints
                    .range(path.clone()..)
                    .map(|(cached, _)| cached)
                    .take_while(|cached| cached.starts_with(path))
                    .cloned()
                    .collect();
                for cached in removed {
                    self.fingerprints.remove(&cached);
                }
                continue;
            }
            if !self.config.files.is_match(path) || self.config.exclude.is_match(path) {
                continue;
            }
            if self.fingerprints.get(path).is_some_and(|previous| {
                Fingerprint::read(&root.join(path)).as_ref() == Some(previous)
            }) {
                continue;
            }
            if let Some(run) = &mut self.running {
                run.paths.insert(path.clone());
                // The follow-up also records its writes, but does not schedule
                // another follow-up while it runs.
                if run.rerun {
                    continue;
                }
                self.pending.rerun = true;
            }
            self.pending.paths.insert(path.clone());
            self.pending.last_change = Some(Instant::now());
        }
    }

    fn next(&mut self) -> Option<Job> {
        if self.running.is_some() {
            return None;
        }
        if let Some(job) = self.ready.pop_front() {
            return Some(job);
        }
        let debounce = Duration::from_millis(self.config.rule.debounce_ms);
        if self.pending.last_change?.elapsed() < debounce {
            return None;
        }
        let Pending { paths, rerun, .. } = std::mem::take(&mut self.pending);
        let rule = &self.config.rule;
        if macros::uses_file(&rule.cwd)
            || rule.args.iter().any(|arg| macros::uses_file(arg))
            || rule.output_paths.iter().any(|path| macros::uses_file(path))
        {
            self.ready.extend(paths.into_iter().map(|path| Job {
                file: Some(path.clone()),
                paths: BTreeSet::from([path]),
                rerun,
            }));
            self.ready.pop_front()
        } else {
            Some(Job {
                file: None,
                paths,
                rerun,
            })
        }
    }

    fn spec(&self, job: &Job, root: &Path, path_env: &OsStr) -> Result<Spec, Failure> {
        let rule = &self.config.rule;
        let file = job.file.as_ref().map(|path| root.join(path));
        let expand = |value: &str| macros::expand(value, root, file.as_deref());
        let cwd = rule.working_directory(root, file.as_deref())?;
        if !cwd.is_dir() {
            return Err(Failure::BadCwd(cwd));
        }
        let args = rule
            .args
            .iter()
            .map(|arg| expand(arg))
            .collect::<Result<_, _>>()?;
        let requested = if rule.program.contains('/') {
            root.join(&rule.program).into_os_string()
        } else {
            OsString::from(&rule.program)
        };
        let program = fogbow_process::find_executable_in(&requested, path_env, &cwd)
            .ok_or(Failure::ProgramNotFound)?;
        Ok(Spec {
            program,
            args,
            cwd,
            env: vec![("PATH".into(), path_env.to_owned())],
            env_remove: Vec::new(),
        })
    }

    fn poll(&mut self, root: &Path, events: &Events, job_pids: &JobPids) {
        let Some(run) = &mut self.running else { return };
        let name = &self.config.rule.name;
        let Some(status) = run.poll(name, events) else {
            return;
        };
        let mut run = self.running.take().unwrap();
        job_pids.lock().unwrap().remove(name);
        if let Some(filter) = &run.filter {
            run.lines.finish(|line| {
                collect_problem(&mut run.problems, filter, &run.cwd, line);
            });
        }
        for path in run.paths {
            match Fingerprint::read(&root.join(&path)) {
                Some(fingerprint) => {
                    self.fingerprints.insert(path, fingerprint);
                }
                None => {
                    self.fingerprints.remove(&path);
                }
            }
        }
        events.send(WatcherEvent::Finished {
            rule: name.clone(),
            status,
            problems: run.problems,
        });
    }
}

struct ActiveRun {
    process: Running,
    cwd: PathBuf,
    filter: Option<Filter>,
    lines: Lines,
    problems: Vec<Problem>,
    paths: BTreeSet<PathBuf>,
    rerun: bool,
}

impl ActiveRun {
    fn poll(&mut self, name: &str, events: &Events) -> Option<Option<ExitStatus>> {
        // Bound each drain so a continuously writing tool cannot starve changes.
        for _ in 0..64 {
            let (stream, bytes) = match self.process.events().try_recv() {
                Ok(Event::Stdout(bytes)) => (Stream::Stdout, bytes),
                Ok(Event::Stderr(bytes)) => (Stream::Stderr, bytes),
                Ok(Event::Exited(status)) => return Some(Some(status)),
                Err(TryRecvError::Disconnected) => return Some(None),
                Err(TryRecvError::Empty) => break,
            };
            if let Some(filter) = &self.filter {
                self.lines.push(stream, &bytes, |line| {
                    collect_problem(&mut self.problems, filter, &self.cwd, line);
                });
            }
            events.send(WatcherEvent::Output {
                rule: name.to_owned(),
                stream,
                bytes,
            });
        }
        None
    }
}

fn collect_problem(problems: &mut Vec<Problem>, filter: &Filter, cwd: &Path, line: &[u8]) {
    if problems.len() < MAX_PROBLEMS
        && let Some(problem) = filter.problem(cwd, line)
    {
        problems.push(problem);
    }
}

#[derive(Eq, PartialEq)]
struct Fingerprint {
    len: u64,
    modified: SystemTime,
    digest: [u8; 32],
}

impl Fingerprint {
    fn read(path: &Path) -> Option<Self> {
        if !fs::symlink_metadata(path).ok()?.is_file() {
            return None;
        }
        let mut file = File::open(path).ok()?;
        let metadata = file.metadata().ok()?;
        let len = metadata.len();
        let modified = metadata.modified().ok()?;
        let mut digest = Sha256::new();
        let read = io::copy(&mut file, &mut digest).ok()?;
        let after = file.metadata().ok()?;
        (read == len && after.len() == len && after.modified().ok()? == modified).then(|| Self {
            len,
            modified,
            digest: digest.finalize().into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watcher(script: &str) -> (tempfile::TempDir, Watchers, Sender<ProjectEvent>) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("project");
        fs::create_dir_all(root.join(".fogbow")).unwrap();
        fs::write(root.join("tool.sh"), script).unwrap();
        fs::write(
            root.join(CONFIG_PATH),
            r#"{"watchers":[{"name":"check","program":"/bin/sh","args":["tool.sh"],"files":["*.ts"],"debounce_ms":0}]}"#,
        )
        .unwrap();
        let mut trust = TrustStore::load(temp.path().join("state"));
        trust.trust(&root).unwrap();
        let (send, receive) = mpsc::channel();
        let watchers = Watchers::with_events(&root, &trust, OsStr::new("/bin"), receive).unwrap();
        (temp, watchers, send)
    }

    fn changed(send: &Sender<ProjectEvent>, path: &str) {
        send.send(ProjectEvent::Changes(vec![ProjectChange {
            path: path.into(),
            kind: ChangeKind::Changed,
        }]))
        .unwrap();
    }

    fn receive(watchers: &Watchers) -> WatcherEvent {
        watchers
            .events()
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
    }

    fn quiet(watchers: &Watchers) {
        let event = watchers.events().recv_timeout(Duration::from_millis(100));
        assert!(matches!(event, Err(RecvTimeoutError::Timeout)), "{event:?}");
    }

    fn term_resistant_watcher() -> (tempfile::TempDir, Watchers, Sender<ProjectEvent>, String) {
        let (temp, watchers, send) =
            watcher("trap '' TERM\nprintf '%s\\n' \"$$\"\nexec /bin/sleep 60");
        changed(&send, "file.ts");
        assert!(matches!(receive(&watchers), WatcherEvent::Started { .. }));
        let WatcherEvent::Output { bytes, .. } = receive(&watchers) else {
            panic!("expected the running tool to publish its PID");
        };
        let pid = String::from_utf8(bytes).unwrap().trim().to_owned();
        assert!(pid.parse::<u32>().is_ok());
        (temp, watchers, send, pid)
    }

    fn assert_tool_reaped(pid: &str) {
        let alive = std::process::Command::new("/bin/kill")
            .args(["-0", pid])
            .output()
            .unwrap()
            .status
            .success();
        if alive {
            // Clean up the test's group if the engine failed to reap it.
            let _ = std::process::Command::new("/bin/kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .status();
        }
        assert!(!alive, "tool group leader {pid} survived");
    }

    #[test]
    fn job_pids_tracks_the_running_tool_until_it_finishes() {
        let (temp, watchers, send) =
            watcher("printf '%s\\n' \"$$\"\nwhile [ ! -f finish ]; do /bin/sleep 0.01; done");
        assert!(watchers.job_pids().is_empty());
        changed(&send, "file.ts");
        receive(&watchers);
        let WatcherEvent::Output { bytes, .. } = receive(&watchers) else {
            panic!("expected the running tool to publish its PID");
        };
        let pid = std::str::from_utf8(&bytes).unwrap().trim().parse().unwrap();
        assert_eq!(watchers.job_pids(), BTreeMap::from([("check".into(), pid)]));

        fs::write(temp.path().join("project/finish"), "").unwrap();
        receive(&watchers);
        assert!(watchers.job_pids().is_empty());
    }

    #[test]
    fn job_pids_drops_a_retired_rule() {
        let (temp, watchers, send) = watcher("exec /bin/sleep 60");
        changed(&send, "file.ts");
        receive(&watchers);
        assert!(watchers.job_pids().contains_key("check"));

        fs::write(
            temp.path().join("project").join(CONFIG_PATH),
            r#"{"watchers":[]}"#,
        )
        .unwrap();
        changed(&send, CONFIG_PATH);
        while !matches!(receive(&watchers), WatcherEvent::RulesReloaded(Ok(0))) {}
        assert!(watchers.job_pids().is_empty());
    }

    #[test]
    fn dropping_the_engine_reaps_a_term_resistant_tool() {
        let (_temp, watchers, _send, pid) = term_resistant_watcher();
        drop(watchers);
        assert_tool_reaped(&pid);
    }

    #[test]
    fn reloading_the_engine_reaps_a_retired_term_resistant_tool() {
        let (temp, watchers, send, pid) = term_resistant_watcher();
        fs::write(
            temp.path().join("project").join(CONFIG_PATH),
            r#"{"watchers":[]}"#,
        )
        .unwrap();
        changed(&send, CONFIG_PATH);
        loop {
            if matches!(receive(&watchers), WatcherEvent::RulesReloaded(Ok(0))) {
                break;
            }
        }
        drop(watchers);
        assert_tool_reaped(&pid);
    }

    #[test]
    fn a_paused_engine_launches_nothing_and_runs_coalesced_work_once_on_resume() {
        let (_temp, watchers, send) = watcher("exit 0");
        watchers.set_paused(true);
        changed(&send, "first.ts");
        changed(&send, "first.ts");
        changed(&send, "second.ts");
        send.send(ProjectEvent::Rescan).unwrap();
        assert!(matches!(
            receive(&watchers),
            WatcherEvent::RulesReloaded(Ok(1))
        ));
        quiet(&watchers);

        watchers.set_paused(false);
        assert!(matches!(receive(&watchers), WatcherEvent::Started { .. }));
        assert!(matches!(
            receive(&watchers),
            WatcherEvent::Finished {
                status: Some(ExitStatus::Code(0)),
                ..
            }
        ));
        quiet(&watchers);
    }

    #[test]
    fn a_running_job_finishes_while_paused() {
        let (temp, watchers, send) = watcher("while [ ! -f release ]; do /bin/sleep 0.01; done");
        changed(&send, "first.ts");
        assert!(matches!(receive(&watchers), WatcherEvent::Started { .. }));
        watchers.set_paused(true);
        changed(&send, "second.ts");
        send.send(ProjectEvent::Rescan).unwrap();
        assert!(matches!(
            receive(&watchers),
            WatcherEvent::RulesReloaded(Ok(1))
        ));
        fs::write(temp.path().join("project/release"), "").unwrap();
        assert!(matches!(
            receive(&watchers),
            WatcherEvent::Finished {
                status: Some(ExitStatus::Code(0)),
                ..
            }
        ));
        quiet(&watchers);

        watchers.set_paused(false);
        assert!(matches!(receive(&watchers), WatcherEvent::Started { .. }));
        assert!(matches!(
            receive(&watchers),
            WatcherEvent::Finished {
                status: Some(ExitStatus::Code(0)),
                ..
            }
        ));
        quiet(&watchers);
    }
}
