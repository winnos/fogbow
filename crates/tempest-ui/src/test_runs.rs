//! Discover tests from editor snapshots and forward runner events to the workbench.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, SystemTime},
};

use futures::{
    FutureExt, StreamExt,
    channel::{mpsc, oneshot},
    future::{BoxFuture, Either, Shared, select},
};
use gpui::{Context, Task, Window};
use tempest_project::{TrustStore, read_bounded};
use tempest_run::Target;
use tempest_test::{
    ConfigCache, Runner, RunnerKind, RunnerOptions, Scope, TestEvent, TestKiller, TestNode,
    TestRequest, debug_command, list_tests_for, playwright_cli, playwright_projects, run,
    runner_for_file,
};

use crate::{
    debug::Availability,
    foundation::Foundation,
    python_tests,
    state::{
        coverage::{CoverageResult, DocumentStamp, FileEntry},
        debug::{LaunchKind, LaunchRequest},
        dock::ToolWindowId,
        documents::{Document, DocumentId},
        label::single_line,
        menu::Row,
        runs::Identity,
        test_runs::{LastRun, ResultRow, TestRuns, package_dir_for},
        test_subject::is_test_path,
        tooltip::Rect,
        virtual_tree::Key,
    },
};

pub(crate) const DISCOVERY_DEBOUNCE: Duration = Duration::from_millis(150);
const TEST_DEBUG_RETRY: Duration = Duration::from_secs(1);
const MAX_RUNNER_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
const COVERAGE_RUNNERS: &str = "Coverage is available for Jest, Vitest and Mocha";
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
    project_probe: Option<ProjectProbe>,
    project_probe_package: Option<PathBuf>,
    project_catalog: HashMap<PathBuf, ProjectCatalog>,
    project_selection_package: Option<PathBuf>,
    #[cfg(test)]
    pub(crate) spawn_worker: bool,
    #[cfg(test)]
    pub(crate) requests: Vec<LastRun>,
    #[cfg(test)]
    pub(crate) wake: Option<std::sync::mpsc::Receiver<()>>,
    #[cfg(test)]
    pub(crate) debug_lookup_gate: Option<oneshot::Receiver<()>>,
    pub(crate) pytest: Option<python_tests::Environment>,
}

#[derive(Clone, PartialEq, Eq)]
struct TestDebugKey {
    root: PathBuf,
    file: PathBuf,
    listed: Option<RunnerKind>,
    last: Option<(PathBuf, RunnerKind)>,
}

#[derive(Default)]
struct DebugTestSelection {
    chain: Vec<String>,
    line: Option<u32>,
    line_on_disk: Option<u32>,
    title_from_result: bool,
}

pub(crate) enum MenuTarget {
    Gutter {
        document: DocumentId,
        version: u64,
        row: usize,
        chains: Vec<Vec<String>>,
    },
    Result(Key),
    PlaywrightProjects(PathBuf),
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

#[derive(Clone)]
struct ProjectCatalog {
    config: Option<(PathBuf, SystemTime)>,
    names: Vec<String>,
}

struct ProjectProbe {
    cancelled: Arc<AtomicBool>,
    cancel_path: oneshot::Sender<()>,
    exit: Exit,
}

impl ProjectProbe {
    fn stop(self) -> Exit {
        self.cancelled.store(true, Ordering::Release);
        let _ = self.cancel_path.send(());
        self.exit
    }
}

enum Control {
    Starting,
    Running(TestKiller),
    Cancelled,
}

enum RunUpdate {
    Event(TestEvent),
    Coverage(CoverageResult),
}

impl Host {
    pub(crate) fn run_pid(&self) -> Option<u32> {
        let control = self.worker.as_ref()?.control.lock().unwrap();
        match &*control {
            Control::Running(killer) => killer.pid(),
            Control::Starting | Control::Cancelled => None,
        }
    }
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
    #[cfg(test)]
    pub(crate) fn project_preflight_pending(&self) -> bool {
        self.tests.project_probe.is_some()
    }

    pub(crate) fn sync_test_discovery(&mut self, cx: &mut Context<Self>) {
        self.sync_coverage_documents(cx);
        self.sync_pytest_environment(cx);
        let Some(root) = self
            .canonical_file_operation_root
            .as_deref()
            .filter(|_| self.server_trust() == Some(true))
        else {
            for entry in self
                .tests
                .documents
                .values()
                .filter(|entry| python_tests::is_test_path(&entry.path))
            {
                self.tests
                    .state
                    .set_listed(&entry.path, entry.version, Vec::new());
            }
            self.tests.documents.clear();
            return;
        };
        let canonical = self.canonical_file_operation_root.as_deref();
        let pytest_paused = self.pause_pytest_discovery();
        self.tests.documents.retain(|id, entry| {
            (!pytest_paused || !python_tests::is_test_path(&entry.path) || entry._task.is_ready())
                && self
                    .documents
                    .get(*id)
                    .and_then(|doc| test_path(doc, root, canonical))
                    .is_some()
        });
        for doc in &self.documents.tabs {
            let Some(path) = test_path(doc, root, canonical) else {
                continue;
            };
            let python = python_tests::is_test_path(path);
            if python && pytest_paused {
                continue;
            }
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
            let work_root = if python {
                canonical.unwrap_or(root)
            } else {
                root
            }
            .to_owned();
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
                        if python {
                            return python_tests::discover(&work_root, &lookup_path, &source);
                        }
                        let runner = if is_rust_test_source(&lookup_path) {
                            // The worker resolves Cargo from Run's PATH when invoked.
                            tempest_test::detect_cargo(&work_root, &lookup_path, "".as_ref())
                                .ok()
                                .flatten()
                        } else {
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
                            })
                        };
                        let nodes = runner.as_ref().map_or_else(Vec::new, |runner| {
                            list_tests_for(runner.kind, &lookup_path, &source)
                        });
                        (runner, nodes)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if python && this.pause_pytest_discovery() {
                        this.tests.documents.remove(&id);
                        return;
                    }
                    let canonical = this.canonical_file_operation_root.as_deref();
                    let current = canonical.is_some_and(|root| {
                        this.server_trust() == Some(true)
                            && this.documents.get(id).is_some_and(|doc| {
                                doc.version == version
                                    && test_path(doc, root, canonical) == Some(&work_path)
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
        let path = doc.key().map_or(doc.path.as_path(), |key| key.path());
        self.tests
            .documents
            .get(&doc.id)
            .filter(|entry| {
                entry.path == doc.path || (python_tests::is_test_path(path) && entry.path == path)
            })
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

    pub(crate) fn playwright_package(&self) -> Option<&Path> {
        if let Some(runner) = self
            .documents
            .active()
            .and_then(|doc| self.test_runner(doc))
        {
            return (runner.kind == RunnerKind::Playwright).then_some(&runner.package_dir);
        }
        (self.tests.last_runner == Some(RunnerKind::Playwright))
            .then(|| {
                self.tests
                    .state
                    .last
                    .as_ref()
                    .map(|run| run.package_dir.as_path())
            })
            .flatten()
    }

    pub(crate) fn playwright_project_names(&self, package: &Path) -> &[String] {
        if self.tests.last_runner == Some(RunnerKind::Playwright)
            && self
                .tests
                .state
                .last
                .as_ref()
                .is_some_and(|last| last.package_dir == package)
            && !self.tests.state.projects.is_empty()
        {
            &self.tests.state.projects
        } else {
            self.tests
                .project_catalog
                .get(package)
                .map_or(&[], |catalog| catalog.names.as_slice())
        }
    }

    pub(crate) fn selected_playwright_project(&self, package: &Path) -> Option<&str> {
        (self.tests.project_selection_package.as_deref() == Some(package))
            .then(|| {
                self.tests
                    .state
                    .selected_projects
                    .first()
                    .map(String::as_str)
                    .filter(|name| !name.is_empty())
            })
            .flatten()
    }

    fn playwright_options(&self, package: &Path, project: Option<&str>) -> RunnerOptions {
        RunnerOptions {
            headed: self.tests.state.headed,
            projects: project
                .or_else(|| self.selected_playwright_project(package))
                .map(str::to_owned)
                .into_iter()
                .collect(),
            ..Default::default()
        }
    }

    pub(crate) fn open_playwright_projects(&mut self, anchor: Rect, cx: &mut Context<Self>) {
        let Some(package) = self.playwright_package().map(Path::to_owned) else {
            return;
        };
        let rows = std::iter::once("All projects".to_owned())
            .chain(
                self.playwright_project_names(&package)
                    .iter()
                    .filter(|name| !name.is_empty())
                    .map(|name| single_line(name)),
            )
            .enumerate()
            .map(|(index, name)| Row::choice(name, index))
            .collect();
        self.open_choice_menu(rows, anchor, cx);
        self.tests.menu_target = Some(MenuTarget::PlaywrightProjects(package));
    }

    pub(crate) fn open_test_trace(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_start_run() {
            return;
        }
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let state = &self.tests.state;
        let rows = state.visible_rows();
        let Some(file) = rows
            .selected()
            .and_then(|key| rows.get(key))
            .and_then(|row| state.file_for(row))
            .map(Path::to_owned)
        else {
            return;
        };
        let path = path.to_owned();
        let lookup_root = root.clone();
        let lookup = cx.background_executor().spawn(async move {
            let package = package_dir_for(&file, &lookup_root)?;
            trace_target(&lookup_root, &package, &path)
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(target) = lookup.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.canonical_file_operation_root.as_ref() == Some(&root) {
                    this.start_run(
                        Identity::from(&target),
                        "Playwright Trace",
                        target,
                        window,
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub(crate) fn sync_playwright_projects(&mut self, cx: &mut Context<Self>) {
        let package = (self.dock.showing(ToolWindowId::Tests)
            && self.server_trust() == Some(true)
            && !self.power_save()
            && !self.quit_started
            && !self.project_switch_waiting)
            .then(|| self.playwright_package().map(Path::to_owned))
            .flatten();
        if self.tests.project_probe_package == package {
            return;
        }
        self.tests.project_probe_package.clone_from(&package);
        self.stop_project_probe(cx);
        let (Some(package), Some(root), Some(trust)) = (
            package,
            self.project_root.clone(),
            self.folder_trust.as_ref(),
        ) else {
            return;
        };
        if self.tests.last_runner == Some(RunnerKind::Playwright)
            && self
                .tests
                .state
                .last
                .as_ref()
                .is_some_and(|last| last.package_dir == package)
            && !self.tests.state.projects.is_empty()
        {
            return;
        }
        let trust_dir = trust.store().directory().to_owned();
        let path = crate::run_environment::path(
            self.run_environment.as_ref(),
            &mut self.runs.path_probe,
            cx,
        );
        let (cancel_path, cancellation) = oneshot::channel();
        let (exited, exit) = oneshot::channel();
        let (finished, result) = oneshot::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.tests.project_probe = Some(ProjectProbe {
            cancelled: cancelled.clone(),
            cancel_path,
            exit: async move {
                let _ = exit.await;
            }
            .boxed()
            .shared(),
        });
        let cached = self.tests.project_catalog.get(&package).cloned();
        let worker_package = package.clone();
        let worker_cancelled = cancelled.clone();
        thread::spawn(move || {
            if let Either::Right((resolution, _)) =
                futures::executor::block_on(select(cancellation, path))
            {
                let config = playwright_config_stamp(&worker_package);
                let catalog = if cached
                    .as_ref()
                    .is_some_and(|cached| cached.config == config)
                {
                    cached
                } else {
                    let request = TestRequest {
                        project_root: &root,
                        package_dir: &worker_package,
                        runner: Some(RunnerKind::Playwright),
                        scope: Scope::All,
                        coverage: false,
                        options: RunnerOptions::default(),
                        invocation_events: false,
                        path_env: &resolution.path,
                    };
                    playwright_projects(&request, &TrustStore::load(trust_dir), &worker_cancelled)
                        .ok()
                        .map(|names| ProjectCatalog { config, names })
                };
                let _ = finished.send(catalog);
            }
            let _ = exited.send(());
        });
        cx.spawn(async move |this, cx| {
            if let Ok(catalog) = result.await {
                let _ = this.update(cx, |this, cx| {
                    if cancelled.load(Ordering::Acquire) {
                        return;
                    }
                    this.stop_project_probe(cx);
                    if let Some(catalog) = catalog {
                        this.tests.project_catalog.insert(package, catalog);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn stop_project_probe(&mut self, cx: &mut Context<Self>) {
        self.tests.stopping.retain(|exit| exit.peek().is_none());
        if let Some(probe) = self.tests.project_probe.take() {
            let exit = probe.stop();
            cx.background_executor().spawn(exit.clone()).detach();
            self.tests.stopping.push(exit);
        }
    }

    /// Start a scope in the active test file's package.
    pub fn run_tests(&mut self, scope: Scope, cx: &mut Context<Self>) -> Result<(), &'static str> {
        self.run_tests_mode(scope, false, cx)
    }

    fn run_tests_mode(
        &mut self,
        scope: Scope,
        coverage: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if self.server_trust() != Some(true) {
            return Err("Running tests requires a trusted folder");
        }
        if let Some(runner) = self.active_cargo_test_runner() {
            return self.start_test_run(
                RunnerKind::Cargo,
                LastRun {
                    package_dir: runner.package_dir,
                    scope,
                    options: RunnerOptions::default(),
                    coverage,
                },
                cx,
            );
        }
        let runner = self
            .documents
            .active()
            .and_then(|doc| self.test_runner(doc))
            .ok_or("No installed test runner for the active file")?;
        if let Some(reason) = self.test_runner_problem(runner) {
            return Err(reason);
        }
        let request = LastRun {
            package_dir: runner.package_dir.clone(),
            scope,
            options: if runner.kind == RunnerKind::Playwright {
                self.playwright_options(&runner.package_dir, None)
            } else {
                RunnerOptions::default()
            },
            coverage,
        };
        self.start_test_run(runner.kind, request, cx)
    }

    fn start_test_run(
        &mut self,
        kind: RunnerKind,
        mut request: LastRun,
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
        let interpreter = if kind == RunnerKind::Pytest {
            if self.web_lsp.seeded_features {
                return Err("Tests are unavailable in the scene driver");
            }
            if let Some(reason) = self.pytest_problem() {
                return Err(reason);
            }
            self.python.model.selected.clone()
        } else {
            None
        };
        if kind == RunnerKind::Cargo {
            if request.coverage {
                return Err(COVERAGE_RUNNERS);
            }
            request.options = self.cargo_test_options(&request.package_dir);
        }
        self.stop_tests(cx);
        if self.tests.last_runner != Some(kind) {
            self.tests.state.projects.clear();
        }
        let epoch = self.tests.state.begin(request.clone());
        self.sync_status_items(cx);
        let coverage_started_at = self.tests.state.coverage_started_at;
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
                let path_env = python_tests::activate(&resolution.path, interpreter.as_deref());
                let started = path_env.map_err(str::to_owned).and_then(|path_env| {
                    let request = TestRequest {
                        project_root: &root,
                        package_dir: &request.package_dir,
                        runner: Some(kind),
                        scope: request.scope,
                        coverage: request.coverage,
                        options: request.options,
                        invocation_events: kind == RunnerKind::Jest,
                        path_env: &path_env,
                    };
                    match interpreter.as_deref() {
                        Some(path) => {
                            tempest_test::run_pytest_with_interpreter(&request, &trust, path)
                        }
                        None => run(&request, &trust),
                    }
                    .map_err(|error| error.to_string())
                });
                match started {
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
                                    let update = match event {
                                        TestEvent::Coverage(coverage) => {
                                            RunUpdate::Coverage(CoverageResult::collect_for_run(
                                                &root,
                                                coverage,
                                                coverage_started_at
                                                    .expect("coverage was requested"),
                                            ))
                                        }
                                        event => RunUpdate::Event(event),
                                    };
                                    if !forward(Ok(update)) || completed {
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
                        forward(Err(error));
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
                    .update(cx, |this, cx| match event {
                        Ok(RunUpdate::Coverage(result)) => {
                            this.tests.state.receive_coverage(epoch, result)
                        }
                        Ok(RunUpdate::Event(event)) => this.update_test_run(epoch, Ok(event), cx),
                        Err(error) => this.update_test_run(epoch, Err(error), cx),
                    })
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
            && self.last_test_runner_problem().is_none()
            && self.tests.state.last.is_some()
            && self.server_trust() == Some(true)
            && !self.project_switch_waiting
    }

    pub(crate) fn last_test_runner_problem(&self) -> Option<&'static str> {
        if self.tests.last_runner == Some(RunnerKind::Pytest) {
            return self.pytest_problem();
        }
        None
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
        } else if python_tests::is_test_path(file) {
            self.pytest_problem()
        } else if self.tests.last_runner == Some(RunnerKind::Cargo)
            && is_rust_test_source(file)
            && self
                .canonical_file_operation_root
                .as_deref()
                .is_some_and(|root| file.starts_with(root))
        {
            None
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

    fn test_result_runner(&self, file: &Path) -> Option<RunnerKind> {
        if python_tests::is_test_path(file) {
            return Some(RunnerKind::Pytest);
        }
        let last = self.tests.state.last.as_ref()?;
        self.listed_test_runner(file)
            .filter(|runner| runner.package_dir == last.package_dir)
            .map(|runner| runner.kind)
            .or(self.tests.last_runner)
    }

    pub(crate) fn run_test_result(&mut self, key: &Key, cx: &mut Context<Self>) {
        self.run_test_result_mode(key, false, cx);
    }

    fn run_test_result_mode(&mut self, key: &Key, coverage: bool, cx: &mut Context<Self>) {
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
        let Some(file) = state.file_for(row) else {
            return;
        };
        if python_tests::is_test_path(file) {
            if let (Some(root), Some(scope)) = (
                self.canonical_file_operation_root.clone(),
                python_tests::result_scope(state, file, row),
            ) {
                self.start_test_result(RunnerKind::Pytest, root, scope, None, coverage, cx);
            }
            return;
        }
        let (Some(last), Some(scope)) = (&state.last, state.scope_for_result(row)) else {
            return;
        };
        if self.tests.last_runner == Some(RunnerKind::Cargo) && is_rust_test_source(file) {
            if let Some(package) = self
                .canonical_file_operation_root
                .as_deref()
                .and_then(|root| package_dir_for(file, root))
            {
                self.start_test_result(RunnerKind::Cargo, package, scope, None, coverage, cx);
            }
            return;
        }
        let package = last.package_dir.clone();
        let project = row.project.clone();
        if let Some(runner) = self
            .listed_test_runner(file)
            .filter(|runner| runner.package_dir == package)
        {
            self.start_test_result(
                runner.kind,
                package,
                scope,
                project.as_deref(),
                coverage,
                cx,
            );
            return;
        }
        let Some(key) = self.test_debug_key(file, self.tests.last_runner) else {
            return;
        };
        let root = key.root.clone();
        let epoch = state.current_epoch();
        let config_cache = self.tests.config_cache.clone();
        let lookup = cx
            .background_executor()
            .spawn(async move { resolve_test_file_runner(&key, &config_cache) });
        cx.spawn(async move |this, cx| {
            let Ok((_, _, runner)) = lookup.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.project_root.as_ref() == Some(&root)
                    && this.tests.state.current_epoch() == epoch
                    && !this.tests.state.running
                    && runner.package_dir == package
                {
                    this.start_test_result(
                        runner.kind,
                        package,
                        scope,
                        project.as_deref(),
                        coverage,
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn start_test_result(
        &mut self,
        kind: RunnerKind,
        package: PathBuf,
        scope: Scope,
        project: Option<&str>,
        coverage: bool,
        cx: &mut Context<Self>,
    ) {
        if coverage && !supports_coverage(kind) {
            return;
        }
        let options = if kind == RunnerKind::Playwright {
            self.playwright_options(&package, project)
        } else {
            RunnerOptions::default()
        };
        let request = LastRun {
            package_dir: package,
            scope,
            options,
            coverage,
        };
        let _ = self.start_test_run(kind, request, cx);
    }

    pub(crate) fn rerun_tests(&mut self, failed: bool, cx: &mut Context<Self>) {
        self.rerun_tests_mode(failed, false, cx);
    }

    pub(crate) fn coverage_rerun_disabled_reason(&self) -> Option<&'static str> {
        if self
            .tests
            .last_runner
            .is_some_and(|kind| !supports_coverage(kind))
        {
            Some(COVERAGE_RUNNERS)
        } else if self.tests.state.running {
            Some("A test run is already in progress")
        } else if !self.tests_can_rerun() || self.quit_started {
            Some("A previous test run in a trusted folder is required")
        } else {
            None
        }
    }

    pub(crate) fn rerun_tests_with_coverage(&mut self, cx: &mut Context<Self>) {
        if let Some(reason) = self.coverage_rerun_disabled_reason() {
            if reason == COVERAGE_RUNNERS {
                self.tests.state.error = Some(reason.to_owned());
                self.tests_panel.open_on_render = true;
                cx.notify();
            }
            return;
        }
        self.rerun_tests_mode(false, true, cx);
    }

    fn rerun_tests_mode(&mut self, failed: bool, coverage: bool, cx: &mut Context<Self>) {
        if !self.tests_can_rerun() {
            return;
        }
        let (Some(kind), Some(mut request)) =
            (self.tests.last_runner, self.tests.state.last.clone())
        else {
            return;
        };
        request.coverage |= coverage;
        if failed {
            request.scope = if kind == RunnerKind::Playwright {
                let groups = self
                    .tests
                    .state
                    .playwright_failure_groups(&request.options.projects);
                if groups.is_empty() {
                    return;
                }
                Scope::PlaywrightFailed(groups)
            } else {
                let mut tests: Vec<_> = self
                    .tests
                    .state
                    .failed_for_last(kind)
                    .map(|(file, names)| (file.to_owned(), names.to_vec()))
                    .collect();
                if kind == RunnerKind::Cargo {
                    let original_len = tests.len();
                    let mut exists = HashMap::new();
                    tests.retain(|(file, _)| {
                        *exists.entry(file.clone()).or_insert_with(|| {
                            if matches!(file.try_exists(), Ok(false)) {
                                self.tests.state.forget_cargo_failures(file);
                                false
                            } else {
                                true
                            }
                        })
                    });
                    if tests.len() != original_len {
                        cx.notify();
                    }
                }
                if tests.is_empty() {
                    return;
                }
                Scope::Failed(tests)
            };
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
            self.sync_status_items(cx);
            cx.notify();
        }
    }

    pub(crate) fn shutdown_test_runs(&mut self) -> Vec<BoxFuture<'static, ()>> {
        self.tests.state.stop();
        self.tests.retire_pytest_environment();
        let mut exits = std::mem::take(&mut self.tests.stopping);
        exits.extend(self.tests.worker.take().map(Worker::stop));
        exits.extend(self.tests.project_probe.take().map(ProjectProbe::stop));
        self.tests.project_probe_package = None;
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
        let coverage_epoch = self.tests.state.coverage.epoch;
        match event {
            Ok(TestEvent::CargoTarget {
                file,
                source,
                label,
            }) => {
                if let Some(root) = self.canonical_file_operation_root.as_deref() {
                    self.tests
                        .state
                        .set_cargo_target(root, &file, source, label);
                }
            }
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
            self.sync_status_items(cx);
        }
        if coverage_epoch != self.tests.state.coverage.epoch {
            self.sync_coverage_documents(cx);
        }
        cx.notify();
    }

    pub(crate) fn sync_coverage_documents(&mut self, cx: &mut Context<Self>) {
        let coverage = &mut self.tests.state.coverage;
        if coverage.files.is_empty() {
            return;
        }
        let epoch = coverage.epoch;
        let checks: Vec<_> = self
            .documents
            .tabs
            .iter()
            .filter_map(|doc| {
                let (path, stamp) = coverage_document_stamp(doc)?;
                let entry = coverage.begin_check(path, stamp)?;
                Some((path.to_owned(), stamp, entry))
            })
            .collect();
        if checks.is_empty() {
            return;
        }
        let task = cx.background_executor().spawn(async move {
            checks
                .into_iter()
                .map(|(path, stamp, entry)| (path, stamp, entry.changed_on_disk(stamp.modified)))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            let _ = this.update(cx, |this, cx| {
                let coverage = &mut this.tests.state.coverage;
                for (path, stamp, stale) in results {
                    coverage.finish_check(epoch, path, stamp, stale);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn coverage_marks(&self, doc: &Document) -> Option<&FileEntry> {
        let (path, stamp) = coverage_document_stamp(doc)?;
        let coverage = &self.tests.state.coverage;
        if coverage.is_stale(path, doc.dirty, stamp) {
            return None;
        }
        coverage.files.get(path).map(Arc::as_ref)
    }
}

fn coverage_document_stamp(doc: &Document) -> Option<(&Path, DocumentStamp)> {
    if doc.is_diff() || doc.merge().is_some() || !doc.valid_utf8 || doc.dirty {
        return None;
    }
    let disk = doc.file.as_ref()?;
    Some((
        disk.key().path(),
        DocumentStamp {
            id: doc.id,
            version: doc.version,
            modified: disk.known_mtime(),
        },
    ))
}

fn supports_coverage(kind: RunnerKind) -> bool {
    matches!(
        kind,
        RunnerKind::Jest | RunnerKind::Vitest | RunnerKind::Mocha
    )
}

fn test_path<'a>(doc: &'a Document, root: &Path, canonical: Option<&Path>) -> Option<&'a Path> {
    let path = doc.key()?.path();
    let root = if python_tests::is_test_path(path) {
        canonical?
    } else {
        root
    };
    let eligible = doc.merge().is_none()
        && doc.buffer.is_some()
        && doc.valid_utf8
        && doc.mode.language_features_enabled()
        && path.starts_with(root);
    if eligible && is_rust_test_source(path) {
        return Some(path);
    }
    (eligible && (is_test_path(path) || python_tests::is_test_path(path))).then_some(path)
}

fn is_rust_test_source(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "rs")
}

impl Foundation {
    pub(crate) fn has_rust_test_gutter(&self, doc: &Document) -> bool {
        self.server_trust() == Some(true)
            && self
                .canonical_file_operation_root
                .as_deref()
                .is_some_and(|root| {
                    test_path(doc, root, Some(root)).is_some_and(|path| {
                        is_rust_test_source(path) && self.tests.state.has_gutter_tests(path)
                    })
                })
    }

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
        } else if self.active_cargo_test_runner().is_some() {
            None
        } else if let Some(runner) = self
            .documents
            .active()
            .and_then(|doc| self.test_runner(doc))
        {
            self.test_runner_problem(runner)
        } else {
            Some("No installed test runner for the active file")
        }
    }

    fn test_runner_problem(&self, runner: &Runner) -> Option<&'static str> {
        if runner.kind == RunnerKind::Pytest {
            return self.pytest_problem();
        }
        runner
            .bin
            .is_none()
            .then_some("No installed test runner for the active file")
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
        if let Some(runner) = self.test_runner(doc) {
            rows.extend(tests.iter().enumerate().map(|(index, test)| {
                let name = single_line(test.chain.last().expect("listed test name"));
                let mut row = Row::choice(
                    format!("Run '{name}' with Coverage"),
                    tests.len() * 2 + 1 + index,
                );
                row.disabled_reason = (!supports_coverage(runner.kind))
                    .then_some(COVERAGE_RUNNERS)
                    .or(disabled_reason);
                row.enabled = row.disabled_reason.is_none();
                row
            }));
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
        let coverage_reason = self
            .test_result_runner(file)
            .is_some_and(|kind| !supports_coverage(kind))
            .then_some(COVERAGE_RUNNERS)
            .or(run_reason);
        let rows = [
            (format!("Run '{name}'"), run_reason),
            (format!("Debug '{name}'"), debug_reason),
            (format!("Run '{name}' with Coverage"), coverage_reason),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (label, reason))| {
            let mut row = Row::choice(label, index);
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
            let (file, line, project) = (file.to_owned(), row.line, row.project.clone());
            self.debug_test_with_project(
                &file,
                DebugTestSelection {
                    chain,
                    line,
                    title_from_result: state.has_concrete_result_title(row),
                    ..Default::default()
                },
                self.tests.last_runner,
                project,
                window,
                cx,
            );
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
            match target {
                MenuTarget::Result(key) => match index {
                    0 => self.run_test_result(&key, cx),
                    1 => self.debug_test_result(&key, window, cx),
                    2 => self.run_test_result_mode(&key, true, cx),
                    _ => {}
                },
                MenuTarget::PlaywrightProjects(package) => {
                    if let Some(name) = index
                        .checked_sub(1)
                        .and_then(|i| {
                            self.playwright_project_names(&package)
                                .iter()
                                .filter(|name| !name.is_empty())
                                .nth(i)
                        })
                        .cloned()
                    {
                        self.tests.state.selected_projects = vec![name];
                        self.tests.project_selection_package = Some(package);
                    } else if index == 0 {
                        self.tests.state.selected_projects.clear();
                        self.tests.project_selection_package = None;
                    }
                }
                MenuTarget::Gutter { .. } => unreachable!(),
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
        let coverage = index > chains.len() * 2;
        let debug = !coverage && index >= chains.len();
        let index = if coverage {
            index - (chains.len() * 2 + 1)
        } else if debug {
            index - chains.len()
        } else {
            index
        };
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
            } else if self.test_run_disabled_reason().is_none()
                && (!coverage
                    || self
                        .test_runner(doc)
                        .is_some_and(|runner| supports_coverage(runner.kind)))
            {
                let scope = if is_rust_test_source(key.path()) {
                    Scope::Test {
                        file: key.path().to_owned(),
                        names: chain.clone(),
                    }
                } else {
                    self.tests
                        .state
                        .scope_for(key.path(), chain, u32::try_from(row + 1).ok())
                };
                let _ = self.run_tests_mode(scope, coverage, cx);
            }
        }
    }

    fn test_debug_key(&self, file: &Path, kind: Option<RunnerKind>) -> Option<TestDebugKey> {
        if is_rust_test_source(file) || kind == Some(RunnerKind::Cargo) {
            return None;
        }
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
        if self.project_root.is_none() || self.server_trust() != Some(true) {
            self.tests.debug_availability.clear();
            return;
        }
        let gutter = self
            .canonical_file_operation_root
            .as_deref()
            .zip(self.documents.active())
            .and_then(|(root, doc)| test_path(doc, root, Some(root)))
            .filter(|file| !python_tests::is_test_path(file))
            .and_then(|file| self.test_debug_key(file, None));
        let selected = (self.dock.showing(crate::state::dock::ToolWindowId::Tests))
            .then(|| self.selected_test_to_debug())
            .flatten()
            .filter(|(file, _)| !python_tests::is_test_path(file))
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
                            debug_test_target(
                                &key,
                                &DebugTestSelection::default(),
                                None,
                                &config_cache,
                                |_, _| RunnerOptions::default(),
                            )
                            .map(|_| ())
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
        let pytest = python_tests::is_test_path(file);
        if !pytest
            && self.server_trust() == Some(true)
            && (is_rust_test_source(file) || kind == Some(RunnerKind::Cargo))
        {
            return Some("Debugging Rust tests is not supported yet");
        }
        self.debug_start_disabled_reason().or_else(|| {
            if pytest {
                return Some(python_tests::DEBUG_UNAVAILABLE);
            }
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
        self.debug_test_with_project(
            file,
            DebugTestSelection {
                chain: chain.to_vec(),
                line,
                ..Default::default()
            },
            kind,
            None,
            window,
            cx,
        );
    }

    fn debug_test_with_project(
        &mut self,
        file: &Path,
        mut selection: DebugTestSelection,
        kind: Option<RunnerKind>,
        project: Option<String>,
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
        // The runner reads the file from disk, and debug does not save the editor buffer.
        selection.line_on_disk = selection.line.filter(|_| {
            !self
                .documents
                .tabs
                .iter()
                .any(|doc| !doc.is_diff() && doc.dirty && doc.path.as_path() == file)
        });
        let nodes = self.tests.state.listed_nodes(file);
        let config_cache = self.tests.config_cache.clone();
        let selected_package = self.tests.project_selection_package.clone();
        let options = RunnerOptions {
            headed: self.tests.state.headed,
            projects: self.tests.state.selected_projects.clone(),
            ..Default::default()
        };
        #[cfg(test)]
        let gate = self.tests.debug_lookup_gate.take();
        let lookup = cx.background_executor().spawn(async move {
            #[cfg(test)]
            if let Some(gate) = gate {
                gate.await.unwrap();
            }
            debug_test_target(
                &lookup_key,
                &selection,
                nodes.as_deref(),
                &config_cache,
                |package, kind| {
                    if kind != RunnerKind::Playwright {
                        return RunnerOptions::default();
                    }
                    let projects = if let Some(project) = project {
                        vec![project]
                    } else if selected_package.as_deref() == Some(package) {
                        options.projects
                    } else {
                        Vec::new()
                    };
                    RunnerOptions {
                        projects,
                        headed: options.headed,
                        ..Default::default()
                    }
                },
            )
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

impl Foundation {
    pub(crate) fn active_rust_test_source(&self) -> bool {
        self.documents
            .active()
            .and_then(Document::key)
            .is_some_and(|key| is_rust_test_source(key.path()))
    }

    fn active_cargo_test_runner(&self) -> Option<Runner> {
        let root = self.canonical_file_operation_root.as_deref()?;
        let doc = self.documents.active()?;
        let path = test_path(doc, root, Some(root))?;
        // The worker resolves the executable using the injected or login-shell PATH.
        tempest_test::detect_cargo(root, path, "".as_ref())
            .ok()
            .flatten()
    }

    fn cargo_test_options(&self, manifest_dir: &Path) -> RunnerOptions {
        let workspace = self.cargo_run.workspaces.iter().find(|workspace| {
            workspace.workspace_root == manifest_dir
                || workspace.packages.iter().any(|package| {
                    package
                        .manifest_path
                        .parent()
                        .and_then(|dir| dir.canonicalize().ok())
                        .as_deref()
                        == Some(manifest_dir)
                })
        });
        let cargo_targets = workspace
            .into_iter()
            .flat_map(|workspace| &workspace.packages)
            .flat_map(|package| {
                package.targets.iter().filter_map(|target| {
                    Some(tempest_test::CargoTarget {
                        package: package.name.clone(),
                        kind: tempest_test::CargoTargetKind::from_metadata(&target.kind)?,
                        name: target.name.clone(),
                        src_path: target.src_path.clone(),
                        manifest_dir: package.manifest_path.parent()?.to_owned(),
                    })
                })
            })
            .collect();
        RunnerOptions {
            cargo_targets,
            cargo_features: crate::state::rust_settings::cargo_features(&self.settings),
            cargo_workspace_root: workspace.map(|workspace| workspace.workspace_root.clone()),
            ..Default::default()
        }
    }
}

fn resolve_test_file_runner(
    key: &TestDebugKey,
    config_cache: &ConfigCache,
) -> Result<(PathBuf, PathBuf, Runner), &'static str> {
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
                .filter(|(last, kind)| *kind != RunnerKind::Pytest && *last == package_dir)
                .map(|(_, kind)| *kind)
        })
        .ok_or("No test runner for this file")?;
    let runner = Runner {
        kind,
        package_dir,
        bin: None,
    };
    Ok((root, file, runner))
}

fn debug_test_target(
    key: &TestDebugKey,
    selection: &DebugTestSelection,
    nodes: Option<&[TestNode]>,
    config_cache: &ConfigCache,
    options: impl FnOnce(&Path, RunnerKind) -> RunnerOptions,
) -> Result<LaunchRequest, &'static str> {
    let (root, file, runner) = resolve_test_file_runner(key, config_cache)?;
    if matches!(runner.kind, RunnerKind::Karma | RunnerKind::Cypress) {
        return Err("Debug is available for Jest, Vitest, Mocha and Playwright");
    }
    let chain = &selection.chain;
    let chains = if selection.title_from_result && runner.kind == RunnerKind::Playwright {
        vec![chain.clone()]
    } else {
        match TestRuns::debug_scope_for(&file, chain, selection.line, nodes, runner.kind) {
            Scope::Test { names, .. } => vec![names],
            Scope::Failed(tests) => tests.into_iter().map(|(_, names)| names).collect(),
            Scope::File(_) | Scope::All | Scope::PlaywrightFailed(_) => Vec::new(),
        }
    };
    let options = options(&runner.package_dir, runner.kind);
    let (entry, args) = debug_command(
        &root,
        &runner,
        &file,
        selection.line_on_disk,
        &chains,
        &options,
    )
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

fn playwright_config_stamp(package: &Path) -> Option<(PathBuf, SystemTime)> {
    tempest_test::PLAYWRIGHT_CONFIG_EXTENSIONS
        .iter()
        .find_map(|extension| {
            let path = package.join(format!("playwright.config.{extension}"));
            let metadata = path.metadata().ok()?;
            metadata
                .is_file()
                .then(|| Some((path, metadata.modified().ok()?)))
                .flatten()
        })
}

pub(crate) fn trace_target(root: &Path, package: &Path, path: &Path) -> Option<Target> {
    let package = package.canonicalize().ok()?;
    let package_relative = package.strip_prefix(root).ok()?;
    let cli = playwright_cli(root, &package)?;
    let cli = trace_argument(cli.strip_prefix(root).ok()?, package_relative)?;
    let trace = trace_argument(path.strip_prefix(root).ok()?, package_relative)?;
    Some(Target::Command {
        line: format!("node {cli} show-trace {trace}"),
        cwd: package,
    })
}

fn trace_argument(path: &Path, package: &Path) -> Option<String> {
    let relative = if let Ok(path) = path.strip_prefix(package) {
        Path::new("./").join(path)
    } else {
        package
            .components()
            .fold(PathBuf::new(), |base, _| base.join(".."))
            .join(path)
    };
    let relative = relative.to_str()?;
    if relative.contains(['\0', '\n', '\r']) {
        return None;
    }
    let quoted = relative.replace('\'', "'\\''");
    Some(format!("'{quoted}'"))
}

#[cfg(test)]
#[path = "python_test_run_shutdown_tests.rs"]
mod python_test_run_shutdown_tests;

impl Host {
    pub(crate) fn retire_pytest_environment(&mut self) {
        if let Some(environment) = self.pytest.take() {
            self.stopping.retain(|exit| exit.peek().is_none());
            self.stopping.push(environment.stop());
        }
    }
}
