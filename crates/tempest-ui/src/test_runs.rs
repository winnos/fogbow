//! Discover tests from editor snapshots and forward runner events to the workbench.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use futures::{
    FutureExt, StreamExt,
    channel::{mpsc, oneshot},
    future::{BoxFuture, Either, Shared, select},
};
use gpui::{Context, Task, Window};
use tempest_project::{TrustStore, read_bounded};
use tempest_test::{
    ConfigCache, Runner, RunnerKind, Scope, TestEvent, TestKiller, TestNode, TestRequest,
    debug_command, list_tests_for, run, runner_for_file,
};

use crate::{
    debug::Availability,
    foundation::Foundation,
    state::{
        debug::{LaunchKind, LaunchRequest},
        documents::{Document, DocumentId},
        label::single_line,
        menu::Row,
        test_runs::{LastRun, ResultRow, TestRuns, package_dir_for},
        test_subject::is_test_path,
        tooltip::Rect,
        virtual_tree::Key,
    },
};

pub(crate) const DISCOVERY_DEBOUNCE: Duration = Duration::from_millis(150);
const TEST_DEBUG_RETRY: Duration = Duration::from_secs(1);
const MAX_RUNNER_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
type Exit = Shared<BoxFuture<'static, ()>>;

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) state: TestRuns,
    pub(crate) menu_target: Option<MenuTarget>,
    pub(crate) last_runner: Option<RunnerKind>,
    config_cache: Arc<ConfigCache>,
    documents: HashMap<DocumentId, Discovery>,
    debug_availability: Vec<Availability<TestDebugKey>>,
    worker: Option<Worker>,
    stopping: Vec<Exit>,
    #[cfg(test)]
    pub(crate) spawn_worker: bool,
    #[cfg(test)]
    pub(crate) requests: Vec<LastRun>,
    #[cfg(test)]
    pub(crate) wake: Option<std::sync::mpsc::Receiver<()>>,
    #[cfg(test)]
    pub(crate) debug_lookup_gate: Option<oneshot::Receiver<()>>,
}

#[derive(Clone, PartialEq, Eq)]
struct TestDebugKey {
    root: PathBuf,
    file: PathBuf,
    listed: Option<RunnerKind>,
    last: Option<(PathBuf, RunnerKind)>,
}

pub(crate) enum MenuTarget {
    Gutter {
        document: DocumentId,
        version: u64,
        row: usize,
        chains: Vec<Vec<String>>,
    },
    Result(Key),
}

struct Discovery {
    path: PathBuf,
    version: u64,
    runner: Option<Runner>,
    _task: Task<()>,
}

struct Worker {
    control: Arc<Mutex<Control>>,
    cancel_launch: oneshot::Sender<()>,
    exit: Exit,
}

enum Control {
    Starting,
    Running(TestKiller),
    Cancelled,
}

impl Worker {
    fn stop(self) -> Exit {
        let mut control = self.control.lock().unwrap();
        if let Control::Running(killer) = std::mem::replace(&mut *control, Control::Cancelled) {
            killer.kill();
        }
        let _ = self.cancel_launch.send(());
        self.exit
    }
}

impl Foundation {
    pub(crate) fn sync_test_discovery(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self
            .project_root
            .as_deref()
            .filter(|_| self.server_trust() == Some(true))
        else {
            self.tests.documents.clear();
            return;
        };
        self.tests.documents.retain(|id, _| {
            self.documents
                .get(*id)
                .and_then(|doc| test_path(doc, root))
                .is_some()
        });
        for doc in &self.documents.tabs {
            let Some(path) = test_path(doc, root) else {
                continue;
            };
            let previous = self
                .tests
                .documents
                .get(&doc.id)
                .filter(|entry| entry.path == path);
            if previous.is_some_and(|entry| entry.version == doc.version) {
                continue;
            }
            let (id, version) = (doc.id, doc.version);
            let snapshot = doc.buffer.as_ref().expect("open test buffer").snapshot();
            let runner = previous.and_then(|entry| entry.runner.clone());
            let debounce = previous.is_some();
            self.tests.state.expect_listing(path, version);
            let work_root = root.to_owned();
            let work_path = path.to_owned();
            let config_cache = self.tests.config_cache.clone();
            let task = cx.spawn(async move |this, cx| {
                if debounce {
                    cx.background_executor().timer(DISCOVERY_DEBOUNCE).await;
                }
                let lookup_path = work_path.clone();
                let (runner, nodes) = cx
                    .background_executor()
                    .spawn(async move {
                        let source = snapshot.to_string();
                        let runner =
                            package_dir_for(&lookup_path, &work_root).and_then(|package| {
                                runner_for_file(
                                    &work_root,
                                    &package,
                                    &lookup_path,
                                    &source,
                                    &config_cache,
                                )
                                .ok()
                                .flatten()
                            });
                        let nodes = runner.as_ref().map_or_else(Vec::new, |runner| {
                            list_tests_for(runner.kind, &lookup_path, &source)
                        });
                        (runner, nodes)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let current = this.project_root.as_deref().is_some_and(|root| {
                        this.server_trust() == Some(true)
                            && this.documents.get(id).is_some_and(|doc| {
                                doc.version == version && test_path(doc, root) == Some(&work_path)
                            })
                    });
                    if current
                        && let Some(entry) = this.tests.documents.get_mut(&id)
                        && entry.version == version
                        && entry.path == work_path
                        && this.tests.state.set_listed(&work_path, version, nodes)
                    {
                        entry.runner = runner;
                        cx.notify();
                    }
                });
            });
            self.tests.documents.insert(
                id,
                Discovery {
                    path: path.to_owned(),
                    version,
                    runner,
                    _task: task,
                },
            );
        }
    }

    pub(crate) fn test_runner(&self, doc: &Document) -> Option<&Runner> {
        self.tests
            .documents
            .get(&doc.id)
            .filter(|entry| entry.path == doc.path)
            .and_then(|entry| entry.runner.as_ref())
    }

    fn listed_test_runner(&self, file: &Path) -> Option<&Runner> {
        self.tests
            .documents
            .values()
            .find(|entry| entry.path == file)?
            .runner
            .as_ref()
    }

    /// Start a scope in the active test file's package.
    pub fn run_tests(&mut self, scope: Scope, cx: &mut Context<Self>) -> Result<(), &'static str> {
        if self.server_trust() != Some(true) {
            return Err("Running tests requires a trusted folder");
        }
        let runner = self
            .documents
            .active()
            .and_then(|doc| self.test_runner(doc))
            .filter(|runner| runner.bin.is_some())
            .ok_or("No installed test runner for the active file")?;
        let request = LastRun {
            package_dir: runner.package_dir.clone(),
            scope,
        };
        self.start_test_run(runner.kind, request, cx)
    }

    fn start_test_run(
        &mut self,
        kind: RunnerKind,
        request: LastRun,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if self.quit_started || self.project_switch_waiting {
            return Err("Tests are unavailable while the project is closing");
        }
        let trust = self
            .folder_trust
            .as_ref()
            .filter(|trust| trust.answer() == Some(true))
            .ok_or("Running tests requires a trusted folder")?;
        let root = self
            .project_root
            .clone()
            .ok_or("Open a project to run tests")?;
        let trust_dir = trust.store().directory().to_owned();
        self.stop_tests(cx);
        if self.tests.last_runner != Some(kind) {
            self.tests.state.projects.clear();
        }
        let epoch = self.tests.state.begin(request.clone());
        self.tests.last_runner = Some(kind);
        self.tests_panel.open_on_render = true;
        cx.notify();
        #[cfg(test)]
        if !self.tests.spawn_worker {
            self.tests.requests.push(request);
            return Ok(());
        }

        let path = crate::run_environment::path(
            self.run_environment.as_ref(),
            &mut self.runs.path_probe,
            cx,
        );
        let control = Arc::new(Mutex::new(Control::Starting));
        let (cancel_launch, cancellation) = oneshot::channel();
        let (exited, exit) = oneshot::channel();
        let (updates, mut receiver) = mpsc::unbounded();
        self.tests.worker = Some(Worker {
            control: control.clone(),
            cancel_launch,
            exit: async move {
                let _ = exit.await;
            }
            .boxed()
            .shared(),
        });
        #[cfg(test)]
        let (wake, wakes) = std::sync::mpsc::channel();
        #[cfg(test)]
        {
            self.tests.wake = Some(wakes);
        }
        thread::spawn(move || {
            let forward = |result| {
                let sent = updates.unbounded_send(result).is_ok();
                #[cfg(test)]
                let _ = wake.send(());
                sent
            };
            let resolution = futures::executor::block_on(select(cancellation, path));
            let starting = matches!(*control.lock().unwrap(), Control::Starting);
            if let Either::Right((resolution, _)) = resolution
                && starting
            {
                let trust = TrustStore::load(trust_dir);
                let request = TestRequest {
                    project_root: &root,
                    package_dir: &request.package_dir,
                    runner: Some(kind),
                    scope: request.scope,
                    coverage: false,
                    options: Default::default(),
                    invocation_events: kind == RunnerKind::Jest,
                    path_env: &resolution.path,
                };
                match run(&request, &trust) {
                    Ok(run) => {
                        {
                            let mut control = control.lock().unwrap();
                            if matches!(*control, Control::Cancelled) {
                                run.killer().kill();
                            } else {
                                *control = Control::Running(run.killer());
                            }
                        }
                        loop {
                            match run.events().recv() {
                                Ok(event) => {
                                    let completed = matches!(event, TestEvent::Completed { .. });
                                    if !forward(Ok(event)) || completed {
                                        break;
                                    }
                                }
                                Err(error) => {
                                    forward(Err(format!(
                                        "Test runner ended before completion: {error}"
                                    )));
                                    break;
                                }
                            }
                        }
                    }
                    Err(error) => {
                        forward(Err(error.to_string()));
                    }
                }
            }
            let _ = exited.send(());
            #[cfg(test)]
            let _ = wake.send(());
        });
        cx.spawn(async move |this, cx| {
            while let Some(event) = receiver.next().await {
                if this
                    .update(cx, |this, cx| this.update_test_run(epoch, event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Ok(())
    }

    pub(crate) fn tests_can_rerun(&self) -> bool {
        self.tests.last_runner.is_some()
            && self.tests.state.last.is_some()
            && self.server_trust() == Some(true)
            && !self.project_switch_waiting
    }

    pub(crate) fn tests_have_failures(&self) -> bool {
        self.tests
            .last_runner
            .is_some_and(|runner| self.tests.state.failed_for_last(runner).next().is_some())
    }

    pub(crate) fn test_result_run_disabled_reason(
        &self,
        result: Option<(&Path, &ResultRow)>,
    ) -> Option<&'static str> {
        let Some((file, _)) = result else {
            return Some("Select a test or test file to run");
        };
        if self.server_trust() != Some(true) {
            Some("Running tests requires a trusted folder")
        } else if self.quit_started || self.project_switch_waiting {
            Some("Tests are unavailable while the project is closing")
        } else if self.tests.state.running {
            Some("A test run is already in progress")
        } else if !self
            .tests
            .last_runner
            .zip(self.tests.state.last.as_ref())
            .is_some_and(|(_, last)| file.starts_with(&last.package_dir))
        {
            Some("Run tests in the selected file's package first")
        } else {
            None
        }
    }

    pub(crate) fn run_test_result(&mut self, key: &Key, cx: &mut Context<Self>) {
        let state = &self.tests.state;
        let Some(row) = state.visible_rows().get(key) else {
            return;
        };
        if self
            .test_result_run_disabled_reason(state.file_for(row).map(|file| (file, row)))
            .is_some()
        {
            return;
        }
        if let (Some(kind), Some(last), Some(scope)) = (
            self.tests.last_runner,
            &state.last,
            state.scope_for_result(row),
        ) {
            // The selected file may use another runner in the same package.
            let kind = state
                .file_for(row)
                .and_then(|file| self.listed_test_runner(file))
                .filter(|runner| runner.package_dir == last.package_dir)
                .map_or(kind, |runner| runner.kind);
            let request = LastRun {
                package_dir: last.package_dir.clone(),
                scope,
            };
            let _ = self.start_test_run(kind, request, cx);
        }
    }

    pub(crate) fn rerun_tests(&mut self, failed: bool, cx: &mut Context<Self>) {
        if !self.tests_can_rerun() {
            return;
        }
        let (Some(kind), Some(mut request)) =
            (self.tests.last_runner, self.tests.state.last.clone())
        else {
            return;
        };
        if failed {
            let tests: Vec<_> = self
                .tests
                .state
                .failed_for_last(kind)
                .map(|(file, names)| (file.to_owned(), names.to_vec()))
                .collect();
            if tests.is_empty() {
                return;
            }
            request.scope = Scope::Failed(tests);
        }
        let _ = self.start_test_run(kind, request, cx);
    }

    pub fn stop_tests(&mut self, cx: &mut Context<Self>) {
        self.tests.stopping.retain(|exit| exit.peek().is_none());
        if let Some(worker) = self.tests.worker.take() {
            let exit = worker.stop();
            cx.background_executor().spawn(exit.clone()).detach();
            self.tests.stopping.push(exit);
        }
        if self.tests.state.running {
            self.tests.state.stop();
            cx.notify();
        }
    }

    pub(crate) fn shutdown_test_runs(&mut self) -> Vec<BoxFuture<'static, ()>> {
        self.tests.state.stop();
        let mut exits = std::mem::take(&mut self.tests.stopping);
        exits.extend(self.tests.worker.take().map(Worker::stop));
        exits.into_iter().map(FutureExt::boxed).collect()
    }

    pub(crate) fn update_test_run(
        &mut self,
        epoch: u64,
        event: Result<TestEvent, String>,
        cx: &mut Context<Self>,
    ) {
        if !self.tests.state.accepts(epoch) {
            return;
        }
        match event {
            Ok(event) => {
                if let Some(runner) = self.tests.last_runner {
                    self.tests.state.apply_from_runner(epoch, &event, runner);
                } else {
                    self.tests.state.apply(epoch, &event);
                }
            }
            Err(error) => {
                self.tests.state.stop();
                self.tests.state.error = Some(error);
            }
        }
        if !self.tests.state.running {
            self.tests.worker.take();
        }
        cx.notify();
    }
}

fn test_path<'a>(doc: &'a Document, root: &Path) -> Option<&'a Path> {
    let path = doc.key()?.path();
    (doc.merge().is_none()
        && doc.buffer.is_some()
        && doc.valid_utf8
        && doc.mode.language_features_enabled()
        && path.starts_with(root)
        && is_test_path(path))
    .then_some(path)
}

impl Foundation {
    pub(crate) fn test_discovery_ready(&self, doc: &Document) -> bool {
        self.tests
            .documents
            .get(&doc.id)
            .is_none_or(|entry| entry._task.is_ready())
    }

    pub(crate) fn test_run_disabled_reason(&self) -> Option<&'static str> {
        if self.server_trust() != Some(true) {
            Some("Running tests requires a trusted folder")
        } else if self.tests.state.running {
            Some("A test run is already in progress")
        } else if !self
            .documents
            .active()
            .and_then(|doc| self.test_runner(doc))
            .is_some_and(|runner| runner.bin.is_some())
        {
            Some("No installed test runner for the active file")
        } else {
            None
        }
    }

    pub(crate) fn run_tests_in_file(&mut self, cx: &mut Context<Self>) {
        if self.test_run_disabled_reason().is_none()
            && let Some(key) = self.documents.active().and_then(Document::key)
        {
            let _ = self.run_tests(Scope::File(key.path().to_owned()), cx);
        }
    }

    pub(crate) fn open_test_run_menu(
        &mut self,
        row: usize,
        anchor: Rect,
        disabled_reason: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(key) = doc.key() else { return };
        let tests = self.tests.state.gutter_tests_on_row(key.path(), row);
        if tests.is_empty() {
            return;
        }
        let mut rows: Vec<_> = tests
            .iter()
            .enumerate()
            .map(|(index, test)| {
                let name = single_line(test.chain.last().expect("listed test name"));
                let mut row = Row::choice(format!("Run '{name}'"), index);
                row.enabled = disabled_reason.is_none();
                row.disabled_reason = disabled_reason;
                row
            })
            .collect();
        let reason = self.test_debug_disabled_reason(key.path(), None);
        rows.extend(tests.iter().enumerate().map(|(index, test)| {
            let name = single_line(test.chain.last().expect("listed test name"));
            let mut row = Row::choice(format!("Debug '{name}'"), tests.len() + index);
            row.enabled = reason.is_none();
            row.disabled_reason = reason;
            row
        }));
        if tempest_run::typescript::is_runnable(key.path()) {
            let mut row = Row::choice("Run File with Node".into(), rows.len());
            row.enabled = self.run_file_available();
            rows.push(row);
        }
        let target = MenuTarget::Gutter {
            document: doc.id,
            version: doc.version,
            row,
            chains: tests.iter().map(|test| test.chain.clone()).collect(),
        };
        self.diagnostic_hover.hide();
        self.open_choice_menu(rows, anchor, cx);
        self.tests.menu_target = Some(target);
    }

    pub(crate) fn open_test_result_menu(
        &mut self,
        key: &Key,
        anchor: Rect,
        cx: &mut Context<Self>,
    ) {
        let state = &self.tests.state;
        let Some(row) = state.visible_rows().get(key) else {
            return;
        };
        let Some(file) = state.file_for(row) else {
            return;
        };
        let name = single_line(&row.name);
        let run_reason = self.test_result_run_disabled_reason(Some((file, row)));
        let debug_reason = self.test_debug_disabled_reason(file, self.tests.last_runner);
        let rows = [("Run", run_reason), ("Debug", debug_reason)]
            .into_iter()
            .enumerate()
            .map(|(index, (label, reason))| {
                let mut row = Row::choice(format!("{label} '{name}'"), index);
                row.enabled = reason.is_none();
                row.disabled_reason = reason;
                row
            })
            .collect();
        self.open_choice_menu(rows, anchor, cx);
        self.tests.menu_target = Some(MenuTarget::Result(key.clone()));
    }

    fn refresh_test_result_debug_menu(&mut self) {
        let Some(MenuTarget::Result(key)) = &self.tests.menu_target else {
            return;
        };
        let state = &self.tests.state;
        let reason = state
            .visible_rows()
            .get(key)
            .and_then(|row| state.file_for(row))
            .map_or(Some("Select a test or test file to debug"), |file| {
                self.test_debug_disabled_reason(file, self.tests.last_runner)
            });
        if let Some(row) = self
            .menu
            .as_mut()
            .and_then(|menu| menu.state.levels[0].rows.get_mut(1))
        {
            row.enabled = reason.is_none();
            row.disabled_reason = reason;
        }
    }

    pub(crate) fn debug_test_result(
        &mut self,
        key: &Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &self.tests.state;
        if let Some(row) = state.visible_rows().get(key)
            && let Some(file) = state.file_for(row)
            && let Some(chain) = state.source_chain(row)
        {
            let (file, line) = (file.to_owned(), row.line);
            self.debug_test(&file, &chain, line, self.tests.last_runner, window, cx);
        }
    }

    pub(crate) fn pick_test_run_menu(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.tests.menu_target.take() else {
            return;
        };
        self.clear_menu(cx);
        let MenuTarget::Gutter {
            document,
            version,
            row,
            chains,
        } = target
        else {
            if let MenuTarget::Result(key) = target {
                match index {
                    0 => self.run_test_result(&key, cx),
                    1 => self.debug_test_result(&key, window, cx),
                    _ => {}
                }
            }
            return;
        };
        if index == chains.len() * 2 {
            if let Some(doc) = self.documents.active()
                && doc.id == document
                && doc.version == version
                && doc
                    .key()
                    .is_some_and(|key| tempest_run::typescript::is_runnable(key.path()))
            {
                self.run_file(window, cx);
            }
            return;
        }
        let debug = index >= chains.len();
        let index = if debug { index - chains.len() } else { index };
        if let Some(doc) = self.documents.active()
            && doc.id == document
            && doc.version == version
            && let Some(key) = doc.key()
            && let Some(chain) = chains.get(index)
            && self
                .tests
                .state
                .gutter_tests_on_row(key.path(), row)
                .iter()
                .any(|test| test.chain == *chain)
        {
            if debug {
                let file = key.path().to_owned();
                self.debug_test(&file, chain, u32::try_from(row + 1).ok(), None, window, cx);
            } else if self.test_run_disabled_reason().is_none() {
                let scope =
                    self.tests
                        .state
                        .scope_for(key.path(), chain, u32::try_from(row + 1).ok());
                let _ = self.run_tests(scope, cx);
            }
        }
    }

    fn test_debug_key(&self, file: &Path, kind: Option<RunnerKind>) -> Option<TestDebugKey> {
        Some(TestDebugKey {
            root: self.project_root.clone()?,
            file: file.to_owned(),
            listed: self.listed_test_runner(file).map(|runner| runner.kind),
            last: self
                .tests
                .state
                .last
                .as_ref()
                .map(|last| last.package_dir.clone())
                .zip(kind),
        })
    }

    pub(crate) fn invalidate_test_debug_availability(&mut self, cx: &mut Context<Self>) {
        self.tests.debug_availability.clear();
        cx.notify();
    }

    pub(crate) fn sync_test_debug_availability(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self
            .project_root
            .as_deref()
            .filter(|_| self.server_trust() == Some(true))
        else {
            self.tests.debug_availability.clear();
            return;
        };
        let gutter = self
            .documents
            .active()
            .and_then(|doc| test_path(doc, root))
            .and_then(|file| self.test_debug_key(file, None));
        let selected = (self.dock.showing(crate::state::dock::ToolWindowId::Tests))
            .then(|| self.selected_test_to_debug())
            .flatten()
            .and_then(|(file, _)| self.test_debug_key(file, self.tests.last_runner));
        let keys = [gutter, selected];
        self.tests
            .debug_availability
            .retain(|cached| keys.iter().flatten().any(|key| *key == cached.key));
        for key in keys.into_iter().flatten() {
            if self
                .tests
                .debug_availability
                .iter()
                .any(|cached| cached.key == key)
            {
                continue;
            }
            let lookup = key.clone();
            let config_cache = self.tests.config_cache.clone();
            let task = cx.spawn(async move |this, cx| {
                let executor = cx.background_executor().clone();
                loop {
                    let key = lookup.clone();
                    let config_cache = config_cache.clone();
                    let result = executor
                        .spawn(async move {
                            debug_test_target(&key, &[], None, None, &config_cache).map(|_| ())
                        })
                        .await;
                    let current = this
                        .update(cx, |this, cx| {
                            let Some(cached) = this
                                .tests
                                .debug_availability
                                .iter_mut()
                                .find(|cached| cached.key == lookup)
                            else {
                                return false;
                            };
                            if cached.result != Some(result) {
                                cached.result = Some(result);
                                this.refresh_test_result_debug_menu();
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !current || result.is_ok() {
                        break;
                    }
                    // The project watcher excludes installed packages under node_modules.
                    executor.timer(TEST_DEBUG_RETRY).await;
                }
            });
            self.tests.debug_availability.push(Availability {
                key,
                result: None,
                _task: task,
            });
        }
    }

    pub(crate) fn test_debug_disabled_reason(
        &self,
        file: &Path,
        kind: Option<RunnerKind>,
    ) -> Option<&'static str> {
        self.debug_start_disabled_reason().or_else(|| {
            let key = self.test_debug_key(file, kind)?;
            self.tests
                .debug_availability
                .iter()
                .find(|cached| cached.key == key)
                .map_or(
                    Some("Checking debug availability"),
                    Availability::disabled_reason,
                )
        })
    }

    pub(crate) fn debug_test(
        &mut self,
        file: &Path,
        chain: &[String],
        line: Option<u32>,
        kind: Option<RunnerKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.test_debug_disabled_reason(file, kind).is_some() {
            return;
        }
        let Some(key) = self.test_debug_key(file, kind) else {
            return;
        };
        let ticket = self.debug.next_lookup_ticket();
        let lookup_key = key.clone();
        let chain = chain.to_vec();
        let nodes = self.tests.state.listed_nodes(file);
        let config_cache = self.tests.config_cache.clone();
        #[cfg(test)]
        let gate = self.tests.debug_lookup_gate.take();
        let lookup = cx.background_executor().spawn(async move {
            #[cfg(test)]
            if let Some(gate) = gate {
                gate.await.unwrap();
            }
            debug_test_target(&lookup_key, &chain, line, nodes.as_deref(), &config_cache)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = lookup.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.debug.is_current_lookup(ticket) {
                    return;
                }
                if result.is_err() {
                    this.tests
                        .debug_availability
                        .retain(|cached| cached.key != key);
                }
                if this.project_root.as_ref() == Some(&key.root)
                    && this.debug_start_disabled_reason().is_none()
                    && let Ok(mut request) = result
                {
                    request.breakpoints = this.breakpoint_requests();
                    this.start_debug(request, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn debug_test_target(
    key: &TestDebugKey,
    chain: &[String],
    line: Option<u32>,
    nodes: Option<&[TestNode]>,
    config_cache: &ConfigCache,
) -> Result<LaunchRequest, &'static str> {
    let root = key
        .root
        .canonicalize()
        .map_err(|_| "Open a project to debug")?;
    let file = key
        .file
        .canonicalize()
        .ok()
        .filter(|file| file.starts_with(&root) && file.is_file())
        .ok_or("Test file is missing or is outside the project")?;
    let package_dir = package_dir_for(&file, &root).ok_or("No test package in the project")?;
    let kind = key
        .listed
        .or_else(|| {
            let source = read_bounded(&file, MAX_RUNNER_SOURCE_BYTES)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .unwrap_or_default();
            runner_for_file(&root, &package_dir, &file, &source, config_cache)
                .ok()
                .flatten()
                .map(|runner| runner.kind)
        })
        .or_else(|| {
            key.last
                .as_ref()
                .filter(|(last, _)| *last == package_dir)
                .map(|(_, kind)| *kind)
        })
        .ok_or("No test runner for this file")?;
    let runner = Runner {
        kind,
        package_dir,
        bin: None,
    };
    if matches!(runner.kind, RunnerKind::Karma | RunnerKind::Cypress) {
        return Err("Debug is available for Jest, Vitest, Mocha and Playwright");
    }
    let chains = match TestRuns::debug_scope_for(&file, chain, line, nodes, runner.kind) {
        Scope::Test { names, .. } => vec![names],
        Scope::Failed(tests) => tests.into_iter().map(|(_, names)| names).collect(),
        Scope::File(_) | Scope::All => Vec::new(),
    };
    let (entry, args) = debug_command(&root, &runner, &file, &chains)
        .ok_or("The runner entry is missing or the runner is outside the project")?;
    let args = args
        .iter()
        .map(|arg| arg.to_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
        .ok_or("Debug test arguments must be valid UTF-8")?;
    Ok(LaunchRequest {
        name: chain
            .last()
            .cloned()
            .unwrap_or_else(|| runner.kind.name().to_owned()),
        root,
        target: LaunchKind::Program(entry),
        args,
        cwd: runner.package_dir,
        breakpoints: Vec::new(),
        exception_filters: Vec::new(),
    })
}
