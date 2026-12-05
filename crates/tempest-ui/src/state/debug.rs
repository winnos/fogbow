use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::LazyLock,
};
use tempest_dap::{
    DebugState, EndReason, EvaluateContext, SessionEvent, SessionId, SessionState,
    protocol::{
        Breakpoint, CompletionItem, EvaluateResult, ExceptionFilter, Scope, SourceBreakpoint,
        StackFrame, Thread, Variable,
    },
};

use super::{
    breakpoints::{BreakpointRequests, BreakpointRows, next_revision},
    debug_console::{Completion, CompletionTarget, Console, RowView, Scope as ConsoleScope},
    inline_values::{InlineValues, MAX_SCOPES, TopFrame},
    line_input::LineInput,
    virtual_tree::{Key, Node, VirtualTree},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Starting,
    Running,
    Stopped,
    Ending,
    WaitingForDevServer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub launch: u64,
    pub session: SessionId,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSelection {
    pub id: i64,
    revision: u64,
}

impl FrameSelection {
    pub(crate) const NONE: Self = Self { id: 0, revision: 0 };
}

#[derive(Clone)]
pub struct VariableRow {
    pub name: String,
    pub value: String,
    pub type_name: Option<String>,
    pub reference: i64,
}

pub struct Watch {
    pub id: u64,
    pub expression: String,
    pub result: Option<Result<VariableRow, String>>,
    revision: u64,
}

impl Watch {
    pub fn key(&self) -> Key {
        vec![format!("watch:{}", self.id)]
    }

    fn node(&self, preserve_expansion: bool) -> Node<VariableRow> {
        let value = match &self.result {
            Some(Ok(row)) => row.clone(),
            _ => VariableRow {
                name: self.expression.clone(),
                value: String::new(),
                type_name: None,
                reference: 0,
            },
        };
        let mut node = value.node(format!("watch:{}", self.id));
        node.expandable |= self.result.is_none() && preserve_expansion;
        node
    }
}

pub fn watch_id(key: &Key) -> Option<u64> {
    key.first()?.strip_prefix("watch:")?.parse().ok()
}

/// Extend a hovered identifier over plain member access on its left.
pub fn member_chain(line: &str, word: Range<usize>) -> Range<usize> {
    let mut start = word.start;
    while let Some(prefix) = line
        .get(..start)
        .and_then(|prefix| prefix.strip_suffix('.'))
    {
        let name =
            prefix.trim_end_matches(|ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '$'));
        let member = &prefix[name.len()..];
        if !member
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphabetic() || matches!(ch, '_' | '$'))
        {
            break;
        }
        start = name.len();
    }
    start..word.end
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvaluatePurpose {
    Watch(u64, u64),
    Panel(u64),
    Quick(u64),
    Hover(u64),
    Console(u64),
}

impl VariableRow {
    fn node(self, part: String) -> Node<Self> {
        Node {
            part,
            expandable: self.reference > 0,
            value: self,
            children: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchKind {
    Program(PathBuf),
    Runtime {
        executable: &'static str,
        args: Vec<String>,
    },
    Attach {
        host: String,
        port: u16,
    },
    Browser(BrowserLaunch),
    Python {
        interpreter: PathBuf,
        entry: tempest_run::PythonEntry,
        probe: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserLaunch {
    pub browser: tempest_dap::BrowserKind,
    pub request: BrowserLaunchRequest,
    pub web_root: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserLaunchRequest {
    Launch { url: Option<String> },
    Attach { port: u16, url: Option<String> },
}

impl BrowserLaunch {
    pub fn name(&self) -> String {
        let browser = match self.browser {
            tempest_dap::BrowserKind::Chrome => "Chrome",
            tempest_dap::BrowserKind::Edge => "Edge",
        };
        match &self.request {
            BrowserLaunchRequest::Attach { port, .. } => format!("{browser} — attach :{port}"),
            BrowserLaunchRequest::Launch { url } => url
                .as_deref()
                .and_then(tempest_run::BrowserDebug::url_authority)
                .map_or_else(|| browser.to_owned(), |host| format!("{browser} — {host}")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchRequest {
    pub name: String,
    pub root: PathBuf,
    pub target: LaunchKind,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
    pub exception_filters: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DebugCommand {
    Launch(LaunchRequest),
    SetBreakpoints {
        path: PathBuf,
        breakpoints: Vec<SourceBreakpoint>,
        revision: u64,
    },
    Resume {
        ticket: Ticket,
        thread: i64,
    },
    Pause {
        ticket: Ticket,
        thread: i64,
    },
    StepOver {
        ticket: Ticket,
        thread: i64,
    },
    StepInto {
        ticket: Ticket,
        thread: i64,
    },
    StepOut {
        ticket: Ticket,
        thread: i64,
    },
    Threads {
        ticket: Ticket,
    },
    StackTrace {
        ticket: Ticket,
        thread: i64,
    },
    Disconnect,
    Scopes {
        ticket: Ticket,
        frame: FrameSelection,
    },
    Variables {
        ticket: Ticket,
        frame: FrameSelection,
        key: Key,
        reference: i64,
        watch_revision: Option<u64>,
    },
    Evaluate {
        ticket: Ticket,
        purpose: EvaluatePurpose,
        frame: FrameSelection,
        expression: String,
        context: EvaluateContext,
    },
    EvaluateChildren {
        ticket: Ticket,
        frame: FrameSelection,
        purpose: EvaluatePurpose,
        key: Key,
        reference: i64,
    },
    SetExceptionFilters(Vec<String>),
    ConsoleVariables {
        ticket: Ticket,
        entry: u64,
        reference: i64,
    },
    ConsoleEvaluate {
        ticket: Ticket,
        entry: u64,
        frame: Option<FrameSelection>,
        expression: String,
    },
    Completions {
        ticket: Ticket,
        frame: Option<FrameSelection>,
        request: u64,
        text: String,
        caret: usize,
    },
    Detach,
    InlineScopes {
        ticket: Ticket,
        frame: i64,
    },
    InlineVariables {
        ticket: Ticket,
        scope: usize,
        reference: i64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum DebugReply {
    Started,
    StartFailed(String),
    Threads {
        ticket: Ticket,
        result: Result<Vec<Thread>, String>,
    },
    Frames {
        ticket: Ticket,
        thread: i64,
        result: Result<Vec<StackFrame>, String>,
    },
    BreakpointsFailed {
        path: PathBuf,
        revision: u64,
        message: String,
    },
    Control {
        ticket: Ticket,
        thread: i64,
        action: DebugAction,
        result: Result<(), String>,
    },
    Scopes {
        ticket: Ticket,
        frame: FrameSelection,
        result: Result<Vec<Scope>, String>,
    },
    Variables {
        ticket: Ticket,
        frame: FrameSelection,
        key: Key,
        result: Result<Vec<Variable>, String>,
        watch_revision: Option<u64>,
    },
    Evaluate {
        ticket: Ticket,
        purpose: EvaluatePurpose,
        frame: FrameSelection,
        result: Result<EvaluateResult, String>,
    },
    EvaluateChildren {
        ticket: Ticket,
        frame: FrameSelection,
        purpose: EvaluatePurpose,
        key: Key,
        result: Result<Vec<Variable>, String>,
    },
    ExceptionFiltersFailed(String),
    ConsoleVariables {
        entry: u64,
        result: Result<Vec<Variable>, String>,
    },
    ConsoleEvaluate {
        ticket: Ticket,
        entry: u64,
        frame: Option<FrameSelection>,
        result: Result<EvaluateResult, String>,
    },
    Completions {
        request: u64,
        result: Result<Vec<CompletionItem>, String>,
    },
    InlineScopes {
        ticket: Ticket,
        frame: i64,
        result: Result<Vec<Scope>, String>,
    },
    InlineVariables {
        ticket: Ticket,
        scope: usize,
        result: Result<Vec<Variable>, String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugAction {
    Resume,
    Pause,
    StepOver,
    StepInto,
    StepOut,
    Restart,
    Stop,
    Detach,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConsoleInputState<'a> {
    Disabled(&'static str),
    LoadingStack(&'static str),
    Paused,
    Running,
    Connecting { host: &'a str, port: u16 },
}

static JS_DEBUG_EXCEPTION_FILTERS: LazyLock<[ExceptionFilter; 2]> = LazyLock::new(|| {
    [
        ("all", "Caught Exceptions"),
        ("uncaught", "Uncaught Exceptions"),
    ]
    .map(|(filter, label)| ExceptionFilter {
        filter: filter.into(),
        label: label.into(),
        description: None,
        default: false,
    })
});

#[derive(Default)]
pub struct DebugController {
    pub state: DebugState,
    pub phase: Phase,
    pub selected: Option<SessionId>,
    pub failure: Option<String>,
    launch: Option<LaunchRequest>,
    launch_id: u64,
    restart_pending: bool,
    dirty_paths: BTreeSet<PathBuf>,
    sources: BTreeMap<PathBuf, Vec<SourceBreakpoint>>,
    source_rows: BTreeMap<PathBuf, BreakpointRows>,
    source_revisions: BTreeMap<PathBuf, u64>,
    confirmed_lines: BTreeMap<PathBuf, BTreeMap<SessionId, BTreeMap<u32, usize>>>,
    console: Console,
    selected_thread: Option<i64>,
    // Entries represent all-threads stops, with any subsequently resumed threads excluded.
    all_stopped: BTreeMap<SessionId, BTreeSet<i64>>,
    frame: Option<FrameSelection>,
    frame_revision: u64,
    pub scopes_pending: bool,
    pub variables: VirtualTree<VariableRow>,
    watches: Vec<Watch>,
    next_watch: u64,
    verification_revision: u64,
    reported_exception_filters: Option<Vec<ExceptionFilter>>,
    live_exception_filters_empty: bool,
    enabled_exception_filters: BTreeSet<String>,
    exception_revision: u64,
    pub inline_values: InlineValues,
}

impl DebugController {
    pub(crate) fn exception_filters(&self) -> &[ExceptionFilter] {
        if self.live_exception_filters_empty {
            return &[];
        }
        self.reported_exception_filters
            .as_deref()
            .unwrap_or(&*JS_DEBUG_EXCEPTION_FILTERS)
    }

    pub(crate) fn exception_enabled(&self, filter: &str) -> bool {
        self.enabled_exception_filters.contains(filter)
    }

    pub(crate) fn exception_revision(&self) -> u64 {
        self.exception_revision
    }

    pub(crate) fn toggle_exception_filter(&mut self, filter: &str) -> Vec<DebugCommand> {
        if !self
            .exception_filters()
            .iter()
            .any(|entry| entry.filter == filter)
        {
            return Vec::new();
        }
        if !self.enabled_exception_filters.remove(filter) {
            self.enabled_exception_filters.insert(filter.to_owned());
        }
        if self.live() {
            vec![DebugCommand::SetExceptionFilters(
                self.exception_selection(),
            )]
        } else {
            Vec::new()
        }
    }

    fn refresh_exception_filters(&mut self) {
        let mut seen = BTreeSet::new();
        let filters: Vec<_> = self
            .state
            .sessions
            .iter()
            .filter(|session| !session.ended)
            .flat_map(|session| &session.capabilities.exception_filters)
            .filter(|filter| seen.insert(filter.filter.as_str()))
            .cloned()
            .collect();
        if filters != self.exception_filters() {
            self.exception_revision = next_revision();
        }
        self.live_exception_filters_empty = filters.is_empty();
        if !filters.is_empty() {
            self.reported_exception_filters = Some(filters);
        }
    }

    fn exception_selection(&self) -> Vec<String> {
        self.enabled_exception_filters.iter().cloned().collect()
    }

    pub fn verification_revision(&self) -> u64 {
        self.verification_revision
    }

    pub fn launch_id(&self) -> u64 {
        self.launch_id
    }

    pub(crate) fn wait_for_dev_server(&mut self) {
        debug_assert!(!self.live());
        self.launch_id += 1;
        self.phase = Phase::WaitingForDevServer;
        self.launch = None;
        self.failure = None;
    }

    pub fn launch(&mut self, mut request: LaunchRequest) -> Vec<DebugCommand> {
        if self.live() {
            return Vec::new();
        }
        self.launch_id += 1;
        self.state = DebugState::new();
        if matches!(request.target, LaunchKind::Browser(_)) {
            self.state.sessions[0].name.clone_from(&request.name);
        }
        self.console.clear();
        self.inline_values.clear_session();
        self.selected_thread = None;
        self.all_stopped.clear();
        self.reset_frame();
        self.variables.prune();
        self.phase = Phase::Starting;
        self.selected = Some(SessionId::ROOT);
        self.failure = None;
        self.dirty_paths.clear();
        self.source_revisions.clear();
        self.source_rows.clear();
        self.confirmed_lines.clear();
        self.verification_revision = next_revision();
        self.sources = request.breakpoints.iter().cloned().collect();
        // All launch paths, including debug-a-test and restart, use the current selection.
        request.exception_filters = self.exception_selection();
        self.launch = Some(request.clone());
        vec![DebugCommand::Launch(request)]
    }

    pub fn event(&mut self, event: &SessionEvent) -> Vec<DebugCommand> {
        if !self.live() {
            return Vec::new();
        }
        if let SessionEvent::Ended { reason } = event {
            let failure = match reason {
                EndReason::StartFailed(message) => Some(match self.attach_target() {
                    Some((host, port)) if self.phase != Phase::Starting => {
                        format!("No Node.js inspector at {host}:{port} ({message})")
                    }
                    _ => self.start_failure(message.clone()),
                }),
                EndReason::Untrusted => Some("The debug project is no longer trusted".into()),
                _ => None,
            };
            return self.finish_session(reason, failure);
        }
        let reply = match event {
            SessionEvent::Breakpoints {
                session, source, ..
            } => Some((*session, source, 0)),
            SessionEvent::BreakpointsRevision {
                session,
                source,
                revision,
                ..
            } => Some((*session, source, *revision)),
            _ => None,
        };
        if let Some((session, source, revision)) = reply {
            if revision != self.source_revision(source) {
                return Vec::new();
            }
            let lines = self
                .sources
                .get(source)
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(index, breakpoint)| (breakpoint.line, index))
                .collect();
            self.confirmed_lines
                .entry(source.clone())
                .or_default()
                .insert(session, lines);
        }
        let previous_thread = self.active_thread();
        self.state.apply(event);
        match event {
            SessionEvent::Capabilities { session, .. }
                if self
                    .state
                    .session(*session)
                    .is_some_and(|state| !state.ended) =>
            {
                self.refresh_exception_filters();
            }
            SessionEvent::ChildEnded { session, .. } => {
                self.inline_values.child_ended(*session);
                self.refresh_exception_filters();
            }
            _ => {}
        }
        if reply.is_some()
            || matches!(
                event,
                SessionEvent::BreakpointChanged { .. } | SessionEvent::ChildEnded { .. }
            )
        {
            self.verification_revision = next_revision();
        }
        if let SessionEvent::Output {
            session,
            category,
            text,
            variables_reference,
            ..
        } = event
        {
            let scope = ConsoleScope::Session {
                launch: self.launch_id,
                session: *session,
            };
            let ticket = self
                .state
                .session(*session)
                .filter(|_| *variables_reference > 0 && self.console_scope_live(scope))
                .map(|session| self.ticket(session));
            let reference = ticket.map_or(0, |_| *variables_reference);
            return self
                .console
                .push_output(category.clone(), text, reference, scope)
                .zip(ticket)
                .map(|(entry, ticket)| DebugCommand::ConsoleVariables {
                    ticket,
                    entry,
                    reference,
                })
                .into_iter()
                .collect();
        }
        if self.phase == Phase::Ending {
            return Vec::new();
        }
        match event {
            SessionEvent::Stopped {
                session,
                all_threads_stopped,
                ..
            } => {
                if let Some(stopped) = self.state.session(*session).filter(|s| !s.ended) {
                    let ticket = self.ticket(stopped);
                    self.inline_values.stopped(*session);
                    if *all_threads_stopped {
                        self.all_stopped.insert(*session, BTreeSet::new());
                    } else {
                        self.all_stopped.remove(session);
                    }
                    self.selected = Some(*session);
                    self.selected_thread = None;
                    self.reset_frame();
                    self.phase = Phase::Stopped;
                    return vec![DebugCommand::Threads { ticket }];
                }
            }
            SessionEvent::Continued {
                session,
                thread_id,
                all_threads_continued,
            } => {
                self.inline_values
                    .continued(*session, *thread_id, *all_threads_continued);
                if *all_threads_continued {
                    self.all_stopped.remove(session);
                } else if let Some(resumed) = self.all_stopped.get_mut(session) {
                    resumed.insert(*thread_id);
                }
                if self.phase != Phase::Starting {
                    return self.sync_inspection(previous_thread);
                }
            }
            SessionEvent::Thread { started: false, .. } | SessionEvent::ChildEnded { .. }
                if self.phase != Phase::Starting =>
            {
                return self.sync_inspection(previous_thread);
            }
            _ => {}
        }
        Vec::new()
    }

    fn finish_session(&mut self, reason: &EndReason, failure: Option<String>) -> Vec<DebugCommand> {
        self.console.finish_session();
        self.inline_values.clear_session();
        self.state.apply(&SessionEvent::Ended {
            reason: reason.clone(),
        });
        self.verification_revision = next_revision();
        self.phase = Phase::Idle;
        if std::mem::take(&mut self.live_exception_filters_empty) {
            self.exception_revision = next_revision();
        }
        self.selected = None;
        self.reset_frame();
        self.failure = failure;
        if std::mem::take(&mut self.restart_pending)
            && let Some(mut request) = self.launch.take()
        {
            request.breakpoints = std::mem::take(&mut self.sources).into_iter().collect();
            return self.launch(request);
        }
        Vec::new()
    }

    pub fn reply(&mut self, reply: DebugReply) -> Vec<DebugCommand> {
        match reply {
            DebugReply::ConsoleVariables { entry, result } => {
                self.console.object_children(entry, result);
            }
            DebugReply::ConsoleEvaluate {
                ticket,
                entry,
                frame,
                result,
            } if ticket.launch == self.launch_id => {
                let scope = ConsoleScope::evaluation(ticket, frame);
                self.console.push_result(entry, scope, result);
            }
            DebugReply::Started if self.phase == Phase::Starting => self.sync_phase(),
            DebugReply::StartFailed(message) if self.live() => {
                let message = self.start_failure(message);
                return self
                    .finish_session(&EndReason::StartFailed(message.clone()), Some(message));
            }
            DebugReply::Threads { ticket, result } if self.current_stop(ticket) => {
                let previous = self.active_thread();
                if let Ok(threads) = result {
                    self.state.set_threads(ticket.session, threads);
                }
                if previous.is_some_and(|(session, _)| session == ticket.session)
                    && self.active_thread() != previous
                {
                    self.reset_frame();
                    self.selected_thread = None;
                }
                if let Some(thread) = self.thread_for(ticket.session) {
                    return vec![DebugCommand::StackTrace { ticket, thread }];
                }
            }
            DebugReply::Frames {
                ticket,
                thread,
                result: Ok(frames),
            } if self.current_stop(ticket) => {
                self.state
                    .set_frames(ticket.session, ticket.generation, thread, frames);
                let mut commands: Vec<_> = self
                    .start_inline_values(ticket, thread)
                    .into_iter()
                    .collect();
                if self.frame.is_none() && self.active_thread() == Some((ticket.session, thread)) {
                    commands.extend(self.inspect_top_frame());
                }
                return commands;
            }
            DebugReply::InlineScopes {
                ticket,
                frame,
                result,
            } if self.accepts_inline_values(ticket, Some(frame))
                && self.inline_values.waiting_for_scopes() =>
            {
                let commands: Vec<_> = result
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|scope| !scope.expensive && scope.variables_reference > 0)
                    .take(MAX_SCOPES)
                    .enumerate()
                    .map(|(scope, entry)| DebugCommand::InlineVariables {
                        ticket,
                        scope,
                        reference: entry.variables_reference,
                    })
                    .collect();
                self.inline_values.expect_scopes(commands.len());
                return commands;
            }
            DebugReply::InlineVariables {
                ticket,
                scope,
                result,
            } if self.accepts_inline_values(ticket, None) => {
                self.inline_values
                    .variables(scope, result.unwrap_or_default());
            }
            DebugReply::Scopes {
                ticket,
                frame,
                result,
            } if self.accepts_frame(ticket, frame) && self.scopes_pending => {
                self.scopes_pending = false;
                match result {
                    Ok(scopes) => {
                        self.variables.replace_roots_from(
                            self.watches.len(),
                            scopes
                                .into_iter()
                                .map(|scope| {
                                    let part = format!("scope:{}", scope.name);
                                    VariableRow {
                                        name: scope.name,
                                        value: String::new(),
                                        type_name: None,
                                        reference: scope.variables_reference,
                                    }
                                    .node(part)
                                })
                                .collect(),
                        );
                        return self.restore_expansions();
                    }
                    Err(message) => {
                        self.failure = Some(format!("Scopes: {message}"));
                        return self.restore_expansions();
                    }
                }
            }
            DebugReply::Variables {
                ticket,
                frame,
                key,
                result,
                watch_revision,
            } if self.accepts_frame(ticket, frame)
                && self.watch_revision(&key) == watch_revision =>
            {
                match result {
                    Ok(variables) => {
                        self.variables.set_children(
                            &key,
                            variables
                                .into_iter()
                                .map(|variable| {
                                    let part = variable.name.clone();
                                    VariableRow {
                                        name: variable.name,
                                        value: variable.value,
                                        type_name: variable.type_name,
                                        reference: variable.variables_reference,
                                    }
                                    .node(part)
                                })
                                .collect(),
                        );
                        return self.restore_expansions();
                    }
                    Err(message) => {
                        self.variables.load_failed(&key);
                        self.failure = Some(format!("Variables: {message}"));
                    }
                }
            }
            DebugReply::Evaluate {
                ticket,
                purpose: EvaluatePurpose::Watch(id, revision),
                frame,
                result,
            } if self.accepts_frame(ticket, frame) => {
                if let Some((index, watch)) = self
                    .watches
                    .iter_mut()
                    .enumerate()
                    .find(|(_, watch)| watch.id == id && watch.revision == revision)
                {
                    watch.result = Some(result.map(|result| VariableRow {
                        name: watch.expression.clone(),
                        value: result.result,
                        type_name: result.type_name,
                        reference: result.variables_reference,
                    }));
                    self.variables.remove_root(index, false);
                    self.variables.insert_root(index, watch.node(false));
                    return self.restore_expansions();
                }
            }
            DebugReply::BreakpointsFailed {
                path,
                revision,
                message,
            } if self.live() && revision == self.source_revision(&path) => {
                self.failure = Some(format!("{}: {message}", path.display()));
            }
            DebugReply::Control {
                ticket,
                thread,
                action,
                result,
            } if self.phase == Phase::Running || self.phase == Phase::Stopped => {
                if self
                    .state
                    .session(ticket.session)
                    .is_some_and(|s| !s.ended && self.ticket(s) == ticket)
                {
                    match result {
                        Err(message) => self.failure = Some(message),
                        Ok(()) if action != DebugAction::Pause => {
                            if matches!(
                                action,
                                DebugAction::StepOver
                                    | DebugAction::StepInto
                                    | DebugAction::StepOut
                            ) {
                                self.inline_values.prepare_step(ticket, thread);
                            } else {
                                self.inline_values.clear();
                            }
                            return self.event(&SessionEvent::Continued {
                                session: ticket.session,
                                thread_id: thread,
                                all_threads_continued: false,
                            });
                        }
                        Ok(()) => self.inline_values.clear(),
                    }
                }
            }
            DebugReply::ExceptionFiltersFailed(message) if self.live() => {
                self.failure = Some(format!("Exception breakpoints: {message}"));
            }
            _ => {}
        }
        Vec::new()
    }

    pub fn act(&mut self, action: DebugAction) -> Vec<DebugCommand> {
        if action == DebugAction::Stop || (action == DebugAction::Detach && self.attached()) {
            self.restart_pending = false;
        }
        if !self.can(action) {
            return Vec::new();
        }
        if matches!(
            action,
            DebugAction::Restart | DebugAction::Stop | DebugAction::Detach
        ) {
            self.restart_pending = action == DebugAction::Restart;
            self.phase = Phase::Ending;
            self.inline_values.clear();
            self.reset_frame();
            return vec![if self.attached() {
                DebugCommand::Detach
            } else {
                DebugCommand::Disconnect
            }];
        }
        if matches!(action, DebugAction::Resume | DebugAction::Pause) {
            self.inline_values.clear();
        }
        let (ticket, thread) = if action == DebugAction::Pause {
            self.running_thread()
        } else {
            self.selected_session().and_then(|session| {
                self.thread_for(session.id)
                    .map(|thread| (self.ticket(session), thread))
            })
        }
        .expect("enabled debug action has a thread");
        vec![match action {
            DebugAction::Resume => DebugCommand::Resume { ticket, thread },
            DebugAction::Pause => DebugCommand::Pause { ticket, thread },
            DebugAction::StepOver => DebugCommand::StepOver { ticket, thread },
            DebugAction::StepInto => DebugCommand::StepInto { ticket, thread },
            DebugAction::StepOut => DebugCommand::StepOut { ticket, thread },
            DebugAction::Restart | DebugAction::Stop | DebugAction::Detach => unreachable!(),
        }]
    }

    pub fn breakpoints_changed(&mut self, path: PathBuf, lines: Vec<u32>) -> Vec<DebugCommand> {
        self.update_source(
            path,
            lines.into_iter().map(SourceBreakpoint::line).collect(),
            None,
        );
        Vec::new()
    }

    fn update_source(
        &mut self,
        path: PathBuf,
        breakpoints: Vec<SourceBreakpoint>,
        rows: Option<BreakpointRows>,
    ) {
        let previous = self
            .sources
            .get(&path)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let tracked = self.source_rows.get(&path).zip(rows.as_ref());
        if self.live() && (previous != breakpoints || tracked.is_some_and(|(old, new)| old != new))
        {
            self.dirty_paths.insert(path.clone());
            *self.source_revisions.entry(path.clone()).or_default() += 1;
            if let Some(confirmed) = self.confirmed_lines.get_mut(&path) {
                if let Some((old, new)) = tracked {
                    // Keep each adapter's reply index attached to the breakpoint that requested it.
                    let by_id: BTreeMap<_, _> = old
                        .iter()
                        .zip(previous)
                        .map(|(&(_, id), breakpoint)| (id, breakpoint))
                        .collect();
                    for request in confirmed.values_mut() {
                        *request = new
                            .iter()
                            .zip(&breakpoints)
                            .filter_map(|(&(line, id), breakpoint)| {
                                let old = by_id.get(&id)?;
                                if old.condition != breakpoint.condition
                                    || old.hit_condition != breakpoint.hit_condition
                                    || old.log_message != breakpoint.log_message
                                {
                                    return None;
                                }
                                Some((line, *request.get(&old.line)?))
                            })
                            .collect();
                    }
                } else {
                    for request in confirmed.values_mut() {
                        request.retain(|line, _| {
                            previous
                                .iter()
                                .find(|bp| bp.line == *line)
                                .is_some_and(|bp| breakpoints.contains(bp))
                        });
                    }
                }
            }
            if breakpoints.is_empty() {
                self.sources.remove(&path);
            } else {
                self.sources.insert(path.clone(), breakpoints);
            }
        }
        if let Some(rows) = rows {
            self.source_rows.insert(path, rows);
        } else {
            self.source_rows.remove(&path);
        }
    }

    pub(crate) fn sync_breakpoint_sources(&mut self, sources: Vec<(PathBuf, BreakpointRequests)>) {
        // The editor supplies the sources in path order, including parked files.
        let removed: Vec<_> = self
            .sources
            .keys()
            .filter(|path| {
                sources
                    .binary_search_by(|(candidate, _)| candidate.cmp(path))
                    .is_err()
            })
            .cloned()
            .collect();
        for path in removed {
            self.update_source(path, Vec::new(), None);
        }
        for (path, rows) in sources {
            let ids = rows.iter().map(|(bp, id)| (bp.line, *id)).collect();
            let breakpoints = rows.into_iter().map(|(bp, _)| bp).collect();
            self.update_source(path, breakpoints, Some(ids));
        }
    }

    pub fn flush(&mut self) -> Vec<DebugCommand> {
        if !matches!(self.phase, Phase::Running | Phase::Stopped) {
            return Vec::new();
        }
        std::mem::take(&mut self.dirty_paths)
            .into_iter()
            .map(|path| {
                let breakpoints = self.sources.get(&path).cloned().unwrap_or_default();
                let revision = self.source_revision(&path);
                DebugCommand::SetBreakpoints {
                    path,
                    breakpoints,
                    revision,
                }
            })
            .collect()
    }

    pub fn live(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub(crate) fn python_interpreter(&self) -> Option<&std::path::Path> {
        match &self.launch.as_ref()?.target {
            LaunchKind::Python { interpreter, .. } => Some(interpreter),
            _ => None,
        }
    }

    pub(crate) fn attach_target(&self) -> Option<(&str, u16)> {
        match &self.launch.as_ref()?.target {
            LaunchKind::Attach { host, port } => Some((host, *port)),
            _ => None,
        }
    }

    pub fn attached(&self) -> bool {
        self.live() && (self.attach_target().is_some() || self.browser_attach_target().is_some())
    }

    fn browser_attach_target(&self) -> Option<(tempest_dap::BrowserKind, u16)> {
        match &self.launch.as_ref()?.target {
            LaunchKind::Browser(BrowserLaunch {
                browser,
                request: BrowserLaunchRequest::Attach { port, .. },
                ..
            }) => Some((*browser, *port)),
            _ => None,
        }
    }

    fn start_failure(&self, message: String) -> String {
        if let Some((browser, port)) = self.browser_attach_target()
            && (message.contains("ECONNREFUSED")
                || message.to_ascii_lowercase().contains("connection refused"))
        {
            let browser = match browser {
                tempest_dap::BrowserKind::Chrome => "Chrome",
                tempest_dap::BrowserKind::Edge => browser.label(),
            };
            return format!(
                "No browser is listening on 127.0.0.1:{port}. Start {browser} with --remote-debugging-port={port} and a separate --user-data-dir."
            );
        }
        message
    }

    pub fn can(&self, action: DebugAction) -> bool {
        match action {
            DebugAction::Restart => {
                self.live() && !matches!(self.phase, Phase::Ending | Phase::WaitingForDevServer)
            }
            DebugAction::Stop => self.live() && self.phase != Phase::Ending,
            DebugAction::Detach => self.attached() && self.can(DebugAction::Stop),
            DebugAction::Pause => self.phase == Phase::Running && self.running_thread().is_some(),
            _ => {
                self.phase == Phase::Stopped
                    && self
                        .selected
                        .and_then(|id| self.stopped_thread(id))
                        .is_some()
            }
        }
    }

    pub fn paused_location(&self) -> Option<(PathBuf, u32)> {
        let frame = self.frames().first()?;
        Some((
            PathBuf::from(frame.source.as_ref()?.path.as_ref()?),
            frame.line,
        ))
    }

    pub fn frames(&self) -> &[StackFrame] {
        self.active_thread()
            .and_then(|(session, thread)| self.state.session(session)?.frames.get(&thread))
            .map_or(&[], Vec::as_slice)
    }

    pub fn active_thread(&self) -> Option<(SessionId, i64)> {
        let session = self.selected.filter(|_| self.phase == Phase::Stopped)?;
        Some((session, self.thread_for(session)?))
    }

    pub fn stopped_threads(&self) -> Vec<(SessionId, Thread)> {
        let mut threads = Vec::new();
        for session in &self.state.sessions {
            let Some(thread) = self.stopped_thread(session.id) else {
                continue;
            };
            let resumed = self.all_stopped.get(&session.id);
            threads.extend(
                session
                    .threads
                    .iter()
                    .filter(|t| t.id == thread || resumed.is_some_and(|ids| !ids.contains(&t.id)))
                    .cloned()
                    .map(|thread| (session.id, thread)),
            );
            if !session.threads.iter().any(|t| t.id == thread) {
                threads.push((
                    session.id,
                    Thread {
                        id: thread,
                        name: String::new(),
                    },
                ));
            }
        }
        threads
    }

    pub fn select_thread(&mut self, session: SessionId, thread: i64) -> Vec<DebugCommand> {
        if self.phase != Phase::Stopped
            || self.active_thread() == Some((session, thread))
            || !self.thread_is_stopped(session, thread)
        {
            return Vec::new();
        }
        self.inline_values.select_session(session);
        self.selected = Some(session);
        self.selected_thread = Some(thread);
        self.reset_frame();
        let ticket = self.ticket(self.selected_session().unwrap());
        vec![DebugCommand::StackTrace { ticket, thread }]
    }

    pub fn selected_frame(&self) -> Option<FrameSelection> {
        self.frame
    }

    pub fn select_frame(&mut self, id: i64) -> Vec<DebugCommand> {
        if self.frame.is_some_and(|frame| frame.id == id)
            || !self.frames().iter().any(|frame| frame.id == id)
        {
            return Vec::new();
        }
        let ticket = self.ticket(self.selected_session().unwrap());
        self.reset_frame();
        self.frame_revision += 1;
        let frame = FrameSelection {
            id,
            revision: self.frame_revision,
        };
        self.frame = Some(frame);
        self.scopes_pending = true;
        let mut commands = vec![DebugCommand::Scopes { ticket, frame }];
        commands.extend(
            self.watches
                .iter()
                .filter_map(|watch| self.evaluate_watch(watch)),
        );
        commands
    }

    pub(crate) fn evaluation_frame(&self) -> Option<(Ticket, FrameSelection)> {
        let ticket = self.ticket(self.selected_session()?);
        let frame = self.frame?;
        self.accepts_frame(ticket, frame).then_some((ticket, frame))
    }

    pub fn accepts_frame(&self, ticket: Ticket, frame: FrameSelection) -> bool {
        self.accepts_stop(ticket) && self.frame == Some(frame)
    }

    pub fn toggle_variable(&mut self, key: &Key) -> Vec<DebugCommand> {
        if self.frame.is_none() || !self.variables.get(key).is_some_and(|row| row.reference > 0) {
            return Vec::new();
        }
        let fetch = self.variables.toggle(key);
        let mut commands: Vec<_> = fetch
            .and_then(|key| self.variable_request(key))
            .into_iter()
            .collect();
        commands.extend(self.restore_expansions());
        commands
    }

    fn reset_frame(&mut self) {
        self.frame = None;
        self.scopes_pending = false;
        let nodes = self
            .watches
            .iter_mut()
            .map(|watch| {
                watch.result = None;
                watch.node(self.variables.expanded().contains(&watch.key()))
            })
            .collect();
        self.variables.replace_roots_from(0, nodes);
        self.variables.select(None);
    }

    fn inspect_top_frame(&mut self) -> Vec<DebugCommand> {
        self.frames()
            .first()
            .map(|frame| frame.id)
            .map_or_else(Vec::new, |id| self.select_frame(id))
    }

    fn restore_expansions(&mut self) -> Vec<DebugCommand> {
        if !self.scopes_pending {
            self.variables.prune();
        }
        self.variables
            .load_expanded_where(|row| row.reference > 0)
            .into_iter()
            .filter_map(|key| self.variable_request(key))
            .collect()
    }

    fn variable_request(&self, key: Key) -> Option<DebugCommand> {
        let reference = self.variables.get(&key)?.reference;
        Some(DebugCommand::Variables {
            ticket: self.ticket(self.selected_session()?),
            frame: self.frame?,
            watch_revision: self.watch_revision(&key),
            key,
            reference,
        })
    }

    pub fn watches(&self) -> &[Watch] {
        &self.watches
    }

    pub fn watch(&self, id: u64) -> Option<&Watch> {
        self.watches.iter().find(|watch| watch.id == id)
    }

    pub fn add_watch(&mut self, expression: String) -> (u64, Vec<DebugCommand>) {
        let id = self.next_watch;
        self.next_watch += 1;
        let watch = Watch {
            id,
            expression,
            result: None,
            revision: 0,
        };
        let commands = self.evaluate_watch(&watch).into_iter().collect();
        self.variables
            .insert_root(self.watches.len(), watch.node(false));
        self.watches.push(watch);
        (id, commands)
    }

    pub fn edit_watch(&mut self, id: u64, expression: String) -> Vec<DebugCommand> {
        let Some((index, watch)) = self
            .watches
            .iter_mut()
            .enumerate()
            .find(|(_, watch)| watch.id == id)
        else {
            return Vec::new();
        };
        if watch.expression == expression {
            return Vec::new();
        }
        watch.expression = expression;
        watch.revision += 1;
        watch.result = None;
        self.variables.remove_root(index, true);
        self.variables.insert_root(index, watch.node(false));
        self.evaluate_watch(&self.watches[index])
            .into_iter()
            .collect()
    }

    pub fn remove_watch(&mut self, id: u64) {
        if let Some(index) = self.watches.iter().position(|watch| watch.id == id) {
            self.watches.remove(index);
            self.variables.remove_root(index, true);
        }
    }

    fn watch_revision(&self, key: &Key) -> Option<u64> {
        self.watch(watch_id(key)?).map(|watch| watch.revision)
    }

    fn evaluate_watch(&self, watch: &Watch) -> Option<DebugCommand> {
        let ticket = self.ticket(self.selected_session()?);
        let frame = self.frame?;
        self.accepts_frame(ticket, frame)
            .then(|| DebugCommand::Evaluate {
                ticket,
                frame,
                purpose: EvaluatePurpose::Watch(watch.id, watch.revision),
                expression: watch.expression.clone(),
                context: EvaluateContext::Watch,
            })
    }

    pub fn verified(&self, path: &Path, enabled_index: usize) -> Option<bool> {
        self.breakpoint(path, enabled_index).map(|row| row.verified)
    }

    pub fn resolved_line(&self, path: &Path, enabled_index: usize) -> Option<u32> {
        self.breakpoint(path, enabled_index)?.line
    }

    pub fn message(&self, path: &Path, enabled_index: usize) -> Option<&str> {
        self.breakpoint(path, enabled_index)?.message.as_deref()
    }

    pub(crate) fn console(&self) -> &Console {
        &self.console
    }

    fn console_target(&self) -> Result<(Ticket, Option<FrameSelection>), &'static str> {
        match self.phase {
            Phase::Idle | Phase::Ending => Err("No debug session"),
            Phase::Starting => Err("Starting…"),
            Phase::WaitingForDevServer => Err("Waiting for the dev server"),
            Phase::Stopped => self
                .evaluation_frame()
                .map(|(ticket, frame)| (ticket, Some(frame)))
                .ok_or("Loading the stack…"),
            Phase::Running => self
                .selected_session()
                .into_iter()
                .chain(self.state.sessions.iter().rev().filter(|s| !s.ended))
                .find(|session| !session.threads.is_empty())
                .map(|session| (self.ticket(session), None))
                .ok_or("Waiting for the program to start"),
        }
    }

    pub(crate) fn console_input_state(&self) -> ConsoleInputState<'_> {
        match self.console_target() {
            Ok((_, Some(_))) => ConsoleInputState::Paused,
            Ok((_, None)) => ConsoleInputState::Running,
            Err(reason) if self.phase == Phase::Stopped => ConsoleInputState::LoadingStack(reason),
            Err(_) if self.phase == Phase::Running => match self.attach_target() {
                Some((host, port)) => ConsoleInputState::Connecting { host, port },
                None => ConsoleInputState::Disabled("Waiting for the program to start"),
            },
            Err(reason) => ConsoleInputState::Disabled(reason),
        }
    }

    pub(crate) fn console_completion_target(&self) -> Option<CompletionTarget> {
        let target = self.console_target().ok()?;
        self.state
            .session(target.0.session)?
            .capabilities
            .completions
            .then_some(target)
    }

    pub(crate) fn console_completions(
        &self,
        request: u64,
        input: &LineInput,
    ) -> Option<(DebugCommand, Completion)> {
        let (ticket, frame) = self.console_completion_target()?;
        if input.composition().is_some() || !input.selections.selections[0].is_empty() {
            return None;
        }
        let completion = Completion::new(request, (ticket, frame), input);
        let command = DebugCommand::Completions {
            ticket,
            frame,
            request,
            text: completion.text.clone(),
            caret: completion.caret,
        };
        Some((command, completion))
    }

    pub(crate) fn console_submit(&mut self, text: &str) -> Vec<DebugCommand> {
        let Ok((ticket, frame)) = self.console_target() else {
            return Vec::new();
        };
        let entry = self
            .console
            .push_input(text, ConsoleScope::evaluation(ticket, frame));
        vec![DebugCommand::ConsoleEvaluate {
            ticket,
            entry,
            frame,
            expression: text.to_owned(),
        }]
    }

    pub(crate) fn console_row(&self, index: usize) -> Option<RowView<'_>> {
        self.console
            .row_with_scope(index, |scope| self.console_scope_live(scope))
    }

    pub(crate) fn console_toggle(&mut self, seq: u64, key: &Key) -> Vec<DebugCommand> {
        let Some(scope) = self.console.scope(seq) else {
            return Vec::new();
        };
        let live = self.console_scope_live(scope);
        let Some(reference) = self.console.toggle_node(seq, key, live) else {
            return Vec::new();
        };
        let (ticket, frame) = match scope {
            ConsoleScope::Stop { ticket, frame } => (ticket, frame),
            ConsoleScope::Session { session, .. } => (
                self.ticket(self.state.session(session).expect("live console session")),
                FrameSelection::NONE,
            ),
        };
        vec![DebugCommand::EvaluateChildren {
            ticket,
            frame,
            purpose: EvaluatePurpose::Console(seq),
            key: key.clone(),
            reference,
        }]
    }

    pub(crate) fn console_children(
        &mut self,
        seq: u64,
        key: &Key,
        result: Result<Vec<Variable>, String>,
    ) {
        self.console.children(seq, key, result);
    }

    fn console_scope_live(&self, scope: ConsoleScope) -> bool {
        match scope {
            ConsoleScope::Stop { ticket, frame } => self.accepts_frame(ticket, frame),
            ConsoleScope::Session { launch, session } => {
                launch == self.launch_id
                    && matches!(
                        self.phase,
                        Phase::Starting | Phase::Running | Phase::Stopped
                    )
                    && self
                        .state
                        .session(session)
                        .is_some_and(|state| !state.ended)
            }
        }
    }

    pub fn selected_session(&self) -> Option<&SessionState> {
        self.state.session(self.selected?).filter(|s| !s.ended)
    }

    pub fn ticket(&self, session: &SessionState) -> Ticket {
        Ticket {
            launch: self.launch_id,
            session: session.id,
            generation: session.stop_generation,
        }
    }

    pub fn accepts_stop(&self, ticket: Ticket) -> bool {
        self.selected == Some(ticket.session) && self.current_stop(ticket)
    }

    fn current_stop(&self, ticket: Ticket) -> bool {
        self.phase == Phase::Stopped
            && self
                .state
                .session(ticket.session)
                .is_some_and(|s| self.ticket(s) == ticket && s.stopped.is_some())
    }

    fn start_inline_values(&mut self, ticket: Ticket, thread: i64) -> Option<DebugCommand> {
        if self.selected != Some(ticket.session)
            || self.stopped_thread(ticket.session) != Some(thread)
        {
            return None;
        }
        let top = self
            .state
            .session(ticket.session)?
            .frames
            .get(&thread)?
            .first()?;
        let path = PathBuf::from(top.source.as_ref()?.path.as_ref()?);
        if !path.is_absolute() || top.line == 0 {
            return None;
        }
        let frame = top.id;
        self.inline_values
            .begin(TopFrame {
                ticket,
                thread,
                id: frame,
                path,
                line: top.line,
                column: top.column,
            })
            .then_some(DebugCommand::InlineScopes { ticket, frame })
    }

    fn accepts_inline_values(&self, ticket: Ticket, frame: Option<i64>) -> bool {
        self.current_stop(ticket)
            && self.inline_values.frame().is_some_and(|top| {
                top.ticket == ticket
                    && frame.is_none_or(|id| id == top.id)
                    && self
                        .state
                        .session(ticket.session)
                        .and_then(|session| session.frames.get(&top.thread)?.first())
                        .is_some_and(|frame| frame.id == top.id)
            })
    }

    fn stopped_thread(&self, id: SessionId) -> Option<i64> {
        let session = self.state.session(id)?;
        let stopped = session.stopped.as_ref()?;
        stopped
            .thread_id
            .or_else(|| session.threads.first().map(|t| t.id))
    }

    fn thread_is_stopped(&self, session: SessionId, thread: i64) -> bool {
        self.stopped_thread(session).is_some_and(|first| {
            first == thread || {
                self.all_stopped
                    .get(&session)
                    .is_some_and(|resumed| !resumed.contains(&thread))
                    && self
                        .state
                        .session(session)
                        .is_some_and(|s| s.threads.iter().any(|t| t.id == thread))
            }
        })
    }

    fn thread_for(&self, session: SessionId) -> Option<i64> {
        self.selected_thread
            .filter(|thread| {
                self.selected == Some(session) && self.thread_is_stopped(session, *thread)
            })
            .or_else(|| self.stopped_thread(session))
    }

    fn sync_inspection(&mut self, previous: Option<(SessionId, i64)>) -> Vec<DebugCommand> {
        let selected = self.selected;
        self.sync_phase();
        if selected != self.selected {
            self.selected_thread = None;
        }
        let current = self.active_thread();
        if current == previous {
            return Vec::new();
        }
        self.reset_frame();
        let Some((session, thread)) = current else {
            return Vec::new();
        };
        self.inline_values.select_session(session);
        self.selected_thread = Some(thread);
        if self.frames().is_empty() {
            let ticket = self.ticket(self.selected_session().unwrap());
            debug_assert_eq!(ticket.session, session);
            vec![DebugCommand::StackTrace { ticket, thread }]
        } else {
            self.inspect_top_frame()
        }
    }

    fn running_thread(&self) -> Option<(Ticket, i64)> {
        self.selected_session()
            .into_iter()
            .chain(self.state.sessions.iter().filter(|s| !s.ended))
            .find_map(|session| {
                session
                    .threads
                    .first()
                    .map(|thread| (self.ticket(session), thread.id))
            })
    }

    fn sync_phase(&mut self) {
        let stopped = self
            .selected_session()
            .filter(|s| s.stopped.is_some())
            .or_else(|| {
                self.state
                    .sessions
                    .iter()
                    .find(|s| !s.ended && s.stopped.is_some())
            });
        if let Some(session) = stopped {
            self.selected = Some(session.id);
            self.phase = Phase::Stopped;
        } else {
            if self.selected_session().is_none() {
                self.selected = Some(SessionId::ROOT);
            }
            self.phase = Phase::Running;
        }
    }

    fn source_revision(&self, path: &Path) -> u64 {
        self.source_revisions.get(path).copied().unwrap_or_default()
    }

    pub(crate) fn breakpoint(&self, path: &Path, index: usize) -> Option<&Breakpoint> {
        if !self.live() {
            return None;
        }
        let line = self.sources.get(path)?.get(index)?.line;
        let confirmed = self.confirmed_lines.get(path)?;
        self.state
            .sessions
            .iter()
            .filter(|session| !session.ended)
            .filter_map(|session| {
                let position = confirmed.get(&session.id)?.get(&line)?;
                session.breakpoints.get(path)?.get(*position)
            })
            .min_by_key(|row| !row.verified)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_dap::{OutputCategory, protocol::Source};

    const ROOT: SessionId = SessionId::ROOT;
    const CHILD: SessionId = SessionId(1);

    fn request() -> LaunchRequest {
        LaunchRequest {
            name: "Node".into(),
            root: "/project".into(),
            target: LaunchKind::Program("/project/app.js".into()),
            args: vec!["arg".into()],
            cwd: "/project".into(),
            exception_filters: Vec::new(),
            breakpoints: vec![
                (
                    "/project/app.js".into(),
                    vec![SourceBreakpoint::line(2), SourceBreakpoint::line(4)],
                ),
                ("/project/lib.js".into(), vec![SourceBreakpoint::line(6)]),
            ],
        }
    }

    fn running() -> DebugController {
        let mut controller = DebugController::default();
        controller.launch(request());
        controller.reply(DebugReply::Started);
        controller
    }

    fn attach_request() -> LaunchRequest {
        LaunchRequest {
            target: LaunchKind::Attach {
                host: "127.0.0.1".into(),
                port: 9330,
            },
            ..request()
        }
    }

    #[test]
    fn an_attach_request_is_attached_from_starting() {
        let mut controller = DebugController::default();
        assert!(!controller.attached());
        controller.launch(attach_request());
        assert_eq!(controller.phase, Phase::Starting);
        assert!(controller.attached());
        controller.reply(DebugReply::Started);
        assert!(controller.attached());
        controller.event(&SessionEvent::Ended {
            reason: EndReason::Disconnected,
        });
        assert!(!controller.attached());
        controller.launch(request());
        assert!(!controller.attached());
    }

    #[test]
    fn detach_during_attach_startup_cancels_without_a_thread() {
        let mut controller = DebugController::default();
        controller.launch(request());
        assert!(!controller.can(DebugAction::Detach));
        assert!(controller.act(DebugAction::Detach).is_empty());
        assert_eq!(controller.phase, Phase::Starting);

        let mut controller = DebugController::default();
        controller.launch(attach_request());
        assert!(controller.selected_session().unwrap().threads.is_empty());
        assert!(controller.can(DebugAction::Detach));
        assert_eq!(controller.act(DebugAction::Detach), [DebugCommand::Detach]);
        assert_eq!(controller.phase, Phase::Ending);
        assert!(!controller.can(DebugAction::Detach));
    }

    #[test]
    fn a_failed_attach_names_the_host_and_port() {
        let mut controller = DebugController::default();
        controller.launch(attach_request());
        controller.reply(DebugReply::Started);
        controller.event(&SessionEvent::Ended {
            reason: EndReason::StartFailed("connection refused".into()),
        });
        assert_eq!(
            controller.failure.as_deref(),
            Some("No Node.js inspector at 127.0.0.1:9330 (connection refused)")
        );
    }

    #[test]
    fn a_refused_edge_attach_names_microsoft_edge_and_the_port() {
        let mut controller = DebugController::default();
        controller.launch(LaunchRequest {
            target: LaunchKind::Browser(BrowserLaunch {
                browser: tempest_dap::BrowserKind::Edge,
                request: BrowserLaunchRequest::Attach {
                    port: 9333,
                    url: None,
                },
                web_root: "/project".into(),
            }),
            ..request()
        });
        controller.reply(DebugReply::StartFailed("connect ECONNREFUSED".into()));
        assert_eq!(
            controller.failure.as_deref(),
            Some(
                "No browser is listening on 127.0.0.1:9333. Start Microsoft Edge with --remote-debugging-port=9333 and a separate --user-data-dir."
            )
        );
    }

    #[test]
    fn a_missing_adapter_is_not_reported_as_a_missing_inspector() {
        let mut controller = DebugController::default();
        controller.launch(attach_request());
        controller.reply(DebugReply::StartFailed("adapter not found".into()));
        assert_eq!(controller.phase, Phase::Idle);
        assert_eq!(controller.failure.as_deref(), Some("adapter not found"));
    }

    #[test]
    fn stop_and_restart_on_an_attach_session_emit_detach() {
        for action in [DebugAction::Stop, DebugAction::Restart] {
            let mut controller = DebugController::default();
            controller.launch(attach_request());
            controller.reply(DebugReply::Started);
            assert_eq!(controller.act(action), [DebugCommand::Detach]);
            assert_eq!(controller.phase, Phase::Ending);
            let commands = controller.event(&SessionEvent::Ended {
                reason: EndReason::Disconnected,
            });
            if action == DebugAction::Restart {
                let [DebugCommand::Launch(request)] = commands.as_slice() else {
                    panic!("expected re-attach, got {commands:?}");
                };
                assert_eq!(request.target, attach_request().target);
                assert!(controller.attached());
            } else {
                assert!(commands.is_empty());
                assert!(!controller.attached());
            }
        }
    }

    #[test]
    fn stop_on_a_launch_session_still_emits_disconnect() {
        assert_eq!(running().act(DebugAction::Stop), [DebugCommand::Disconnect]);
    }

    fn stop(controller: &mut DebugController, session: SessionId) -> Ticket {
        let commands = controller.event(&SessionEvent::Stopped {
            session,
            thread_id: Some(7),
            reason: "breakpoint".into(),
            description: None,
            hit_breakpoint_ids: vec![1],
            all_threads_stopped: true,
        });
        let [DebugCommand::Threads { ticket }] = commands.as_slice() else {
            panic!("expected one threads request, got {commands:?}");
        };
        assert_eq!(ticket.session, session);
        *ticket
    }

    fn end() -> SessionEvent {
        SessionEvent::Ended {
            reason: EndReason::Disconnected,
        }
    }

    fn frames(ticket: Ticket) -> DebugReply {
        DebugReply::Frames {
            ticket,
            thread: 7,
            result: Ok(vec![StackFrame {
                id: 13,
                name: "main".into(),
                line: 4,
                column: 1,
                source: Some(Source {
                    name: None,
                    path: Some("/project/app.js".into()),
                }),
            }]),
        }
    }

    fn breakpoint(line: u32, verified: bool) -> Breakpoint {
        Breakpoint {
            id: Some(i64::from(line)),
            verified,
            line: Some(line),
            message: None,
            source: None,
        }
    }

    #[test]
    fn launch_carries_every_enabled_breakpoint_path() {
        let mut controller = DebugController::default();
        assert_eq!(
            controller.launch(request()),
            vec![DebugCommand::Launch(request())]
        );
        assert_eq!(controller.phase, Phase::Starting);
    }

    #[test]
    fn a_stop_requests_threads_then_the_stopped_threads_frames() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        let threads = vec![
            Thread {
                id: 2,
                name: "A different thread".into(),
            },
            Thread {
                id: 7,
                name: "main".into(),
            },
        ];
        assert_eq!(
            controller.reply(DebugReply::Threads {
                ticket,
                result: Ok(threads.clone())
            }),
            vec![DebugCommand::StackTrace { ticket, thread: 7 }]
        );
        assert_eq!(controller.selected_session().unwrap().threads, threads);
        controller.reply(frames(ticket));
        assert_eq!(
            controller.paused_location(),
            Some(("/project/app.js".into(), 4))
        );
    }

    #[test]
    fn a_reply_from_an_old_stop_is_dropped() {
        let mut controller = running();
        let old = stop(&mut controller, ROOT);
        let new = stop(&mut controller, ROOT);
        assert_ne!(old.generation, new.generation);
        assert!(
            controller
                .reply(DebugReply::Threads {
                    ticket: old,
                    result: Ok(vec![])
                })
                .is_empty()
        );
        controller.reply(frames(old));
        assert_eq!(controller.paused_location(), None);
        controller.reply(frames(new));
        assert!(controller.paused_location().is_some());
    }

    #[test]
    fn a_reply_from_the_previous_launch_is_dropped_after_restart() {
        let mut controller = running();
        let old = stop(&mut controller, ROOT);
        controller.act(DebugAction::Restart);
        controller.event(&end());
        assert_eq!(controller.state.ended, None);
        controller.reply(DebugReply::Started);
        let new = stop(&mut controller, ROOT);
        assert_eq!((old.session, old.generation), (new.session, new.generation));
        assert_ne!(old.launch, new.launch);
        assert!(
            controller
                .reply(DebugReply::Threads {
                    ticket: old,
                    result: Ok(vec![])
                })
                .is_empty()
        );
        controller.reply(frames(old));
        assert_eq!(controller.paused_location(), None);
        controller.reply(frames(new));
        assert!(controller.paused_location().is_some());
    }

    #[test]
    fn resume_clears_the_paused_location() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(frames(ticket));
        assert!(controller.paused_location().is_some());
        assert_eq!(
            controller.act(DebugAction::Resume),
            vec![DebugCommand::Resume { ticket, thread: 7 }]
        );
        controller.reply(DebugReply::Control {
            ticket,
            thread: 7,
            action: DebugAction::Resume,
            result: Ok(()),
        });
        assert_eq!(controller.phase, Phase::Running);
        assert_eq!(controller.paused_location(), None);
    }

    #[test]
    fn step_commands_target_the_stopped_session_and_thread() {
        let mut controller = running();
        controller.event(&SessionEvent::ChildStarted {
            session: CHILD,
            parent: ROOT,
            name: "child".into(),
        });
        let ticket = stop(&mut controller, CHILD);
        for (action, command) in [
            (
                DebugAction::StepOver,
                DebugCommand::StepOver { ticket, thread: 7 },
            ),
            (
                DebugAction::StepInto,
                DebugCommand::StepInto { ticket, thread: 7 },
            ),
            (
                DebugAction::StepOut,
                DebugCommand::StepOut { ticket, thread: 7 },
            ),
        ] {
            assert_eq!(controller.act(action), vec![command]);
        }
    }

    #[test]
    fn pause_targets_a_running_thread() {
        let mut controller = running();
        controller.event(&SessionEvent::Thread {
            session: ROOT,
            thread_id: 3,
            started: true,
        });
        let ticket = controller.ticket(controller.selected_session().unwrap());
        assert_eq!(
            controller.act(DebugAction::Pause),
            vec![DebugCommand::Pause { ticket, thread: 3 }]
        );
    }

    #[test]
    fn stop_disconnects_and_the_end_returns_to_idle() {
        let mut controller = running();
        assert_eq!(
            controller.act(DebugAction::Stop),
            vec![DebugCommand::Disconnect]
        );
        assert_eq!(controller.phase, Phase::Ending);
        assert!(controller.event(&end()).is_empty());
        assert_eq!(controller.phase, Phase::Idle);
        assert_eq!(controller.state.ended, Some(EndReason::Disconnected));
    }

    #[test]
    fn restart_waits_for_the_end_then_relaunches_with_current_breakpoints() {
        let mut controller = running();
        controller.breakpoints_changed("/project/app.js".into(), vec![]);
        assert_eq!(
            controller.act(DebugAction::Restart),
            vec![DebugCommand::Disconnect]
        );
        assert_eq!(controller.phase, Phase::Ending);
        controller.breakpoints_changed("/project/lib.js".into(), vec![9]);
        let mut expected = request();
        expected.breakpoints = vec![("/project/lib.js".into(), vec![SourceBreakpoint::line(9)])];
        assert_eq!(
            controller.event(&end()),
            vec![DebugCommand::Launch(expected)]
        );
        assert_eq!(controller.phase, Phase::Starting);
    }

    #[test]
    fn breakpoint_replies_map_to_enabled_rows_in_request_order() {
        let mut controller = running();
        let source = PathBuf::from("/project/app.js");
        controller.event(&SessionEvent::Breakpoints {
            session: ROOT,
            source: source.clone(),
            breakpoints: vec![breakpoint(4, false), breakpoint(3, true)],
        });
        assert_eq!(controller.verified(&source, 0), Some(false));
        assert_eq!(controller.resolved_line(&source, 0), Some(4));
        assert_eq!(controller.verified(&source, 1), Some(true));
        assert_eq!(controller.resolved_line(&source, 1), Some(3));
        assert_eq!(controller.verified(&source, 2), None);
    }

    #[test]
    fn a_late_breakpoint_list_cannot_verify_a_different_line() {
        let mut controller = running();
        let source = PathBuf::from("/project/app.js");
        controller.breakpoints_changed(source.clone(), vec![4]);
        controller.flush();
        controller.event(&SessionEvent::Breakpoints {
            session: ROOT,
            source: source.clone(),
            breakpoints: vec![breakpoint(2, true), breakpoint(4, false)],
        });
        assert_eq!(controller.verified(&source, 0), None);
        controller.breakpoints_changed(source.clone(), vec![8]);
        controller.flush();
        controller.event(&SessionEvent::BreakpointsRevision {
            session: ROOT,
            source: source.clone(),
            revision: 1,
            breakpoints: vec![breakpoint(4, true)],
        });
        assert_eq!(controller.verified(&source, 0), None);
        controller.event(&SessionEvent::BreakpointsRevision {
            session: ROOT,
            source: source.clone(),
            revision: 2,
            breakpoints: vec![breakpoint(8, true)],
        });
        assert_eq!(controller.resolved_line(&source, 0), Some(8));
    }

    #[test]
    fn a_breakpoint_list_edit_keeps_the_look_of_unchanged_lines() {
        let mut controller = running();
        let source = PathBuf::from("/project/app.js");
        controller.event(&SessionEvent::Breakpoints {
            session: ROOT,
            source: source.clone(),
            breakpoints: vec![breakpoint(2, false), breakpoint(5, true)],
        });
        controller.breakpoints_changed(source.clone(), vec![4, 8]);
        assert_eq!(controller.verified(&source, 0), Some(true));
        assert_eq!(controller.resolved_line(&source, 0), Some(5));
        assert_eq!(controller.verified(&source, 1), None);
    }

    #[test]
    fn a_breakpoint_verified_only_in_a_child_session_shows_a_disc() {
        let mut controller = running();
        let source = PathBuf::from("/project/app.js");
        controller.event(&SessionEvent::ChildStarted {
            session: CHILD,
            parent: ROOT,
            name: "child".into(),
        });
        for (session, row) in [(ROOT, breakpoint(2, false)), (CHILD, breakpoint(3, true))] {
            controller.event(&SessionEvent::Breakpoints {
                session,
                source: source.clone(),
                breakpoints: vec![row],
            });
        }
        assert_eq!(controller.verified(&source, 0), Some(true));
        assert_eq!(controller.resolved_line(&source, 0), Some(3));
        controller.event(&SessionEvent::ChildEnded { session: CHILD });
        assert_eq!(controller.verified(&source, 0), Some(false));
    }

    #[test]
    fn a_breakpoint_edit_while_live_is_sent_once_per_flush_and_path() {
        let mut controller = running();
        let path = PathBuf::from("/project/app.js");
        assert!(
            controller
                .breakpoints_changed(path.clone(), vec![3])
                .is_empty()
        );
        controller.breakpoints_changed(path.clone(), vec![]);
        controller.breakpoints_changed("/project/lib.js".into(), vec![8]);
        assert_eq!(
            controller.flush(),
            vec![
                DebugCommand::SetBreakpoints {
                    path,
                    breakpoints: vec![],
                    revision: 2,
                },
                DebugCommand::SetBreakpoints {
                    path: "/project/lib.js".into(),
                    breakpoints: vec![SourceBreakpoint::line(8)],
                    revision: 1,
                },
            ]
        );
        assert!(controller.flush().is_empty());
    }

    #[test]
    fn a_child_session_stop_selects_the_child() {
        let mut controller = running();
        let root = stop(&mut controller, ROOT);
        controller.event(&SessionEvent::ChildStarted {
            session: CHILD,
            parent: ROOT,
            name: "child".into(),
        });
        stop(&mut controller, CHILD);
        assert_eq!(controller.selected, Some(CHILD));
        controller.reply(frames(root));
        controller.event(&SessionEvent::ChildEnded { session: CHILD });
        assert_eq!(controller.phase, Phase::Stopped);
        assert_eq!(controller.selected, Some(ROOT));
        assert!(controller.paused_location().is_some());
    }

    #[test]
    fn output_events_reach_the_console_in_order() {
        let mut controller = running();
        controller.event(&SessionEvent::ChildStarted {
            session: CHILD,
            parent: ROOT,
            name: "child".into(),
        });
        for (session, text) in [(ROOT, "first\n"), (CHILD, "second\n"), (ROOT, "third\n")] {
            controller.event(&SessionEvent::Output {
                session,
                category: OutputCategory::Stdout,
                text: text.into(),
                source: None,
                line: None,
                variables_reference: 0,
            });
        }
        assert_eq!(
            (0..controller.console().len())
                .map(|index| match controller.console_row(index).unwrap() {
                    RowView::Text { text, .. } => text,
                    row => panic!("expected output row, got {row:?}"),
                })
                .collect::<Vec<_>>(),
            vec!["first", "second", "third"]
        );
    }

    #[test]
    fn the_none_frame_is_never_accepted() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(frames(ticket));
        let (selected, frame) = controller.evaluation_frame().unwrap();
        assert_eq!(selected, ticket);
        assert!(controller.accepts_frame(ticket, frame));
        assert!(!controller.accepts_frame(ticket, FrameSelection::NONE));
    }

    fn console_output(session: SessionId, text: &str, reference: i64) -> SessionEvent {
        SessionEvent::Output {
            session,
            category: OutputCategory::Console,
            text: text.into(),
            source: None,
            line: None,
            variables_reference: reference,
        }
    }

    fn console_object(name: &str, value: &str, reference: i64) -> Variable {
        Variable {
            name: name.into(),
            value: value.into(),
            type_name: None,
            variables_reference: reference,
        }
    }

    #[test]
    fn an_output_object_requests_its_container_once() {
        let mut controller = running();
        controller.event(&SessionEvent::ChildStarted {
            session: CHILD,
            parent: ROOT,
            name: "child".into(),
        });
        let request = controller.event(&console_output(CHILD, "", 21));
        assert_eq!(
            request,
            [DebugCommand::ConsoleVariables {
                ticket: controller.ticket(controller.state.session(CHILD).unwrap()),
                entry: 0,
                reference: 21,
            }]
        );
        assert!(matches!(controller.console_row(0), Some(RowView::Pending)));
        assert!(
            controller
                .event(&console_output(CHILD, "text", 0))
                .is_empty()
        );
    }

    #[test]
    fn an_output_object_reply_fills_the_entry_after_a_resume() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        let commands = controller.event(&console_output(ROOT, "", 21));
        let [DebugCommand::ConsoleVariables { entry, .. }] = commands.as_slice() else {
            panic!("expected one object request, got {commands:?}");
        };
        controller.event(&SessionEvent::Continued {
            session: ticket.session,
            thread_id: 7,
            all_threads_continued: true,
        });
        controller.event(&console_output(ROOT, "after", 0));
        controller.reply(DebugReply::ConsoleVariables {
            entry: *entry,
            result: Ok(vec![console_object("arg0", "Object", 22)]),
        });
        assert_eq!(controller.phase, Phase::Running);
        assert!(matches!(
            controller.console_row(0),
            Some(RowView::Value {
                value: "Object",
                expandable: true,
                ..
            })
        ));
        assert!(matches!(
            controller.console_row(1),
            Some(RowView::Text { text, .. }) if text == "after"
        ));
    }

    #[test]
    fn console_children_use_evaluate_children_with_the_console_purpose() {
        let mut controller = running();
        controller.event(&console_output(ROOT, "", 21));
        controller.reply(DebugReply::ConsoleVariables {
            entry: 0,
            result: Ok(vec![console_object("arg0", "Object", 22)]),
        });
        let Some(RowView::Value { seq, key, .. }) = controller.console_row(0) else {
            panic!("expected object row");
        };
        let key = key.clone();
        assert_eq!(
            controller.console_toggle(seq, &key),
            [DebugCommand::EvaluateChildren {
                ticket: controller.ticket(controller.state.session(ROOT).unwrap()),
                frame: FrameSelection::NONE,
                purpose: EvaluatePurpose::Console(seq),
                key: key.clone(),
                reference: 22,
            }]
        );
        assert!(controller.console_toggle(seq, &key).is_empty());
        assert!(controller.console_toggle(seq, &key).is_empty());
        controller.console_children(seq, &key, Ok(vec![console_object("x", "42", 0)]));
        assert!(matches!(
            controller.console_row(1),
            Some(RowView::Value {
                name: Some("x"),
                value: "42",
                ..
            })
        ));
    }

    #[test]
    fn an_expired_console_value_requests_nothing() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(frames(ticket));
        let frame = controller.selected_frame().unwrap();
        let seq = controller
            .console
            .push_input("obj", ConsoleScope::Stop { ticket, frame });
        controller.console.push_result(
            seq,
            ConsoleScope::Stop { ticket, frame },
            Ok(EvaluateResult {
                result: "Object".into(),
                type_name: None,
                variables_reference: 22,
            }),
        );
        let Some(RowView::Value {
            seq,
            key,
            expandable: true,
            ..
        }) = controller.console_row(1)
        else {
            panic!("expected expandable value while stopped");
        };
        let key = key.clone();
        controller.event(&SessionEvent::Continued {
            session: ticket.session,
            thread_id: 7,
            all_threads_continued: true,
        });
        assert!(controller.console_toggle(seq, &key).is_empty());
        assert!(matches!(
            controller.console_row(1),
            Some(RowView::Value {
                value: "Object",
                expandable: false,
                ..
            })
        ));
    }

    #[test]
    fn a_new_launch_clears_the_console() {
        let mut controller = running();
        controller.event(&console_output(ROOT, "", 21));
        controller.event(&end());
        assert_eq!(controller.console().len(), 1);
        controller.launch(request());
        controller.event(&console_output(ROOT, "new", 0));
        controller.reply(DebugReply::ConsoleVariables {
            entry: 0,
            result: Ok(vec![console_object("old", "stale", 0)]),
        });
        assert_eq!(controller.console().len(), 1);
        assert!(matches!(
            controller.console_row(0),
            Some(RowView::Text { text, .. }) if text == "new"
        ));
    }

    #[test]
    fn console_input_while_paused_evaluates_in_the_selected_frame_with_the_repl_context() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        let mut reply = frames(ticket);
        if let DebugReply::Frames {
            result: Ok(frames), ..
        } = &mut reply
        {
            frames.push(StackFrame {
                id: 17,
                name: "caller".into(),
                ..frames[0].clone()
            });
        }
        controller.reply(reply);
        controller.select_frame(17);
        let frame = controller.selected_frame().unwrap();
        assert_eq!(frame.id, 17);
        assert_eq!(controller.console_input_state(), ConsoleInputState::Paused);
        assert!(matches!(
            controller.console_submit("x + 1").as_slice(),
            [DebugCommand::ConsoleEvaluate {
                ticket: target,
                frame: Some(selected),
                expression,
                ..
            }] if *target == ticket && *selected == frame && expression == "x + 1"
        ));
    }

    fn start_console_thread(controller: &mut DebugController, session: SessionId) {
        controller.event(&SessionEvent::Thread {
            session,
            thread_id: 7,
            started: true,
        });
    }

    fn running_console() -> DebugController {
        let mut controller = running();
        start_console_thread(&mut controller, ROOT);
        controller
    }

    fn advertise_completions(controller: &mut DebugController, completions: bool) {
        controller.event(&SessionEvent::Capabilities {
            session: ROOT,
            capabilities: tempest_dap::protocol::Capabilities {
                completions,
                ..Default::default()
            },
        });
    }

    #[test]
    fn a_completion_request_needs_the_adapter_capability() {
        let mut controller = running_console();
        let input = super::super::line_input::LineInput::multiline("process.");
        assert!(controller.console_completions(1, &input).is_none());
        advertise_completions(&mut controller, true);
        assert!(controller.console_completions(2, &input).is_some());
        controller.act(DebugAction::Stop);
        assert!(controller.console_completions(3, &input).is_none());
    }

    #[test]
    fn a_completion_request_carries_the_frame_only_when_paused() {
        let mut controller = running_console();
        advertise_completions(&mut controller, true);
        let input = super::super::line_input::LineInput::multiline("o.ấ");
        assert!(matches!(
            controller.console_completions(1, &input),
            Some((DebugCommand::Completions { request: 1, ticket, frame: None, text, caret }, _))
                if ticket.session == ROOT && text == "o.ấ" && caret == text.len()
        ));
        let ticket = stop(&mut controller, ROOT);
        controller.reply(frames(ticket));
        assert!(matches!(
            controller.console_completions(2, &input),
            Some((DebugCommand::Completions { request: 2, ticket: target, frame: Some(frame), .. }, _))
                if target == ticket && Some(frame) == controller.selected_frame()
        ));
    }

    #[test]
    fn a_completion_reply_after_a_resume_is_dropped() {
        let mut controller = running_console();
        advertise_completions(&mut controller, true);
        let ticket = stop(&mut controller, ROOT);
        controller.reply(frames(ticket));
        let input = super::super::line_input::LineInput::multiline("o.al");
        let (_, mut completion) = controller.console_completions(1, &input).unwrap();
        controller.event(&SessionEvent::Continued {
            session: ROOT,
            thread_id: 7,
            all_threads_continued: true,
        });
        assert_eq!(controller.phase, Phase::Running);
        let items = vec![tempest_dap::protocol::CompletionItem {
            label: "alpha".into(),
            text: None,
            sort_text: None,
            kind: None,
            start: None,
            length: None,
        }];
        assert!(!completion.reply(controller.console_completion_target(), &input, Ok(items), 5));
    }

    #[test]
    fn console_input_while_running_omits_the_frame() {
        let mut controller = running_console();
        assert_eq!(controller.console_input_state(), ConsoleInputState::Running);
        assert!(matches!(
            controller.console_submit("process.pid").as_slice(),
            [DebugCommand::ConsoleEvaluate { ticket, frame: None, expression, .. }]
                if ticket.session == ROOT && expression == "process.pid"
        ));
    }

    #[test]
    fn a_pending_console_evaluation_gets_an_error_on_session_end() {
        let mut controller = running_console();
        let late = console_evaluation_reply(&mut controller, console_evaluated("late", 0));
        assert!(matches!(
            controller.console_row(0),
            Some(RowView::Input { pending: true, .. })
        ));
        controller.event(&SessionEvent::Ended {
            reason: EndReason::Terminated,
        });
        let input = controller.console_row(0);
        assert!(
            matches!(input, Some(RowView::Input { pending: false, .. })),
            "expected the submitted input to clear its pending mark, got {input:?}"
        );
        assert!(matches!(
            controller.console_row(1),
            Some(RowView::Error("The debug session ended"))
        ));
        controller.reply(late);
        assert_eq!(controller.console().len(), 2);
    }

    #[test]
    fn a_pending_console_object_gets_an_error_on_session_end() {
        let mut controller = running_console();
        let commands = controller.event(&console_output(ROOT, "", 21));
        let [DebugCommand::ConsoleVariables { entry, .. }] = commands.as_slice() else {
            panic!("expected one object request, got {commands:?}");
        };
        assert!(matches!(controller.console_row(0), Some(RowView::Pending)));
        controller.event(&SessionEvent::Ended {
            reason: EndReason::Disconnected,
        });
        let row = controller.console_row(0);
        assert!(
            matches!(row, Some(RowView::Error("The debug session ended"))),
            "expected a session-end error for the pending object, got {row:?}"
        );
        controller.reply(DebugReply::ConsoleVariables {
            entry: *entry,
            result: Ok(vec![console_object("late", "Object", 22)]),
        });
        assert!(matches!(
            controller.console_row(0),
            Some(RowView::Error("The debug session ended"))
        ));
    }

    #[test]
    fn a_running_evaluation_skips_a_session_without_threads() {
        let mut controller = running();
        assert_eq!(
            controller.console_input_state(),
            ConsoleInputState::Disabled("Waiting for the program to start")
        );
        assert!(controller.console_submit("x").is_empty());
        let latest = SessionId(2);
        for session in [CHILD, latest, SessionId(3)] {
            controller.event(&SessionEvent::ChildStarted {
                session,
                parent: ROOT,
                name: "child".into(),
            });
            if session != SessionId(3) {
                start_console_thread(&mut controller, session);
            }
        }
        assert!(matches!(
            controller.console_submit("x").as_slice(),
            [DebugCommand::ConsoleEvaluate { ticket, frame: None, .. }] if ticket.session == latest
        ));
        start_console_thread(&mut controller, ROOT);
        assert!(matches!(
            controller.console_submit("x").as_slice(),
            [DebugCommand::ConsoleEvaluate { ticket, frame: None, .. }] if ticket.session == ROOT
        ));
    }

    #[test]
    fn console_input_is_refused_while_idle_starting_or_ending() {
        let mut controller = DebugController::default();
        for (phase, reason) in [
            (Phase::Idle, "No debug session"),
            (Phase::Starting, "Starting…"),
            (Phase::Ending, "No debug session"),
        ] {
            match phase {
                Phase::Starting => {
                    controller.launch(request());
                }
                Phase::Ending => {
                    controller.act(DebugAction::Stop);
                }
                _ => {}
            }
            assert_eq!(controller.phase, phase);
            assert_eq!(
                controller.console_input_state(),
                ConsoleInputState::Disabled(reason)
            );
            assert!(controller.console_submit("x").is_empty());
            assert!(controller.console().is_empty());
        }
    }

    #[test]
    fn console_input_waits_for_the_stack_while_paused() {
        let mut controller = running_console();
        let ticket = stop(&mut controller, ROOT);
        assert_eq!(
            controller.console_input_state(),
            ConsoleInputState::LoadingStack("Loading the stack…")
        );
        assert!(controller.console_submit("x").is_empty());
        assert!(controller.console().is_empty());
        controller.reply(frames(ticket));
        assert_eq!(controller.console_input_state(), ConsoleInputState::Paused);
    }

    fn console_evaluation_reply(
        controller: &mut DebugController,
        result: Result<EvaluateResult, String>,
    ) -> DebugReply {
        let commands = controller.console_submit("expression");
        let [
            DebugCommand::ConsoleEvaluate {
                entry,
                ticket,
                frame,
                ..
            },
        ] = commands.as_slice()
        else {
            panic!("expected a console evaluation, got {commands:?}");
        };
        DebugReply::ConsoleEvaluate {
            entry: *entry,
            ticket: *ticket,
            frame: *frame,
            result,
        }
    }

    fn console_evaluated(text: &str, reference: i64) -> Result<EvaluateResult, String> {
        Ok(EvaluateResult {
            result: text.into(),
            type_name: None,
            variables_reference: reference,
        })
    }

    #[test]
    fn a_console_reply_after_resume_still_lands_and_is_expired() {
        let mut controller = running_console();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(frames(ticket));
        let reply = console_evaluation_reply(&mut controller, console_evaluated("Object", 22));
        controller.event(&SessionEvent::Continued {
            session: ROOT,
            thread_id: 7,
            all_threads_continued: true,
        });
        controller.reply(reply);
        assert!(matches!(
            controller.console_row(1),
            Some(RowView::Value {
                value: "Object",
                expandable: false,
                ..
            })
        ));
    }

    #[test]
    fn a_running_result_stays_expandable_across_a_pause() {
        let mut controller = running_console();
        let reply = console_evaluation_reply(&mut controller, console_evaluated("Object", 22));
        controller.reply(reply);
        stop(&mut controller, ROOT);
        let Some(RowView::Value {
            seq,
            key,
            expandable: true,
            ..
        }) = controller.console_row(1)
        else {
            panic!("expected the running result to stay expandable");
        };
        assert!(matches!(
            controller.console_toggle(seq, &key.clone()).as_slice(),
            [DebugCommand::EvaluateChildren { ticket, reference: 22, .. }] if ticket.session == ROOT
        ));
    }

    #[test]
    fn an_evaluation_error_becomes_an_error_row() {
        let mut controller = running_console();
        let reply = console_evaluation_reply(&mut controller, Err("ReferenceError".into()));
        controller.reply(reply);
        assert!(matches!(
            controller.console_row(1),
            Some(RowView::Error("ReferenceError"))
        ));
    }

    #[test]
    fn output_logged_during_an_evaluation_precedes_its_result() {
        let mut controller = running_console();
        let reply = console_evaluation_reply(&mut controller, console_evaluated("42", 0));
        assert!(matches!(
            controller.console_row(0),
            Some(RowView::Input { pending: true, .. })
        ));
        assert_eq!(controller.console().len(), 1);
        controller.event(&console_output(ROOT, "logged\n", 0));
        controller.reply(reply);
        assert!(matches!(
            controller.console_row(0),
            Some(RowView::Input { pending: false, .. })
        ));
        assert!(
            matches!(controller.console_row(1), Some(RowView::Text { text, .. }) if text == "logged")
        );
        assert!(matches!(
            controller.console_row(2),
            Some(RowView::Value { value: "42", .. })
        ));
    }

    #[test]
    fn a_start_failure_keeps_the_reason_and_returns_to_idle() {
        let mut controller = DebugController::default();
        controller.launch(request());
        controller.reply(DebugReply::StartFailed("adapter not found".into()));
        assert_eq!(controller.phase, Phase::Idle);
        assert_eq!(controller.failure.as_deref(), Some("adapter not found"));
    }

    #[test]
    fn can_follows_the_phase() {
        use DebugAction::*;
        let mut controller = DebugController::default();
        let actions = [Resume, Pause, StepOver, StepInto, StepOut, Restart, Stop];
        let enabled = |controller: &DebugController| actions.map(|action| controller.can(action));
        assert_eq!(enabled(&controller), [false; 7]);
        controller.launch(request());
        assert_eq!(
            enabled(&controller),
            [false, false, false, false, false, true, true]
        );
        controller.reply(DebugReply::Started);
        assert_eq!(
            enabled(&controller),
            [false, false, false, false, false, true, true]
        );
        stop(&mut controller, ROOT);
        assert_eq!(
            enabled(&controller),
            [true, false, true, true, true, true, true]
        );
        controller.act(Stop);
        assert_eq!(enabled(&controller), [false; 7]);
    }

    fn two_frames(ticket: Ticket) -> DebugReply {
        let DebugReply::Frames {
            ticket,
            thread,
            result: Ok(mut frames),
        } = frames(ticket)
        else {
            unreachable!();
        };
        frames.push(StackFrame {
            id: 14,
            ..frames[0].clone()
        });
        DebugReply::Frames {
            ticket,
            thread,
            result: Ok(frames),
        }
    }

    fn scopes(ticket: Ticket, frame: FrameSelection, entries: &[(&str, i64)]) -> DebugReply {
        DebugReply::Scopes {
            ticket,
            frame,
            result: Ok(entries
                .iter()
                .map(|&(name, reference)| Scope {
                    name: name.into(),
                    variables_reference: reference,
                    expensive: false,
                })
                .collect()),
        }
    }

    fn variables(
        ticket: Ticket,
        frame: FrameSelection,
        key: &Key,
        children: &[(&str, i64)],
    ) -> DebugReply {
        DebugReply::Variables {
            ticket,
            frame,
            key: key.clone(),
            watch_revision: None,
            result: Ok(children
                .iter()
                .map(|&(name, reference)| Variable {
                    name: name.into(),
                    value: String::new(),
                    type_name: None,
                    variables_reference: reference,
                })
                .collect()),
        }
    }

    #[test]
    fn selecting_a_frame_requests_its_scopes_once() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        let commands = controller.reply(two_frames(ticket));
        let top = controller.selected_frame().unwrap();
        assert_eq!(commands, [DebugCommand::Scopes { ticket, frame: top }]);
        assert_eq!(top.id, 13);
        assert!(controller.select_frame(99).is_empty());
        let commands = controller.select_frame(14);
        let frame = controller.selected_frame().unwrap();
        assert_eq!(frame.id, 14);
        assert_eq!(commands, [DebugCommand::Scopes { ticket, frame }]);
        assert!(controller.select_frame(14).is_empty());
    }

    #[test]
    fn expanding_a_variable_sends_exactly_one_variables_request() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(frames(ticket));
        let frame = controller.selected_frame().unwrap();
        let key = vec!["scope:Local".into()];
        assert!(
            controller
                .reply(scopes(ticket, frame, &[("Local", 10)]))
                .is_empty()
        );
        assert_eq!(
            controller.toggle_variable(&key),
            [DebugCommand::Variables {
                ticket,
                frame,
                key: key.clone(),
                reference: 10,
                watch_revision: None,
            }]
        );
        assert!(controller.toggle_variable(&key).is_empty());
        assert!(controller.toggle_variable(&key).is_empty());
        assert!(
            controller
                .reply(variables(ticket, frame, &key, &[("primitive", 0)]))
                .is_empty()
        );
        assert_eq!(controller.variables.len(), 2);
        assert!(
            controller
                .toggle_variable(&vec!["scope:Local".into(), "primitive".into()])
                .is_empty()
        );
        assert!(controller.toggle_variable(&key).is_empty());
        assert!(controller.toggle_variable(&key).is_empty());
    }

    #[test]
    fn a_new_stop_reexpands_surviving_keys_once_and_prunes_the_rest() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(frames(ticket));
        let frame = controller.selected_frame().unwrap();
        let root = vec!["scope:Local".into()];
        let keep = vec!["scope:Local".into(), "keep".into()];
        let removed = vec!["scope:Local".into(), "removed".into()];
        controller.reply(scopes(ticket, frame, &[("Local", 10)]));
        controller.toggle_variable(&root);
        controller.reply(variables(
            ticket,
            frame,
            &root,
            &[("keep", 11), ("removed", 12)],
        ));
        controller.toggle_variable(&keep);
        controller.toggle_variable(&removed);

        let ticket = stop(&mut controller, ROOT);
        controller.reply(frames(ticket));
        let frame = controller.selected_frame().unwrap();
        let commands = controller.reply(scopes(ticket, frame, &[("Local", 20)]));
        assert_eq!(
            commands,
            [DebugCommand::Variables {
                ticket,
                frame,
                key: root.clone(),
                reference: 20,
                watch_revision: None,
            }]
        );
        assert!(controller.variables.expanded().contains(&removed));
        let commands = controller.reply(variables(ticket, frame, &root, &[("keep", 21)]));
        assert_eq!(
            commands,
            [DebugCommand::Variables {
                ticket,
                frame,
                key: keep.clone(),
                reference: 21,
                watch_revision: None,
            }]
        );
        assert_eq!(
            controller.variables.expanded(),
            &BTreeSet::from([root, keep.clone()])
        );
        assert!(
            controller
                .reply(variables(ticket, frame, &keep, &[("value", 0)]))
                .is_empty()
        );
        assert_eq!(controller.variables.len(), 3);
    }

    #[test]
    fn a_variables_reply_from_an_old_stop_is_dropped() {
        let mut controller = running();
        let old_ticket = stop(&mut controller, ROOT);
        controller.reply(frames(old_ticket));
        let old_frame = controller.selected_frame().unwrap();
        let root = vec!["scope:Local".into()];
        controller.reply(scopes(old_ticket, old_frame, &[("Local", 10)]));
        controller.toggle_variable(&root);

        let ticket = stop(&mut controller, ROOT);
        controller.reply(frames(ticket));
        let frame = controller.selected_frame().unwrap();
        controller.reply(scopes(ticket, frame, &[("Local", 20)]));
        assert!(
            controller
                .reply(variables(old_ticket, old_frame, &root, &[("stale", 0)]))
                .is_empty()
        );
        assert_eq!(controller.variables.len(), 1);
        assert!(controller.variables.rows()[0].loading);
        controller.reply(variables(ticket, frame, &root, &[("fresh", 0)]));
        assert_eq!(controller.variables.rows()[1].key[1], "fresh");
    }

    #[test]
    fn a_scopes_reply_for_a_deselected_frame_is_dropped() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(two_frames(ticket));
        let old_frame = controller.selected_frame().unwrap();
        controller.select_frame(14);
        controller.reply(scopes(ticket, old_frame, &[("Old", 1)]));
        assert!(controller.scopes_pending);
        assert!(controller.variables.is_empty());
        controller.select_frame(13);
        controller.reply(scopes(ticket, old_frame, &[("Old", 1)]));
        assert!(controller.scopes_pending);
        assert!(controller.variables.is_empty());
        let new_frame = controller.selected_frame().unwrap();
        controller.reply(scopes(ticket, new_frame, &[("Current", 2)]));
        assert_eq!(controller.variables.rows()[0].key, ["scope:Current"]);
    }

    #[test]
    fn a_variables_reply_for_a_deselected_frame_is_dropped() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(two_frames(ticket));
        let old_frame = controller.selected_frame().unwrap();
        let root = vec!["scope:Local".into()];
        controller.reply(scopes(ticket, old_frame, &[("Local", 10)]));
        controller.toggle_variable(&root);

        controller.select_frame(14);
        let frame = controller.selected_frame().unwrap();
        controller.reply(scopes(ticket, frame, &[("Local", 20)]));
        controller.reply(variables(ticket, old_frame, &root, &[("stale", 0)]));
        assert!(controller.variables.rows()[0].loading);
        assert_eq!(controller.variables.len(), 1);
    }

    #[test]
    fn each_stop_selects_the_top_frame() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(two_frames(ticket));
        controller.select_frame(14);
        let new_ticket = stop(&mut controller, ROOT);
        assert_eq!(controller.selected_frame(), None);
        assert!(controller.reply(two_frames(ticket)).is_empty());
        let commands = controller.reply(two_frames(new_ticket));
        let top = controller.selected_frame().unwrap();
        assert_eq!(top.id, 13);
        assert_eq!(
            commands,
            [DebugCommand::Scopes {
                ticket: new_ticket,
                frame: top
            }]
        );
    }

    fn watch_reply(command: &DebugCommand, result: Result<(&str, i64), &str>) -> DebugReply {
        let DebugCommand::Evaluate {
            ticket,
            purpose,
            frame,
            ..
        } = command
        else {
            panic!("expected a watch evaluation, got {command:?}");
        };
        DebugReply::Evaluate {
            ticket: *ticket,
            purpose: *purpose,
            frame: *frame,
            result: result
                .map(|(value, reference)| EvaluateResult {
                    result: value.into(),
                    type_name: None,
                    variables_reference: reference,
                })
                .map_err(str::to_owned),
        }
    }

    #[test]
    fn watches_reevaluate_after_each_stop_with_the_watch_context() {
        let mut controller = running();
        let (id, commands) = controller.add_watch("a + b".into());
        assert!(commands.is_empty());
        let ticket = stop(&mut controller, ROOT);
        for (ticket, frame_id) in [(ticket, 13), (ticket, 14)] {
            let commands = if frame_id == 13 {
                controller.reply(two_frames(ticket))
            } else {
                controller.select_frame(frame_id)
            };
            let frame = controller.selected_frame().unwrap();
            assert_eq!(frame.id, frame_id);
            assert_eq!(
                commands[1],
                DebugCommand::Evaluate {
                    ticket,
                    purpose: EvaluatePurpose::Watch(id, 0),
                    frame,
                    expression: "a + b".into(),
                    context: EvaluateContext::Watch,
                }
            );
            controller.reply(watch_reply(&commands[1], Ok(("5", 0))));
        }
        let next = stop(&mut controller, ROOT);
        assert!(controller.watch(id).unwrap().result.is_none());
        assert!(matches!(
            controller.reply(two_frames(next)).last(),
            Some(DebugCommand::Evaluate { ticket, frame, context: EvaluateContext::Watch, .. })
                if *ticket == next && frame.id == 13
        ));
    }

    #[test]
    fn a_stale_watch_reply_is_dropped() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(two_frames(ticket));
        let (id, commands) = controller.add_watch("a".into());
        let old_reply = watch_reply(&commands[0], Ok(("old", 0)));
        controller.select_frame(14);
        controller.select_frame(13);
        controller.reply(old_reply.clone());
        assert!(controller.watch(id).unwrap().result.is_none());
        let ticket = stop(&mut controller, ROOT);
        controller.reply(two_frames(ticket));
        controller.reply(old_reply);
        assert!(controller.watch(id).unwrap().result.is_none());
    }

    #[test]
    fn a_watch_reply_for_an_edited_expression_is_dropped() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(two_frames(ticket));
        let (id, commands) = controller.add_watch("before".into());
        let old = watch_reply(&commands[0], Ok(("old value", 0)));
        let updated = controller.edit_watch(id, "after".into());
        controller.reply(old);
        assert!(controller.watch(id).unwrap().result.is_none());
        controller.reply(watch_reply(&updated[0], Ok(("new value", 0))));
        let row = controller
            .watch(id)
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap();
        assert_eq!((&*row.name, &*row.value), ("after", "new value"));
    }

    #[test]
    fn a_watch_error_keeps_its_message() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(two_frames(ticket));
        let (id, commands) = controller.add_watch("missing".into());
        controller.reply(watch_reply(&commands[0], Err("missing is not defined")));
        let watch = controller.watch(id).unwrap();
        assert!(matches!(&watch.result, Some(Err(error)) if error == "missing is not defined"));
        assert!(controller.failure.is_none());
    }

    #[test]
    fn removing_a_watch_drops_its_rows_and_expansion() {
        let mut controller = running();
        let ticket = stop(&mut controller, ROOT);
        controller.reply(two_frames(ticket));
        let frame = controller.selected_frame().unwrap();
        let (id, commands) = controller.add_watch("config".into());
        controller.reply(watch_reply(&commands[0], Ok(("{…}", 10))));
        let key = controller.watch(id).unwrap().key();
        assert!(matches!(
            controller.toggle_variable(&key).as_slice(),
            [DebugCommand::Variables {
                reference: 10,
                watch_revision: Some(0),
                ..
            }]
        ));
        let DebugReply::Variables { result, .. } = variables(ticket, frame, &key, &[("child", 11)])
        else {
            unreachable!();
        };
        controller.reply(DebugReply::Variables {
            ticket,
            frame,
            key: key.clone(),
            watch_revision: Some(0),
            result,
        });
        assert_eq!(controller.variables.len(), 2);
        controller.variables.select(Some(key.clone()));
        controller.remove_watch(id);
        assert!(controller.variables.is_empty());
        assert!(controller.variables.expanded().is_empty());
        assert!(controller.variables.selected().is_none());
    }

    #[test]
    fn member_chain_extends_left_over_dots_only() {
        let line = "return cấu_hình.server.port + retries";
        let start = line.find("port").unwrap();
        let range = member_chain(line, start..start + "port".len());
        assert_eq!(&line[range], "cấu_hình.server.port");
        let line = "a + port";
        assert_eq!(member_chain(line, 4..8), 4..8);
    }

    #[test]
    fn member_chain_stops_at_calls_and_brackets() {
        for line in [
            "make().server.port",
            "items[0].server.port",
            "proxy?.server.port",
        ] {
            let start = line.find("port").unwrap();
            assert_eq!(&line[member_chain(line, start..line.len())], "server.port");
        }
    }

    #[test]
    fn inspection_replies_from_the_previous_launch_are_dropped_and_watches_survive_restart() {
        let mut controller = running();
        let (id, _) = controller.add_watch("a".into());
        let old = stop(&mut controller, ROOT);
        let commands = controller.reply(frames(old));
        let old_watch = watch_reply(&commands[1], Ok(("old", 0)));
        controller.act(DebugAction::Restart);
        controller.event(&end());
        controller.reply(DebugReply::Started);
        let new = stop(&mut controller, ROOT);
        assert_eq!((old.session, old.generation), (new.session, new.generation));
        let commands = controller.reply(frames(new));
        let frame = controller.selected_frame().unwrap();
        assert!(matches!(
            commands.as_slice(),
            [
                DebugCommand::Scopes { ticket, .. },
                DebugCommand::Evaluate { ticket: watch_ticket, purpose: EvaluatePurpose::Watch(watch, 0), .. },
            ] if *ticket == new && *watch_ticket == new && *watch == id
        ));
        let key = vec!["scope:Local".into()];
        // Only the launch id tells these apart from replies to the current stop.
        for reply in [
            scopes(old, frame, &[("Local", 10)]),
            variables(old, frame, &key, &[("stale", 0)]),
            DebugReply::Evaluate {
                ticket: old,
                purpose: EvaluatePurpose::Watch(id, 0),
                frame,
                result: Ok(EvaluateResult {
                    result: "old frame".into(),
                    type_name: None,
                    variables_reference: 0,
                }),
            },
            old_watch,
        ] {
            assert!(controller.reply(reply).is_empty());
        }
        assert!(controller.scopes_pending);
        assert!(controller.variables.get(&key).is_none());
        assert!(controller.watch(id).unwrap().result.is_none());
        controller.reply(watch_reply(&commands[1], Ok(("new", 0))));
        let Some(Ok(row)) = &controller.watch(id).unwrap().result else {
            panic!("the current watch reply applies");
        };
        assert_eq!(row.value, "new");
    }
    #[test]
    fn launch_carries_breakpoint_options() {
        let mut request = request();
        let source = request.breakpoints[0].0.clone();
        let breakpoint = &mut request.breakpoints[0].1[0];
        breakpoint.condition = Some("ready".into());
        breakpoint.hit_condition = Some("3".into());
        breakpoint.log_message = Some("Value: {value}".into());
        let mut controller = DebugController::default();
        assert_eq!(
            controller.launch(request.clone()),
            [DebugCommand::Launch(request.clone())]
        );

        // The live snapshot is also the source of truth for a restart.
        controller.update_source(source, request.breakpoints[0].1.clone(), None);
        assert!(controller.flush().is_empty());
        controller.reply(DebugReply::Started);
        assert!(
            controller.flush().is_empty(),
            "the launch options were already sent"
        );
        controller.act(DebugAction::Restart);
        assert_eq!(
            controller.event(&SessionEvent::Ended {
                reason: EndReason::Disconnected
            }),
            [DebugCommand::Launch(request)]
        );
    }

    #[test]
    fn an_options_only_edit_while_live_resends_that_source_once() {
        use crate::state::breakpoints::{Lines, Options};
        let mut controller = running();
        let path = PathBuf::from("/project/app.js");
        let other = PathBuf::from("/project/lib.js");
        let mut lines = Lines::default();
        lines.toggle(1);
        lines.toggle(3);
        let mut other_lines = Lines::default();
        other_lines.toggle(5);
        let sync = |controller: &mut DebugController, lines: &Lines| {
            controller.sync_breakpoint_sources(vec![
                (path.clone(), lines.enabled_requests().collect()),
                (other.clone(), other_lines.enabled_requests().collect()),
            ]);
        };
        sync(&mut controller, &lines);
        assert!(controller.flush().is_empty());
        controller.event(&SessionEvent::Breakpoints {
            session: ROOT,
            source: path.clone(),
            breakpoints: vec![breakpoint(2, true), breakpoint(4, true)],
        });
        assert_eq!(controller.verified(&path, 0), Some(true));
        lines.set_options(
            1,
            Options {
                condition: Some("ready".into()),
                ..Options::default()
            },
        );
        sync(&mut controller, &lines);
        lines.set_options(
            1,
            Options {
                hit_condition: Some("2".into()),
                ..Options::default()
            },
        );
        sync(&mut controller, &lines);
        let mut hit = SourceBreakpoint::line(2);
        hit.hit_condition = Some("2".into());
        assert_eq!(
            controller.flush(),
            [DebugCommand::SetBreakpoints {
                path: path.clone(),
                breakpoints: vec![hit, SourceBreakpoint::line(4)],
                revision: 2,
            }]
        );
        sync(&mut controller, &lines);
        assert!(controller.flush().is_empty());
        controller.event(&SessionEvent::BreakpointsRevision {
            session: ROOT,
            source: path.clone(),
            revision: 1,
            breakpoints: vec![breakpoint(2, true), breakpoint(4, true)],
        });
        assert_eq!(controller.verified(&path, 0), None);
        assert_eq!(controller.verified(&path, 1), Some(true));
        controller.event(&SessionEvent::BreakpointsRevision {
            session: ROOT,
            source: path.clone(),
            revision: 2,
            breakpoints: vec![breakpoint(2, true), breakpoint(4, true)],
        });
        assert_eq!(controller.verified(&path, 0), Some(true));
    }
    #[test]
    fn a_padded_unsupported_reply_keeps_request_order_and_exposes_its_message() {
        use tempest_dap::protocol::UNSUPPORTED_LOG_POINTS;

        let mut request = request();
        request.breakpoints[0].1[0].log_message = Some("Value: {value}".into());
        let path = request.breakpoints[0].0.clone();
        let mut controller = DebugController::default();
        controller.launch(request);
        let mut unsupported = breakpoint(2, false);
        unsupported.id = None;
        unsupported.message = Some(UNSUPPORTED_LOG_POINTS.into());
        controller.event(&SessionEvent::Breakpoints {
            session: ROOT,
            source: path.clone(),
            breakpoints: vec![unsupported, breakpoint(7, true)],
        });
        assert_eq!(controller.verified(&path, 0), Some(false));
        assert_eq!(controller.resolved_line(&path, 0), Some(2));
        assert_eq!(controller.message(&path, 0), Some(UNSUPPORTED_LOG_POINTS));
        assert_eq!(controller.verified(&path, 1), Some(true));
        assert_eq!(controller.resolved_line(&path, 1), Some(7));
        assert_eq!(controller.message(&path, 1), None);
    }

    fn advertised(session: SessionId, filters: &[(&str, &str)]) -> SessionEvent {
        SessionEvent::Capabilities {
            session,
            capabilities: tempest_dap::protocol::Capabilities {
                exception_filters: filters
                    .iter()
                    .map(|&(filter, label)| ExceptionFilter {
                        filter: filter.into(),
                        label: label.into(),
                        description: Some("Stops when an exception is thrown".into()),
                        default: true,
                    })
                    .collect(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn exception_filters_start_from_the_js_debug_defaults_both_off() {
        let controller = DebugController::default();
        let filters: Vec<_> = controller
            .exception_filters()
            .iter()
            .map(|filter| {
                (
                    filter.filter.as_str(),
                    filter.label.as_str(),
                    controller.exception_enabled(&filter.filter),
                )
            })
            .collect();
        assert_eq!(
            filters,
            [
                ("all", "Caught Exceptions", false),
                ("uncaught", "Uncaught Exceptions", false)
            ]
        );
    }

    #[test]
    fn an_adapter_reported_list_replaces_the_defaults_and_outlives_the_session() {
        let mut controller = running();
        controller.event(&advertised(ROOT, &[("panic", "Panics")]));
        assert_eq!(
            controller
                .exception_filters()
                .iter()
                .map(|filter| filter.filter.as_str())
                .collect::<Vec<_>>(),
            ["panic"]
        );
        assert!(!controller.exception_enabled("panic"));
        controller.event(&SessionEvent::ChildStarted {
            session: CHILD,
            parent: ROOT,
            name: "child".into(),
        });
        controller.event(&advertised(CHILD, &[("throw", "Throws")]));
        controller.event(&advertised(ROOT, &[]));
        controller.event(&end());
        let filters = controller.exception_filters();
        assert_eq!(filters.len(), 1);
        assert_eq!(
            (filters[0].filter.as_str(), filters[0].label.as_str()),
            ("throw", "Throws")
        );
    }

    #[test]
    fn live_exception_filters_are_a_root_first_union() {
        let mut controller = running();
        controller.event(&SessionEvent::ChildStarted {
            session: CHILD,
            parent: ROOT,
            name: "child".into(),
        });
        controller.event(&advertised(
            ROOT,
            &[("caught", "Caught"), ("shared", "Root label")],
        ));
        controller.event(&advertised(
            CHILD,
            &[("uncaught", "Uncaught"), ("shared", "Child label")],
        ));
        let filters: Vec<_> = controller
            .exception_filters()
            .iter()
            .map(|filter| (filter.filter.as_str(), filter.label.as_str()))
            .collect();
        assert_eq!(
            filters,
            [
                ("caught", "Caught"),
                ("shared", "Root label"),
                ("uncaught", "Uncaught")
            ]
        );
        assert_eq!(
            controller.toggle_exception_filter("caught"),
            [DebugCommand::SetExceptionFilters(vec!["caught".into()])]
        );
        let revision = controller.exception_revision();
        controller.event(&SessionEvent::ChildEnded { session: CHILD });
        assert!(controller.exception_revision() > revision);
        assert_eq!(controller.exception_filters().len(), 2);
        controller.event(&end());
        assert_eq!(controller.exception_filters()[0].filter, "caught");
    }

    #[test]
    fn idle_exception_filters_retain_the_last_nonempty_list_after_child_exit() {
        let mut controller = running();
        controller.event(&advertised(ROOT, &[]));
        controller.event(&SessionEvent::ChildStarted {
            session: CHILD,
            parent: ROOT,
            name: "child".into(),
        });
        controller.event(&advertised(
            CHILD,
            &[("caught", "Caught"), ("uncaught", "Uncaught")],
        ));
        controller.event(&SessionEvent::ChildEnded { session: CHILD });
        assert!(controller.exception_filters().is_empty());
        controller.event(&end());
        let filters: Vec<_> = controller
            .exception_filters()
            .iter()
            .map(|filter| filter.filter.as_str())
            .collect();
        assert_eq!(filters, ["caught", "uncaught"]);
    }

    #[test]
    fn enabled_filters_are_keyed_by_id_across_a_list_replacement() {
        let mut controller = running();
        controller.toggle_exception_filter("uncaught");
        controller.event(&advertised(ROOT, &[("panic", "Panics")]));
        controller.toggle_exception_filter("panic");
        controller.event(&advertised(
            ROOT,
            &[("uncaught", "Uncaught throws"), ("all", "All throws")],
        ));
        assert!(controller.exception_enabled("uncaught"));
        assert!(controller.exception_enabled("panic"));
        assert!(!controller.exception_enabled("all"));
    }

    #[test]
    fn toggling_a_filter_while_live_sends_set_exception_filters_once() {
        let mut controller = running();
        assert_eq!(
            controller.toggle_exception_filter("uncaught"),
            [DebugCommand::SetExceptionFilters(vec!["uncaught".into()])]
        );
        assert_eq!(
            controller.toggle_exception_filter("uncaught"),
            [DebugCommand::SetExceptionFilters(Vec::new())]
        );
    }

    #[test]
    fn launch_carries_the_enabled_filters() {
        let mut controller = DebugController::default();
        assert!(controller.toggle_exception_filter("uncaught").is_empty());
        let commands = controller.launch(request());
        let [DebugCommand::Launch(launched)] = commands.as_slice() else {
            panic!("expected a launch");
        };
        assert_eq!(launched.exception_filters, ["uncaught"]);
        controller.toggle_exception_filter("all");
        controller.reply(DebugReply::Started);
        assert_eq!(
            controller.act(DebugAction::Restart),
            [DebugCommand::Disconnect]
        );
        let commands = controller.event(&end());
        let [DebugCommand::Launch(restarted)] = commands.as_slice() else {
            panic!("expected a restart");
        };
        assert_eq!(restarted.exception_filters, ["all", "uncaught"]);
    }
    fn inline_stop(controller: &mut DebugController) -> Ticket {
        controller.inline_values.set_enabled(true);
        let ticket = stop(controller, ROOT);
        assert!(
            controller
                .reply(frames(ticket))
                .contains(&DebugCommand::InlineScopes { ticket, frame: 13 })
        );
        ticket
    }

    fn inline_scope(reference: i64, expensive: bool) -> Scope {
        Scope {
            name: format!("Scope {reference}"),
            variables_reference: reference,
            expensive,
        }
    }

    fn inline_scopes(ticket: Ticket, scopes: Vec<Scope>) -> DebugReply {
        DebugReply::InlineScopes {
            ticket,
            frame: 13,
            result: Ok(scopes),
        }
    }

    #[test]
    fn the_top_frame_starts_an_inline_chain_and_skips_expensive_scopes() {
        let mut controller = running();
        let ticket = inline_stop(&mut controller);
        assert_eq!(
            controller.reply(inline_scopes(
                ticket,
                vec![
                    inline_scope(1, true),
                    inline_scope(2, false),
                    inline_scope(0, false)
                ]
            )),
            [DebugCommand::InlineVariables {
                ticket,
                scope: 0,
                reference: 2
            }]
        );
    }

    #[test]
    fn an_inline_reply_from_an_older_stop_is_dropped() {
        let mut controller = running();
        let old = inline_stop(&mut controller);
        controller.reply(inline_scopes(old, vec![inline_scope(1, false)]));
        let current = inline_stop(&mut controller);
        assert!(
            controller
                .reply(inline_scopes(old, vec![inline_scope(1, false)]))
                .is_empty()
        );
        controller.reply(inline_scopes(current, vec![inline_scope(1, false)]));
        controller.reply(DebugReply::InlineVariables {
            ticket: old,
            scope: 0,
            result: Ok(Vec::new()),
        });
        assert!(controller.inline_values.ready().is_none());
    }

    #[test]
    fn selecting_another_frame_does_not_change_inline_values() {
        let mut controller = running();
        controller.inline_values.set_enabled(true);
        let ticket = stop(&mut controller, ROOT);
        let DebugReply::Frames {
            result: Ok(mut entries),
            ..
        } = frames(ticket)
        else {
            unreachable!()
        };
        entries.push(StackFrame {
            id: 14,
            ..entries[0].clone()
        });
        controller.reply(DebugReply::Frames {
            ticket,
            thread: 7,
            result: Ok(entries),
        });
        controller.select_frame(14);
        controller.reply(inline_scopes(ticket, Vec::new()));
        assert_eq!(controller.inline_values.ready().unwrap().id, 13);
    }

    #[test]
    fn the_chain_is_capped_at_4_scopes_and_200_variables() {
        let mut controller = running();
        let ticket = inline_stop(&mut controller);
        assert_eq!(
            controller
                .reply(inline_scopes(
                    ticket,
                    (1..=6).map(|id| inline_scope(id, false)).collect()
                ))
                .len(),
            4
        );
        for scope in 0..4 {
            controller.reply(DebugReply::InlineVariables {
                ticket,
                scope,
                result: Ok((0..201)
                    .map(|i| Variable {
                        name: format!("v{scope}_{i}"),
                        value: "1".into(),
                        type_name: None,
                        variables_reference: 0,
                    })
                    .collect()),
            });
        }
        controller
            .inline_values
            .publish("/project/app.js".into(), 0);
        let values = &controller.inline_values.shown().unwrap().values;
        assert_eq!(values.len(), 800);
        assert!(values.contains_key("v3_199"));
        assert!(!values.contains_key("v3_200"));
    }

    #[test]
    fn no_inline_requests_are_sent_when_the_setting_is_off() {
        let mut controller = running();
        let ticket = inline_stop(&mut controller);
        controller.inline_values.set_enabled(false);
        assert!(
            controller
                .reply(inline_scopes(ticket, vec![inline_scope(1, false)]))
                .is_empty()
        );
        let ticket = stop(&mut controller, ROOT);
        assert!(
            !controller
                .reply(frames(ticket))
                .iter()
                .any(|command| matches!(command, DebugCommand::InlineScopes { .. }))
        );
    }

    #[test]
    fn a_step_reply_keeps_inline_values_through_its_own_continued() {
        let mut controller = running();
        let ticket = inline_stop(&mut controller);
        controller.reply(inline_scopes(ticket, Vec::new()));
        controller
            .inline_values
            .publish("/project/app.js".into(), 0);
        let now = std::time::Instant::now();
        assert_eq!(
            controller.act(DebugAction::StepOver),
            [DebugCommand::StepOver { ticket, thread: 7 }]
        );
        assert!(controller.inline_values.arm_hold(now).is_none());
        controller.reply(DebugReply::Control {
            ticket,
            thread: 7,
            action: DebugAction::StepOver,
            result: Err("step failed".into()),
        });
        assert!(controller.inline_values.arm_hold(now).is_none());
        controller.reply(DebugReply::Control {
            ticket,
            thread: 7,
            action: DebugAction::StepOver,
            result: Ok(()),
        });
        assert_eq!(controller.phase, Phase::Running);
        assert!(controller.inline_values.shown().is_some());
        assert!(controller.inline_values.arm_hold(now).is_some());
        assert!(
            controller
                .inline_values
                .expire(now + std::time::Duration::from_millis(250))
        );
    }
}
