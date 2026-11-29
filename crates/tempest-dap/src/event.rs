use crate::protocol::{Breakpoint, Capabilities, EvaluateResult};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct SessionId(pub u32);

impl SessionId {
    pub const ROOT: SessionId = SessionId(0);
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum OutputCategory {
    Console,
    Stdout,
    Stderr,
    Other(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum EndReason {
    Terminated,
    Disconnected,
    ConnectionClosed,
    AdapterExited {
        code: Option<i32>,
        signal: Option<i32>,
    },
    StartFailed(String),
    Untrusted,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionEvent {
    ChildStarted {
        session: SessionId,
        parent: SessionId,
        name: String,
    },
    ChildEnded {
        session: SessionId,
    },
    Thread {
        session: SessionId,
        thread_id: i64,
        started: bool,
    },
    Stopped {
        session: SessionId,
        thread_id: Option<i64>,
        reason: String,
        description: Option<String>,
        hit_breakpoint_ids: Vec<i64>,
        all_threads_stopped: bool,
    },
    Continued {
        session: SessionId,
        thread_id: i64,
        all_threads_continued: bool,
    },
    Breakpoints {
        session: SessionId,
        source: PathBuf,
        breakpoints: Vec<Breakpoint>,
    },
    /// Reply to a source list sent with `Session::set_breakpoints_revisioned`.
    BreakpointsRevision {
        session: SessionId,
        source: PathBuf,
        revision: u64,
        breakpoints: Vec<Breakpoint>,
    },
    BreakpointChanged {
        session: SessionId,
        reason: String,
        breakpoint: Breakpoint,
    },
    Output {
        session: SessionId,
        category: OutputCategory,
        text: String,
        source: Option<PathBuf>,
        line: Option<u32>,
        variables_reference: i64,
    },
    Exited {
        session: SessionId,
        exit_code: i64,
    },
    AdapterLog {
        stderr: bool,
        text: String,
    },
    Ended {
        reason: EndReason,
    },
    Capabilities {
        session: SessionId,
        capabilities: Capabilities,
    },
    /// A console evaluation reply, delivered alongside output in reader order.
    ConsoleEvaluation {
        entry: u64,
        result: Result<EvaluateResult, String>,
    },
}
