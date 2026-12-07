//! Own the project's tool watcher and feed its output into Run.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak, mpsc},
    time::{Instant, SystemTime},
};

use fogbow_process::{ExitStatus, Stream};
use fogbow_project::{ChangeKind, ProjectChange, ProjectEvent, TrustStore};
use fogbow_run::Target;
use fogbow_watchers::{
    Problem, Rule, WatcherEvent, Watchers, WatchersError, expand_output_paths, load_rules,
};
use futures::{
    FutureExt, StreamExt,
    channel::{mpsc as async_mpsc, oneshot},
    future::BoxFuture,
};
use gpui::{AppContext, Context, Entity, Task, Window};

use crate::{
    file_watchers_status::{Widget, failure_message},
    foundation::Foundation,
    run::Console,
    state::{
        diagnostics::{Diagnostic, Severity},
        dialog::Dialog,
        dock::ToolWindowId,
        documents::DocumentId,
        file_watchers::{SERVER, State},
        label::single_line,
        runs::{Identity, RunId, State as RunState},
        terminal::{Emulator, Stream as ConsoleStream},
    },
    tree::{ProjectFilesChanged, ProjectTree, TailwindInputsRescan},
};

pub(crate) const CONFIG_PATH: &str = ".fogbow/watchers.json";

#[derive(Default)]
pub(crate) struct FileWatchers {
    pub state: State,
    session: Option<Session>,
    pump: Option<Task<()>>,
    autosave_timer: Option<(Instant, Task<()>)>,
    pending_focus: Option<RunId>,
    jobs: HashMap<String, Job>,
    pub(crate) live_save_sent: bool,
    pub(crate) allow_seeded_perf: bool,
    pub(crate) status_widget: Widget,
    problem_publishes: HashMap<DocumentId, u64>,
    refused_notice: Option<String>,
}

struct Job {
    console: RunId,
    file: Option<PathBuf>,
}

struct Session {
    sender: Arc<mpsc::Sender<Input>>,
    controls: Arc<Mutex<Controls>>,
    exit: oneshot::Receiver<()>,
}

struct Controls {
    paused: bool,
    watchers: Option<Watchers>,
    stopping: bool,
    started_engine: bool,
    done: Option<oneshot::Sender<()>>,
}

enum Input {
    Project(ProjectEvent),
    Saved { path: PathBuf, modified: SystemTime },
    Wake,
}

pub(crate) enum Update {
    Rules(Result<Vec<Rule>, String>),
    Event(WatcherEvent),
    Outputs(Vec<PathBuf>),
}

impl Session {
    fn start(
        root: PathBuf,
        trust_directory: PathBuf,
        path: OsString,
        paused: bool,
    ) -> (Self, async_mpsc::UnboundedReceiver<Vec<Update>>) {
        let (sender, input) = mpsc::channel();
        let sender = Arc::new(sender);
        let wake = Arc::downgrade(&sender);
        let (updates, output) = async_mpsc::unbounded();
        let (done, exit) = oneshot::channel();
        let controls = Arc::new(Mutex::new(Controls {
            paused,
            watchers: None,
            stopping: false,
            started_engine: false,
            done: Some(done),
        }));
        let background_controls = controls.clone();
        #[cfg(test)]
        let diagnostic_gate = host_tests::DIAGNOSTIC_GATE.take();
        std::thread::spawn(move || {
            let trust = TrustStore::load(trust_directory);
            let mut host = Host::new(root, trust, path, wake);
            #[cfg(test)]
            {
                host.diagnostic_gate = diagnostic_gate;
            }
            host.run(input, updates, &background_controls);
            let (watchers, done) = {
                let mut controls = background_controls.lock().unwrap();
                (controls.watchers.take(), controls.done.take())
            };
            drop(watchers);
            if let Some(done) = done {
                let _ = done.send(());
            }
        });
        (
            Self {
                sender,
                controls,
                exit,
            },
            output,
        )
    }

    fn pause(&self, paused: bool) {
        let mut controls = self.controls.lock().unwrap();
        if controls.stopping {
            return;
        }
        controls.paused = paused;
        if let Some(watchers) = &controls.watchers {
            watchers.set_paused(paused);
        }
    }

    fn stop(&self) -> bool {
        let mut controls = self.controls.lock().unwrap();
        controls.stopping = true;
        if let Some(watchers) = controls.watchers.take() {
            watchers.set_paused(true);
            watchers.request_stop();
            let done = controls.done.take().expect("watcher exit sender");
            // The host can be inside a blocking path lookup. Join the engine independently.
            std::thread::spawn(move || {
                drop(watchers);
                let _ = done.send(());
            });
        }
        let _ = self.sender.send(Input::Wake);
        controls.started_engine
    }
}

struct Host {
    root: PathBuf,
    trust: TrustStore,
    path: OsString,
    changes: Option<mpsc::Sender<ProjectEvent>>,
    rules: Vec<Rule>,
    outputs: HashMap<String, Vec<PathBuf>>,
    saved: HashMap<PathBuf, (SystemTime, u64)>,
    wake: Weak<mpsc::Sender<Input>>,
    #[cfg(test)]
    waits: usize,
    #[cfg(test)]
    diagnostic_gate: Option<Box<dyn FnOnce() + Send>>,
}

impl Host {
    fn new(
        root: PathBuf,
        trust: TrustStore,
        path: OsString,
        wake: Weak<mpsc::Sender<Input>>,
    ) -> Self {
        Self {
            root,
            trust,
            path,
            changes: None,
            rules: Vec::new(),
            outputs: HashMap::new(),
            saved: HashMap::new(),
            wake,
            #[cfg(test)]
            waits: 0,
            #[cfg(test)]
            diagnostic_gate: None,
        }
    }

    fn run(
        &mut self,
        input: mpsc::Receiver<Input>,
        output: async_mpsc::UnboundedSender<Vec<Update>>,
        controls: &Mutex<Controls>,
    ) {
        let mut updates = Vec::new();
        self.discover(controls, &mut updates);
        loop {
            if controls.lock().unwrap().stopping {
                break;
            }
            if !updates.is_empty() && output.unbounded_send(std::mem::take(&mut updates)).is_err() {
                break;
            }
            let message = input.recv();
            #[cfg(test)]
            {
                self.waits += 1;
            }
            let Ok(message) = message else { break };
            for message in std::iter::once(message).chain(input.try_iter().take(63)) {
                self.forward(message, controls, &mut updates);
            }
        }
    }

    fn discover(&mut self, controls: &Mutex<Controls>, updates: &mut Vec<Update>) {
        let result = load_rules(&self.root, &self.trust).and_then(|rules| {
            if !rules.is_empty() {
                let (send, receive) = mpsc::channel();
                let wake = self.wake.clone();
                let watchers = Watchers::with_events_notifying(
                    &self.root,
                    &self.trust,
                    &self.path,
                    receive,
                    move || {
                        if let Some(sender) = wake.upgrade() {
                            let _ = sender.send(Input::Wake);
                        }
                    },
                )?;
                let mut controls = controls.lock().unwrap();
                if controls.stopping {
                    return Ok(rules);
                }
                watchers.set_paused(controls.paused);
                controls.watchers = Some(watchers);
                controls.started_engine = true;
                self.changes = Some(send);
            }
            Ok(rules)
        });
        let rules = result.map_err(|error| rule_load_error(&self.root, error));
        self.publish_rules(rules, updates);
    }

    fn publish_rules(&mut self, rules: Result<Vec<Rule>, String>, updates: &mut Vec<Update>) {
        if let Ok(rules) = &rules {
            self.rules.clone_from(rules);
        }
        updates.push(Update::Rules(rules));
    }

    fn forward(&mut self, input: Input, controls: &Mutex<Controls>, updates: &mut Vec<Update>) {
        let event = match input {
            Input::Wake => {
                let event = controls
                    .lock()
                    .unwrap()
                    .watchers
                    .as_ref()
                    .and_then(|watchers| watchers.events().try_recv().ok());
                if let Some(event) = event {
                    self.receive(event, controls, updates);
                }
                return;
            }
            Input::Saved { path, modified } => {
                if self.changes.is_none()
                    && !fogbow_project::legacy::is_config_path(&path, CONFIG_PATH)
                {
                    return;
                }
                if let Some(stamp) = self.stamp(&path).filter(|stamp| stamp.0 == modified) {
                    if self.saved.len() >= 4096 {
                        self.saved.clear();
                    }
                    self.saved.insert(path.clone(), stamp);
                }
                ProjectEvent::Changes(vec![ProjectChange {
                    path,
                    kind: ChangeKind::Changed,
                }])
            }
            Input::Project(ProjectEvent::Changes(mut changes)) => {
                changes.retain(|change| {
                    if let Some(saved) = self.saved.get(&change.path) {
                        if change.kind == ChangeKind::Changed
                            && self.stamp(&change.path).as_ref() == Some(saved)
                        {
                            return false;
                        }
                        self.saved.remove(&change.path);
                    }
                    true
                });
                if changes.is_empty() {
                    return;
                }
                ProjectEvent::Changes(changes)
            }
            Input::Project(ProjectEvent::Rescan) => ProjectEvent::Rescan,
        };
        if self.changes.is_none()
            && (matches!(&event, ProjectEvent::Rescan)
                || matches!(&event, ProjectEvent::Changes(changes)
                    if changes.iter().any(|change| fogbow_project::legacy::is_config_path(&change.path, CONFIG_PATH))))
        {
            self.discover(controls, updates);
        }
        if let Some(changes) = &self.changes {
            let _ = changes.send(event);
        }
    }

    fn stamp(&self, path: &Path) -> Option<(SystemTime, u64)> {
        let metadata = self.root.join(path).metadata().ok()?;
        Some((metadata.modified().ok()?, metadata.len()))
    }

    fn receive(
        &mut self,
        mut event: WatcherEvent,
        controls: &Mutex<Controls>,
        updates: &mut Vec<Update>,
    ) {
        match &mut event {
            WatcherEvent::RulesReloaded(result) => {
                // The engine keeps its old rules after an invalid edit.
                let rules = match result {
                    Ok(_) => load_rules(&self.root, &self.trust)
                        .map_err(|error| rule_load_error(&self.root, error)),
                    Err(error) => Err(rule_load_error(
                        &self.root,
                        WatchersError::Config(error.clone()),
                    )),
                };
                if matches!(result, Ok(0)) {
                    self.changes = None;
                    self.outputs.clear();
                    let watchers = controls.lock().unwrap().watchers.take();
                    drop(watchers);
                    self.discover(controls, updates);
                } else {
                    self.publish_rules(rules, updates);
                }
                return;
            }
            WatcherEvent::Started { rule, file, .. } => {
                if let Some(rule) = self.rules.iter().find(|entry| entry.name == *rule)
                    && let Ok(paths) = expand_output_paths(rule, &self.root, file.as_deref())
                {
                    self.outputs.insert(rule.name.clone(), paths);
                }
            }
            WatcherEvent::Finished { rule, problems, .. } => {
                #[cfg(test)]
                if !problems.is_empty()
                    && let Some(gate) = self.diagnostic_gate.take()
                {
                    gate();
                }
                problems.retain_mut(|problem| {
                    let Ok(path) = self.root.join(&problem.path).canonicalize() else {
                        return false;
                    };
                    if !path.starts_with(&self.root) {
                        return false;
                    }
                    problem.path = path;
                    true
                });
                if let Some(paths) = self.outputs.remove(rule) {
                    let paths = paths
                        .into_iter()
                        .filter_map(|path| {
                            let path = path.canonicalize().ok()?;
                            path.starts_with(&self.root).then_some(path)
                        })
                        .collect();
                    updates.push(Update::Outputs(paths));
                }
            }
            WatcherEvent::Stopped { rule } => {
                self.outputs.remove(rule);
            }
            _ => {}
        }
        updates.push(Update::Event(event));
    }
}

impl FileWatchers {
    pub(crate) fn job_pids(&self) -> Vec<(u32, Option<RunId>)> {
        let Some(session) = &self.session else {
            return Vec::new();
        };
        let controls = session.controls.lock().unwrap();
        let Some(watchers) = &controls.watchers else {
            return Vec::new();
        };
        watchers
            .job_pids()
            .into_iter()
            .map(|(rule, pid)| (pid, self.jobs.get(&rule).map(|job| job.console)))
            .collect()
    }

    pub(crate) fn running_jobs(&self) -> impl Iterator<Item = (&str, RunId, Option<&Path>)> {
        self.jobs
            .iter()
            .map(|(rule, job)| (rule.as_str(), job.console, job.file.as_deref()))
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        if let Some(session) = &self.session {
            session.pause(paused);
        }
    }

    fn send(&self, input: Input) {
        if let Some(session) = &self.session {
            let _ = session.sender.send(input);
        }
    }

    pub(crate) fn shutdown(&mut self) -> Option<BoxFuture<'static, ()>> {
        self.pump = None;
        self.autosave_timer = None;
        self.pending_focus = None;
        self.jobs.clear();
        let session = self.session.take()?;
        // A dormant config listener owns no tools and must not delay folder replacement.
        let needs_join = session.stop();
        let Session { sender, exit, .. } = session;
        drop(sender);
        needs_join.then(|| {
            async move {
                let _ = exit.await;
            }
            .boxed()
        })
    }

    #[cfg(test)]
    pub(crate) fn engine_running(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.controls.lock().unwrap().watchers.is_some())
    }

    #[cfg(test)]
    pub(crate) fn session_started_for_test(&self) -> bool {
        self.session.is_some()
    }
}

impl Foundation {
    pub(crate) fn attach_file_watchers(
        &mut self,
        tree: &Entity<ProjectTree>,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe(tree, |this, tree, event: &ProjectFilesChanged, _| {
            if this.project.as_ref() == Some(&tree) {
                this.file_watchers_project_event(ProjectEvent::Changes(event.0.to_vec()));
            }
        })
        .detach();
        // This existing tree signal covers an actual rescan and native registration readiness.
        cx.subscribe(tree, |this, tree, _: &TailwindInputsRescan, _| {
            if this.project.as_ref() == Some(&tree) {
                this.file_watchers_project_event(ProjectEvent::Rescan);
            }
        })
        .detach();
    }

    pub(crate) fn file_watchers_project_event(&self, event: ProjectEvent) {
        self.file_watchers.send(Input::Project(event));
    }

    pub(crate) fn file_watchers_saved(&self, id: DocumentId) {
        if self.file_watchers.session.is_none() {
            return;
        }
        if let Some(doc) = self.documents.get(id)
            && let Some(file) = &doc.file
            && let Some(root) = &self.canonical_file_operation_root
            && let Ok(path) = file.key().path().strip_prefix(root)
        {
            self.file_watchers.send(Input::Saved {
                path: path.to_owned(),
                modified: file.known_mtime(),
            });
        }
    }

    fn ensure_file_watchers(&mut self, cx: &mut Context<Self>) {
        if self.file_watchers.session.is_some()
            || !self.watcher_folder_trusted()
            || (self.web_lsp.seeded_features && !self.file_watchers.allow_seeded_perf)
            || self.quit_started
            || self.project_switch_waiting
            || self.pending_project.is_some()
        {
            return;
        }
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let trust = self
            .folder_trust
            .as_ref()
            .unwrap()
            .store()
            .directory()
            .to_owned();
        let path = self
            .run_environment
            .clone()
            .unwrap_or_else(|| std::env::var_os("PATH").unwrap_or_default());
        let (session, mut updates) = Session::start(root.clone(), trust, path, self.power_save());
        self.file_watchers.session = Some(session);
        self.file_watchers.pump = Some(cx.spawn(async move |view, cx| {
            while let Some(batch) = updates.next().await {
                if view
                    .update(cx, |view, cx| {
                        for update in batch {
                            view.apply_watcher_update(&root, update, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(crate) fn sync_file_watchers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_file_watchers(cx);
        if let Some(id) = self.file_watchers.pending_focus.take()
            && self.runs.model.get(id).is_some()
        {
            self.runs.model.activate(id);
            self.show_tool_window(ToolWindowId::Run, window, cx);
        }
        if self.dialog.is_none()
            && !self.quit_started
            && let Some(rule) = self.file_watchers.refused_notice.take()
        {
            self.replace_dialog(Some(Dialog::notice(
                "File Watchers stopped".into(),
                format!(
                    "Folder trust was revoked before \"{}\" could run.",
                    single_line(&rule)
                ),
            )));
        }
        self.sync_watcher_problems();
        if self.watcher_status_menu_visible() && !self.has_watcher_status() {
            self.clear_menu(cx);
        }
        self.sync_watcher_autosave(cx);
    }

    pub(crate) fn sync_watcher_autosave(&mut self, cx: &mut Context<Self>) {
        if self.file_watchers.state.refused
            || !self
                .file_watchers
                .state
                .rules
                .iter()
                .any(|rule| rule.enabled && rule.auto_save)
        {
            return;
        }
        let Some(root) = &self.canonical_file_operation_root else {
            return;
        };
        let blocked = self.power_save()
            || self.action_context().dialog_open
            || self.composition().is_some()
            || self.pending_project.is_some()
            || self.project_switch_waiting;
        let dirty = self
            .documents
            .tabs
            .iter()
            .filter_map(|doc| {
                if !doc.dirty
                    || doc.is_diff()
                    || doc.merge().is_some()
                    || doc.read_only_reason.is_some()
                    || self.saving_with_actions(doc.id)
                    || self.refactor_document_busy(doc.id)
                {
                    return None;
                }
                let path = doc.file.as_ref()?.key().path().strip_prefix(root).ok()?;
                Some((doc.id, doc.version, path))
            })
            .collect::<Vec<_>>();
        let now = cx.background_executor().now();
        let (ready, wake) = self
            .file_watchers
            .state
            .next_saves(dirty.into_iter(), now, blocked);
        if wake
            != self
                .file_watchers
                .autosave_timer
                .as_ref()
                .map(|(at, _)| *at)
        {
            self.file_watchers.autosave_timer = wake.map(|at| {
                let timer = cx
                    .background_executor()
                    .timer(at.saturating_duration_since(now));
                (
                    at,
                    cx.spawn(async move |view, cx| {
                        timer.await;
                        let _ = view.update(cx, |view, cx| {
                            view.file_watchers.autosave_timer = None;
                            view.sync_watcher_autosave(cx);
                        });
                    }),
                )
            });
        }
        for id in ready {
            self.save_document(id, cx);
        }
    }

    pub(crate) fn apply_watcher_update(
        &mut self,
        root: &Path,
        update: Update,
        cx: &mut Context<Self>,
    ) {
        if self.file_watchers.state.refused {
            return;
        }
        match update {
            Update::Rules(Ok(rules)) => {
                if self.file_watchers.state.rules == rules
                    && self.file_watchers.state.config_error.is_none()
                {
                    return;
                }
                self.file_watchers.state.config_error = None;
                self.file_watchers.state.replace_rules(rules);
            }
            Update::Rules(Err(error)) => self.file_watchers.state.config_error = Some(error),
            Update::Event(WatcherEvent::Started { rule, file, paths }) => {
                let Some(id) =
                    self.attach_configured_watcher_console(&rule, root, file.as_deref(), cx)
                else {
                    return;
                };
                let file = file.or_else(|| (paths.len() == 1).then(|| paths[0].clone()));
                self.file_watchers
                    .jobs
                    .insert(rule.clone(), Job { console: id, file });
                let mut suffix = paths
                    .first()
                    .map(|path| format!(" · {}", single_line(&path.to_string_lossy())))
                    .unwrap_or_default();
                if paths.len() > 1 {
                    suffix.push_str(&format!(" (+{})", paths.len() - 1));
                }
                self.write_watcher_console(
                    id,
                    ConsoleStream::Stdout,
                    format!("{}{}\r\n", single_line(&rule), suffix).as_bytes(),
                );
            }
            Update::Event(WatcherEvent::Output {
                rule,
                stream,
                bytes,
            }) => {
                let Some(id) = self.file_watchers.jobs.get(&rule).map(|job| job.console) else {
                    return;
                };
                let stream = match stream {
                    Stream::Stdout => ConsoleStream::Stdout,
                    Stream::Stderr => ConsoleStream::Stderr,
                };
                self.write_watcher_console(id, stream, &bytes);
                if !self.dock.showing(ToolWindowId::Run)
                    || !self.runs.model.current().is_some_and(|run| run.id == id)
                {
                    return;
                }
            }
            Update::Event(WatcherEvent::Finished {
                rule,
                status,
                problems,
            }) => {
                self.file_watchers.state.replace_problems(&rule, problems);
                let now = cx.background_executor().now();
                let run_state = status
                    .map(RunState::Exited)
                    .unwrap_or_else(|| RunState::Failed("Exit status unavailable".to_owned()));
                let summary = run_state.header(now, now);
                let succeeded = status == Some(ExitStatus::Code(0));
                if succeeded {
                    self.file_watchers.state.failed.remove(&rule);
                } else {
                    self.file_watchers
                        .state
                        .failed
                        .insert(rule.clone(), summary.clone());
                }
                let Some(Job { console: id, .. }) = self.file_watchers.jobs.remove(&rule) else {
                    cx.notify();
                    return;
                };
                self.write_watcher_console(
                    id,
                    ConsoleStream::Stdout,
                    format!("\r\n{summary}\r\n").as_bytes(),
                );
                self.runs.model.set_state(id, run_state);
                if !succeeded {
                    self.file_watchers.pending_focus = Some(id);
                }
            }
            Update::Event(WatcherEvent::Stopped { rule }) => {
                self.file_watchers.state.replace_problems(&rule, Vec::new());
                if let Some(Job { console: id, .. }) = self.file_watchers.jobs.remove(&rule) {
                    self.write_watcher_console(id, ConsoleStream::Stdout, b"\r\nStopped\r\n");
                    self.runs.model.set_state(id, RunState::Stopped);
                    if self.file_watchers.pending_focus == Some(id) {
                        self.file_watchers.pending_focus = None;
                    }
                }
            }
            Update::Event(WatcherEvent::Disabled { rule, failure }) => {
                self.file_watchers.state.failed.remove(&rule);
                if let Some(id) = self.attach_configured_watcher_console(&rule, root, None, cx) {
                    let message = failure_message(&failure, root);
                    self.write_watcher_console(
                        id,
                        ConsoleStream::Stderr,
                        format!("{} · {message}\r\n", single_line(&rule),).as_bytes(),
                    );
                    self.runs.model.set_state(id, RunState::Failed(message));
                }
                self.file_watchers.state.disable(rule, failure);
            }
            Update::Event(WatcherEvent::Refused { rule }) => {
                self.file_watchers.state.refused = true;
                if let Some(session) = &self.file_watchers.session {
                    session.stop();
                }
                self.file_watchers.pending_focus = None;
                for (_, job) in self.file_watchers.jobs.drain() {
                    self.runs.model.set_state(
                        job.console,
                        RunState::Failed("Folder trust was revoked".into()),
                    );
                }
                self.file_watchers.refused_notice = Some(rule);
            }
            Update::Outputs(paths) => self.refresh_file_outputs(paths, false, cx),
            Update::Event(WatcherEvent::RulesReloaded(_)) => return,
        }
        cx.notify();
    }

    pub(crate) fn reenable_watcher_rule(&mut self, rule: &str, cx: &mut Context<Self>) {
        let (Some(root), Some(trust), Some(session)) = (
            &self.canonical_file_operation_root,
            &self.folder_trust,
            &self.file_watchers.session,
        ) else {
            return;
        };
        if self.file_watchers.state.refused
            || trust.answer() != Some(true)
            || !TrustStore::load(trust.store().directory()).is_trusted(root)
        {
            return;
        }
        let controls = session.controls.lock().unwrap();
        if let Some(watchers) = &controls.watchers {
            watchers.enable(rule);
            self.file_watchers.state.enable(rule);
            cx.notify();
        }
    }

    fn attach_configured_watcher_console(
        &mut self,
        rule: &str,
        root: &Path,
        file: Option<&Path>,
        cx: &Context<Self>,
    ) -> Option<RunId> {
        let config = self
            .file_watchers
            .state
            .rules
            .iter()
            .find(|config| config.name == rule)?;
        let line = shlex::try_join(
            std::iter::once(config.program.as_str()).chain(config.args.iter().map(String::as_str)),
        )
        .unwrap_or_else(|_| config.program.clone());
        let cwd = config
            .working_directory(root, file)
            .unwrap_or_else(|_| root.to_owned());
        Some(self.attach_watcher_console(
            rule,
            Target::Command { line, cwd },
            cx.background_executor().now(),
        ))
    }

    fn sync_watcher_problems(&mut self) {
        let FileWatchers {
            state,
            problem_publishes,
            ..
        } = &mut self.file_watchers;
        if state.problems.is_empty() && problem_publishes.is_empty() {
            return;
        }
        problem_publishes.retain(|id, _| self.documents.get(*id).is_some());
        for doc in &mut self.documents.tabs {
            if doc.view.is_some()
                || problem_publishes.get(&doc.id) == Some(&state.problems_revision)
            {
                continue;
            }
            let (Some(key), Some(buffer)) = (doc.key(), &doc.buffer) else {
                continue;
            };
            let entries: Vec<_> = state
                .problems
                .iter()
                .flat_map(|(rule, rows)| {
                    rows.iter()
                        .filter(|row| row.path == key.path())
                        .map(|row| watcher_diagnostic(rule, row, buffer))
                })
                .collect();
            let version = doc.version;
            let store = doc.diagnostic_store(SERVER);
            if !entries.is_empty() || store.entries.iter().any(|entry| entry.server == SERVER) {
                store.receive_local(SERVER, entries, version, version);
            }
            problem_publishes.insert(doc.id, state.problems_revision);
        }
    }

    pub(crate) fn attach_watcher_console(
        &mut self,
        rule: &str,
        description: Target,
        now: Instant,
    ) -> RunId {
        let id = self.runs.model.attach_console(
            Identity::Watcher(rule.to_owned()),
            rule,
            description,
            now,
        );
        self.runs.consoles.entry(id).or_insert_with(|| {
            let mut emulator = Emulator::new(24, 80, true);
            emulator.advance(ConsoleStream::Stdout, b"\x1b[?25l");
            Console::new(emulator)
        });
        id
    }

    pub(crate) fn write_watcher_console(&self, id: RunId, stream: ConsoleStream, bytes: &[u8]) {
        if let Some(console) = self.runs.consoles.get(&id) {
            console.grid.emulator.lock().advance(stream, bytes);
        }
    }

    pub(crate) fn refresh_agent_edit_outputs(
        &mut self,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if let Some(root) = &self.canonical_file_operation_root {
            self.refresh_file_outputs(
                paths.into_iter().map(|path| root.join(path)).collect(),
                true,
                cx,
            );
        }
    }

    fn refresh_file_outputs(
        &mut self,
        paths: Vec<PathBuf>,
        confined: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = &self.canonical_file_operation_root else {
            return;
        };
        if let Some(tree) = &self.project
            && let Some(project) = &self.project_root
        {
            let parents: HashSet<_> = paths
                .iter()
                .filter_map(|path| path.parent()?.strip_prefix(root).ok())
                .collect();
            tree.update(cx, |tree, cx| {
                for parent in parents {
                    tree.refresh_after_file_operation(project.join(parent), None, cx);
                }
            });
        }
        if self.composition().is_some() {
            return;
        }
        let reloads: Vec<_> = self
            .documents
            .tabs
            .iter()
            .filter_map(|doc| {
                let path = doc.file.as_ref()?.key().path();
                (!doc.dirty
                    && doc.read_only_reason.is_none()
                    && !doc.is_diff()
                    && doc.merge().is_none()
                    && paths.iter().any(|output| output == path))
                .then(|| (doc.id, doc.version, path.to_owned()))
            })
            .collect();
        for (id, version, path) in reloads {
            let root = confined.then(|| root.clone());
            let read = cx.background_spawn(async move {
                if let Some(root) = root
                    && !fogbow_agent::confine(&root, &path).is_ok_and(|expected| expected == path)
                {
                    return None;
                }
                fogbow_project::open_file_with_limit(
                    path,
                    crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes,
                )
                .ok()
            });
            cx.spawn(async move |view, cx| {
                if let Some(opened) = read.await {
                    let _ = view.update(cx, |view, cx| {
                        if view.composition().is_none()
                            && view
                                .documents
                                .get(id)
                                .is_some_and(|doc| !doc.dirty && doc.file.is_some())
                            && view.documents.complete_reload(id, version, opened).is_ok()
                        {
                            view.request_syntax(id, Vec::new(), cx);
                            view.sync_language_server(cx);
                            view.reset_caret(cx);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }
}

fn rule_load_error(root: &Path, error: WatchersError) -> String {
    match error {
        WatchersError::Config(error) => {
            let path = Path::new(&error.file);
            let file = path.strip_prefix(root).unwrap_or(path);
            format!(
                "{}:{}:{}: {}",
                file.display(),
                error.line,
                error.column,
                error.message
            )
        }
        error => error.to_string(),
    }
}

fn watcher_diagnostic(rule: &str, problem: &Problem, buffer: &fogbow_text::Buffer) -> Diagnostic {
    let row = (problem.line.saturating_sub(1) as usize).min(buffer.line_count().saturating_sub(1));
    let line = buffer
        .line(row)
        .map_or_else(String::new, |line| line.to_string());
    let line = line.strip_suffix('\n').unwrap_or(&line);
    let start = buffer.line_to_byte(row);
    let range = if let Some(column) = problem.column {
        let line_end = start + line.len();
        line.char_indices()
            .nth(column.saturating_sub(1) as usize)
            .map_or(line_end..line_end, |(offset, character)| {
                start + offset..start + offset + character.len_utf8()
            })
    } else {
        start..start + line.len()
    };
    Diagnostic::local(
        SERVER,
        range,
        Severity::Error,
        "File Watchers",
        Some(single_line(rule)),
        problem.message.clone(),
    )
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink, thread, time::Duration};

    thread_local! {
        pub(super) static DIAGNOSTIC_GATE: std::cell::Cell<Option<Box<dyn FnOnce() + Send>>> =
            const { std::cell::Cell::new(None) };
    }

    fn controls(paused: bool) -> Mutex<Controls> {
        Mutex::new(Controls {
            paused,
            watchers: None,
            stopping: false,
            started_engine: false,
            done: None,
        })
    }

    #[test]
    fn the_host_publishes_only_canonical_project_problems() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("project");
        fs::create_dir(&root).unwrap();
        let source = root.join("source.ts");
        fs::write(&source, "").unwrap();
        fs::write(base.join("outside.ts"), "").unwrap();
        symlink(&source, root.join("internal.ts")).unwrap();
        symlink(base.join("outside.ts"), root.join("escaped.ts")).unwrap();
        let mut host = Host::new(
            root.clone(),
            TrustStore::load(base.join("trust")),
            "/bin".into(),
            Weak::new(),
        );
        let mut updates = Vec::new();
        host.receive(
            WatcherEvent::Finished {
                rule: "check".into(),
                status: Some(ExitStatus::Code(1)),
                problems: ["internal.ts", "escaped.ts", "missing.ts"]
                    .map(|path| Problem {
                        path: root.join(path),
                        line: 1,
                        column: None,
                        message: "error".into(),
                    })
                    .into(),
            },
            &controls(false),
            &mut updates,
        );
        let [Update::Event(WatcherEvent::Finished { problems, .. })] = updates.as_slice() else {
            panic!("expected a finished event");
        };
        assert_eq!(
            problems
                .iter()
                .map(|problem| &problem.path)
                .collect::<Vec<_>>(),
            [&source]
        );
    }

    #[test]
    fn a_paused_host_blocks_when_its_input_is_idle() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("project");
        fs::create_dir_all(root.join(".fogbow")).unwrap();
        fs::write(
            root.join(CONFIG_PATH),
            r#"{"watchers":[{"name":"check","files":["*.ts"],"program":"/usr/bin/true"}]}"#,
        )
        .unwrap();
        let mut trust = TrustStore::load(dir.path().join("trust"));
        trust.trust(&root).unwrap();
        let (send, input) = mpsc::channel();
        let send = Arc::new(send);
        let mut host = Host::new(root, trust, "/bin".into(), Arc::downgrade(&send));
        let (output, mut updates) = async_mpsc::unbounded();
        let controls = controls(true);
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                host.run(input, output, &controls);
                host.waits
            });
            let batch = futures::executor::block_on(updates.next()).unwrap();
            assert!(matches!(batch.as_slice(), [Update::Rules(Ok(rules))] if rules.len() == 1));
            thread::sleep(Duration::from_millis(150));
            drop(send);
            let waits = worker.join().unwrap();
            assert_eq!(waits, 1, "the idle host did not block");
        });
    }

    #[test]
    fn stopping_reaps_other_process_groups_while_diagnostics_are_blocked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join(".fogbow")).unwrap();
        fs::write(root.join("check.ts"), "").unwrap();
        fs::write(
            root.join(CONFIG_PATH),
            r#"{"watchers":[
                {"name":"hold","files":["hold.ts"],"program":"/bin/sh","debounce_ms":0,
                 "args":["-c","trap '' TERM; printf '%s\\n' \"$$\" > process-id; exec /bin/sleep 60"]},
                {"name":"check","files":["check.ts"],"program":"/bin/echo","debounce_ms":0,
                 "args":["check.ts:1:1: error"],"output_filter":"$FILE_PATH$:$LINE$:$COLUMN$: $MESSAGE$"}
            ]}"#,
        )
        .unwrap();
        let mut trust = TrustStore::load(root.join("trust"));
        trust.trust(&root).unwrap();
        let (entered, blocked) = mpsc::channel();
        let (release, held) = mpsc::channel::<()>();
        DIAGNOSTIC_GATE.set(Some(Box::new(move || {
            entered.send(()).unwrap();
            let _ = held.recv();
        })));
        let (mut session, _updates) = Session::start(
            root.clone(),
            trust.directory().to_owned(),
            "/bin".into(),
            false,
        );
        let change = |path: &str| {
            session
                .sender
                .send(Input::Project(ProjectEvent::Changes(vec![ProjectChange {
                    path: path.into(),
                    kind: ChangeKind::Changed,
                }])))
                .unwrap();
        };
        change("hold.ts");
        let deadline = Instant::now() + Duration::from_secs(5);
        let group: libc::pid_t = loop {
            if let Ok(text) = fs::read_to_string(root.join("process-id"))
                && text.ends_with('\n')
            {
                break text.trim().parse().unwrap();
            }
            assert!(
                Instant::now() < deadline,
                "the remaining watcher did not start"
            );
            thread::sleep(Duration::from_millis(10));
        };
        change("check.ts");
        blocked.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(session.stop());

        let deadline = Instant::now() + Duration::from_secs(3);
        let acknowledged = loop {
            if session.exit.try_recv() == Ok(Some(())) {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            thread::sleep(Duration::from_millis(10));
        };
        // SAFETY: Signal zero only probes the test watcher's process group.
        let reaped = (unsafe { libc::killpg(group, 0) }) == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        drop(release);
        if !acknowledged {
            let _ = futures::executor::block_on(session.exit);
        }
        assert!(
            reaped,
            "the process group survived while the host was blocked"
        );
        assert!(
            acknowledged,
            "reaping was not acknowledged independently of the host"
        );
    }
}
