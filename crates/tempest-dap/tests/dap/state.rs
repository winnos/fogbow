use std::path::{Path, PathBuf};
use tempest_dap::protocol::{Breakpoint, Capabilities, Scope, StackFrame, Variable};
use tempest_dap::{
    DebugState, EndReason, MAX_OUTPUT_ENTRIES, OutputCategory, SessionEvent, SessionId,
};

const ROOT: SessionId = SessionId::ROOT;
const CHILD: SessionId = SessionId(1);
const SOURCE: &str = "/work/app.js";

fn child_started() -> SessionEvent {
    SessionEvent::ChildStarted {
        session: CHILD,
        parent: ROOT,
        name: "child".into(),
    }
}

#[test]
fn a_capabilities_event_is_stored_on_its_session() {
    let mut state = DebugState::new();
    state.apply(&child_started());
    let capabilities = Capabilities {
        log_points: true,
        ..Capabilities::default()
    };
    state.apply(&SessionEvent::Capabilities {
        session: CHILD,
        capabilities: capabilities.clone(),
    });
    assert_eq!(state.session(CHILD).unwrap().capabilities, capabilities);
    assert_eq!(
        state.session(ROOT).unwrap().capabilities,
        Capabilities::default()
    );
}

fn stopped(session: SessionId) -> SessionEvent {
    SessionEvent::Stopped {
        session,
        thread_id: Some(2),
        reason: "breakpoint".into(),
        description: None,
        hit_breakpoint_ids: vec![1],
        all_threads_stopped: true,
    }
}

fn continued(thread_id: i64, all_threads_continued: bool) -> SessionEvent {
    SessionEvent::Continued {
        session: ROOT,
        thread_id,
        all_threads_continued,
    }
}

fn breakpoint(id: i64, verified: bool) -> Breakpoint {
    Breakpoint {
        id: Some(id),
        verified,
        message: None,
        source: None,
        line: Some(3),
    }
}

fn breakpoints(breakpoints: Vec<Breakpoint>) -> SessionEvent {
    SessionEvent::Breakpoints {
        session: ROOT,
        source: PathBuf::from(SOURCE),
        breakpoints,
    }
}

fn output(session: SessionId, text: String) -> SessionEvent {
    SessionEvent::Output {
        session,
        category: OutputCategory::Stdout,
        text,
        source: None,
        line: None,
        variables_reference: 0,
    }
}

fn frames() -> Vec<StackFrame> {
    vec![StackFrame {
        id: 4,
        name: "frame".into(),
        source: None,
        line: 3,
        column: 1,
    }]
}

#[test]
fn new_state_has_only_the_root_session() {
    let state = DebugState::new();
    assert_eq!(state.sessions.len(), 1);
    let root = state.session(ROOT).unwrap();
    assert_eq!(root.parent, None);
    assert!(root.name.is_empty());
    assert!(!root.ended);
}

#[test]
fn child_started_then_ended() {
    let mut state = DebugState::new();
    state.apply(&child_started());
    state.apply(&child_started());
    state.apply(&stopped(CHILD));
    state.apply(&SessionEvent::Thread {
        session: CHILD,
        thread_id: 2,
        started: true,
    });
    let generation = state.session(CHILD).unwrap().stop_generation;
    state.set_frames(CHILD, generation, 2, frames());
    state.apply(&SessionEvent::ChildEnded { session: CHILD });
    assert_eq!(state.sessions.len(), 2);
    let child = state.session(CHILD).unwrap();
    assert_eq!(child.parent, Some(ROOT));
    assert_eq!(child.name, "child");
    assert!(
        child.ended
            && child.stopped.is_none()
            && child.threads.is_empty()
            && child.frames.is_empty()
    );
    assert!(!state.session(ROOT).unwrap().ended);
}

#[test]
fn stopped_then_continued_clears_frames_scopes_and_variables() {
    let mut state = DebugState::new();
    state.apply(&stopped(ROOT));
    let generation = state.session(ROOT).unwrap().stop_generation;
    state.set_frames(ROOT, generation, 2, frames());
    state.set_scopes(
        ROOT,
        generation,
        4,
        vec![Scope {
            name: "local".into(),
            variables_reference: 7,
            expensive: false,
        }],
    );
    state.set_variables(
        ROOT,
        generation,
        7,
        vec![Variable {
            name: "x".into(),
            value: "5".into(),
            type_name: None,
            variables_reference: 0,
        }],
    );
    let root = state.session(ROOT).unwrap();
    assert!(
        root.frames.contains_key(&2)
            && root.scopes.contains_key(&4)
            && root.variables.contains_key(&7)
    );
    state.apply(&continued(2, false));
    let root = state.session(ROOT).unwrap();
    assert!(
        root.stopped.is_none()
            && root.frames.is_empty()
            && root.scopes.is_empty()
            && root.variables.is_empty()
    );
}

#[test]
fn continued_for_another_thread_keeps_the_stop() {
    let mut state = DebugState::new();
    state.apply(&stopped(ROOT));
    state.apply(&continued(3, false));
    assert_eq!(
        state
            .session(ROOT)
            .unwrap()
            .stopped
            .as_ref()
            .unwrap()
            .thread_id,
        Some(2)
    );
    state.apply(&continued(3, true));
    assert!(state.session(ROOT).unwrap().stopped.is_none());
}

#[test]
fn breakpoint_changed_marks_a_breakpoint_verified() {
    let mut state = DebugState::new();
    state.apply(&breakpoints(vec![breakpoint(1, false)]));
    state.apply(&SessionEvent::BreakpointChanged {
        session: ROOT,
        reason: "changed".into(),
        breakpoint: breakpoint(1, true),
    });
    assert_eq!(
        state.session(ROOT).unwrap().breakpoints[Path::new(SOURCE)],
        [breakpoint(1, true)]
    );
}

#[test]
fn breakpoint_removed_drops_it() {
    let mut state = DebugState::new();
    state.apply(&breakpoints(vec![breakpoint(1, true), breakpoint(2, true)]));
    state.apply(&SessionEvent::BreakpointChanged {
        session: ROOT,
        reason: "removed".into(),
        breakpoint: breakpoint(1, true),
    });
    assert_eq!(
        state.session(ROOT).unwrap().breakpoints[Path::new(SOURCE)],
        [breakpoint(2, true)]
    );
}

#[test]
fn breakpoints_event_replaces_the_source_entry() {
    let mut state = DebugState::new();
    state.apply(&breakpoints(vec![breakpoint(1, true)]));
    state.apply(&breakpoints(vec![breakpoint(2, false)]));
    assert_eq!(
        state.session(ROOT).unwrap().breakpoints[Path::new(SOURCE)],
        [breakpoint(2, false)]
    );
    state.apply(&breakpoints(Vec::new()));
    assert!(state.session(ROOT).unwrap().breakpoints.is_empty());
}

#[test]
fn thread_exit_of_the_stopped_thread_clears_the_stop() {
    let mut state = DebugState::new();
    state.apply(&SessionEvent::Thread {
        session: ROOT,
        thread_id: 2,
        started: true,
    });
    state.apply(&stopped(ROOT));
    let generation = state.session(ROOT).unwrap().stop_generation;
    state.set_frames(ROOT, generation, 2, frames());
    state.apply(&SessionEvent::Thread {
        session: ROOT,
        thread_id: 2,
        started: false,
    });
    let root = state.session(ROOT).unwrap();
    assert!(root.threads.is_empty() && root.stopped.is_none() && root.frames.is_empty());
}

#[test]
fn output_entries_keep_the_variables_reference() {
    let mut state = DebugState::new();
    state.apply(&SessionEvent::Output {
        session: ROOT,
        category: OutputCategory::Console,
        text: String::new(),
        source: None,
        line: None,
        variables_reference: 7,
    });
    assert_eq!(
        state.session(ROOT).unwrap().output[0].variables_reference,
        7
    );
}

#[test]
fn output_is_capped_dropping_the_oldest() {
    let mut state = DebugState::new();
    for i in 0..=MAX_OUTPUT_ENTRIES {
        state.apply(&output(ROOT, i.to_string()));
    }
    let output = &state.session(ROOT).unwrap().output;
    assert_eq!(output.len(), MAX_OUTPUT_ENTRIES);
    assert_eq!(output.front().unwrap().text, "1");
    assert_eq!(output.back().unwrap().text, MAX_OUTPUT_ENTRIES.to_string());
}

#[test]
fn late_frames_after_continue_are_ignored() {
    let mut state = DebugState::new();
    state.apply(&stopped(ROOT));
    let generation = state.session(ROOT).unwrap().stop_generation;
    state.apply(&continued(2, false));
    state.set_frames(ROOT, generation, 2, frames());
    assert!(state.session(ROOT).unwrap().frames.is_empty());
}

#[test]
fn ended_marks_every_session_ended_and_ignores_later_events() {
    let mut state = DebugState::new();
    state.apply(&child_started());
    state.apply(&stopped(CHILD));
    state.apply(&SessionEvent::Ended {
        reason: EndReason::Terminated,
    });
    assert_eq!(state.ended, Some(EndReason::Terminated));
    assert!(
        state
            .sessions
            .iter()
            .all(|session| session.ended && session.stopped.is_none())
    );
    let ended = state.clone();
    state.apply(&output(CHILD, "late".into()));
    state.apply(&SessionEvent::Ended {
        reason: EndReason::Disconnected,
    });
    assert_eq!(state, ended);
}

#[test]
fn events_for_an_unknown_session_are_ignored() {
    let mut state = DebugState::new();
    state.apply(&stopped(CHILD));
    state.apply(&output(CHILD, "unexpected".into()));
    assert_eq!(state, DebugState::new());
}

#[test]
fn adapter_exit_reason_is_recorded() {
    let mut state = DebugState::new();
    let reason = EndReason::AdapterExited {
        code: Some(3),
        signal: None,
    };
    state.apply(&SessionEvent::Ended {
        reason: reason.clone(),
    });
    assert_eq!(state.ended, Some(reason));
}

#[test]
fn late_thread_list_cannot_repopulate_ended_sessions() {
    let mut state = DebugState::new();
    state.apply(&child_started());
    state.apply(&SessionEvent::ChildEnded { session: CHILD });
    state.set_threads(
        CHILD,
        vec![tempest_dap::protocol::Thread {
            id: 2,
            name: "late".into(),
        }],
    );
    assert!(state.session(CHILD).unwrap().threads.is_empty());

    state.apply(&SessionEvent::Ended {
        reason: EndReason::Terminated,
    });
    state.set_threads(
        ROOT,
        vec![tempest_dap::protocol::Thread {
            id: 2,
            name: "late".into(),
        }],
    );
    assert!(state.session(ROOT).unwrap().threads.is_empty());
}

#[test]
fn late_inspection_cannot_populate_a_new_stop() {
    let mut state = DebugState::new();
    state.apply(&stopped(ROOT));
    let previous = state.session(ROOT).unwrap().stop_generation;
    state.apply(&continued(2, true));
    state.apply(&stopped(ROOT));

    state.set_frames(ROOT, previous, 2, frames());
    state.set_scopes(ROOT, previous, 4, Vec::new());
    state.set_variables(ROOT, previous, 7, Vec::new());
    let root = state.session(ROOT).unwrap();
    assert!(root.frames.is_empty(), "stale frames were applied");
    assert!(root.scopes.is_empty(), "stale scopes were applied");
    assert!(root.variables.is_empty(), "stale variables were applied");
}

#[test]
fn a_provisional_response_preserves_event_verification_for_the_same_id() {
    let mut state = DebugState::new();
    let mut verified = breakpoint(1, true);
    verified.line = Some(8);
    state.apply(&breakpoints(vec![
        breakpoint(1, false),
        breakpoint(2, true),
    ]));
    state.apply(&SessionEvent::BreakpointChanged {
        session: ROOT,
        reason: "changed".into(),
        breakpoint: verified.clone(),
    });
    state.apply(&breakpoints(vec![
        breakpoint(1, false),
        breakpoint(3, false),
    ]));
    assert_eq!(
        state.session(ROOT).unwrap().breakpoints[Path::new(SOURCE)],
        [verified, breakpoint(3, false)]
    );
}

#[test]
fn evaluations_are_capped_dropping_the_oldest() {
    let mut state = DebugState::new();
    for i in 0..=MAX_OUTPUT_ENTRIES {
        state.push_evaluation(
            ROOT,
            tempest_dap::Evaluation {
                expression: i.to_string(),
                result: Err("evaluation failed".into()),
            },
        );
    }
    let evaluations = &state.session(ROOT).unwrap().evaluations;
    assert_eq!(evaluations.len(), MAX_OUTPUT_ENTRIES);
    assert_eq!(evaluations[0].expression, "1");
    assert_eq!(
        evaluations[MAX_OUTPUT_ENTRIES - 1].expression,
        MAX_OUTPUT_ENTRIES.to_string()
    );
}
