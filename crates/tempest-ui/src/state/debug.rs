use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
};
use tempest_dap::{
    DebugState, EndReason, MAX_OUTPUT_ENTRIES, OutputEntry, SessionEvent, SessionId, SessionState,
    protocol::{Breakpoint, StackFrame, Thread},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Starting,
    Running,
    Stopped,
    Ending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub launch: u64,
    pub session: SessionId,
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchKind {
    Program(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchRequest {
    pub name: String,
    pub root: PathBuf,
    pub target: LaunchKind,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub breakpoints: Vec<(PathBuf, Vec<u32>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DebugCommand {
    Launch(LaunchRequest),
    SetBreakpoints { path: PathBuf, lines: Vec<u32> },
    Resume { ticket: Ticket, thread: i64 },
    Pause { ticket: Ticket, thread: i64 },
    StepOver { ticket: Ticket, thread: i64 },
    StepInto { ticket: Ticket, thread: i64 },
    StepOut { ticket: Ticket, thread: i64 },
    Threads { ticket: Ticket },
    StackTrace { ticket: Ticket, thread: i64 },
    Disconnect,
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
        message: String,
    },
    Control {
        ticket: Ticket,
        thread: i64,
        action: DebugAction,
        result: Result<(), String>,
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
}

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
    sources: BTreeMap<PathBuf, Vec<u32>>,
    console: VecDeque<OutputEntry>,
}

impl DebugController {
    pub fn launch_id(&self) -> u64 {
        self.launch_id
    }

    pub fn launch(&mut self, request: LaunchRequest) -> Vec<DebugCommand> {
        if self.live() {
            return Vec::new();
        }
        self.launch_id += 1;
        self.state = DebugState::new();
        self.console.clear();
        self.phase = Phase::Starting;
        self.selected = Some(SessionId::ROOT);
        self.failure = None;
        self.dirty_paths.clear();
        self.sources = request.breakpoints.iter().cloned().collect();
        self.launch = Some(request.clone());
        vec![DebugCommand::Launch(request)]
    }

    pub fn event(&mut self, event: &SessionEvent) -> Vec<DebugCommand> {
        if !self.live() {
            return Vec::new();
        }
        self.state.apply(event);
        if let SessionEvent::Ended { reason } = event {
            self.phase = Phase::Idle;
            self.selected = None;
            self.failure = match reason {
                EndReason::StartFailed(message) => Some(message.clone()),
                EndReason::Untrusted => Some("The debug project is no longer trusted".into()),
                _ => None,
            };
            if std::mem::take(&mut self.restart_pending)
                && let Some(mut request) = self.launch.take()
            {
                request.breakpoints = std::mem::take(&mut self.sources).into_iter().collect();
                return self.launch(request);
            }
            return Vec::new();
        }
        if let SessionEvent::Output {
            category,
            text,
            source,
            line,
            ..
        } = event
        {
            self.console.push_back(OutputEntry {
                category: category.clone(),
                text: text.clone(),
                source: source.clone(),
                line: *line,
            });
            if self.console.len() > MAX_OUTPUT_ENTRIES {
                self.console.pop_front();
            }
        }
        if self.phase == Phase::Ending {
            return Vec::new();
        }
        match event {
            SessionEvent::Stopped { session, .. } => {
                if let Some(stopped) = self.state.session(*session).filter(|s| !s.ended) {
                    let ticket = self.ticket(stopped);
                    self.selected = Some(*session);
                    self.phase = Phase::Stopped;
                    return vec![DebugCommand::Threads { ticket }];
                }
            }
            SessionEvent::Continued { .. }
            | SessionEvent::Thread { started: false, .. }
            | SessionEvent::ChildEnded { .. }
                if self.phase != Phase::Starting =>
            {
                self.sync_phase();
            }
            _ => {}
        }
        Vec::new()
    }

    pub fn reply(&mut self, reply: DebugReply) -> Vec<DebugCommand> {
        match reply {
            DebugReply::Started if self.phase == Phase::Starting => self.sync_phase(),
            DebugReply::StartFailed(message) => {
                return self.event(&SessionEvent::Ended {
                    reason: EndReason::StartFailed(message),
                });
            }
            DebugReply::Threads { ticket, result } if self.current_stop(ticket) => {
                if let Ok(threads) = result {
                    self.state.set_threads(ticket.session, threads);
                }
                if let Some(thread) = self.stopped_thread(ticket.session) {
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
            }
            DebugReply::BreakpointsFailed { path, message } if self.live() => {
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
                            return self.event(&SessionEvent::Continued {
                                session: ticket.session,
                                thread_id: thread,
                                all_threads_continued: false,
                            });
                        }
                        Ok(()) => {}
                    }
                }
            }
            _ => {}
        }
        Vec::new()
    }

    pub fn act(&mut self, action: DebugAction) -> Vec<DebugCommand> {
        if action == DebugAction::Stop {
            self.restart_pending = false;
        }
        if !self.can(action) {
            return Vec::new();
        }
        if matches!(action, DebugAction::Restart | DebugAction::Stop) {
            self.restart_pending = action == DebugAction::Restart;
            self.phase = Phase::Ending;
            return vec![DebugCommand::Disconnect];
        }
        let (ticket, thread) = if action == DebugAction::Pause {
            self.running_thread()
        } else {
            self.selected_session().and_then(|session| {
                self.stopped_thread(session.id)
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
            DebugAction::Restart | DebugAction::Stop => unreachable!(),
        }]
    }

    pub fn breakpoints_changed(&mut self, path: PathBuf, lines: Vec<u32>) -> Vec<DebugCommand> {
        if self.live()
            && self
                .sources
                .get(&path)
                .map(Vec::as_slice)
                .unwrap_or_default()
                != lines
        {
            self.dirty_paths.insert(path.clone());
            for session in &mut self.state.sessions {
                session.breakpoints.remove(&path);
            }
            if lines.is_empty() {
                self.sources.remove(&path);
            } else {
                self.sources.insert(path, lines);
            }
        }
        Vec::new()
    }

    pub(crate) fn sync_breakpoint_sources(&mut self, sources: Vec<(PathBuf, Vec<u32>)>) {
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
            self.breakpoints_changed(path, Vec::new());
        }
        for (path, lines) in sources {
            self.breakpoints_changed(path, lines);
        }
    }

    pub fn flush(&mut self) -> Vec<DebugCommand> {
        if !matches!(self.phase, Phase::Running | Phase::Stopped) {
            return Vec::new();
        }
        std::mem::take(&mut self.dirty_paths)
            .into_iter()
            .map(|path| {
                let lines = self.sources.get(&path).cloned().unwrap_or_default();
                DebugCommand::SetBreakpoints { path, lines }
            })
            .collect()
    }

    pub fn live(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub fn can(&self, action: DebugAction) -> bool {
        match action {
            DebugAction::Restart | DebugAction::Stop => self.live() && self.phase != Phase::Ending,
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
        if self.phase != Phase::Stopped {
            return None;
        }
        let session = self.selected_session()?;
        let frame = session
            .frames
            .get(&self.stopped_thread(session.id)?)?
            .first()?;
        Some((
            PathBuf::from(frame.source.as_ref()?.path.as_ref()?),
            frame.line,
        ))
    }

    pub fn verified(&self, path: &Path, enabled_index: usize) -> Option<bool> {
        self.breakpoint(path, enabled_index).map(|row| row.verified)
    }

    pub fn resolved_line(&self, path: &Path, enabled_index: usize) -> Option<u32> {
        self.breakpoint(path, enabled_index)?.line
    }

    pub fn console(&self) -> impl Iterator<Item = &OutputEntry> {
        self.console.iter()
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

    fn stopped_thread(&self, id: SessionId) -> Option<i64> {
        let session = self.state.session(id)?;
        let stopped = session.stopped.as_ref()?;
        stopped
            .thread_id
            .or_else(|| session.threads.first().map(|t| t.id))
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

    fn breakpoint(&self, path: &Path, index: usize) -> Option<&Breakpoint> {
        if !self.live() || self.dirty_paths.contains(path) {
            return None;
        }
        self.state
            .sessions
            .iter()
            .filter(|session| !session.ended)
            .filter_map(|session| session.breakpoints.get(path)?.get(index))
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
            breakpoints: vec![
                ("/project/app.js".into(), vec![2, 4]),
                ("/project/lib.js".into(), vec![6]),
            ],
        }
    }

    fn running() -> DebugController {
        let mut controller = DebugController::default();
        controller.launch(request());
        controller.reply(DebugReply::Started);
        controller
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
        expected.breakpoints = vec![("/project/lib.js".into(), vec![9])];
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
                    lines: vec![]
                },
                DebugCommand::SetBreakpoints {
                    path: "/project/lib.js".into(),
                    lines: vec![8]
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
        for (session, text) in [(ROOT, "first"), (CHILD, "second"), (ROOT, "third")] {
            controller.event(&SessionEvent::Output {
                session,
                category: OutputCategory::Stdout,
                text: text.into(),
                source: None,
                line: None,
            });
        }
        assert_eq!(
            controller
                .console()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "second", "third"]
        );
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
}
