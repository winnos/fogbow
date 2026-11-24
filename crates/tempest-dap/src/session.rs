use crate::connection::{Connection, Incoming};
use crate::protocol::{Breakpoint, SourceBreakpoint};
use crate::{EndReason, OutputCategory, RequestError, SessionEvent, SessionId};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;
use tempest_process::{Event as ProcessEvent, ExitStatus, Killer, ProcessError, Running};
use tempest_project::TrustStore;

pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
type Breakpoints = BTreeMap<PathBuf, Vec<SourceBreakpoint>>;

#[derive(Debug)]
pub enum SessionError {
    Untrusted,
    NodeNotFound,
    SocketPath,
    Adapter(String),
    AdapterTimeout,
    Process(ProcessError),
    Io(io::Error),
    Request(RequestError),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Project is not trusted"),
            Self::NodeNotFound => f.write_str("Node is not on PATH"),
            Self::SocketPath => f.write_str("Debug adapter socket path is too long"),
            Self::Adapter(message) => write!(f, "Debug adapter failed: {message}"),
            Self::AdapterTimeout => f.write_str("Debug adapter did not start listening in time"),
            Self::Process(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::Request(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Process(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::Request(error) => Some(error),
            _ => None,
        }
    }
}

pub(crate) struct Transport {
    pub connect: Box<dyn FnMut() -> io::Result<UnixStream> + Send>,
    pub process: Option<Running>,
    pub socket_dir: Option<tempfile::TempDir>,
}

pub(crate) struct Start {
    pub request: &'static str,
    pub arguments: Value,
    pub breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
    pub project_root: PathBuf,
    pub trust_directory: PathBuf,
}

struct Emitter {
    sender: Mutex<Option<mpsc::Sender<SessionEvent>>>,
}

impl Emitter {
    fn emit(&self, event: SessionEvent) {
        if let Some(sender) = self.sender.lock().unwrap().as_ref() {
            let _ = sender.send(event);
        }
    }

    fn end(&self, reason: EndReason) {
        if let Some(sender) = self.sender.lock().unwrap().take() {
            let _ = sender.send(SessionEvent::Ended { reason });
        }
    }
}

struct Shared {
    connections: Mutex<BTreeMap<SessionId, Arc<Connection>>>,
    breakpoints: Mutex<Breakpoints>,
    emitter: Emitter,
}

impl Shared {
    fn connection(&self, id: SessionId) -> Option<Arc<Connection>> {
        self.connections.lock().unwrap().get(&id).cloned()
    }
}

pub struct Session {
    incoming: mpsc::Sender<Incoming>,
}

impl Session {
    pub(crate) fn start(
        mut transport: Transport,
        start: Start,
    ) -> Result<(Self, mpsc::Receiver<SessionEvent>), SessionError> {
        let (incoming, receiver) = mpsc::channel();
        let root = (transport.connect)().map_err(SessionError::Io)?;
        let root =
            Connection::start(SessionId::ROOT, root, incoming.clone()).map_err(SessionError::Io)?;
        let killer = transport.process.as_ref().map(Running::killer);
        if let Some(running) = transport.process.take() {
            let incoming = incoming.clone();
            thread::Builder::new()
                .spawn(move || {
                    for event in running.events() {
                        if incoming.send(Incoming::Process(event)).is_err() {
                            break;
                        }
                    }
                })
                .map_err(SessionError::Io)?;
        }

        let (sender, events) = mpsc::channel();
        let shared = Arc::new(Shared {
            connections: Mutex::new(BTreeMap::from([(SessionId::ROOT, Arc::clone(&root))])),
            breakpoints: Mutex::new(start.breakpoints.into_iter().collect()),
            emitter: Emitter {
                sender: Mutex::new(Some(sender)),
            },
        });
        let supervisor = Supervisor {
            shared: Arc::clone(&shared),
            connect: transport.connect,
            killer: killer.clone(),
            socket_dir: transport.socket_dir,
            incoming: incoming.clone(),
            project_root: start.project_root,
            trust_directory: start.trust_directory,
            next_child: 1,
        };
        let supervisor = thread::Builder::new().spawn(move || supervisor.run(receiver));
        let supervisor = match supervisor {
            Ok(supervisor) => supervisor,
            Err(error) => {
                // Stop the adapter if its forwarder was already started.
                if let Some(killer) = killer {
                    killer.kill();
                }
                return Err(SessionError::Io(error));
            }
        };

        let result = handshake(
            &root,
            SessionId::ROOT,
            start.request,
            start.arguments,
            &shared.breakpoints.lock().unwrap(),
            &shared.emitter,
        );
        if let Err(error) = result {
            let _ = incoming.send(Incoming::End(EndReason::StartFailed(error.to_string())));
            let _ = supervisor.join();
            return Err(SessionError::Request(error));
        }
        Ok((Self { incoming }, events))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.incoming.send(Incoming::End(EndReason::Disconnected));
    }
}

struct Supervisor {
    shared: Arc<Shared>,
    connect: Box<dyn FnMut() -> io::Result<UnixStream> + Send>,
    killer: Option<Killer>,
    socket_dir: Option<tempfile::TempDir>,
    incoming: mpsc::Sender<Incoming>,
    project_root: PathBuf,
    trust_directory: PathBuf,
    next_child: u32,
}

impl Supervisor {
    fn run(mut self, receiver: mpsc::Receiver<Incoming>) {
        for incoming in receiver {
            if let Some(reason) = self.handle(incoming) {
                self.end(reason);
                break;
            }
        }
    }

    fn end(&mut self, reason: EndReason) {
        let connections = std::mem::take(&mut *self.shared.connections.lock().unwrap());
        for connection in connections.into_values() {
            connection.close();
        }
        if let Some(killer) = &self.killer {
            killer.kill();
        }
        self.socket_dir.take();
        self.shared.emitter.end(reason);
    }

    fn handle(&mut self, incoming: Incoming) -> Option<EndReason> {
        match incoming {
            Incoming::End(reason) => return Some(reason),
            Incoming::Event {
                session,
                event,
                body,
            } => {
                if self.shared.connection(session).is_none() {
                    return None;
                }
                if event == "terminated" {
                    if session == SessionId::ROOT {
                        return Some(EndReason::Terminated);
                    }
                    self.end_child(session);
                } else if let Some(event) = session_event(session, &event, &body) {
                    self.shared.emitter.emit(event);
                }
            }
            Incoming::Reverse {
                session,
                seq,
                command,
                arguments,
            } => {
                let connection = self.shared.connection(session)?;
                if command == "startDebugging" {
                    return self.start_child(&connection, session, seq, arguments);
                }
                let _ = connection.respond(seq, &command, false, Some("unsupported"));
            }
            Incoming::Reply {
                session,
                command,
                result: Err(message),
            } if matches!(command.as_str(), "launch" | "attach") => {
                if session == SessionId::ROOT {
                    return Some(EndReason::StartFailed(message));
                }
                self.end_child(session);
            }
            Incoming::Reply { .. } => {}
            Incoming::Closed { session } => {
                if session == SessionId::ROOT {
                    return Some(EndReason::ConnectionClosed);
                }
                self.end_child(session);
            }
            Incoming::Process(ProcessEvent::Stdout(bytes)) => self.adapter_log(false, &bytes),
            Incoming::Process(ProcessEvent::Stderr(bytes)) => self.adapter_log(true, &bytes),
            Incoming::Process(ProcessEvent::Exited(status)) => {
                let (code, signal) = match status {
                    ExitStatus::Code(code) => (Some(code), None),
                    ExitStatus::Signal(signal) => (None, Some(signal)),
                };
                return Some(EndReason::AdapterExited { code, signal });
            }
        }
        None
    }

    fn start_child(
        &mut self,
        parent_connection: &Connection,
        parent: SessionId,
        seq: i64,
        arguments: Value,
    ) -> Option<EndReason> {
        let command = "startDebugging";
        if !TrustStore::load(&self.trust_directory).is_trusted(&self.project_root) {
            let _ = parent_connection.respond(seq, command, false, Some("Project is not trusted"));
            return Some(EndReason::Untrusted);
        }
        let Some(request @ ("launch" | "attach")) = arguments["request"].as_str() else {
            let _ = parent_connection.respond(seq, command, false, Some("unsupported"));
            return None;
        };
        let configuration = arguments["configuration"].clone();
        if parent_connection.respond(seq, command, true, None).is_err() {
            return None;
        }

        // Lock order is breakpoints then connections. Keep replay and live edits serialized.
        let breakpoints = self.shared.breakpoints.lock().unwrap();
        let id = SessionId(self.next_child);
        self.next_child += 1;
        let connection = (self.connect)()
            .and_then(|stream| Connection::start(id, stream, self.incoming.clone()));
        match connection {
            Ok(connection) => {
                self.shared
                    .connections
                    .lock()
                    .unwrap()
                    .insert(id, Arc::clone(&connection));
                self.shared.emitter.emit(SessionEvent::ChildStarted {
                    session: id,
                    parent,
                    name: configuration["name"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                });
                if handshake(
                    &connection,
                    id,
                    request,
                    configuration,
                    &breakpoints,
                    &self.shared.emitter,
                )
                .is_err()
                {
                    self.end_child(id);
                }
            }
            Err(_) => self
                .shared
                .emitter
                .emit(SessionEvent::ChildEnded { session: id }),
        }
        None
    }

    fn end_child(&self, session: SessionId) {
        let connection = self.shared.connections.lock().unwrap().remove(&session);
        if let Some(connection) = connection {
            connection.close();
            self.shared
                .emitter
                .emit(SessionEvent::ChildEnded { session });
        }
    }

    fn adapter_log(&self, stderr: bool, bytes: &[u8]) {
        self.shared.emitter.emit(SessionEvent::AdapterLog {
            stderr,
            text: String::from_utf8_lossy(bytes).into_owned(),
        });
    }
}

fn handshake(
    connection: &Connection,
    id: SessionId,
    request: &str,
    arguments: Value,
    breakpoints: &Breakpoints,
    emitter: &Emitter,
) -> Result<(), RequestError> {
    connection
        .request(
            "initialize",
            json!({
                "clientID": "tempest", "clientName": "Tempest", "adapterID": "pwa-node",
                "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path",
                "supportsStartDebuggingRequest": true,
            }),
            Ok,
        )
        .wait(REQUEST_TIMEOUT)?;
    for (source, list) in breakpoints {
        send_breakpoints(connection, id, source, list, emitter)?;
    }
    connection
        .request("setExceptionBreakpoints", json!({"filters": []}), Ok)
        .wait(REQUEST_TIMEOUT)?;
    connection
        .request("configurationDone", Value::Null, Ok)
        .wait(REQUEST_TIMEOUT)?;
    connection.request_forwarded(request, arguments);
    Ok(())
}

fn send_breakpoints(
    connection: &Connection,
    session: SessionId,
    source: &Path,
    breakpoints: &[SourceBreakpoint],
    emitter: &Emitter,
) -> Result<(), RequestError> {
    let source_path = source.to_string_lossy();
    let arguments = json!({"source": {"path": source_path}, "breakpoints": breakpoints});
    let breakpoints = connection
        .request("setBreakpoints", arguments, decode_breakpoints)
        .wait(REQUEST_TIMEOUT)?;
    emitter.emit(SessionEvent::Breakpoints {
        session,
        source: source.to_owned(),
        breakpoints,
    });
    Ok(())
}

fn decode_breakpoints(mut body: Value) -> Result<Vec<Breakpoint>, String> {
    serde_json::from_value(body["breakpoints"].take()).map_err(|error| error.to_string())
}

fn session_event(session: SessionId, event: &str, body: &Value) -> Option<SessionEvent> {
    let event = match event {
        "output" => {
            let category = match body["category"].as_str() {
                Some("telemetry") => return None,
                None | Some("console") => OutputCategory::Console,
                Some("stdout") => OutputCategory::Stdout,
                Some("stderr") => OutputCategory::Stderr,
                Some(other) => OutputCategory::Other(other.to_owned()),
            };
            SessionEvent::Output {
                session,
                category,
                text: body["output"].as_str()?.to_owned(),
                source: body["source"]["path"].as_str().map(PathBuf::from),
                line: body["line"].as_u64().and_then(|line| line.try_into().ok()),
            }
        }
        "thread" => SessionEvent::Thread {
            session,
            thread_id: body["threadId"].as_i64()?,
            started: body["reason"].as_str() == Some("started"),
        },
        "stopped" => SessionEvent::Stopped {
            session,
            thread_id: body["threadId"].as_i64(),
            reason: body["reason"].as_str()?.to_owned(),
            description: body["description"].as_str().map(str::to_owned),
            hit_breakpoint_ids: body["hitBreakpointIds"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect(),
            all_threads_stopped: body["allThreadsStopped"].as_bool().unwrap_or(false),
        },
        "continued" => SessionEvent::Continued {
            session,
            thread_id: body["threadId"].as_i64()?,
            all_threads_continued: body["allThreadsContinued"].as_bool().unwrap_or(true),
        },
        "breakpoint" => SessionEvent::BreakpointChanged {
            session,
            reason: body["reason"].as_str()?.to_owned(),
            breakpoint: serde_json::from_value(body["breakpoint"].clone()).ok()?,
        },
        "exited" => SessionEvent::Exited {
            session,
            exit_code: body["exitCode"].as_i64()?,
        },
        _ => return None,
    };
    Some(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakeAdapter, FakeConnection};
    use tempfile::TempDir;

    const ROOT: SessionId = SessionId::ROOT;
    const CHILD: SessionId = SessionId(1);
    const WAIT: Duration = Duration::from_secs(2);
    const SOURCE: &str = "/work/app.js";

    struct Project {
        root: TempDir,
        support: TempDir,
    }

    impl Project {
        fn trusted() -> Self {
            let root = tempfile::tempdir().unwrap();
            let support = tempfile::tempdir().unwrap();
            TrustStore::load(support.path()).trust(root.path()).unwrap();
            Self { root, support }
        }

        fn start(
            &self,
            connect: Box<dyn FnMut() -> io::Result<UnixStream> + Send>,
            request: &'static str,
            breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
            process: Option<Running>,
        ) -> (Session, mpsc::Receiver<SessionEvent>) {
            Session::start(
                Transport {
                    connect,
                    process,
                    socket_dir: None,
                },
                Start {
                    request,
                    arguments: json!({"name": "Tempest"}),
                    breakpoints,
                    project_root: self.root.path().canonicalize().unwrap(),
                    trust_directory: self.support.path().to_owned(),
                },
            )
            .unwrap()
        }
    }

    fn launch() -> (Project, FakeAdapter, Session, mpsc::Receiver<SessionEvent>) {
        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        let (session, events) = project.start(connect, "launch", Vec::new(), None);
        (project, fake, session, events)
    }

    fn line_breakpoint(line: u32) -> SourceBreakpoint {
        SourceBreakpoint {
            line,
            condition: None,
            log_message: None,
        }
    }

    fn child_configuration() -> Value {
        json!({"type": "pwa-node", "name": "app.js [1]", "__pendingTargetId": "pending-target"})
    }

    fn start_child(parent: &FakeConnection) {
        let reply = parent.send_reverse(
            "startDebugging",
            json!({"request": "launch", "configuration": child_configuration()}),
        );
        assert!(reply.success, "{reply:?}");
    }

    fn event(events: &mpsc::Receiver<SessionEvent>) -> SessionEvent {
        events.recv_timeout(WAIT).unwrap()
    }

    fn end_reason(events: &mpsc::Receiver<SessionEvent>) -> EndReason {
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            let event = events
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap();
            if let SessionEvent::Ended { reason } = event {
                return reason;
            }
        }
    }

    fn assert_events_closed(events: &mpsc::Receiver<SessionEvent>) {
        assert_eq!(
            events.recv_timeout(WAIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn root_handshake_sends_initialize_breakpoints_exception_filters_configuration_then_launch() {
        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        let (_session, events) = project.start(
            connect,
            "launch",
            vec![(SOURCE.into(), vec![line_breakpoint(2)])],
            None,
        );
        let root = fake.connection(0);
        root.wait_for("launch");
        assert_eq!(
            root.commands(),
            [
                "initialize",
                "setBreakpoints",
                "setExceptionBreakpoints",
                "configurationDone",
                "launch"
            ]
        );
        assert_eq!(
            root.received("initialize"),
            [json!({
                "clientID": "tempest", "clientName": "Tempest", "adapterID": "pwa-node",
                "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path",
                "supportsStartDebuggingRequest": true,
            })]
        );
        assert_eq!(
            root.received("setExceptionBreakpoints"),
            [json!({"filters": []})]
        );
        assert!(
            matches!(event(&events), SessionEvent::Breakpoints { session: ROOT, source, breakpoints }
            if source == Path::new(SOURCE) && breakpoints.len() == 1 && !breakpoints[0].verified)
        );
    }

    #[test]
    fn start_returns_without_waiting_for_the_launch_response() {
        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        let hold = fake.hold(0, "launch");
        let (ready, result) = mpsc::channel();
        let starter = thread::spawn(move || {
            let started = project.start(connect, "launch", Vec::new(), None);
            let _ = ready.send(started);
        });
        hold.wait_for_request();
        let (_session, _events) = result
            .recv_timeout(WAIT)
            .expect("start blocked on the launch response");
        hold.release();
        starter.join().unwrap();
    }

    #[test]
    fn start_debugging_opens_a_child_and_passes_the_configuration_verbatim() {
        let (_project, fake, _session, events) = launch();
        start_child(&fake.connection(0));
        assert_eq!(
            event(&events),
            SessionEvent::ChildStarted {
                session: CHILD,
                parent: ROOT,
                name: "app.js [1]".into()
            }
        );
        let child = fake.connection(1);
        child.wait_for("launch");
        assert_eq!(child.received("launch"), [child_configuration()]);
    }

    #[test]
    fn child_events_carry_the_child_session_id() {
        let (_project, fake, _session, events) = launch();
        start_child(&fake.connection(0));
        assert!(matches!(
            event(&events),
            SessionEvent::ChildStarted { session: CHILD, .. }
        ));
        let child = fake.connection(1);
        child.wait_for("launch");
        child.send_event("thread", json!({"reason": "started", "threadId": 0}));
        child.send_event(
            "stopped",
            json!({"threadId": 0, "reason": "breakpoint", "description": "paused",
            "hitBreakpointIds": [2], "allThreadsStopped": true}),
        );
        assert_eq!(
            event(&events),
            SessionEvent::Thread {
                session: CHILD,
                thread_id: 0,
                started: true
            }
        );
        assert_eq!(
            event(&events),
            SessionEvent::Stopped {
                session: CHILD,
                thread_id: Some(0),
                reason: "breakpoint".into(),
                description: Some("paused".into()),
                hit_breakpoint_ids: vec![2],
                all_threads_stopped: true,
            }
        );
    }

    #[test]
    fn a_nested_start_debugging_names_the_requesting_child_as_parent() {
        let (_project, fake, _session, events) = launch();
        start_child(&fake.connection(0));
        assert!(matches!(
            event(&events),
            SessionEvent::ChildStarted {
                session: CHILD,
                parent: ROOT,
                ..
            }
        ));
        let child = fake.connection(1);
        child.wait_for("launch");
        start_child(&child);
        assert!(matches!(
            event(&events),
            SessionEvent::ChildStarted {
                session: SessionId(2),
                parent: CHILD,
                ..
            }
        ));
    }

    #[test]
    fn a_second_initialized_event_is_ignored() {
        let (_project, fake, _session, events) = launch();
        let root = fake.connection(0);
        root.wait_for("launch");
        let commands = root.commands();
        root.send_event("initialized", Value::Null);
        root.send_event("output", json!({"output": "after initialized"}));
        assert!(
            matches!(event(&events), SessionEvent::Output { session: ROOT, text, .. } if text == "after initialized")
        );
        assert_eq!(root.commands(), commands);
    }

    #[test]
    fn telemetry_output_is_dropped_and_stdout_output_is_kept() {
        let (_project, fake, _session, events) = launch();
        let root = fake.connection(0);
        root.wait_for("launch");
        root.send_event(
            "output",
            json!({"category": "telemetry", "output": "hidden"}),
        );
        root.send_event(
            "output",
            json!({"category": "stdout", "output": "hello", "source": {"path": SOURCE}, "line": 4}),
        );
        assert_eq!(
            event(&events),
            SessionEvent::Output {
                session: ROOT,
                category: OutputCategory::Stdout,
                text: "hello".into(),
                source: Some(SOURCE.into()),
                line: Some(4)
            }
        );
    }

    #[test]
    fn child_terminated_ends_only_that_child() {
        let (_project, fake, _session, events) = launch();
        let root = fake.connection(0);
        start_child(&root);
        assert!(matches!(
            event(&events),
            SessionEvent::ChildStarted { session: CHILD, .. }
        ));
        let child = fake.connection(1);
        child.wait_for("launch");
        child.send_event("terminated", Value::Null);
        assert_eq!(event(&events), SessionEvent::ChildEnded { session: CHILD });
        root.send_event("output", json!({"output": "root still live"}));
        assert!(matches!(
            event(&events),
            SessionEvent::Output { session: ROOT, .. }
        ));
    }

    #[test]
    fn root_terminated_ends_the_session_once() {
        let (_project, fake, _session, events) = launch();
        fake.connection(0).send_event("terminated", Value::Null);
        assert_eq!(
            event(&events),
            SessionEvent::Ended {
                reason: EndReason::Terminated
            }
        );
        assert_events_closed(&events);
    }

    #[test]
    fn root_connection_close_ends_the_session() {
        let (_project, fake, _session, events) = launch();
        fake.connection(0).close();
        assert_eq!(
            event(&events),
            SessionEvent::Ended {
                reason: EndReason::ConnectionClosed
            }
        );
        assert_events_closed(&events);
    }

    #[test]
    fn adapter_process_exit_ends_the_session() {
        let project = Project::trusted();
        let (_fake, connect) = FakeAdapter::new();
        let process = tempest_process::spawn(&tempest_process::Spec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "sleep 0.3; exit 3".into()],
            cwd: project.root.path().into(),
            env: Vec::new(),
            env_remove: Vec::new(),
        })
        .unwrap();
        let (_session, events) = project.start(connect, "launch", Vec::new(), Some(process));
        assert_eq!(
            end_reason(&events),
            EndReason::AdapterExited {
                code: Some(3),
                signal: None
            }
        );
        assert_events_closed(&events);
    }

    #[test]
    fn a_failed_launch_ends_the_session_with_the_adapter_message() {
        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        fake.fail_start("could not launch");
        let (_session, events) = project.start(connect, "launch", Vec::new(), None);
        assert_eq!(
            event(&events),
            SessionEvent::Ended {
                reason: EndReason::StartFailed("could not launch".into())
            }
        );
    }

    #[test]
    fn revoked_trust_refuses_a_child_and_ends_the_session() {
        let (project, fake, _session, events) = launch();
        std::fs::write(project.support.path().join("trust.json"), "[]").unwrap();
        let response = fake.connection(0).send_reverse(
            "startDebugging",
            json!({"request": "launch", "configuration": child_configuration()}),
        );
        assert!(!response.success);
        assert_eq!(response.message.as_deref(), Some("Project is not trusted"));
        assert_eq!(
            event(&events),
            SessionEvent::Ended {
                reason: EndReason::Untrusted
            }
        );
    }

    #[test]
    fn an_unsupported_reverse_request_is_refused() {
        let (_project, fake, _session, _events) = launch();
        let response = fake.connection(0).send_reverse("runInTerminal", json!({}));
        assert!(!response.success);
        assert_eq!(response.message.as_deref(), Some("unsupported"));
    }

    #[test]
    fn no_event_follows_ended() {
        let (_project, fake, _session, events) = launch();
        let root = fake.connection(0);
        root.send_event("output", json!({"output": "before"}));
        root.send_event("terminated", Value::Null);
        let _ = root.event("output", json!({"output": "after"}));
        assert!(matches!(event(&events), SessionEvent::Output { text, .. } if text == "before"));
        assert_eq!(
            event(&events),
            SessionEvent::Ended {
                reason: EndReason::Terminated
            }
        );
        assert_events_closed(&events);
    }

    #[test]
    fn ending_from_drop_closes_the_event_channel() {
        let (_project, _fake, session, events) = launch();
        drop(session);
        assert_eq!(
            event(&events),
            SessionEvent::Ended {
                reason: EndReason::Disconnected
            }
        );
        assert_events_closed(&events);
    }
}
