//! The workbench owns the debug controller. The worker owns the DAP session.
use std::{
    cell::Cell,
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc as worker_channel,
    },
    thread,
    time::Duration,
};

use futures::{
    FutureExt, StreamExt,
    channel::{mpsc, oneshot},
    future::{BoxFuture, Either, Shared, select},
};
use gpui::{Context, FocusHandle, Task, UniformListScrollHandle, Window};
use tempest_dap::{
    AttachConfig, BrowserConfig, BrowserKind, BrowserRequest, BrowserTarget, EndReason,
    JS_DEBUG_ENV, LaunchConfig, LaunchTarget, Pending, Session, SessionError, SessionEvent,
    SessionShutdown, discover, locate, protocol::EvaluateResult,
};
use tempest_project::TrustStore;
use tempest_run::{
    Browser, BrowserDebug, DebugRequest, Target, command_line, detect_package_manager,
};

use crate::{
    foundation::Foundation,
    run::node_command,
    state::{
        actions::ActionId,
        browser_debug::{PendingBrowserDebug, Poll as BeforeLaunchPoll, URL_WAIT},
        debug::{
            BrowserLaunch, BrowserLaunchRequest, DebugAction, DebugCommand, DebugController,
            DebugReply, EvaluatePurpose, FrameSelection, LaunchKind, LaunchRequest, Ticket,
        },
        debug_console::Completion,
        dock::ToolWindowId,
        evaluate::Evaluation,
        hover::WordKey,
        run_configs::Invalid,
        runs::{Identity, RunId, State as RunState},
    },
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const UNSUPPORTED_COMMAND: &str = "Debug requires a command of the form node <program> [args]";

type Exit = Shared<BoxFuture<'static, ()>>;
type ConsoleSubmissions = HashMap<u64, (Ticket, Option<FrameSelection>)>;

pub(crate) struct Availability<K> {
    pub(crate) key: K,
    pub(crate) result: Option<Result<(), &'static str>>,
    pub(crate) _task: Task<()>,
}

impl<K> Availability<K> {
    pub(crate) fn disabled_reason(&self) -> Option<&'static str> {
        self.result
            .unwrap_or(Err("Checking debug availability"))
            .err()
    }
}

pub(crate) struct Host {
    pub(crate) controller: DebugController,
    pub(crate) tab: crate::debug_panel::DebugTab,
    pub(crate) variables_focus: FocusHandle,
    pub(crate) variables_scroll: UniformListScrollHandle,
    pub(crate) watch_editor: Option<crate::debug_panel::WatchEditor>,
    pub(crate) canonical_pause: Option<(tempest_project::DocumentKey, u32)>,
    worker: Option<Worker>,
    configuration: Option<Availability<(PathBuf, Target)>>,
    pending_browser: Option<PendingBrowserDebug>,
    pending_browser_timer: Option<Task<()>>,
    inline_hold_timer: Option<Task<()>>,
    pub(crate) inline_labels: Option<std::rc::Rc<crate::editor::inline_values::Labels>>,
    lookup_ticket: u64,
    #[cfg(test)]
    pub(crate) spawn_worker: bool,
    #[cfg(test)]
    commands: Vec<DebugCommand>,
    #[cfg(test)]
    pub(crate) adapter_env: Option<OsString>,
    #[cfg(test)]
    pub(crate) browser_paths: Option<[Option<PathBuf>; 2]>,
    #[cfg(test)]
    wake: Option<worker_channel::Receiver<()>>,
    pub(crate) evaluate_panel: crate::evaluate_panel::EvaluatePanel,
    evaluate_sequence: u64,
    pub(crate) value_hover: Option<crate::hover::ValueHover>,
    pub(crate) breakpoints: crate::breakpoints_list::Host,
    pub(crate) console_scroll: UniformListScrollHandle,
    pub(crate) console_pinned: Cell<bool>,
    pub(crate) console_selected: Option<(u64, crate::state::virtual_tree::Key)>,
    #[cfg(test)]
    pub(crate) console_rows_built: Cell<usize>,
    pub(crate) console_input: crate::debug_console::ConsoleInput,
    pub(crate) console_completion: Option<Completion>,
    console_completion_sequence: u64,
    pub(crate) attach_picker: Option<crate::attach_picker::AttachPicker>,
}

enum Work {
    Command(DebugCommand),
    Ended,
}

struct Worker {
    commands: worker_channel::Sender<Work>,
    cancel_launch: Option<oneshot::Sender<()>>,
    cancelled: Arc<AtomicBool>,
    detach: Arc<AtomicBool>,
    shutdown: Arc<Mutex<Option<Arc<SessionShutdown>>>>,
    exit: Exit,
}

impl Worker {
    fn send(&mut self, command: DebugCommand) {
        if matches!(command, DebugCommand::Disconnect | DebugCommand::Detach) {
            let detach = matches!(command, DebugCommand::Detach);
            self.detach.store(detach, Ordering::Relaxed);
            self.cancelled.store(true, Ordering::Release);
            if let Some(cancel) = self.cancel_launch.take() {
                let _ = cancel.send(());
            }
            let shutdown = self.shutdown.lock().unwrap().take();
            if let Some(shutdown) = shutdown {
                if detach {
                    thread::spawn(move || end_session(&shutdown, true));
                } else {
                    end_session(&shutdown, false);
                }
            }
            return;
        }
        let _ = self.commands.send(Work::Command(command));
    }
}

pub(crate) struct Update {
    pub(crate) launch: u64,
    pub(crate) payload: Payload,
}

pub(crate) enum Payload {
    Event(SessionEvent),
    Reply(DebugReply),
}

#[derive(Clone)]
struct Updates {
    launch: u64,
    send: mpsc::UnboundedSender<Update>,
    console_evaluations: Arc<Mutex<ConsoleSubmissions>>,
    #[cfg(test)]
    wake: worker_channel::Sender<()>,
}

impl Updates {
    fn post(&self, payload: Payload) {
        let _ = self.send.unbounded_send(Update {
            launch: self.launch,
            payload,
        });
        #[cfg(test)]
        let _ = self.wake.send(());
    }

    fn reply(&self, reply: DebugReply) {
        self.post(Payload::Reply(reply));
    }

    fn console_evaluated(&self, entry: u64, result: Result<EvaluateResult, String>) {
        // Claim the request once even if a reply arrives as its timeout expires.
        let submission = self.console_evaluations.lock().unwrap().remove(&entry);
        if let Some((ticket, frame)) = submission {
            self.reply(DebugReply::ConsoleEvaluate {
                ticket,
                entry,
                frame,
                result,
            });
        }
    }

    fn wait<T: Send + 'static>(
        &self,
        pending: Pending<T>,
        reply: impl FnOnce(Result<T, String>) -> DebugReply + Send + 'static,
    ) {
        let updates = self.clone();
        thread::spawn(move || {
            updates.reply(reply(
                pending
                    .wait(REQUEST_TIMEOUT)
                    .map_err(|error| error.to_string()),
            ));
        });
    }
}

impl Foundation {
    pub(crate) fn can_debug_selected(&self) -> bool {
        self.run_configs.selected().is_some() && self.debug_disabled_reason().is_none()
    }

    pub(crate) fn debug_disabled_reason(&self) -> Option<&'static str> {
        let entry = self.run_configs.selected()?;
        self.debug_start_disabled_reason().or_else(|| {
            if matches!(entry.target, Target::JavaScriptDebug(_)) {
                return self.run_config_error.map(Invalid::message);
            }
            if matches!(entry.target, Target::Python(_)) {
                return self.python_debug_disabled_reason(&entry.target);
            }
            let reason = self
                .debug
                .configuration
                .as_ref()
                .filter(|cached| {
                    self.project_root.as_ref() == Some(&cached.key.0)
                        && cached.key.1 == entry.target
                })
                .map_or(
                    Some("Checking debug availability"),
                    Availability::disabled_reason,
                );
            reason.or_else(|| self.run_config_error.map(|error| error.message()))
        })
    }

    pub(crate) fn sync_debug_configuration(&mut self, cx: &mut Context<Self>) {
        self.sync_debug_inline_values();
        self.refresh_inline_value_labels();
        let target = self
            .run_configs
            .selected()
            .map(|entry| &entry.target)
            .filter(|target| !matches!(target, Target::JavaScriptDebug(_)));
        let target = target.filter(|target| !matches!(target, Target::Python(_)));
        let (Some(root), Some(target)) = (&self.project_root, target) else {
            self.debug.configuration = None;
            return;
        };
        if self
            .debug
            .configuration
            .as_ref()
            .is_some_and(|cached| &cached.key.0 == root && &cached.key.1 == target)
        {
            return;
        }
        let key = (root.clone(), target.clone());
        let lookup = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let (key, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = debug_configuration(&lookup.1, &lookup.0, false).map(|_| ());
                    (lookup, result)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(cached) = this
                    .debug
                    .configuration
                    .as_mut()
                    .filter(|cached| cached.key == key)
                {
                    cached.result = Some(result);
                    cx.notify();
                }
            });
        });
        self.debug.configuration = Some(Availability {
            key,
            result: None,
            _task: task,
        });
    }

    pub(crate) fn debug_start_disabled_reason(&self) -> Option<&'static str> {
        if self.server_trust() != Some(true) {
            return Some(crate::npm_scripts::TRUST_NOTICE);
        }
        if self.debug.controller.live() {
            return Some("A debug session is already active");
        }
        if !self.can_start_run() || self.run_selector_scene {
            return Some("Debug is unavailable while the project is closing");
        }
        None
    }

    pub(crate) fn debug_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !ActionId::DebugSelected
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        self.recheck_run_selection();
        let (Some(entry), Some(root)) = (
            self.run_configs
                .selected()
                .filter(|_| self.run_config_error.is_none())
                .cloned(),
            self.project_root.clone(),
        ) else {
            cx.notify();
            return;
        };
        let lookup_root = root.clone();
        let lookup_target = entry.target.clone();
        let python = self.python_debug_interpreter(&lookup_target);
        let lookup_target = crate::python_debug::resolve(lookup_target, python.as_ref());
        let probe = python
            .as_ref()
            .is_some_and(|entry| entry.source == tempest_python::detect::Source::System);
        let ticket = self.debug.next_lookup_ticket();
        let lookup = cx.background_executor().spawn(async move {
            debug_configuration(&lookup_target, &lookup_root, probe)
                .map(|(target, args, cwd)| (target, args, cwd.to_owned()))
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok((target, args, cwd)) = lookup.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.debug.is_current_lookup(ticket)
                        && this.project_root.as_ref() == Some(&root)
                        && this.run_configs.selected() == Some(&entry)
                        && this.python_debug_interpreter(&entry.target) == python
                        && this.debug_start_disabled_reason().is_none()
                    {
                        if let Target::JavaScriptDebug(config) = &entry.target
                            && let Some(dependency) = &config.before_launch
                            && let LaunchKind::Browser(browser) = &target
                        {
                            this.debug_before_launch(dependency, browser.clone(), window, cx);
                            return;
                        }
                        let request = LaunchRequest {
                            name: match &target {
                                LaunchKind::Browser(browser) => browser.name(),
                                _ => entry.name,
                            },
                            root,
                            target,
                            args,
                            cwd,
                            breakpoints: this.breakpoint_requests(),
                            exception_filters: Vec::new(),
                        };
                        this.start_debug(request, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn debug_before_launch(
        &mut self,
        name: &str,
        mut browser: BrowserLaunch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dependency) = self
            .run_configs
            .saved
            .iter()
            .find(|entry| entry.name == name && !matches!(entry.target, Target::JavaScriptDebug(_)))
            .cloned()
        else {
            return;
        };
        let identity = Identity::Saved(dependency.name);
        let existing = self
            .runs
            .model
            .entries()
            .iter()
            .find(|run| run.identity == identity && run.state.can_stop())
            .map(|run| run.id);
        let Some(run) =
            existing.or_else(|| self.start_run(identity, name, dependency.target, window, cx))
        else {
            return;
        };
        let own_url = match &mut browser.request {
            BrowserLaunchRequest::Launch { url } | BrowserLaunchRequest::Attach { url, .. } => {
                url.take()
            }
        };
        let deadline = cx.background_executor().now() + URL_WAIT;
        self.debug.pending_browser = Some(PendingBrowserDebug {
            run,
            name: name.to_owned(),
            launch: browser,
            own_url,
            deadline,
        });
        self.debug.controller.wait_for_dev_server();
        self.clear_menu(cx);
        self.debug.tab = crate::debug_panel::DebugTab::Debugger;
        self.show_tool_window(ToolWindowId::Debug, window, cx);
        let timer = cx
            .background_executor()
            .timer(deadline.saturating_duration_since(cx.background_executor().now()));
        self.debug.pending_browser_timer = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| this.poll_before_launch(run, cx));
        }));
        self.poll_before_launch(run, cx);
        cx.notify();
    }

    pub(crate) fn poll_before_launch(&mut self, id: RunId, cx: &mut Context<Self>) {
        let Some(pending) = self
            .debug
            .pending_browser
            .as_ref()
            .filter(|pending| pending.run == id)
        else {
            return;
        };
        let run = self.runs.model.get(id);
        let poll = pending.poll(
            run.and_then(|run| run.url.as_deref()),
            run.map_or(&RunState::Stopped, |run| &run.state),
            cx.background_executor().now(),
        );
        if poll == BeforeLaunchPoll::Waiting {
            return;
        }
        let pending = self.debug.pending_browser.take().unwrap();
        self.debug.pending_browser_timer = None;
        if let BeforeLaunchPoll::Ready(url) = poll {
            self.debug.controller.event(&SessionEvent::Ended {
                reason: EndReason::Disconnected,
            });
            if let Some(root) = self.project_root.clone()
                && self.debug_start_disabled_reason().is_none()
            {
                let mut browser = pending.launch;
                match &mut browser.request {
                    BrowserLaunchRequest::Launch { url: target }
                    | BrowserLaunchRequest::Attach { url: target, .. } => {
                        *target = Some(url);
                    }
                }
                let request = LaunchRequest {
                    name: browser.name(),
                    root: root.clone(),
                    target: LaunchKind::Browser(browser),
                    args: Vec::new(),
                    cwd: root,
                    breakpoints: self.breakpoint_requests(),
                    exception_filters: Vec::new(),
                };
                let commands = self.debug.controller.launch(request);
                self.send_debug_commands(commands, cx);
            }
        } else if let BeforeLaunchPoll::Failed(message) = poll {
            self.debug
                .controller
                .reply(DebugReply::StartFailed(message));
        }
        cx.notify();
    }

    pub(crate) fn start_debug(
        &mut self,
        request: LaunchRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.debug.next_lookup_ticket();
        self.clear_menu(cx);
        let commands = self.debug.controller.launch(request);
        if !self.dock.showing(ToolWindowId::Debug) {
            self.toggle_tool_window(ToolWindowId::Debug, window, cx);
        }
        self.send_debug_commands(commands, cx);
        cx.notify();
    }

    pub(crate) fn start_attach(
        &mut self,
        host: String,
        port: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if let Some(reason) = self.debug_start_disabled_reason() {
            return Err(reason);
        }
        let root = self
            .project_root
            .clone()
            .ok_or("Open a project to attach the debugger")?;
        let request = LaunchRequest {
            name: format!("Attach {host}:{port}"),
            cwd: root.clone(),
            root,
            target: LaunchKind::Attach { host, port },
            args: Vec::new(),
            breakpoints: self.breakpoint_requests(),
            exception_filters: Vec::new(),
        };
        self.start_debug(request, window, cx);
        Ok(())
    }

    fn quick_evaluate_range(&self) -> Option<std::ops::Range<usize>> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let range = doc.selections.selections.first()?.range();
        (!range.is_empty() && buffer.byte_to_line(range.start) == buffer.byte_to_line(range.end))
            .then_some(range)
    }

    pub(crate) fn can_quick_evaluate(&self) -> bool {
        self.debug.controller.evaluation_frame().is_some() && self.quick_evaluate_range().is_some()
    }

    pub(crate) fn quick_evaluate(&mut self, cx: &mut Context<Self>) {
        self.flush_pending_command(cx);
        self.commit_composition();
        let Some(range) = self.quick_evaluate_range() else {
            return;
        };
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(expression) = doc
            .buffer
            .as_ref()
            .and_then(|buffer| buffer.slice(range.clone()).ok())
            .map(|text| text.to_string())
        else {
            return;
        };
        let key = WordKey {
            document: doc.id,
            version: doc.version,
            range,
            selections: doc.selections.clone(),
        };
        let purpose = EvaluatePurpose::Quick(self.debug.next_evaluation());
        if let Some(result) =
            self.evaluate_value(expression, purpose, tempest_dap::EvaluateContext::Repl, cx)
        {
            self.show_quick_value(key, result, cx);
        }
    }

    pub(crate) fn debug_act(&mut self, action: DebugAction) {
        if action == DebugAction::Stop {
            self.debug.next_lookup_ticket();
            if self.debug.pending_browser.take().is_some() {
                self.debug.pending_browser_timer = None;
                self.debug.controller.event(&SessionEvent::Ended {
                    reason: EndReason::Disconnected,
                });
                return;
            }
        }
        let commands = self.debug.controller.act(action);
        if !commands.is_empty() && action != DebugAction::Pause {
            self.debug.console_completion = None;
        }
        for command in commands {
            self.debug.send(command);
        }
    }

    pub(crate) fn shutdown_debug(&mut self) -> Option<BoxFuture<'static, ()>> {
        self.debug_act(DebugAction::Stop);
        let exit = self.debug.worker.as_ref()?.exit.clone();
        Some(crate::project_switch::bounded_exit(exit.boxed()).boxed())
    }

    pub(crate) fn update_debug(&mut self, update: Update, cx: &mut Context<Self>) {
        if update.launch != self.debug.controller.launch_id() {
            return;
        }
        if matches!(
            &update.payload,
            Payload::Event(SessionEvent::Ended {
                reason: EndReason::StartFailed(_),
            }) | Payload::Reply(DebugReply::StartFailed(_))
        ) && self.debug.controller.live()
            && let Some((host, port)) = self.debug.controller.attach_target()
        {
            self.clear_terminal_inspector_offers(host, port, cx);
            self.refresh_terminal_attach_offers(cx);
        }
        self.sync_debug_inline_values();
        let previous_location = self.debug.controller.paused_location();
        let was_active = self.debug.session_active();
        let commands = match update.payload {
            Payload::Event(event) => {
                if matches!(
                    event,
                    SessionEvent::Stopped { .. }
                        | SessionEvent::Continued { .. }
                        | SessionEvent::Ended { .. }
                ) {
                    self.debug.console_completion = None;
                }
                if matches!(event, SessionEvent::Ended { .. }) {
                    self.debug.worker = None;
                }
                self.debug.controller.event(&event)
            }
            Payload::Reply(reply) => {
                if matches!(&reply, DebugReply::StartFailed(message) if message == crate::python_debug::MISSING)
                    && let Some(interpreter) = self.debug.controller.python_interpreter()
                {
                    self.python.debugpy.insert(interpreter.to_owned(), false);
                    self.refresh_python_interpreter_menu(cx);
                }
                if matches!(reply, DebugReply::StartFailed(_)) {
                    self.debug.worker = None;
                }
                match reply {
                    DebugReply::Evaluate {
                        ticket,
                        frame,
                        purpose,
                        result,
                    } if !matches!(purpose, EvaluatePurpose::Watch(..)) => {
                        if let Some(value) = self.value_result_mut(Evaluation {
                            ticket,
                            frame,
                            purpose,
                        }) && value.pending
                        {
                            value.complete(result);
                        }
                        Vec::new()
                    }
                    DebugReply::EvaluateChildren {
                        purpose: EvaluatePurpose::Console(entry),
                        key,
                        result,
                        ..
                    } => {
                        self.debug.controller.console_children(entry, &key, result);
                        Vec::new()
                    }
                    DebugReply::EvaluateChildren {
                        ticket,
                        frame,
                        purpose,
                        key,
                        result,
                    } => {
                        if let Some(value) = self.value_result_mut(Evaluation {
                            ticket,
                            frame,
                            purpose,
                        }) {
                            value.children(&key, result);
                        }
                        Vec::new()
                    }
                    DebugReply::Completions { request, result } => {
                        let debug = &mut self.debug;
                        let max_rows = cx
                            .global::<crate::theme_adapter::ThemeAdapter>()
                            .scales
                            .metric
                            .completion_max_rows as usize;
                        if let Some(completion) = &mut debug.console_completion
                            && completion.request == request
                            && completion.list.is_none()
                            && !completion.reply(
                                debug.controller.console_completion_target(),
                                &debug.console_input.input,
                                result,
                                max_rows,
                            )
                        {
                            debug.console_completion = None;
                        }
                        Vec::new()
                    }
                    reply => self.debug.controller.reply(reply),
                }
            }
        };
        if was_active != self.debug.session_active() {
            self.sync_status_items(cx);
        }
        self.arm_inline_hold(cx);
        self.send_debug_commands(commands, cx);
        let location = self.debug.controller.paused_location();
        if location != previous_location {
            self.debug.canonical_pause = None;
            if let Some((path, line)) = location {
                self.reveal_paused_location(path, line, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn sync_debug_inline_values(&mut self) {
        let enabled = self.settings.debugger_inline_values;
        self.debug.controller.inline_values.set_enabled(enabled);
        if !enabled {
            self.debug.inline_labels = None;
            self.debug.inline_hold_timer = None;
        }
    }

    fn arm_inline_hold(&mut self, cx: &mut Context<Self>) {
        let executor = cx.background_executor();
        let now = executor.now();
        let Some(deadline) = self.debug.controller.inline_values.arm_hold(now) else {
            return;
        };
        let timer = executor.timer(deadline - now);
        self.debug.inline_hold_timer = Some(cx.spawn(async move |view, cx| {
            timer.await;
            let _ = view.update(cx, |view, cx| {
                if view
                    .debug
                    .controller
                    .inline_values
                    .expire(cx.background_executor().now())
                {
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) fn paused_row(&self, doc: &crate::state::documents::Document) -> Option<usize> {
        let (path, line) = self.debug.controller.paused_location()?;
        let matches = doc.matches_file_path(&path)
            || self
                .debug
                .canonical_pause
                .as_ref()
                .is_some_and(|(key, number)| doc.key() == Some(key) && *number == line);
        matches.then_some(usize::try_from(line.checked_sub(1)?).ok()?)
    }

    fn reveal_paused_location(&mut self, path: PathBuf, line: u32, cx: &mut Context<Self>) {
        if line == 0 || !path.is_absolute() {
            return;
        }
        if let Some(key) = self
            .documents
            .tabs
            .iter()
            .find(|doc| doc.matches_file_path(&path) && doc.buffer.is_some())
            .and_then(|doc| doc.key().cloned())
        {
            self.place_paused_location(key, None, line, cx);
            return;
        }
        let controller = &self.debug.controller;
        let Some(session) = controller.selected_session() else {
            return;
        };
        let ticket = controller.ticket(session);
        let root = self.project_root.clone();
        let source = path.clone();
        let open = cx
            .background_executor()
            .spawn(async move { crate::document_view::read_document(source, root) });
        cx.spawn(async move |view, cx| {
            let Ok(opened) = open.await else { return };
            let key = opened.0.disk.key().clone();
            let _ = view.update(cx, |view, cx| {
                let controller = &view.debug.controller;
                if controller.accepts_stop(ticket)
                    && controller.paused_location().as_ref() == Some(&(path, line))
                {
                    view.place_paused_location(key, Some(opened), line, cx);
                }
            });
        })
        .detach();
    }

    fn place_paused_location(
        &mut self,
        key: tempest_project::DocumentKey,
        opened: Option<crate::document_view::ConfiguredOpen>,
        line: u32,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_command(cx);
        self.commit_composition();
        let Some(id) = self.activate_configured_navigation(&key, opened) else {
            return;
        };
        let buffer = self
            .documents
            .get(id)
            .and_then(|doc| doc.buffer.as_ref())
            .unwrap();
        let row = line as usize - 1;
        if row >= buffer.line_count() {
            return;
        }
        let byte = buffer.line_to_byte(row);
        self.debug.canonical_pause = Some((key, line));
        self.place_navigation(id, byte, cx);
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        self.close_signature();
        self.notify_selection_changed(cx);
    }

    pub(crate) fn sync_debug_breakpoints(&mut self, cx: &mut Context<Self>) {
        if self.debug.controller.live() {
            let sources = self.breakpoint_source_rows();
            self.debug.controller.sync_breakpoint_sources(sources);
            let commands = self.debug.controller.flush();
            self.send_debug_commands(commands, cx);
        }
    }

    pub(crate) fn send_debug_commands(
        &mut self,
        commands: Vec<DebugCommand>,
        cx: &mut Context<Self>,
    ) {
        self.sync_evaluate_panel(cx);
        self.sync_value_hover();
        if self
            .debug
            .console_completion
            .as_ref()
            .is_some_and(|completion| {
                !completion.targets(self.debug.controller.console_completion_target())
            })
        {
            self.debug.console_completion = None;
        }
        for command in commands {
            match command {
                DebugCommand::Launch(request) => {
                    self.debug.console_scroll = UniformListScrollHandle::new();
                    self.debug.console_pinned.set(true);
                    self.debug.console_selected = None;
                    let sources = self.breakpoint_source_rows();
                    self.debug.controller.sync_breakpoint_sources(sources);
                    #[cfg(test)]
                    if !self.debug.spawn_worker {
                        self.debug.commands.push(DebugCommand::Launch(request));
                        continue;
                    }
                    self.spawn_debug(request, cx);
                }
                command => self.debug.send(command),
            }
        }
    }

    fn spawn_debug(&mut self, request: LaunchRequest, cx: &mut Context<Self>) {
        let trust_dir = self
            .folder_trust
            .as_ref()
            .expect("trusted debug project")
            .store()
            .directory()
            .to_owned();
        let path = crate::run_environment::path(
            self.run_environment.as_ref(),
            &mut self.runs.path_probe,
            cx,
        );
        let adapter_env = self.debug.adapter_env();
        let find_browser = self.debug.browser_discovery();
        let launch = self.debug.controller.launch_id();
        let (commands, inbox) = worker_channel::channel();
        let (cancel, cancellation) = oneshot::channel();
        let (exited, exit) = oneshot::channel();
        let (send, mut updates) = mpsc::unbounded();
        #[cfg(test)]
        let (wake, notified) = worker_channel::channel();
        #[cfg(test)]
        {
            self.debug.wake = Some(notified);
        }
        let outgoing = Updates {
            launch,
            send,
            console_evaluations: Arc::default(),
            #[cfg(test)]
            wake,
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let detach = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::new(Mutex::new(None));
        self.debug.worker = Some(Worker {
            commands: commands.clone(),
            cancel_launch: Some(cancel),
            cancelled: cancelled.clone(),
            detach: detach.clone(),
            shutdown: shutdown.clone(),
            exit: exit.map(|_| ()).boxed().shared(),
        });
        self.sync_status_items(cx);
        thread::spawn(move || {
            match futures::executor::block_on(select(cancellation, path)) {
                Either::Left(_) => outgoing.post(Payload::Event(SessionEvent::Ended {
                    reason: EndReason::Disconnected,
                })),
                Either::Right((resolution, _)) => {
                    let cancelled = || cancelled.load(Ordering::Acquire);
                    match launch_session(
                        request,
                        trust_dir,
                        adapter_env,
                        resolution.path,
                        &cancelled,
                        find_browser,
                    ) {
                        Ok((session, events)) => {
                            let handle = Arc::new(session.shutdown_handle());
                            *shutdown.lock().unwrap() = Some(handle.clone());
                            if cancelled() {
                                // Whichever side takes the handle owns shutdown. Release the
                                // mutex before waiting for the DAP response.
                                let active = shutdown.lock().unwrap().take();
                                if let Some(active) = active {
                                    end_session(&active, detach.load(Ordering::Relaxed));
                                }
                            }
                            outgoing.reply(DebugReply::Started);
                            let reason = run_session(
                                &session, events, commands, inbox, &outgoing, &cancelled,
                            );
                            if cancelled()
                                || matches!(
                                    reason,
                                    EndReason::StartFailed(_) | EndReason::ConnectionClosed
                                )
                            {
                                handle.wait_for_adapter(Duration::from_secs(1));
                            }
                            outgoing.post(Payload::Event(SessionEvent::Ended { reason }));
                        }
                        Err(_) if cancelled() => {
                            outgoing.post(Payload::Event(SessionEvent::Ended {
                                reason: EndReason::Disconnected,
                            }))
                        }
                        Err(message) => outgoing.reply(DebugReply::StartFailed(message)),
                    }
                }
            }
            let _ = exited.send(());
        });
        cx.spawn(async move |view, cx| {
            while let Some(update) = updates.next().await {
                if view
                    .update(cx, |view, cx| view.update_debug(update, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
}

impl Host {
    pub(crate) fn session_active(&self) -> bool {
        self.worker.is_some()
    }

    pub(crate) fn adapter_pid(&self) -> Option<u32> {
        self.worker
            .as_ref()?
            .shutdown
            .lock()
            .unwrap()
            .as_ref()?
            .adapter_pid()
    }

    pub(crate) fn new(cx: &Context<Foundation>) -> Self {
        let mut controller = DebugController::default();
        controller.inline_values.set_enabled(true);
        Self {
            controller,
            tab: Default::default(),
            variables_focus: cx.focus_handle(),
            variables_scroll: UniformListScrollHandle::new(),
            watch_editor: None,
            canonical_pause: None,
            worker: None,
            configuration: None,
            pending_browser: None,
            pending_browser_timer: None,
            inline_hold_timer: None,
            inline_labels: None,
            lookup_ticket: 0,
            #[cfg(test)]
            spawn_worker: false,
            #[cfg(test)]
            commands: Vec::new(),
            #[cfg(test)]
            adapter_env: None,
            #[cfg(test)]
            browser_paths: None,
            #[cfg(test)]
            wake: None,
            evaluate_panel: Default::default(),
            evaluate_sequence: 0,
            value_hover: None,
            breakpoints: crate::breakpoints_list::Host::new(cx),
            console_scroll: UniformListScrollHandle::new(),
            console_pinned: Cell::new(true),
            console_selected: None,
            #[cfg(test)]
            console_rows_built: Cell::new(0),
            console_input: crate::debug_console::ConsoleInput::new(cx),
            console_completion: None,
            console_completion_sequence: 0,
            attach_picker: None,
        }
    }

    pub(crate) fn next_lookup_ticket(&mut self) -> u64 {
        self.lookup_ticket += 1;
        self.lookup_ticket
    }

    pub(crate) fn before_launch_status(&self) -> Option<String> {
        self.pending_browser
            .as_ref()
            .map(PendingBrowserDebug::status)
    }

    pub(crate) fn request_console_completion(&mut self) {
        self.console_completion_sequence += 1;
        self.console_completion = self
            .controller
            .console_completions(self.console_completion_sequence, &self.console_input.input)
            .map(|(command, completion)| {
                self.send(command);
                completion
            });
    }

    pub(crate) fn is_current_lookup(&self, ticket: u64) -> bool {
        self.lookup_ticket == ticket
    }

    pub(crate) fn next_evaluation(&mut self) -> u64 {
        self.evaluate_sequence += 1;
        self.evaluate_sequence
    }

    fn adapter_env(&self) -> Option<OsString> {
        #[cfg(test)]
        if self.adapter_env.is_some() {
            return self.adapter_env.clone();
        }
        std::env::var_os(JS_DEBUG_ENV)
    }

    pub(crate) fn browser_discovery(
        &self,
    ) -> impl Fn(BrowserKind) -> Result<PathBuf, Vec<PathBuf>> + Send + 'static + use<> {
        #[cfg(test)]
        let browser_paths = self.browser_paths.clone();
        move |browser| {
            #[cfg(test)]
            if let Some(paths) = &browser_paths {
                let index = usize::from(browser == BrowserKind::Edge);
                return paths[index]
                    .clone()
                    .ok_or_else(|| tempest_dap::browser_candidates(browser, &browser_home()));
            }
            discover(browser, &browser_home(), &Path::exists)
        }
    }

    fn send(&mut self, command: DebugCommand) {
        #[cfg(test)]
        if !self.spawn_worker {
            self.commands.push(command);
            return;
        }
        if let Some(worker) = &mut self.worker {
            worker.send(command);
        }
    }
}

fn debug_configuration<'a>(
    target: &'a Target,
    root: &Path,
    python_probe: bool,
) -> Result<(LaunchKind, Vec<String>, &'a Path), &'static str> {
    match target {
        Target::Script {
            package_dir,
            script,
        } => {
            let manager = detect_package_manager(package_dir, root);
            let (executable, args) = command_line(manager, script).ok_or("Invalid script name")?;
            let args = args
                .iter()
                .map(|arg| arg.to_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or("Debug script arguments must be valid UTF-8")?;
            Ok((
                LaunchKind::Runtime { executable, args },
                Vec::new(),
                package_dir,
            ))
        }
        Target::Command { line, cwd } => {
            let command = node_command(line).ok_or(UNSUPPORTED_COMMAND)?;
            Ok((
                LaunchKind::Program(cwd.join(command.program)),
                command.args,
                cwd,
            ))
        }
        Target::JavaScriptDebug(debug) => {
            let browser = match debug.browser {
                Browser::Chrome => BrowserKind::Chrome,
                Browser::Edge => BrowserKind::Edge,
            };
            let request = match debug.request {
                DebugRequest::Launch => BrowserLaunchRequest::Launch {
                    url: debug.url.clone(),
                },
                DebugRequest::Attach { port } => BrowserLaunchRequest::Attach {
                    port,
                    url: debug.url.clone(),
                },
            };
            Ok((
                LaunchKind::Browser(BrowserLaunch {
                    browser,
                    request,
                    web_root: debug.web_root.clone(),
                }),
                Vec::new(),
                &debug.web_root,
            ))
        }
        Target::Python(run) => Ok((
            LaunchKind::Python {
                interpreter: run
                    .interpreter
                    .clone()
                    .ok_or(Invalid::PythonInterpreter.message())?,
                entry: run.entry.clone(),
                probe: python_probe,
            },
            run.args.clone(),
            &run.cwd,
        )),
    }
}

fn browser_home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

fn launch_session(
    request: LaunchRequest,
    trust_dir: PathBuf,
    adapter_env: Option<OsString>,
    path_env: OsString,
    cancelled: &dyn Fn() -> bool,
    find_browser: impl Fn(BrowserKind) -> Result<PathBuf, Vec<PathBuf>>,
) -> Result<(Session, worker_channel::Receiver<SessionEvent>), String> {
    let adapter =
        || locate(None, adapter_env.as_deref(), &trust_dir).map_err(|error| error.to_string());
    let trust = TrustStore::load(&trust_dir);
    let target = match &request.target {
        LaunchKind::Program(program) => LaunchTarget::Program(program),
        LaunchKind::Runtime { executable, args } => LaunchTarget::Runtime { executable, args },
        LaunchKind::Attach { host, port } => {
            return Session::attach_cancellable(
                &adapter()?,
                AttachConfig {
                    project_root: &request.root,
                    host,
                    port: *port,
                    path_env: &path_env,
                    breakpoints: request.breakpoints,
                    exception_filters: request.exception_filters,
                },
                &trust,
                cancelled,
            )
            .map_err(|error| error.to_string());
        }
        LaunchKind::Browser(browser) => {
            let browser_request = match &browser.request {
                BrowserLaunchRequest::Launch { url } => {
                    let url = url.clone().ok_or(BrowserDebug::URL_ERROR)?;
                    let executable = find_browser(browser.browser).map_err(|checked| {
                        SessionError::BrowserNotFound {
                            browser: browser.browser,
                            checked,
                        }
                        .to_string()
                    })?;
                    BrowserRequest::Launch {
                        target: BrowserTarget::Url(url),
                        executable,
                        runtime_args: Vec::new(),
                    }
                }
                BrowserLaunchRequest::Attach { port, url } => BrowserRequest::Attach {
                    port: *port,
                    url: url.clone(),
                },
            };
            return Session::launch_browser(
                &adapter()?,
                BrowserConfig {
                    project_root: &request.root,
                    browser: browser.browser,
                    request: browser_request,
                    web_root: &browser.web_root,
                    path_env: &path_env,
                    breakpoints: request.breakpoints,
                    exception_filters: request.exception_filters,
                },
                &trust,
                cancelled,
            )
            .map_err(|error| error.to_string());
        }
        LaunchKind::Python { .. } => {
            return crate::python_debug::launch(request, &path_env, &trust, cancelled);
        }
    };
    Session::launch_cancellable(
        &adapter()?,
        LaunchConfig {
            project_root: &request.root,
            target,
            args: &request.args,
            cwd: &request.cwd,
            stop_on_entry: false,
            path_env: &path_env,
            breakpoints: request.breakpoints.into_iter().collect(),
            exception_filters: request.exception_filters,
        },
        &trust,
        cancelled,
    )
    .map_err(|error| error.to_string())
}

pub(super) fn end_session(handle: &SessionShutdown, detach: bool) {
    if detach {
        handle.disconnect(false, Duration::from_secs(1));
    } else {
        handle.request();
    }
}

fn run_session(
    session: &Session,
    events: worker_channel::Receiver<SessionEvent>,
    commands: worker_channel::Sender<Work>,
    inbox: worker_channel::Receiver<Work>,
    updates: &Updates,
    cancelled: &dyn Fn() -> bool,
) -> EndReason {
    let forwarder = {
        let updates = updates.clone();
        thread::spawn(move || {
            let mut reason = EndReason::ConnectionClosed;
            for event in events {
                match event {
                    SessionEvent::Ended { reason: end } => {
                        reason = end;
                        break;
                    }
                    SessionEvent::ConsoleEvaluation { entry, result } => {
                        updates.console_evaluated(entry, result);
                    }
                    event => updates.post(Payload::Event(event)),
                }
            }
            let _ = commands.send(Work::Ended);
            reason
        })
    };
    for work in inbox {
        match work {
            Work::Command(command) if !cancelled() => execute(session, command, updates),
            _ => break,
        }
    }
    forwarder.join().unwrap_or(EndReason::ConnectionClosed)
}

fn execute(session: &Session, command: DebugCommand, updates: &Updates) {
    use DebugCommand::*;
    let (ticket, thread, action, pending) = match command {
        SetBreakpoints {
            path,
            breakpoints,
            revision,
        } => {
            if let Err(error) = session.set_breakpoints_revisioned(&path, breakpoints, revision) {
                updates.reply(DebugReply::BreakpointsFailed {
                    path,
                    revision,
                    message: error.to_string(),
                });
            }
            return;
        }
        Threads { ticket } => {
            updates.wait(session.threads(ticket.session), move |result| {
                DebugReply::Threads { ticket, result }
            });
            return;
        }
        StackTrace { ticket, thread } => {
            updates.wait(session.stack_trace(ticket.session, thread), move |result| {
                DebugReply::Frames {
                    ticket,
                    thread,
                    result,
                }
            });
            return;
        }
        Scopes { ticket, frame } => {
            updates.wait(session.scopes(ticket.session, frame.id), move |result| {
                DebugReply::Scopes {
                    ticket,
                    frame,
                    result,
                }
            });
            return;
        }
        Variables {
            ticket,
            frame,
            key,
            reference,
            watch_revision,
        } => {
            updates.wait(
                session.variables(ticket.session, reference),
                move |result| DebugReply::Variables {
                    ticket,
                    frame,
                    key,
                    result,
                    watch_revision,
                },
            );
            return;
        }
        InlineScopes { ticket, frame } => {
            updates.wait(session.scopes(ticket.session, frame), move |result| {
                DebugReply::InlineScopes {
                    ticket,
                    frame,
                    result,
                }
            });
            return;
        }
        InlineVariables {
            ticket,
            scope,
            reference,
        } => {
            updates.wait(
                session.variables(ticket.session, reference),
                move |result| DebugReply::InlineVariables {
                    ticket,
                    scope,
                    result,
                },
            );
            return;
        }
        Evaluate {
            ticket,
            purpose,
            frame,
            expression,
            context,
        } => {
            updates.wait(
                session.evaluate_in(ticket.session, Some(frame.id), &expression, context),
                move |result| DebugReply::Evaluate {
                    ticket,
                    purpose,
                    frame,
                    result,
                },
            );
            return;
        }
        EvaluateChildren {
            ticket,
            frame,
            purpose,
            key,
            reference,
        } => {
            updates.wait(
                session.variables(ticket.session, reference),
                move |result| DebugReply::EvaluateChildren {
                    ticket,
                    frame,
                    purpose,
                    key,
                    result,
                },
            );
            return;
        }
        ConsoleVariables {
            ticket,
            entry,
            reference,
        } => {
            updates.wait(
                session.variables(ticket.session, reference),
                move |result| DebugReply::ConsoleVariables { entry, result },
            );
            return;
        }
        ConsoleEvaluate {
            ticket,
            entry,
            frame,
            expression,
        } => {
            updates
                .console_evaluations
                .lock()
                .unwrap()
                .insert(entry, (ticket, frame));
            let pending = session.evaluate_console(
                ticket.session,
                frame.map(|frame| frame.id),
                &expression,
                entry,
            );
            let updates = updates.clone();
            thread::spawn(move || {
                if let Err(error) = pending.wait(REQUEST_TIMEOUT) {
                    updates.console_evaluated(entry, Err(error.to_string()));
                }
            });
            return;
        }
        Completions {
            ticket,
            frame,
            request,
            text,
            caret,
        } => {
            updates.wait(
                session.completions(ticket.session, frame.map(|frame| frame.id), &text, caret),
                move |result| DebugReply::Completions { request, result },
            );
            return;
        }
        Resume { ticket, thread } => (
            ticket,
            thread,
            DebugAction::Resume,
            session.continue_(ticket.session, thread),
        ),
        Pause { ticket, thread } => (
            ticket,
            thread,
            DebugAction::Pause,
            session.pause(ticket.session, thread),
        ),
        StepOver { ticket, thread } => (
            ticket,
            thread,
            DebugAction::StepOver,
            session.next(ticket.session, thread),
        ),
        StepInto { ticket, thread } => (
            ticket,
            thread,
            DebugAction::StepInto,
            session.step_in(ticket.session, thread),
        ),
        StepOut { ticket, thread } => (
            ticket,
            thread,
            DebugAction::StepOut,
            session.step_out(ticket.session, thread),
        ),
        SetExceptionFilters(filters) => {
            if let Err(error) = session.set_exception_filters(filters) {
                updates.reply(DebugReply::ExceptionFiltersFailed(error.to_string()));
            }
            return;
        }
        Launch(_) | Disconnect | Detach => {
            unreachable!("session startup and shutdown are handled by the worker")
        }
    };
    updates.wait(pending, move |result| DebugReply::Control {
        ticket,
        thread,
        action,
        result,
    });
}

#[cfg(test)]
impl Foundation {
    pub(crate) fn debug_commands(&self) -> &[DebugCommand] {
        &self.debug.commands
    }

    pub(crate) fn debug_inject(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        self.update_debug(
            Update {
                launch: self.debug.controller.launch_id(),
                payload: Payload::Event(event),
            },
            cx,
        );
    }

    pub(crate) fn debug_reply(&mut self, reply: DebugReply, cx: &mut Context<Self>) {
        self.update_debug(
            Update {
                launch: self.debug.controller.launch_id(),
                payload: Payload::Reply(reply),
            },
            cx,
        );
    }

    pub(crate) fn debug_exit_for_test(&self) -> Exit {
        self.debug
            .worker
            .as_ref()
            .expect("debug worker")
            .exit
            .clone()
    }

    pub(crate) fn debug_wait_for(
        view: &gpui::Entity<Self>,
        cx: &mut gpui::TestAppContext,
        predicate: impl Fn(&DebugController) -> bool,
        timeout: Duration,
    ) {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            cx.run_until_parked();
            if view.read_with(cx, |view, _| predicate(&view.debug.controller)) {
                return;
            }
            view.read_with(cx, |view, _| {
                view.debug.wake.as_ref().expect("real debug worker")
                    .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                    .unwrap_or_else(|error| panic!(
                        "debug worker did not reach the expected state: {error}, phase {:?}, end {:?}, failure {:?}",
                        view.debug.controller.phase, view.debug.controller.state.ended, view.debug.controller.failure,
                    ));
            });
        }
    }
}
