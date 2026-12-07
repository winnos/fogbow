use fogbow_dap::protocol::{SourceBreakpoint, StackFrame};
use fogbow_dap::{
    AttachConfig, DebugState, EndReason, JS_DEBUG_ENV, JsDebug, LaunchConfig, LaunchTarget,
    Session, SessionEvent, SessionId, js_debug_env, locate,
};
use fogbow_process::{Event, ExitStatus, Running, Spec, find_executable, spawn};
use fogbow_project::TrustStore;
use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

const EVENT_TIMEOUT: Duration = Duration::from_secs(20);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const ADAPTER_HELP: &str = "run scripts/prepare-js-debug.sh and export FOGBOW_JS_DEBUG";

fn prerequisites(test: &str) -> Option<(JsDebug, OsString)> {
    let support = env::home_dir()
        .map(|home| {
            use fogbow_project::migration::{legacy_support_root, support_root};
            let current = support_root(&home);
            if current.exists() {
                current
            } else {
                legacy_support_root(&home)
            }
        })
        .unwrap_or_default();
    let js_debug = match locate_adapter(&support) {
        Ok(js_debug) => js_debug,
        Err(error) => {
            writeln!(
                io::stderr().lock(),
                "skipped: {test}: {error}; {ADAPTER_HELP}"
            )
            .unwrap();
            return None;
        }
    };
    let path = env::var_os("PATH").unwrap_or_default();
    if find_executable(OsStr::new("node"), &path).is_none() {
        writeln!(
            io::stderr().lock(),
            "skipped: {test}: node is not on PATH; {ADAPTER_HELP}"
        )
        .unwrap();
        return None;
    }
    Some((js_debug, path))
}

fn locate_adapter(support: &Path) -> Result<JsDebug, fogbow_dap::LocateError> {
    locate(None, js_debug_env().as_deref(), support)
}

#[test]
fn real_adapter_lookup_accepts_the_legacy_variable() {
    const LEGACY_ADAPTER_ENV: &str = "TEMPEST_JS_DEBUG";
    const CHILD: &str = "FOGBOW_TEST_LEGACY_ADAPTER";
    if let Some(root) = env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let adapter = locate_adapter(&root.join("support")).unwrap();
        assert_eq!(adapter.directory, root.join("adapter"));
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let adapter = root.path().join("adapter/src");
    std::fs::create_dir_all(&adapter).unwrap();
    std::fs::File::create(adapter.join("dapDebugServer.js")).unwrap();
    let output = std::process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "real::real_adapter_lookup_accepts_the_legacy_variable",
        ])
        .env_remove(JS_DEBUG_ENV)
        .env(LEGACY_ADAPTER_ENV, adapter.parent().unwrap())
        .env(CHILD, root.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("1 passed"), "{stdout}");
    assert!(output.status.success(), "{stdout}");
}

struct Project {
    root: PathBuf,
    trust: TrustStore,
    _support: tempfile::TempDir,
}

impl Project {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/node-debuggee")
            .canonicalize()
            .unwrap();
        let support = tempfile::tempdir().unwrap();
        let mut trust = TrustStore::load(support.path());
        trust.trust(&root).unwrap();
        Self {
            root,
            trust,
            _support: support,
        }
    }

    fn launch(
        &self,
        js_debug: &JsDebug,
        path: &OsStr,
        program: &Path,
        breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
    ) -> (Session, EventTrace) {
        let (session, events) = Session::launch(
            js_debug,
            LaunchConfig {
                project_root: &self.root,
                target: LaunchTarget::Program(program),
                args: &[],
                cwd: &self.root,
                stop_on_entry: false,
                path_env: path,
                breakpoints,
                exception_filters: Vec::new(),
            },
            &self.trust,
        )
        .unwrap();
        (session, EventTrace::new(events))
    }
}

struct EventTrace {
    events: Receiver<SessionEvent>,
    state: DebugState,
    seen: Vec<SessionEvent>,
}

impl EventTrace {
    fn new(events: Receiver<SessionEvent>) -> Self {
        Self {
            events,
            state: DebugState::new(),
            seen: Vec::new(),
        }
    }

    fn wait_for(
        &mut self,
        timeout: Duration,
        description: &str,
        mut predicate: impl FnMut(&SessionEvent, &DebugState) -> bool,
    ) -> SessionEvent {
        let deadline = Instant::now() + timeout;
        loop {
            let event = deadline
                .checked_duration_since(Instant::now())
                .ok_or(RecvTimeoutError::Timeout)
                .and_then(|remaining| self.events.recv_timeout(remaining))
                .unwrap_or_else(|error| {
                    panic!(
                        "waiting for {description}: {error}; events: {:#?}",
                        self.seen
                    )
                });
            self.state.apply(&event);
            self.seen.push(event.clone());
            if predicate(&event, &self.state) {
                return event;
            }
        }
    }

    fn stopped(&mut self, id: SessionId, reason: Option<&str>) -> (i64, String) {
        let SessionEvent::Stopped {
            thread_id: Some(thread_id),
            reason,
            ..
        } = self.wait_for(EVENT_TIMEOUT, reason.unwrap_or("stop"), |event, _| {
            matches!(
                event, SessionEvent::Stopped { session, thread_id: Some(_), reason: actual, .. }
                    if *session == id && reason.is_none_or(|reason| reason == actual)
            )
        })
        else {
            unreachable!("the predicate selects a stopped thread")
        };
        (thread_id, reason)
    }

    fn child(&mut self) -> SessionId {
        let SessionEvent::ChildStarted { session, .. } = self.wait_for(EVENT_TIMEOUT, "child start", |event, _| {
            matches!(event, SessionEvent::ChildStarted { session, .. } if *session != SessionId::ROOT)
        }) else { unreachable!("the predicate selects a child") };
        session
    }

    fn ended(&mut self, expected: EndReason) {
        let event = self.wait_for(EVENT_TIMEOUT, "session end", |event, _| {
            matches!(event, SessionEvent::Ended { .. })
        });
        assert_eq!(
            event,
            SessionEvent::Ended {
                reason: expected.clone()
            },
            "events: {:#?}",
            self.seen
        );
        assert_eq!(self.state.ended, Some(expected));
        assert_eq!(
            self.events.recv_timeout(REQUEST_TIMEOUT),
            Err(RecvTimeoutError::Disconnected)
        );
    }
}

fn top_frame(session: &Session, id: SessionId, thread: i64, trace: &mut EventTrace) -> StackFrame {
    let generation = trace.state.session(id).unwrap().stop_generation;
    let frames = session
        .stack_trace(id, thread)
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    let frame = frames
        .first()
        .unwrap_or_else(|| panic!("no stack frames; events: {:#?}", trace.seen))
        .clone();
    trace.state.set_frames(id, generation, thread, frames);
    frame
}

#[test]
fn launch_stops_on_a_conditional_breakpoint_and_reads_state() {
    let Some((js_debug, path)) =
        prerequisites("launch_stops_on_a_conditional_breakpoint_and_reads_state")
    else {
        return;
    };
    let project = Project::new();
    let program = project.root.join("app.js");
    let logpoint = SourceBreakpoint {
        log_message: Some("total is {total}".into()),
        ..SourceBreakpoint::line(9)
    };
    let conditional = SourceBreakpoint {
        condition: Some("b === 1".into()),
        ..SourceBreakpoint::line(2)
    };
    let (session, mut trace) = project.launch(
        &js_debug,
        &path,
        &program,
        vec![(program.clone(), vec![conditional, logpoint.clone()])],
    );
    let child = trace.child();
    let (thread, _) = trace.stopped(child, Some("breakpoint"));

    let verified = |state: &DebugState| {
        state
            .session(child)
            .and_then(|child| child.breakpoints.get(&program))
            .is_some_and(|breakpoints| {
                breakpoints
                    .iter()
                    .any(|breakpoint| breakpoint.verified && breakpoint.line == Some(2))
            })
    };
    if !verified(&trace.state) {
        trace.wait_for(
            Duration::from_secs(5),
            "verified line-2 breakpoint",
            |_, state| verified(state),
        );
    }

    let threads = session.threads(child).wait(REQUEST_TIMEOUT).unwrap();
    assert!(!threads.is_empty());
    trace.state.set_threads(child, threads);
    let frame = top_frame(&session, child, thread, &mut trace);
    assert_eq!(frame.line, 2);
    assert!(
        frame
            .source
            .and_then(|source| source.path)
            .is_some_and(|path| Path::new(&path).ends_with("app.js"))
    );
    let generation = trace.state.session(child).unwrap().stop_generation;
    let scopes = session
        .scopes(child, frame.id)
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    let reference = scopes
        .first()
        .expect("no scopes at breakpoint")
        .variables_reference;
    trace.state.set_scopes(child, generation, frame.id, scopes);
    let generation = trace.state.session(child).unwrap().stop_generation;
    let variables = session
        .variables(child, reference)
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    for (name, value) in [("a", "0"), ("b", "1")] {
        assert!(
            variables
                .iter()
                .any(|variable| variable.name == name && variable.value == value),
            "{variables:#?}"
        );
    }
    trace
        .state
        .set_variables(child, generation, reference, variables);
    let expression = "a + b";
    let result = session
        .evaluate(child, Some(frame.id), expression)
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    assert_eq!(result.result, "1");
    trace.state.push_evaluation(
        child,
        fogbow_dap::Evaluation {
            expression: expression.into(),
            result: Ok(result),
        },
    );

    session.next(child, thread).wait(REQUEST_TIMEOUT).unwrap();
    let (thread, _) = trace.stopped(child, Some("step"));
    let frame = top_frame(&session, child, thread, &mut trace);
    assert_eq!(frame.line, 3, "events: {:#?}", trace.seen);
    session
        .step_out(child, thread)
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    let (thread, _) = trace.stopped(child, None);
    let frame = top_frame(&session, child, thread, &mut trace);
    assert!(
        frame.line >= 6,
        "stepOut stopped at {frame:?}; events: {:#?}",
        trace.seen
    );
    session
        .step_in(child, thread)
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    let (thread, _) = trace.stopped(child, Some("step"));

    session.set_breakpoints(&program, vec![logpoint]).unwrap();
    session
        .continue_(child, thread)
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    let (mut stdout, mut log) = (false, false);
    trace.wait_for(
        EVENT_TIMEOUT,
        "debuggee stdout and interpolated logpoint",
        |event, _| {
            if let SessionEvent::Output { text, .. } = event {
                stdout |= text.contains("total 3");
                log |= text.contains("total is 3");
            }
            stdout && log
        },
    );
    trace.ended(EndReason::Terminated);
}

#[test]
fn conditional_logpoints_log_only_when_true_without_stopping() {
    let Some((js_debug, path)) =
        prerequisites("conditional_logpoints_log_only_when_true_without_stopping")
    else {
        return;
    };
    let project = Project::new();
    let program = project.root.join("conditional-logpoints.js");
    let rows = vec![
        SourceBreakpoint {
            condition: Some("false".into()),
            log_message: Some("unexpected logpoint".into()),
            ..SourceBreakpoint::line(2)
        },
        SourceBreakpoint {
            condition: Some("true".into()),
            log_message: Some(
                r#"conditional total is {({value: total}).value} at 100% {"\u007B"}"#.into(),
            ),
            ..SourceBreakpoint::line(3)
        },
    ];
    let (_session, mut trace) =
        project.launch(&js_debug, &path, &program, vec![(program.clone(), rows)]);
    let mut logged = false;
    let mut ran = false;
    let event = trace.wait_for(
        EVENT_TIMEOUT,
        "program termination",
        |event, _| match event {
            SessionEvent::Stopped { .. } | SessionEvent::Ended { .. } => true,
            SessionEvent::Output { text, .. } => {
                assert!(!text.contains("unexpected logpoint"), "{text}");
                logged |= text.contains("conditional total is 3 at 100% {");
                ran |= text.contains("program finished");
                false
            }
            _ => false,
        },
    );
    assert_eq!(
        event,
        SessionEvent::Ended {
            reason: EndReason::Terminated
        },
        "conditional logpoint interrupted the program"
    );
    assert!(logged && ran, "events: {:#?}", trace.seen);
}

#[test]
fn pause_stops_a_running_program_and_disconnect_ends_it() {
    let Some((js_debug, path)) =
        prerequisites("pause_stops_a_running_program_and_disconnect_ends_it")
    else {
        return;
    };
    let project = Project::new();
    let (session, mut trace) =
        project.launch(&js_debug, &path, &project.root.join("loop.js"), Vec::new());
    let child = trace.child();
    let SessionEvent::Thread { thread_id, .. } = trace.wait_for(EVENT_TIMEOUT, "running child thread", |event, _| {
        matches!(event, SessionEvent::Thread { session, started: true, .. } if *session == child)
    }) else { unreachable!("the predicate selects a started thread") };
    trace.wait_for(
        EVENT_TIMEOUT,
        "loop.js startup marker",
        |event, _| matches!(event, SessionEvent::Output { text, .. } if text.contains("looping")),
    );
    session
        .pause(child, thread_id)
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    let (thread, _) = trace.stopped(child, Some("pause"));
    let frame = top_frame(&session, child, thread, &mut trace);
    let result = session
        .evaluate(child, Some(frame.id), "ticks")
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    assert!(
        result.result.parse::<i64>().is_ok(),
        "{result:#?}; events: {:#?}",
        trace.seen
    );
    session.disconnect().unwrap();
    trace.ended(EndReason::Disconnected);
}

fn inspector_port(process: &Running) -> u16 {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut stderr = Vec::new();
    loop {
        match process
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Event::Stderr(bytes)) => {
                stderr.extend(bytes);
                let text = String::from_utf8_lossy(&stderr);
                if let Some((_, address)) = text.split_once("Debugger listening on ws://127.0.0.1:")
                    && let Some((port, _)) = address.split_once('/')
                {
                    return port.parse().unwrap();
                }
            }
            Ok(Event::Stdout(_)) => {}
            result => panic!(
                "inspector did not listen: {result:?}; stderr: {}",
                String::from_utf8_lossy(&stderr)
            ),
        }
    }
}

#[test]
fn attach_reaches_a_breakpoint_in_a_running_process() {
    let Some((js_debug, path)) = prerequisites("attach_reaches_a_breakpoint_in_a_running_process")
    else {
        return;
    };
    let project = Project::new();
    let program = project.root.join("app.js");
    let node = find_executable(OsStr::new("node"), &path).unwrap();
    let debuggee = spawn(&Spec {
        program: node,
        args: vec![
            "--inspect-brk=127.0.0.1:0".into(),
            program.clone().into_os_string(),
        ],
        cwd: project.root.clone(),
        env: vec![("PATH".into(), path.clone())],
        env_remove: Vec::new(),
    })
    .unwrap();
    let port = inspector_port(&debuggee);
    let (session, events) = Session::attach(
        &js_debug,
        AttachConfig {
            project_root: &project.root,
            host: "127.0.0.1",
            port,
            path_env: &path,
            breakpoints: vec![(program, vec![SourceBreakpoint::line(3)])],
            exception_filters: Vec::new(),
        },
        &project.trust,
    )
    .unwrap();
    let mut trace = EventTrace::new(events);
    let child = trace.child();
    let (mut thread, mut reason) = trace.stopped(child, None);
    for _ in 0..3 {
        if reason == "breakpoint" {
            break;
        }
        session
            .continue_(child, thread)
            .wait(REQUEST_TIMEOUT)
            .unwrap();
        (thread, reason) = trace.stopped(child, None);
    }
    assert_eq!(reason, "breakpoint", "events: {:#?}", trace.seen);
    let frame = top_frame(&session, child, thread, &mut trace);
    assert_eq!(frame.line, 3);
    assert_eq!(
        session
            .evaluate(child, Some(frame.id), "sum")
            .wait(REQUEST_TIMEOUT)
            .unwrap()
            .result,
        "0"
    );
    session.disconnect().unwrap();
    trace.ended(EndReason::Disconnected);

    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut stdout = Vec::new();
    loop {
        match debuggee
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Event::Stdout(bytes)) => stdout.extend(bytes),
            Ok(Event::Stderr(_)) => {}
            Ok(Event::Exited(status)) => {
                assert_eq!(status, ExitStatus::Code(0));
                break;
            }
            Err(error) => panic!(
                "debuggee did not exit: {error}; stdout: {}",
                String::from_utf8_lossy(&stdout)
            ),
        }
    }
    assert!(String::from_utf8_lossy(&stdout).contains("total 3"));
}

#[test]
fn launch_without_js_debug_reports_where_it_looked() {
    let support = tempfile::tempdir().unwrap();
    let expected = support.path().join("js-debug/src/dapDebugServer.js");
    let error = locate(None, None, support.path()).unwrap_err();
    let fogbow_dap::LocateError::NotFound { checked } = &error;
    assert_eq!(checked, std::slice::from_ref(&expected));
    assert!(error.to_string().contains(expected.to_str().unwrap()));
    assert!(error.to_string().contains(JS_DEBUG_ENV));
}

fn line_breakpoint(line: u32) -> SourceBreakpoint {
    SourceBreakpoint::line(line)
}

#[test]
fn step_in_enters_the_callee_step_out_returns_and_a_bad_evaluate_fails() {
    let Some((js_debug, path)) =
        prerequisites("step_in_enters_the_callee_step_out_returns_and_a_bad_evaluate_fails")
    else {
        return;
    };
    let project = Project::new();
    let program = project.root.join("app.js");
    let (session, mut trace) = project.launch(
        &js_debug,
        &path,
        &program,
        vec![(program.clone(), vec![line_breakpoint(7)])],
    );
    let child = trace.child();
    let (thread, _) = trace.stopped(child, Some("breakpoint"));
    let verified = |state: &DebugState| {
        state
            .session(child)
            .and_then(|child| child.breakpoints.get(&program))
            .is_some_and(|breakpoints| {
                breakpoints
                    .iter()
                    .any(|breakpoint| breakpoint.verified && breakpoint.line == Some(7))
            })
    };
    if !verified(&trace.state) {
        trace.wait_for(
            Duration::from_secs(5),
            "verified line-7 breakpoint",
            |_, state| verified(state),
        );
    }
    let frame = top_frame(&session, child, thread, &mut trace);
    assert_eq!(frame.line, 7);
    assert!(!frame.name.ends_with("add"), "{frame:?}");

    match session
        .evaluate(child, Some(frame.id), "noSuchName")
        .wait(REQUEST_TIMEOUT)
    {
        Err(fogbow_dap::RequestError::Failed { command, message }) => {
            assert_eq!(command, "evaluate");
            assert!(message.contains("noSuchName"), "{message}");
        }
        other => panic!("expected a failed evaluate, got {other:?}"),
    }

    session
        .step_in(child, thread)
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    let (thread, _) = trace.stopped(child, Some("step"));
    let frame = top_frame(&session, child, thread, &mut trace);
    assert_eq!(frame.line, 2, "stepIn stopped at {frame:?}");
    assert!(frame.name.ends_with("add"), "{frame:?}");
    let caller_depth = session
        .stack_trace(child, thread)
        .wait(REQUEST_TIMEOUT)
        .unwrap()
        .len();

    session
        .step_out(child, thread)
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    let (thread, _) = trace.stopped(child, Some("step"));
    let frames = session
        .stack_trace(child, thread)
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    let frame = frames.first().expect("no frames after stepOut").clone();
    assert!(
        (6..=7).contains(&frame.line),
        "stepOut stopped at {frame:?}"
    );
    assert!(!frame.name.ends_with("add"), "{frame:?}");
    assert_eq!(frames.len() + 1, caller_depth, "{frames:#?}");

    session.disconnect().unwrap();
    trace.ended(EndReason::Disconnected);
}

#[test]
fn killing_the_adapter_mid_session_ends_the_session_and_fails_requests() {
    let Some((js_debug, path)) =
        prerequisites("killing_the_adapter_mid_session_ends_the_session_and_fails_requests")
    else {
        return;
    };
    let wrapper_dir = tempfile::tempdir().unwrap();
    let pid_file = wrapper_dir.path().join("adapter.pid");
    let wrapper = wrapper_dir.path().join("server.js");
    std::fs::write(
        &wrapper,
        format!(
            "require('fs').writeFileSync({:?}, String(process.pid));\nrequire({:?});\n",
            pid_file.to_str().unwrap(),
            js_debug.server.to_str().unwrap()
        ),
    )
    .unwrap();
    let wrapped = JsDebug {
        directory: js_debug.directory.clone(),
        server: wrapper,
    };
    let project = Project::new();
    let program = project.root.join("app.js");
    let (session, mut trace) = project.launch(
        &wrapped,
        &path,
        &program,
        vec![(program.clone(), vec![line_breakpoint(2)])],
    );
    let child = trace.child();
    let (thread, _) = trace.stopped(child, Some("breakpoint"));
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let status = std::process::Command::new("/bin/kill")
        .args(["-KILL", pid.trim()])
        .status()
        .unwrap();
    assert!(status.success());

    let event = trace.wait_for(EVENT_TIMEOUT, "session end", |event, _| {
        matches!(event, SessionEvent::Ended { .. })
    });
    let SessionEvent::Ended { reason } = event else {
        unreachable!("the predicate selects the end")
    };
    assert!(
        matches!(
            reason,
            EndReason::AdapterExited {
                code: None,
                signal: Some(9)
            } | EndReason::ConnectionClosed
        ),
        "{reason:?}; events: {:#?}",
        trace.seen
    );
    assert_eq!(trace.state.ended, Some(reason));
    assert_eq!(
        trace.events.recv_timeout(REQUEST_TIMEOUT),
        Err(RecvTimeoutError::Disconnected)
    );
    assert!(session.threads(child).wait(REQUEST_TIMEOUT).is_err());
    assert!(
        session
            .continue_(child, thread)
            .wait(REQUEST_TIMEOUT)
            .is_err()
    );
}

#[test]
fn real_npm_script_launch_stops_at_a_breakpoint_in_the_child_process() {
    const NAME: &str = "real_npm_script_launch_stops_at_a_breakpoint_in_the_child_process";
    let Some((js_debug, path)) = prerequisites(NAME) else {
        return;
    };
    if find_executable(OsStr::new("npm"), &path).is_none() {
        eprintln!("skipped: {NAME}: npm is not on PATH");
        return;
    }

    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    let program = root.join("app.js");
    std::fs::write(
        &program,
        include_str!("../../../../fixtures/node-debuggee/app.js"),
    )
    .unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"fogbow-debug-npm","scripts":{"start":"node app.js"}}"#,
    )
    .unwrap();
    std::fs::write(root.join(".npmrc"), "update-notifier=false\nfund=false\n").unwrap();
    let support = tempfile::tempdir().unwrap();
    let mut trust = TrustStore::load(support.path());
    trust.trust(&root).unwrap();

    let line = 2;
    let (session, events) = Session::launch(
        &js_debug,
        LaunchConfig {
            project_root: &root,
            target: LaunchTarget::Runtime {
                executable: "npm",
                args: &["run".into(), "start".into()],
            },
            args: &[],
            cwd: &root,
            stop_on_entry: false,
            path_env: &path,
            breakpoints: vec![(program.clone(), vec![line_breakpoint(line)])],
            exception_filters: Vec::new(),
        },
        &trust,
    )
    .unwrap();
    let mut trace = EventTrace::new(events);
    let stopped = trace.wait_for(EVENT_TIMEOUT, "npm script child breakpoint", |event, _| {
        matches!(event, SessionEvent::Stopped { reason, .. } if reason == "breakpoint")
            || matches!(event, SessionEvent::Ended { .. })
    });
    let SessionEvent::Stopped {
        session: child,
        thread_id: Some(thread),
        ..
    } = stopped
    else {
        panic!("npm script did not stop: {:#?}", trace.seen);
    };
    assert!(
        trace.seen.iter().any(|event| {
            matches!(event, SessionEvent::ChildStarted { session, .. } if *session == child)
        }),
        "{:#?}",
        trace.seen
    );
    let frame = top_frame(&session, child, thread, &mut trace);
    assert_eq!(frame.line, line, "{frame:?}; events: {:#?}", trace.seen);
    assert_eq!(
        frame.source.and_then(|source| source.path).as_deref(),
        program.to_str()
    );
    eprintln!("{NAME}: child {child:?} stopped at app.js:{line}");
    session.disconnect().unwrap();
    trace.ended(EndReason::Disconnected);
}

#[test]
fn a_hit_condition_stops_on_the_requested_hit() {
    let Some((js_debug, path)) = prerequisites("a_hit_condition_stops_on_the_requested_hit") else {
        return;
    };
    let project = Project::new();
    let program = project.root.join("app.js");
    let breakpoint = SourceBreakpoint {
        hit_condition: Some("2".into()),
        ..SourceBreakpoint::line(7)
    };
    let (session, mut trace) = project.launch(
        &js_debug,
        &path,
        &program,
        vec![(program.clone(), vec![breakpoint])],
    );
    let child = trace.child();
    let (thread, _) = trace.stopped(child, Some("breakpoint"));
    let frame = top_frame(&session, child, thread, &mut trace);
    let hit = session
        .evaluate(child, Some(frame.id), "i")
        .wait(REQUEST_TIMEOUT)
        .unwrap();
    assert_eq!((frame.line, hit.result.as_str()), (7, "1"));
    let capabilities = &trace.state.session(child).unwrap().capabilities;
    assert!(
        capabilities.conditional && capabilities.hit_conditional && capabilities.log_points,
        "{capabilities:?}"
    );
}

#[test]
fn the_uncaught_exception_filter_stops_on_the_throw() {
    let Some((js_debug, path)) = prerequisites("the_uncaught_exception_filter_stops_on_the_throw")
    else {
        return;
    };
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let program = root.join("throw.js");
    std::fs::write(
        &program,
        "try { throw new Error('caught'); } catch {}\nthrow new Error('uncaught');\n",
    )
    .unwrap();
    let support = tempfile::tempdir().unwrap();
    let mut trust = TrustStore::load(support.path());
    trust.trust(&root).unwrap();
    let (session, events) = Session::launch(
        &js_debug,
        LaunchConfig {
            project_root: &root,
            target: LaunchTarget::Program(&program),
            args: &[],
            cwd: &root,
            stop_on_entry: false,
            path_env: &path,
            breakpoints: Vec::new(),
            exception_filters: vec!["uncaught".into()],
        },
        &trust,
    )
    .unwrap();

    let mut trace = EventTrace::new(events);
    let child = trace.child();
    let stop = trace.wait_for(EVENT_TIMEOUT, "exception or session end", |event, _| {
        matches!(event, SessionEvent::Stopped { session, .. } if *session == child)
            || matches!(event, SessionEvent::Ended { .. })
    });
    let SessionEvent::Stopped {
        thread_id: Some(thread),
        reason,
        ..
    } = stop
    else {
        panic!("expected an uncaught exception stop, got {stop:?}");
    };
    assert_eq!(reason, "exception");
    let frame = top_frame(&session, child, thread, &mut trace);
    assert_eq!(frame.line, 2);
    assert_eq!(
        frame
            .source
            .and_then(|source| source.path)
            .map(PathBuf::from),
        Some(program)
    );

    let filters = &trace
        .state
        .session(child)
        .unwrap()
        .capabilities
        .exception_filters;
    assert!(
        filters
            .iter()
            .any(|filter| filter.filter == "all" && filter.label == "Caught Exceptions"),
        "{filters:?}"
    );
    assert!(
        filters
            .iter()
            .any(|filter| filter.filter == "uncaught" && filter.label == "Uncaught Exceptions"),
        "{filters:?}"
    );
}
