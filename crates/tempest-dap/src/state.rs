use crate::event::{EndReason, OutputCategory, SessionEvent, SessionId};
use crate::protocol::{
    Breakpoint, Capabilities, EvaluateResult, Scope, StackFrame, Thread, Variable,
};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

pub const MAX_OUTPUT_ENTRIES: usize = 10_000;
const MAX_EVALUATION_ENTRIES: usize = MAX_OUTPUT_ENTRIES;

#[derive(Clone, Debug, PartialEq)]
pub struct Stopped {
    pub thread_id: Option<i64>,
    pub reason: String,
    pub description: Option<String>,
    pub hit_breakpoint_ids: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Evaluation {
    pub expression: String,
    pub result: Result<EvaluateResult, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputEntry {
    pub category: OutputCategory,
    pub text: String,
    pub source: Option<PathBuf>,
    pub line: Option<u32>,
    pub variables_reference: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionState {
    pub id: SessionId,
    pub parent: Option<SessionId>,
    pub name: String,
    pub ended: bool,
    pub exit_code: Option<i64>,
    pub threads: Vec<Thread>,
    pub stopped: Option<Stopped>,
    pub stop_generation: u64,
    pub frames: BTreeMap<i64, Vec<StackFrame>>,
    pub scopes: BTreeMap<i64, Vec<Scope>>,
    pub variables: BTreeMap<i64, Vec<Variable>>,
    pub evaluations: VecDeque<Evaluation>,
    pub breakpoints: BTreeMap<PathBuf, Vec<Breakpoint>>,
    pub output: VecDeque<OutputEntry>,
    pub capabilities: Capabilities,
}

impl SessionState {
    fn new(id: SessionId, parent: Option<SessionId>, name: String) -> Self {
        Self {
            id,
            parent,
            name,
            ended: false,
            exit_code: None,
            threads: Vec::new(),
            stopped: None,
            stop_generation: 0,
            frames: BTreeMap::new(),
            scopes: BTreeMap::new(),
            variables: BTreeMap::new(),
            evaluations: VecDeque::new(),
            breakpoints: BTreeMap::new(),
            output: VecDeque::new(),
            capabilities: Capabilities::default(),
        }
    }

    fn clear_inspection(&mut self) {
        self.frames.clear();
        self.scopes.clear();
        self.variables.clear();
    }

    fn resume(&mut self) {
        self.stopped = None;
        self.clear_inspection();
    }

    fn end(&mut self) {
        self.ended = true;
        self.resume();
        self.threads.clear();
    }

    fn is_stopped_thread(&self, thread_id: i64) -> bool {
        self.stopped.as_ref().and_then(|stop| stop.thread_id) == Some(thread_id)
    }

    fn change_breakpoint(&mut self, reason: &str, breakpoint: &Breakpoint) {
        if reason == "removed" {
            if let Some(id) = breakpoint.id {
                self.breakpoints.retain(|_, list| {
                    list.retain(|entry| entry.id != Some(id));
                    !list.is_empty()
                });
            }
            return;
        }
        if let Some(id) = breakpoint.id
            && let Some(entry) = self
                .breakpoints
                .values_mut()
                .flatten()
                .find(|entry| entry.id == Some(id))
        {
            *entry = breakpoint.clone();
        } else if let Some(path) = breakpoint
            .source
            .as_ref()
            .and_then(|source| source.path.as_ref())
        {
            self.breakpoints
                .entry(PathBuf::from(path))
                .or_default()
                .push(breakpoint.clone());
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DebugState {
    pub sessions: Vec<SessionState>,
    pub ended: Option<EndReason>,
}

impl DebugState {
    pub fn new() -> Self {
        Self {
            sessions: vec![SessionState::new(SessionId::ROOT, None, String::new())],
            ended: None,
        }
    }

    pub fn session(&self, id: SessionId) -> Option<&SessionState> {
        self.sessions.iter().find(|session| session.id == id)
    }

    fn session_mut(&mut self, id: SessionId) -> Option<&mut SessionState> {
        self.sessions.iter_mut().find(|session| session.id == id)
    }

    pub fn apply(&mut self, event: &SessionEvent) {
        if self.ended.is_some() {
            return;
        }

        use SessionEvent::*;
        let id = match event {
            ChildStarted {
                session,
                parent,
                name,
            } => {
                if self.session(*session).is_none() {
                    self.sessions
                        .push(SessionState::new(*session, Some(*parent), name.clone()));
                }
                return;
            }
            Ended { reason } => {
                self.ended = Some(reason.clone());
                for session in &mut self.sessions {
                    session.end();
                }
                return;
            }
            AdapterLog { .. } | ConsoleEvaluation { .. } => return,
            ChildEnded { session }
            | Thread { session, .. }
            | Stopped { session, .. }
            | Continued { session, .. }
            | Breakpoints { session, .. }
            | BreakpointsRevision { session, .. }
            | BreakpointChanged { session, .. }
            | Output { session, .. }
            | Capabilities { session, .. }
            | Exited { session, .. } => *session,
        };
        let Some(state) = self.session_mut(id) else {
            return;
        };
        match event {
            ChildEnded { .. } => state.end(),
            Thread {
                thread_id, started, ..
            } => {
                if *started {
                    if !state.threads.iter().any(|thread| thread.id == *thread_id) {
                        state.threads.push(crate::protocol::Thread {
                            id: *thread_id,
                            name: String::new(),
                        });
                    }
                } else {
                    state.threads.retain(|thread| thread.id != *thread_id);
                    if state.is_stopped_thread(*thread_id) {
                        state.resume();
                    }
                }
            }
            Stopped {
                thread_id,
                reason,
                description,
                hit_breakpoint_ids,
                ..
            } => {
                state.stop_generation += 1;
                state.clear_inspection();
                state.stopped = Some(crate::state::Stopped {
                    thread_id: *thread_id,
                    reason: reason.clone(),
                    description: description.clone(),
                    hit_breakpoint_ids: hit_breakpoint_ids.clone(),
                });
            }
            Continued {
                thread_id,
                all_threads_continued,
                ..
            } => {
                if *all_threads_continued || state.is_stopped_thread(*thread_id) {
                    state.resume();
                }
            }
            Breakpoints {
                source,
                breakpoints,
                ..
            }
            | BreakpointsRevision {
                source,
                breakpoints,
                ..
            } => {
                if breakpoints.is_empty() {
                    state.breakpoints.remove(source);
                } else {
                    let breakpoints = breakpoints
                        .iter()
                        .map(|breakpoint| {
                            if !breakpoint.verified
                                && let Some(id) = breakpoint.id
                                && let Some(verified) = state
                                    .breakpoints
                                    .values()
                                    .flatten()
                                    .find(|entry| entry.id == Some(id) && entry.verified)
                            {
                                return verified.clone();
                            }
                            breakpoint.clone()
                        })
                        .collect();
                    state.breakpoints.insert(source.clone(), breakpoints);
                }
            }
            BreakpointChanged {
                reason, breakpoint, ..
            } => state.change_breakpoint(reason, breakpoint),
            Output {
                category,
                text,
                source,
                line,
                variables_reference,
                ..
            } => {
                state.output.push_back(OutputEntry {
                    category: category.clone(),
                    text: text.clone(),
                    source: source.clone(),
                    line: *line,
                    variables_reference: *variables_reference,
                });
                if state.output.len() > MAX_OUTPUT_ENTRIES {
                    state.output.pop_front();
                }
            }
            Exited { exit_code, .. } => state.exit_code = Some(*exit_code),
            Capabilities { capabilities, .. } => state.capabilities = capabilities.clone(),
            ChildStarted { .. } | Ended { .. } | AdapterLog { .. } | ConsoleEvaluation { .. } => {}
        }
    }

    pub fn set_threads(&mut self, session: SessionId, threads: Vec<Thread>) {
        if let Some(state) = self.session_mut(session).filter(|state| !state.ended) {
            state.threads = threads;
        }
    }

    fn stopped_session(
        &mut self,
        session: SessionId,
        generation: u64,
    ) -> Option<&mut SessionState> {
        self.session_mut(session)
            .filter(|state| state.stopped.is_some() && state.stop_generation == generation)
    }

    pub fn set_frames(
        &mut self,
        session: SessionId,
        generation: u64,
        thread_id: i64,
        frames: Vec<StackFrame>,
    ) {
        if let Some(state) = self.stopped_session(session, generation) {
            state.frames.insert(thread_id, frames);
        }
    }

    pub fn set_scopes(
        &mut self,
        session: SessionId,
        generation: u64,
        frame_id: i64,
        scopes: Vec<Scope>,
    ) {
        if let Some(state) = self.stopped_session(session, generation) {
            state.scopes.insert(frame_id, scopes);
        }
    }

    pub fn set_variables(
        &mut self,
        session: SessionId,
        generation: u64,
        reference: i64,
        variables: Vec<Variable>,
    ) {
        if let Some(state) = self.stopped_session(session, generation) {
            state.variables.insert(reference, variables);
        }
    }

    pub fn push_evaluation(&mut self, session: SessionId, evaluation: Evaluation) {
        if let Some(state) = self.session_mut(session) {
            state.evaluations.push_back(evaluation);
            if state.evaluations.len() > MAX_EVALUATION_ENTRIES {
                state.evaluations.pop_front();
            }
        }
    }
}

impl Default for DebugState {
    fn default() -> Self {
        Self::new()
    }
}
