//! Run process ownership. The UI owns cancellation while a worker owns the pipes.
use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Instant,
};

use futures::{
    FutureExt, StreamExt,
    channel::{mpsc, oneshot},
    future::{BoxFuture, Either, select},
};
use gpui::{AppContext, Context, Task, Window};
use tempest_dap::BrowserKind;
use tempest_process::{Event, Killer, Running};
use tempest_project::TrustStore;
use tempest_run::{RunConfiguration, RunRequest, Target, run_script_with_env};
use tempest_runany::{EntryKind, ExecuteRequest, Source, Suggestion, execute_with_env};

use crate::{
    foundation::Foundation,
    grid::Grid,
    project_switch::{Shutdown, bounded_exit},
    state::{
        actions::ActionId,
        debug::{BrowserLaunch, BrowserLaunchRequest, LaunchKind, LaunchRequest},
        dialog::Dialog,
        dock::ToolWindowId,
        label::single_line,
        run_configs::{Invalid, Selection, validity},
        runs::{Identity, RunId, Runs, State},
        terminal::{self, Chunk, Emulator, Stream},
        url_scan::{self, Scanner},
    },
};

#[derive(Default)]
pub(crate) struct RunPanel {
    pub model: Runs,
    pub consoles: HashMap<RunId, Console>,
    closed: Vec<Shutdown>,
    pub(crate) path_probe: Option<crate::run_environment::Probe>,
    pub scene: Option<(crate::state::scenes::Step, Instant)>,
    pub header_timer: Option<Task<()>>,
    pub(crate) hooks: crate::run_hooks::State,
    pub(crate) typescript: crate::run_typescript::State,
    pub(crate) install: crate::install_notice::State,
}

pub(crate) struct Console {
    pub grid: Arc<Grid>,
    process: Option<Process>,
    restart: bool,
}

impl Console {
    pub(crate) fn new(emulator: Emulator) -> Self {
        Self {
            grid: Grid::new(emulator),
            process: None,
            restart: false,
        }
    }
}

#[derive(Default)]
struct Control {
    killed: AtomicBool,
    killer: Mutex<Option<Killer>>,
    capture: std::sync::OnceLock<crate::run_hooks::Capture>,
}

struct Process {
    control: Arc<Control>,
    cancel: Option<oneshot::Sender<()>>,
    exit: Option<oneshot::Receiver<()>>,
}

impl Process {
    fn stop(&mut self) {
        if !self.control.killed.swap(true, Ordering::AcqRel) {
            if let Some(cancel) = self.cancel.take() {
                let _ = cancel.send(());
            }
            if let Some(killer) = self.control.killer.lock().unwrap().as_ref() {
                killer.kill();
            }
        }
    }

    fn shutdown(mut self) -> Option<BoxFuture<'static, ()>> {
        self.stop();
        let exit = self.exit.take()?;
        Some(
            async move {
                let _ = exit.await;
            }
            .boxed(),
        )
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.stop();
    }
}

enum Update {
    Path { used_fallback: bool },
    Started,
    Output,
    Url(String),
    Finished(State),
}

impl RunPanel {
    pub(crate) fn kill_all(&mut self) -> Vec<BoxFuture<'static, ()>> {
        self.hooks.clear();
        self.header_timer = None;
        self.model.clear();
        let mut exits: Vec<_> = self
            .closed
            .drain(..)
            .map(FutureExt::boxed)
            .chain(
                self.consoles
                    .drain()
                    .filter_map(|(_, console)| console.process?.shutdown()),
            )
            .collect();
        exits.extend(
            self.path_probe
                .take()
                .and_then(crate::run_environment::Probe::stop),
        );
        exits
    }

    pub(crate) fn run_pids(&self) -> impl Iterator<Item = (RunId, u32)> + '_ {
        self.model.entries().iter().filter_map(|run| {
            if !run.state.can_stop() {
                return None;
            }
            let process = self.consoles.get(&run.id)?.process.as_ref()?;
            let killer = process.control.killer.lock().unwrap();
            Some((run.id, killer.as_ref()?.pid()))
        })
    }
}

impl Foundation {
    pub(crate) fn can_start_run(&self) -> bool {
        self.server_trust() == Some(true)
            && self.project_root.is_some()
            && self.runs.scene.is_none()
            && !self.quit_started
            && !self.project_switch_waiting
    }

    pub(crate) fn configuration_problem(&self, entry: &RunConfiguration) -> Option<Invalid> {
        let Some(root) = self.canonical_file_operation_root.as_deref() else {
            return Some(Invalid::WorkingDirectory);
        };
        validity(entry, &self.run_config_packages, root, |name| {
            self.run_configs.saved.iter().any(|entry| {
                entry.name == name && !matches!(entry.target, Target::JavaScriptDebug(_))
            })
        })
        .err()
        .or_else(|| {
            matches!(&entry.target, Target::Command { cwd, .. } if !cwd.is_dir())
                .then_some(Invalid::WorkingDirectory)
        })
        .or_else(|| self.python_run_problem(&entry.target))
        .or_else(|| tempest_run::angular_cli_missing(&entry.target).then_some(Invalid::AngularCli))
    }

    pub(crate) fn recheck_run_selection(&mut self) {
        self.run_config_error = self
            .run_configs
            .selected()
            .and_then(|entry| self.configuration_problem(entry));
    }

    pub(crate) fn selected_run_identity(&self, entry: &RunConfiguration) -> Identity {
        match self.run_configs.selected {
            Some(Selection::Saved(_)) => Identity::Saved(entry.name.clone()),
            _ => crate::run_hooks::temporary_identity(entry),
        }
    }

    pub(crate) fn run_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_start_run()
            || self.run_selector_scene
            || !ActionId::RunSelected
                .spec()
                .enabled(&self.action_context(), true)
        {
            return;
        }
        self.recheck_run_selection();
        if self.run_config_error.is_some() {
            cx.notify();
            return;
        }
        if let Some(entry) = self.run_configs.selected().cloned() {
            if matches!(entry.target, Target::JavaScriptDebug(_)) {
                self.clear_menu(cx);
                self.debug_selected(window, cx);
                return;
            }
            self.clear_menu(cx);
            self.start_run(
                self.selected_run_identity(&entry),
                &entry.name,
                entry.target,
                window,
                cx,
            );
        }
    }

    pub(crate) fn run_script_from_list(
        &mut self,
        label: &str,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_configs.record_script(target.clone());
        self.recheck_run_selection();
        let (identity, label) = self.run_configs.selected().map_or_else(
            || (Identity::from(&target), label),
            |entry| (self.selected_run_identity(entry), entry.name.as_str()),
        );
        let label = label.to_owned();
        self.start_run(identity, &label, target, window, cx);
    }

    pub(crate) fn save_selected_configuration(&mut self, cx: &mut Context<Self>) {
        self.clear_menu(cx);
        if !self.can_edit_configurations()
            || !ActionId::SaveConfiguration
                .spec()
                .enabled(&self.action_context(), true)
        {
            return;
        }
        let root = self.canonical_file_operation_root.as_deref().unwrap();
        let Some(file) = &mut self.run_config_file else {
            return;
        };
        let mut configs = self.run_configs.clone();
        if configs.promote_selected().is_none() {
            return;
        }
        match file.save(root, &configs.saved) {
            Ok(()) => {
                configs.load_error = None;
                let entry = configs.selected().unwrap();
                self.runs.model.promote_script(&entry.target, &entry.name);
                self.run_configs = configs;
                self.recheck_run_selection();
            }
            Err(error) => self.replace_dialog(Some(Dialog::notice(
                "Could not save run configurations".into(),
                single_line(&error.to_string()),
            ))),
        }
        cx.notify();
    }

    pub(crate) fn start_run(
        &mut self,
        identity: Identity,
        label: &str,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<RunId> {
        if !self.can_start_run() {
            return None;
        }
        let first = self.runs.model.entries().is_empty();
        let id = self
            .runs
            .model
            .start(identity, label, target, Instant::now())
            .ok()?;
        if first {
            self.services.selection.select(id);
        }
        self.show_tool_window(ToolWindowId::Run, window, cx);
        self.rerun(id, cx);
        Some(id)
    }

    pub(crate) fn stop_run(&mut self, id: RunId, cx: &mut Context<Self>) {
        if self.runs.model.get(id).is_some_and(|run| run.console_only) {
            return;
        }
        if let Some(console) = self.runs.consoles.get_mut(&id)
            && let Some(process) = &mut console.process
        {
            console.restart = false;
            process.stop();
            self.runs.model.set_state(id, State::Stopping);
            self.sync_status_items(cx);
            cx.notify();
        }
    }

    pub(crate) fn rerun(&mut self, id: RunId, cx: &mut Context<Self>) {
        if !self.can_start_run() {
            return;
        }
        let Some(run) = self.runs.model.get_mut(id) else {
            return;
        };
        if run.console_only {
            return;
        }
        run.url = None;
        if let Some(console) = self.runs.consoles.get_mut(&id)
            && let Some(process) = &mut console.process
        {
            console.restart = true;
            process.stop();
            self.runs.model.set_state(id, State::Stopping);
            self.sync_status_items(cx);
            cx.notify();
        } else {
            self.spawn_run(id, cx);
        }
    }

    pub(crate) fn open_run_url(&self, id: RunId, cx: &gpui::App) {
        if let Some(url) = self.runs.model.get(id).and_then(|run| run.url.as_deref())
            && let Some(url) = url_scan::browser_url(url)
        {
            cx.open_url(&url);
        }
    }

    pub(crate) fn debug_run_url(&mut self, id: RunId, window: &mut Window, cx: &mut Context<Self>) {
        if self.debug_start_disabled_reason().is_some() {
            return;
        }
        let (Some(root), Some(raw_url)) = (
            self.project_root.clone(),
            self.runs.model.get(id).and_then(|run| run.url.clone()),
        ) else {
            return;
        };
        let Some(url) = url_scan::browser_url(&raw_url).map(|url| url.into_owned()) else {
            return;
        };
        let ticket = self.debug.next_lookup_ticket();
        let find = self.debug.browser_discovery();
        let lookup = cx.background_executor().spawn(async move {
            if find(BrowserKind::Chrome).is_err() && find(BrowserKind::Edge).is_ok() {
                BrowserKind::Edge
            } else {
                BrowserKind::Chrome
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let browser = lookup.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.debug.is_current_lookup(ticket)
                    || this.project_root.as_ref() != Some(&root)
                    || this.debug_start_disabled_reason().is_some()
                    || this.runs.model.get(id).and_then(|run| run.url.as_ref()) != Some(&raw_url)
                {
                    return;
                }
                let browser = BrowserLaunch {
                    browser,
                    request: BrowserLaunchRequest::Launch { url: Some(url) },
                    web_root: root.clone(),
                };
                this.start_debug(
                    LaunchRequest {
                        name: browser.name(),
                        root: root.clone(),
                        target: LaunchKind::Browser(browser),
                        args: Vec::new(),
                        cwd: root,
                        breakpoints: this.breakpoint_requests(),
                        exception_filters: Vec::new(),
                    },
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    pub(crate) fn close_run(&mut self, id: RunId, cx: &mut Context<Self>) {
        self.runs.hooks.forget(id);
        self.services.selection.removing(&self.runs.model, id);
        self.runs.model.remove(id);
        if let Some(console) = self.runs.consoles.remove(&id)
            && let Some(exit) = console.process.and_then(Process::shutdown)
        {
            self.runs.closed.retain(|exit| exit.peek().is_none());
            let exit = bounded_exit(exit);
            cx.background_spawn(exit.clone()).detach();
            self.runs.closed.push(exit);
        }
        self.poll_before_launch(id, cx);
        self.sync_status_items(cx);
        cx.notify();
    }

    fn spawn_run(&mut self, id: RunId, cx: &mut Context<Self>) {
        if self.runs.model.get(id).is_some_and(|run| run.console_only) {
            return;
        }
        crate::run_hooks::sync_file_note(&mut self.runs, &self.run_configs, id);
        let run = self.runs.model.get_mut(id).unwrap();
        let root = self.project_root.clone().unwrap();
        let trust_dir = self
            .folder_trust
            .as_ref()
            .unwrap()
            .store()
            .directory()
            .to_owned();
        let target = run.target.clone();
        let target = crate::python_run::resolve(target, self.python.model.selected.as_deref());
        run.state = State::Starting;
        run.used_fallback = false;

        let console = self
            .runs
            .consoles
            .entry(id)
            .or_insert_with(|| Console::new(Emulator::new(24, 80, true)));
        {
            let mut emulator = console.grid.emulator.lock();
            emulator.reset();
            emulator.advance(Stream::Stdout, b"\x1b[?25l");
            self.runs.hooks.write_note(id, &target, &mut emulator);
        }
        console.grid.dirty.take();
        let grid = console.grid.clone();

        let path = crate::run_environment::path(
            self.run_environment.as_ref(),
            &mut self.runs.path_probe,
            cx,
        );
        let control = Arc::new(Control::default());
        self.runs.hooks.begin_capture(id, &control.capture);
        let (cancel, cancellation) = oneshot::channel();
        let (exited, exit) = oneshot::channel();
        let (updates, mut receiver) = mpsc::unbounded();
        console.process = Some(Process {
            control: control.clone(),
            cancel: Some(cancel),
            exit: Some(exit),
        });

        thread::spawn(move || {
            let state = match futures::executor::block_on(select(cancellation, path)) {
                Either::Right((resolution, _)) if !control.killed.load(Ordering::Acquire) => {
                    let _ = updates.unbounded_send(Update::Path {
                        used_fallback: resolution.used_fallback,
                    });
                    let trust = TrustStore::load(trust_dir);
                    match launch(&target, &root, &resolution.path, &trust) {
                        Ok(running) => drain(running, &control, &grid, &updates),
                        Err(error) => State::Failed(error),
                    }
                }
                _ => State::Stopped,
            };
            let _ = exited.send(());
            let _ = updates.unbounded_send(Update::Finished(state));
        });
        cx.spawn(async move |view, cx| {
            while let Some(update) = receiver.next().await {
                if view
                    .update(cx, |view, cx| view.update_run(id, update, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        self.sync_status_items(cx);
        cx.notify();
    }

    fn update_run(&mut self, id: RunId, update: Update, cx: &mut Context<Self>) {
        let visible = (self.dock.showing(ToolWindowId::Run)
            && self.runs.model.current().is_some_and(|run| run.id == id))
            || (self.dock.showing(ToolWindowId::Services)
                && self.selected_service().is_some_and(|run| run.id == id));
        let Some(run) = self.runs.model.get_mut(id) else {
            return;
        };
        match update {
            Update::Path { used_fallback } => run.used_fallback = used_fallback,
            Update::Started => {
                run.started = cx.background_executor().now();
                if run.state == State::Starting {
                    run.state = State::Running;
                }
            }
            Update::Output if !visible => return,
            Update::Output => {}
            Update::Url(url) => {
                if run.state == State::Stopping {
                    return;
                }
                run.url.get_or_insert(url);
                self.poll_before_launch(id, cx);
            }
            Update::Finished(state) => {
                let finished = crate::run_hooks::finish_state(run, &state);
                run.state = state;
                self.run_finished(id, &finished, cx);
                let console = self.runs.consoles.get_mut(&id).unwrap();
                console.process = None;
                if std::mem::take(&mut console.restart) && self.can_start_run() {
                    self.spawn_run(id, cx);
                    return;
                }
                self.poll_before_launch(id, cx);
                self.sync_status_items(cx);
            }
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn inject_run_finished(&mut self, id: RunId, state: State, cx: &mut Context<Self>) {
        self.update_run(id, Update::Finished(state), cx);
    }

    #[cfg(test)]
    pub(crate) fn inject_run_url(&mut self, id: RunId, url: String, cx: &mut Context<Self>) {
        self.update_run(id, Update::Url(url), cx);
    }
}

pub(crate) struct NodeCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

pub(crate) fn node_command(line: &str) -> Option<NodeCommand> {
    if line.contains([
        '\0', '\r', '\n', ';', '&', '|', '<', '>', '(', ')', '$', '`', '*', '?', '[', ']', '~',
        '#', '{', '}',
    ]) {
        return None;
    }
    let mut words = shlex::split(line)?.into_iter();
    if words.next()?.as_str() != "node" {
        return None;
    }
    let program = words.next()?;
    if program.is_empty() || program.starts_with('-') {
        return None;
    }
    Some(NodeCommand {
        program: program.into(),
        args: words.collect(),
    })
}

fn launch(
    target: &Target,
    root: &Path,
    path_env: &OsStr,
    trust: &TrustStore,
) -> Result<Running, String> {
    let env = [("FORCE_COLOR".into(), "1".into())];
    match target {
        Target::Script {
            package_dir,
            script,
        } => run_script_with_env(
            &RunRequest {
                project_root: root,
                package_dir,
                script,
                path_env,
            },
            &env,
            trust,
        )
        .map_err(|error| error.to_string()),
        Target::Command { line, .. } => {
            let suggestion = Suggestion {
                display: line.clone(),
                source: Source::Typed,
                kind: EntryKind::Command,
                target: target.clone(),
                skip_history: true,
                matched: Vec::new(),
            };
            execute_with_env(
                &ExecuteRequest {
                    project_root: root,
                    suggestion: &suggestion,
                    path_env,
                    history: None,
                },
                &env,
                trust,
            )
            .map(|started| started.running)
            .map_err(|error| error.to_string())
        }
        Target::JavaScriptDebug(_) => {
            Err("JavaScript Debug configurations start a debug session".into())
        }
        Target::Python(run) => tempest_run::run_python(run, root, path_env, &env, trust),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_command_accepts_a_program_and_its_arguments() {
        let command = node_command(r#"node "src/my app.js" --sample 'two words' """#).unwrap();
        assert_eq!(command.program, PathBuf::from("src/my app.js"));
        assert_eq!(command.args, ["--sample", "two words", ""]);
        assert!(node_command("node app.js").unwrap().args.is_empty());
    }

    #[test]
    fn node_command_rejects_metacharacters_env_prefixes_and_node_flags() {
        for line in [
            "",
            "node",
            "node ''",
            "node -",
            "node --inspect app.js",
            "node -- app.js",
            "DEBUG=1 node app.js",
            "node app.js && echo done",
            "node app.js | cat",
            "node app.js > stdout",
            "node app.js\nother",
            "node app.js\0",
            "node app.js *.js",
            r#"node app.js "$HOME""#,
            "node app.js `pwd`",
            "node 'app.js",
            "node app.js # comment",
        ] {
            assert!(node_command(line).is_none(), "{line:?}");
        }
    }
}

fn drain(
    running: Running,
    control: &Control,
    grid: &Grid,
    updates: &mpsc::UnboundedSender<Update>,
) -> State {
    {
        let mut slot = control.killer.lock().unwrap();
        let killer = running.killer();
        if control.killed.load(Ordering::Acquire) {
            killer.kill();
        }
        *slot = Some(killer);
    }
    let _ = updates.unbounded_send(Update::Started);
    let mut status = None;
    let mut urls = RunUrls::default();
    terminal::drain(
        |receive| loop {
            let event = receive.read(running.events())?;
            let (stream, bytes) = match event {
                Event::Exited(status) => {
                    if !control.killed.load(Ordering::Acquire)
                        && let Some(url) = urls.finish()
                    {
                        let _ = updates.unbounded_send(Update::Url(url));
                    }
                    return Ok(Chunk::Exited(status));
                }
                _ if control.killed.load(Ordering::Acquire) => continue,
                Event::Stdout(bytes) => (Stream::Stdout, bytes),
                Event::Stderr(bytes) => (Stream::Stderr, bytes),
            };
            crate::run_hooks::capture_stdout(control.capture.get(), stream, &bytes);
            if let Some(url) = urls.feed(stream, &bytes) {
                let _ = updates.unbounded_send(Update::Url(url));
            }
            return Ok(Chunk::Output(stream, bytes));
        },
        &grid.emulator,
        &grid.dirty,
        || {
            let _ = updates.unbounded_send(Update::Output);
        },
        |_| {},
        |exited| status = Some(exited),
    );
    status.map_or_else(
        || State::Failed("Run ended without an exit status".into()),
        State::Exited,
    )
}

#[derive(Default)]
pub(crate) struct RunUrls {
    stdout: Scanner,
    stderr: Scanner,
    found: bool,
}

impl RunUrls {
    pub(crate) fn feed(&mut self, stream: Stream, bytes: &[u8]) -> Option<String> {
        if self.found {
            return None;
        }
        let scanner = match stream {
            Stream::Stdout => &mut self.stdout,
            Stream::Stderr => &mut self.stderr,
            Stream::Pty => return None,
        };
        let url = scanner.feed(bytes);
        self.found = url.is_some();
        url
    }

    fn finish(&mut self) -> Option<String> {
        if self.found {
            return None;
        }
        self.stdout.finish().or_else(|| self.stderr.finish())
    }
}
