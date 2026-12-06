use crate::browser::{BrowserGuard, BrowserKind};
use crate::connection::{Connection, Incoming};
use crate::js_logpoint;
use crate::protocol::{
    Breakpoint, Capabilities, CapabilitiesUpdate, CompletionItem, EvaluateResult, Scope,
    SourceBreakpoint, StackFrame, Thread, Variable, unsupported_reason,
};
use crate::{EndReason, OutputCategory, Pending, RequestError, SessionEvent, SessionId};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once, mpsc};
use std::thread;
use std::time::Duration;
use tempest_process::{Event as ProcessEvent, ExitStatus, Killer, ProcessError, Running};
use tempest_project::TrustStore;

pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const CANCELLATION_POLL: Duration = Duration::from_millis(20);
type Breakpoints = BTreeMap<PathBuf, BreakpointList>;

struct BreakpointList {
    rows: Vec<SourceBreakpoint>,
    revision: Option<u64>,
}

struct Configuration {
    breakpoints: Breakpoints,
    exception_filters: Vec<String>,
}

/// The UI surface making a DAP `evaluate` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvaluateContext {
    Repl,
    Watch,
    Hover,
}

#[derive(Debug)]
pub enum SessionError {
    Untrusted,
    NodeNotFound,
    RuntimeNotFound(String),
    BrowserNotFound {
        browser: BrowserKind,
        checked: Vec<PathBuf>,
    },
    SocketPath,
    Adapter(String),
    AdapterTimeout,
    Cancelled,
    Process(ProcessError),
    Io(io::Error),
    Request(RequestError),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Project is not trusted"),
            Self::NodeNotFound => f.write_str("Node is not on PATH"),
            Self::RuntimeNotFound(name) => write!(f, "Runtime {name} is not on PATH"),
            Self::BrowserNotFound { browser, checked } => {
                let checked = checked
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    f,
                    "{} was not found. Checked: {checked}. Install it, or choose {} in the configuration.",
                    browser.label(),
                    browser.alternative().label()
                )
            }
            Self::SocketPath => f.write_str("Debug adapter socket path is too long"),
            Self::Adapter(message) => write!(f, "Debug adapter failed: {message}"),
            Self::AdapterTimeout => f.write_str("Debug adapter did not start listening in time"),
            Self::Cancelled => f.write_str("Debug adapter startup cancelled"),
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

pub(crate) fn check_cancelled(cancelled: &dyn Fn() -> bool) -> Result<(), SessionError> {
    if cancelled() {
        Err(SessionError::Cancelled)
    } else {
        Ok(())
    }
}

pub(crate) struct Transport {
    pub connect: Box<dyn FnMut() -> io::Result<UnixStream> + Send>,
    pub process: Option<Running>,
    pub socket_dir: Option<tempfile::TempDir>,
    pub js_debug: bool,
    pub browser: Option<Arc<BrowserGuard>>,
}

pub(crate) struct Start {
    pub adapter_id: &'static str,
    pub request: &'static str,
    pub arguments: Value,
    pub breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
    pub exception_filters: Vec<String>,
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

    fn capabilities(&self, session: SessionId, capabilities: &Capabilities) {
        self.emit(SessionEvent::Capabilities {
            session,
            capabilities: capabilities.clone(),
        });
    }
}

struct SessionConnection {
    connection: Arc<Connection>,
    parent: Option<SessionId>,
    started: bool,
    capabilities: Option<Capabilities>,
    pending_capabilities: Vec<CapabilitiesUpdate>,
}

struct Shared {
    connections: Mutex<BTreeMap<SessionId, SessionConnection>>,
    configuration: Mutex<Configuration>,
    incoming: mpsc::Sender<Incoming>,
    project_root: PathBuf,
    trust_directory: PathBuf,
    emitter: Emitter,
    disconnecting: AtomicBool,
    js_debug: bool,
    adapter_id: &'static str,
    debugpy_cleanup: Once,
    browser: Option<Arc<BrowserGuard>>,
}

impl Shared {
    fn finish_debugpy(&self, killer: &Killer) {
        self.debugpy_cleanup.call_once(|| finish_debugpy(killer));
    }

    fn is_trusted(&self) -> bool {
        TrustStore::load(&self.trust_directory).is_trusted(&self.project_root)
    }

    fn connection(&self, id: SessionId) -> Option<Arc<Connection>> {
        self.connections
            .lock()
            .unwrap()
            .get(&id)
            .map(|entry| Arc::clone(&entry.connection))
    }

    fn started_connections(&self) -> Vec<(SessionId, Arc<Connection>)> {
        self.connections
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, entry)| entry.started)
            .map(|(&id, entry)| (id, Arc::clone(&entry.connection)))
            .collect()
    }

    fn close_connections(&self) {
        let connections = std::mem::take(&mut *self.connections.lock().unwrap());
        for entry in connections.into_values() {
            entry.connection.close();
        }
    }

    fn capabilities(&self, id: SessionId) -> Capabilities {
        self.connections
            .lock()
            .unwrap()
            .get(&id)
            .and_then(|entry| entry.capabilities.clone())
            .unwrap_or_default()
    }

    fn initialize_capabilities(&self, id: SessionId, mut capabilities: Capabilities) {
        let mut connections = self.connections.lock().unwrap();
        let Some(entry) = connections.get_mut(&id) else {
            return;
        };
        self.emitter.capabilities(id, &capabilities);
        // The supervisor can receive an event before the handshake handles the initialize reply.
        for update in entry.pending_capabilities.drain(..) {
            update.apply(&mut capabilities);
            self.emitter.capabilities(id, &capabilities);
        }
        entry.capabilities = Some(capabilities);
    }

    fn update_capabilities(self: &Arc<Self>, id: SessionId, update: CapabilitiesUpdate) {
        {
            let mut connections = self.connections.lock().unwrap();
            let Some(entry) = connections.get_mut(&id) else {
                return;
            };
            let Some(capabilities) = &mut entry.capabilities else {
                entry.pending_capabilities.push(update);
                return;
            };
            let previous = capabilities.clone();
            update.apply(capabilities);
            self.emitter.capabilities(id, capabilities);
            if *capabilities == previous || !entry.started {
                return;
            }
        }

        // Serialize with the handshake and live edits without blocking the supervisor.
        let shared = Arc::clone(self);
        if let Err(error) = thread::Builder::new().spawn(move || shared.replay_configuration(id)) {
            self.report_replay_error(error);
        }
    }

    fn replay_configuration(&self, id: SessionId) {
        let configuration = self.configuration.lock().unwrap();
        let Some(connection) = self.connection(id) else {
            return;
        };
        let capabilities = self.capabilities(id);
        for (source, list) in &configuration.breakpoints {
            match send_breakpoints(
                &connection,
                &capabilities,
                self.js_debug,
                source,
                &list.rows,
                |pending| pending.wait(REQUEST_TIMEOUT),
            ) {
                Ok(breakpoints) => {
                    emit_breakpoints(&self.emitter, id, source, list.revision, breakpoints);
                }
                Err(error) => self.report_replay_error(error),
            }
        }
        if let Err(error) = exception_breakpoints_request(
            &connection,
            &capabilities,
            &configuration.exception_filters,
        )
        .wait(REQUEST_TIMEOUT)
        {
            self.report_replay_error(error);
        }
    }

    fn report_replay_error(&self, error: impl fmt::Display) {
        self.emitter.emit(SessionEvent::AdapterLog {
            stderr: true,
            text: format!("Could not replay breakpoints after a capabilities update: {error}"),
        });
    }
}

pub struct Session {
    incoming: mpsc::Sender<Incoming>,
    shared: Arc<Shared>,
    launched: bool,
    killer: Option<Killer>,
}

/// Out-of-band teardown for a session whose worker may be waiting for a reply.
pub struct SessionShutdown {
    incoming: mpsc::Sender<Incoming>,
    shared: Arc<Shared>,
    killer: Option<Killer>,
}

impl SessionShutdown {
    /// Attempt a DAP disconnect before closing connections and stopping the adapter.
    /// The wait budget covers both writing the request and receiving the reply.
    pub fn disconnect(&self, terminate_debuggee: bool, wait: Duration) {
        self.shared.disconnecting.store(true, Ordering::Release);
        if let Some(connection) = self.shared.connection(SessionId::ROOT) {
            let (finished, completion) = mpsc::channel();
            // Closing the socket in request() wakes a writer stuck behind a full socket.
            let _ = thread::Builder::new().spawn(move || {
                let _ = connection
                    .request(
                        "disconnect",
                        json!({"terminateDebuggee": terminate_debuggee}),
                        |_| Ok(()),
                    )
                    .wait(wait);
                let _ = finished.send(());
            });
            let _ = completion.recv_timeout(wait);
        }
        self.request();
    }

    /// Close the sockets and request adapter termination without waiting for DAP.
    pub fn request(&self) {
        self.shared.disconnecting.store(true, Ordering::Release);
        self.shared.close_connections();
        if let Some(killer) = &self.killer
            && self.shared.adapter_id != "debugpy"
        {
            killer.kill();
        }
        if let Some(browser) = &self.shared.browser {
            browser.signal();
        }
        let _ = self.incoming.send(Incoming::End(EndReason::Disconnected));
    }

    /// Complete process cleanup before reporting the session worker's exit.
    pub fn wait_for_adapter(&self, timeout: Duration) {
        if let Some(killer) = &self.killer {
            if self.shared.adapter_id == "debugpy" {
                self.request();
                self.shared.finish_debugpy(killer);
            } else {
                killer.kill_now_and_wait(timeout);
            }
        }
    }
}

pub(crate) fn finish_debugpy(killer: &Killer) {
    // Give the bridge's EOF handler time to disconnect before escalating.
    // The bridge can spend 0.6 s on disconnect, 0.4 s on the adapter, and
    // 0.2 s draining stderr during normal shutdown.
    let grace = Duration::from_millis(1250);
    if !killer.wait_for_exit(grace) {
        killer.kill();
        if !killer.wait_for_exit(grace) {
            killer.kill_now_and_wait(Duration::from_millis(400));
        }
    }

    /// Return the PID of the adapter process if this session owns one.
    pub fn adapter_pid(&self) -> Option<u32> {
        self.killer.as_ref().map(Killer::pid)
    }
}

impl Session {
    #[cfg(test)]
    pub(crate) fn start(
        transport: Transport,
        start: Start,
    ) -> Result<(Self, mpsc::Receiver<SessionEvent>), SessionError> {
        Self::start_cancellable(transport, start, None)
    }

    pub(crate) fn start_cancellable(
        mut transport: Transport,
        start: Start,
        cancelled: Option<&dyn Fn() -> bool>,
    ) -> Result<(Self, mpsc::Receiver<SessionEvent>), SessionError> {
        let (incoming, receiver) = mpsc::channel();
        let killer = transport.process.as_ref().map(Running::killer);
        let root = (|| {
            let socket = (transport.connect)()?;
            let connection = Connection::start(SessionId::ROOT, socket, incoming.clone())?;
            if cancelled.is_some() {
                // Keep a stalled handshake write inside the UI shutdown budget too.
                connection.set_write_timeout(Duration::from_secs(1))?;
            }
            Ok(connection)
        })()
        .inspect_err(|_| {
            if start.adapter_id == "debugpy"
                && let Some(killer) = &killer
            {
                finish_debugpy(killer);
            }
        })
        .map_err(SessionError::Io)?;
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
                .inspect_err(|_| {
                    if start.adapter_id == "debugpy"
                        && let Some(killer) = &killer
                    {
                        root.close();
                        finish_debugpy(killer);
                    }
                })
                .map_err(SessionError::Io)?;
        }

        let (sender, events) = mpsc::channel();
        let shared = Arc::new(Shared {
            connections: Mutex::new(BTreeMap::from([(
                SessionId::ROOT,
                SessionConnection {
                    connection: Arc::clone(&root),
                    parent: None,
                    started: false,
                    capabilities: None,
                    pending_capabilities: Vec::new(),
                },
            )])),
            configuration: Mutex::new(Configuration {
                breakpoints: start
                    .breakpoints
                    .into_iter()
                    .map(|(source, rows)| {
                        (
                            source,
                            BreakpointList {
                                rows,
                                revision: None,
                            },
                        )
                    })
                    .collect(),
                exception_filters: start.exception_filters,
            }),
            incoming: incoming.clone(),
            project_root: start.project_root,
            trust_directory: start.trust_directory,
            emitter: Emitter {
                sender: Mutex::new(Some(sender)),
            },
            disconnecting: AtomicBool::new(false),
            js_debug: transport.js_debug,
            adapter_id: start.adapter_id,
            debugpy_cleanup: Once::new(),
            browser: transport.browser,
        });
        let supervisor = Supervisor {
            shared: Arc::clone(&shared),
            connect: transport.connect,
            killer: killer.clone(),
            socket_dir: transport.socket_dir,
            next_child: 1,
        };
        let supervisor = thread::Builder::new().spawn(move || supervisor.run(receiver));
        let supervisor = match supervisor {
            Ok(supervisor) => supervisor,
            Err(error) => {
                // Stop the adapter if its forwarder was already started.
                if let Some(killer) = killer {
                    if shared.adapter_id == "debugpy" {
                        shared.close_connections();
                        shared.finish_debugpy(&killer);
                    } else {
                        killer.kill();
                    }
                }
                return Err(SessionError::Io(error));
            }
        };

        let result = handshake(
            &root,
            SessionId::ROOT,
            start.request,
            start.arguments,
            &shared.configuration.lock().unwrap(),
            &shared,
            cancelled,
        )
        .and_then(|()| {
            root.set_write_timeout(REQUEST_TIMEOUT)
                .map_err(SessionError::Io)
        });
        if let Err(error) = result {
            let reason = match error {
                SessionError::Untrusted => EndReason::Untrusted,
                SessionError::Cancelled => EndReason::Disconnected,
                _ => EndReason::StartFailed(error.to_string()),
            };
            let _ = incoming.send(Incoming::End(reason));
            let _ = supervisor.join();
            return Err(error);
        }
        Ok((
            Self {
                incoming,
                shared,
                launched: start.request == "launch",
                killer,
            },
            events,
        ))
    }

    pub fn set_breakpoints(
        &self,
        source: &Path,
        breakpoints: Vec<SourceBreakpoint>,
    ) -> Result<(), RequestError> {
        self.set_breakpoint_list(source, breakpoints, None)
    }

    /// Set a source list and echo its revision in replies, including child sessions.
    pub fn set_breakpoints_revisioned(
        &self,
        source: &Path,
        breakpoints: Vec<SourceBreakpoint>,
        revision: u64,
    ) -> Result<(), RequestError> {
        self.set_breakpoint_list(source, breakpoints, Some(revision))
    }

    fn set_breakpoint_list(
        &self,
        source: &Path,
        rows: Vec<SourceBreakpoint>,
        revision: Option<u64>,
    ) -> Result<(), RequestError> {
        let mut configuration = self.shared.configuration.lock().unwrap();
        if rows.is_empty() {
            configuration.breakpoints.remove(source);
        } else {
            configuration.breakpoints.insert(
                source.to_owned(),
                BreakpointList {
                    rows: rows.clone(),
                    revision,
                },
            );
        }

        let mut result = Ok(());
        for (id, connection) in self.shared.started_connections() {
            let sent = send_breakpoints(
                &connection,
                &self.shared.capabilities(id),
                self.shared.js_debug,
                source,
                &rows,
                |pending| pending.wait(REQUEST_TIMEOUT),
            )
            .map(|breakpoints| {
                emit_breakpoints(&self.shared.emitter, id, source, revision, breakpoints);
            });
            result = result.and(sent);
        }
        result
    }

    /// Replace the selected exception filters on live connections and future children.
    pub fn set_exception_filters(&self, filters: Vec<String>) -> Result<(), RequestError> {
        let mut configuration = self.shared.configuration.lock().unwrap();
        configuration.exception_filters = filters;
        let mut result = Ok(());
        for (id, connection) in self.shared.started_connections() {
            let sent = exception_breakpoints_request(
                &connection,
                &self.shared.capabilities(id),
                &configuration.exception_filters,
            )
            .wait(REQUEST_TIMEOUT);
            result = result.and(sent);
        }
        result
    }

    pub fn continue_(&self, session: SessionId, thread_id: i64) -> Pending<()> {
        self.thread_request(session, thread_id, "continue")
    }

    pub fn next(&self, session: SessionId, thread_id: i64) -> Pending<()> {
        self.thread_request(session, thread_id, "next")
    }

    pub fn step_in(&self, session: SessionId, thread_id: i64) -> Pending<()> {
        self.thread_request(session, thread_id, "stepIn")
    }

    pub fn step_out(&self, session: SessionId, thread_id: i64) -> Pending<()> {
        self.thread_request(session, thread_id, "stepOut")
    }

    pub fn pause(&self, session: SessionId, thread_id: i64) -> Pending<()> {
        self.thread_request(session, thread_id, "pause")
    }

    fn thread_request(&self, session: SessionId, thread_id: i64, command: &str) -> Pending<()> {
        self.request(session, command, json!({"threadId": thread_id}), |_| Ok(()))
    }

    pub fn threads(&self, session: SessionId) -> Pending<Vec<Thread>> {
        self.request(session, "threads", Value::Null, |body| {
            decode_field(body, "threads")
        })
    }

    pub fn stack_trace(&self, session: SessionId, thread_id: i64) -> Pending<Vec<StackFrame>> {
        self.request(
            session,
            "stackTrace",
            json!({"threadId": thread_id, "startFrame": 0, "levels": 50}),
            |body| decode_field(body, "stackFrames"),
        )
    }

    pub fn scopes(&self, session: SessionId, frame_id: i64) -> Pending<Vec<Scope>> {
        self.request(session, "scopes", json!({"frameId": frame_id}), |body| {
            decode_field(body, "scopes")
        })
    }

    pub fn variables(&self, session: SessionId, reference: i64) -> Pending<Vec<Variable>> {
        self.request(
            session,
            "variables",
            json!({"variablesReference": reference}),
            |body| decode_field(body, "variables"),
        )
    }

    pub fn evaluate(
        &self,
        session: SessionId,
        frame_id: Option<i64>,
        expression: &str,
    ) -> Pending<EvaluateResult> {
        self.evaluate_in(session, frame_id, expression, EvaluateContext::Repl)
    }

    pub fn evaluate_in(
        &self,
        session: SessionId,
        frame_id: Option<i64>,
        expression: &str,
        context: EvaluateContext,
    ) -> Pending<EvaluateResult> {
        let context = match context {
            EvaluateContext::Repl => "repl",
            EvaluateContext::Watch => "watch",
            EvaluateContext::Hover => "hover",
        };
        let arguments = evaluate_arguments(frame_id, expression, context);
        self.request(session, "evaluate", arguments, decode_value)
    }

    /// Deliver the console result as a session event. The pending handle reports
    /// whether a reply arrived, or a transport error if the request could not complete.
    pub fn evaluate_console(
        &self,
        session: SessionId,
        frame_id: Option<i64>,
        expression: &str,
        entry: u64,
    ) -> Pending<()> {
        match self.shared.connection(session) {
            Some(connection) => connection.request_console_evaluation(
                evaluate_arguments(frame_id, expression, "repl"),
                entry,
            ),
            None => Pending::failed(RequestError::UnknownSession, |_| Ok(())),
        }
    }

    /// Request completions for a UTF-8 byte offset in the full input text.
    /// Call this when the selected session advertises completion support.
    pub fn completions(
        &self,
        session: SessionId,
        frame_id: Option<i64>,
        text: &str,
        caret: usize,
    ) -> Pending<Vec<CompletionItem>> {
        let decode = |body| decode_field(body, "targets");
        let Some(prefix) = text.get(..caret) else {
            return Pending::failed(
                RequestError::Decode("completion caret is not a character boundary".into()),
                decode,
            );
        };
        let line = prefix.bytes().filter(|&byte| byte == b'\n').count() + 1;
        let column = prefix
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .encode_utf16()
            .count()
            + 1;
        let mut arguments = json!({"text": text, "line": line, "column": column});
        if let Some(frame_id) = frame_id {
            arguments["frameId"] = json!(frame_id);
        }
        self.request(session, "completions", arguments, decode)
    }

    pub fn terminate(&self) -> Pending<()> {
        self.request(SessionId::ROOT, "terminate", json!({}), |_| Ok(()))
    }

    pub fn disconnect(self) -> Result<(), RequestError> {
        self.shared.disconnecting.store(true, Ordering::Release);
        let result = self
            .request(
                SessionId::ROOT,
                "disconnect",
                json!({"terminateDebuggee": self.launched}),
                |_| Ok(()),
            )
            .wait(Duration::from_secs(2));
        if let Some(browser) = &self.shared.browser {
            browser.signal();
        }
        let _ = self.incoming.send(Incoming::End(EndReason::Disconnected));
        match result {
            Err(RequestError::Timeout) => Ok(()),
            result => result,
        }
    }

    pub fn shutdown_handle(&self) -> SessionShutdown {
        SessionShutdown {
            incoming: self.incoming.clone(),
            shared: Arc::clone(&self.shared),
            killer: self.killer.clone(),
        }
    }

    fn request<T>(
        &self,
        id: SessionId,
        command: &str,
        arguments: Value,
        decode: fn(Value) -> Result<T, String>,
    ) -> Pending<T> {
        match self.shared.connection(id) {
            Some(connection) => connection.request(command, arguments, decode),
            None => Pending::failed(RequestError::UnknownSession, decode),
        }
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
        self.shared.close_connections();
        if let Some(killer) = &self.killer {
            if self.shared.adapter_id == "debugpy" {
                self.shared.finish_debugpy(killer);
            } else if self.shared.browser.is_some() {
                // Stop new detached spawns before the final profile scan.
                killer.kill_now_and_wait(Duration::from_millis(500));
            } else {
                killer.kill();
            }
        }
        if let Some(browser) = &self.shared.browser {
            browser.finish();
        }
        self.socket_dir.take();
        self.shared.emitter.end(reason);
    }

    fn handle(&mut self, incoming: Incoming) -> Option<EndReason> {
        match incoming {
            Incoming::End(reason) => return Some(reason),
            Incoming::StartupBarrier(ready) => {
                let _ = ready.send(Ok(Value::Null));
            }
            Incoming::ConsoleEvaluation { entry, result } => {
                let result = result
                    .and_then(|body| decode_value(body).map_err(RequestError::Decode))
                    .map_err(|error| error.to_string());
                self.shared
                    .emitter
                    .emit(SessionEvent::ConsoleEvaluation { entry, result });
            }
            Incoming::Event {
                session,
                event,
                body,
            } => {
                self.shared.connection(session)?;
                if event == "terminated" {
                    if session == SessionId::ROOT {
                        return Some(self.disconnect_reason(EndReason::Terminated));
                    }
                    self.end_child(session);
                } else if event == "capabilities" {
                    if let Ok(update) = decode_field(body, "capabilities") {
                        self.shared.update_capabilities(session, update);
                    }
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
                    return Some(self.disconnect_reason(EndReason::ConnectionClosed));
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
                return Some(self.disconnect_reason(EndReason::AdapterExited { code, signal }));
            }
        }
        None
    }

    fn disconnect_reason(&self, reason: EndReason) -> EndReason {
        if self.shared.disconnecting.load(Ordering::Acquire) {
            EndReason::Disconnected
        } else {
            reason
        }
    }

    fn start_child(
        &mut self,
        parent_connection: &Connection,
        parent: SessionId,
        seq: i64,
        arguments: Value,
    ) -> Option<EndReason> {
        let command = "startDebugging";
        if self.shared.disconnecting.load(Ordering::Acquire) {
            return Some(EndReason::Disconnected);
        }
        if !self.shared.is_trusted() {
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

        let id = SessionId(self.next_child);
        self.next_child += 1;
        let connection = (self.connect)()
            .and_then(|stream| Connection::start(id, stream, self.shared.incoming.clone()));
        match connection {
            Ok(connection) => {
                {
                    let mut connections = self.shared.connections.lock().unwrap();
                    if self.shared.disconnecting.load(Ordering::Acquire) {
                        return Some(EndReason::Disconnected);
                    }
                    connections.insert(
                        id,
                        SessionConnection {
                            connection: Arc::clone(&connection),
                            parent: Some(parent),
                            started: false,
                            capabilities: None,
                            pending_capabilities: Vec::new(),
                        },
                    );
                }
                let request = if request == "launch" {
                    "launch"
                } else {
                    "attach"
                };
                let shared = Arc::clone(&self.shared);
                let incoming = self.shared.incoming.clone();
                let worker = thread::Builder::new().spawn(move || {
                    // Keep replay and live edits serialized without blocking the supervisor.
                    let stored = shared.configuration.lock().unwrap();
                    {
                        let connections = shared.connections.lock().unwrap();
                        if !connections.contains_key(&id) {
                            return;
                        }
                        shared.emitter.emit(SessionEvent::ChildStarted {
                            session: id,
                            parent,
                            name: configuration["name"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                        });
                    }
                    let failure = match handshake(
                        &connection,
                        id,
                        request,
                        configuration,
                        &stored,
                        &shared,
                        None,
                    ) {
                        Ok(()) => return,
                        Err(SessionError::Untrusted) => Incoming::End(EndReason::Untrusted),
                        Err(_) => Incoming::Closed { session: id },
                    };
                    let _ = incoming.send(failure);
                });
                if worker.is_err() {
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
        let mut ended = BTreeSet::new();
        // Entries are visited by ascending ID, so each parent is visited first.
        self.shared.connections.lock().unwrap().retain(|id, entry| {
            if *id == session || entry.parent.is_some_and(|parent| ended.contains(&parent)) {
                entry.connection.close();
                ended.insert(*id);
                false
            } else {
                true
            }
        });
        for session in ended {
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
    configuration: &Configuration,
    shared: &Shared,
    cancelled: Option<&dyn Fn() -> bool>,
) -> Result<(), SessionError> {
    let check = || cancelled.map_or(Ok(()), check_cancelled);
    check()?;
    let capabilities = wait_for_startup(
        connection.request(
            "initialize",
            json!({
                "clientID": "tempest", "clientName": "Tempest", "adapterID": shared.adapter_id,
                "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path",
                "supportsStartDebuggingRequest": true,
            }),
            |body| {
                if body.is_null() {
                    Ok(Capabilities::default())
                } else {
                    decode_value(body)
                }
            },
        ),
        cancelled,
    )?;
    shared.initialize_capabilities(id, capabilities);
    // debugpy requires launch before it can accept the configuration requests.
    let launch_first = shared.adapter_id == "debugpy";
    if launch_first {
        check()?;
        if !shared.is_trusted() {
            return Err(SessionError::Untrusted);
        }
        connection.request_forwarded(request, arguments.clone());
        wait_for_startup(connection.initialized(), cancelled)?;
    }
    let mut configured = None;
    let mut configuration_done = false;
    loop {
        check()?;
        let capabilities = shared.capabilities(id);
        if configured.as_ref() != Some(&capabilities) {
            for (source, list) in &configuration.breakpoints {
                check()?;
                let breakpoints = send_breakpoints(
                    connection,
                    &capabilities,
                    shared.js_debug,
                    source,
                    &list.rows,
                    |pending| wait_for_startup(pending, cancelled),
                )?;
                emit_breakpoints(&shared.emitter, id, source, list.revision, breakpoints);
            }
            check()?;
            wait_for_startup(
                exception_breakpoints_request(
                    connection,
                    &capabilities,
                    &configuration.exception_filters,
                ),
                cancelled,
            )?;
            configured = Some(capabilities);
            wait_for_startup(Pending::startup_barrier(&shared.incoming), cancelled)?;
        } else {
            if configuration_done && !shared.is_trusted() {
                return Err(SessionError::Untrusted);
            }
            check()?;
            let mut connections = shared.connections.lock().unwrap();
            let entry = connections
                .get_mut(&id)
                .ok_or(SessionError::Request(RequestError::Closed))?;
            if entry.capabilities != configured {
                continue;
            }
            if !configuration_done {
                let pending = connection.request("configurationDone", Value::Null, Ok);
                drop(connections);
                wait_for_startup(pending, cancelled)?;
                configuration_done = true;
                wait_for_startup(Pending::startup_barrier(&shared.incoming), cancelled)?;
                continue;
            }
            // Once the startup configuration is current, later updates use live replay.
            if launch_first {
                entry.started = true;
                return Ok(());
            }
            connection.request_forwarded(request, arguments);
            entry.started = true;
            return Ok(());
        }
    }
}

fn wait_for_startup<T>(
    pending: Pending<T>,
    cancelled: Option<&dyn Fn() -> bool>,
) -> Result<T, SessionError> {
    match cancelled {
        Some(cancelled) => pending.wait_cancellable(cancelled),
        None => pending.wait(REQUEST_TIMEOUT).map_err(SessionError::Request),
    }
}

fn exception_breakpoints_request(
    connection: &Connection,
    capabilities: &Capabilities,
    selected: &[String],
) -> Pending<()> {
    let filters: Vec<_> = selected
        .iter()
        .filter(|id| {
            capabilities
                .exception_filters
                .iter()
                .any(|filter| &filter.filter == *id)
        })
        .collect();
    connection.request(
        "setExceptionBreakpoints",
        json!({"filters": filters}),
        |_| Ok(()),
    )
}

fn send_breakpoints<E>(
    connection: &Connection,
    capabilities: &Capabilities,
    js_debug: bool,
    source: &Path,
    breakpoints: &[SourceBreakpoint],
    wait: impl FnOnce(Pending<Vec<Breakpoint>>) -> Result<Vec<Breakpoint>, E>,
) -> Result<Vec<Breakpoint>, E> {
    let mut supported = Vec::new();
    let slots: Vec<_> = breakpoints
        .iter()
        .map(|breakpoint| {
            let reason = unsupported_reason(breakpoint, capabilities);
            if reason.is_none() {
                supported.push(if js_debug {
                    js_logpoint::encode(breakpoint)
                } else {
                    Cow::Borrowed(breakpoint)
                });
            }
            reason
        })
        .collect();
    let source_path = source.to_string_lossy();
    let arguments = json!({"source": {"path": source_path}, "breakpoints": supported});
    let request = connection.request("setBreakpoints", arguments, |body| {
        decode_field(body, "breakpoints")
    });
    let mut replies = wait(request)?.into_iter();
    Ok(breakpoints
        .iter()
        .zip(slots)
        .map(|(breakpoint, reason)| {
            if reason.is_none()
                && let Some(reply) = replies.next()
            {
                return reply;
            }
            Breakpoint {
                id: None,
                verified: false,
                message: Some(
                    reason
                        .unwrap_or("Debug adapter did not return a breakpoint")
                        .into(),
                ),
                source: None,
                line: Some(breakpoint.line),
            }
        })
        .collect())
}

fn emit_breakpoints(
    emitter: &Emitter,
    session: SessionId,
    source: &Path,
    revision: Option<u64>,
    breakpoints: Vec<Breakpoint>,
) {
    let source = source.to_owned();
    emitter.emit(match revision {
        Some(revision) => SessionEvent::BreakpointsRevision {
            session,
            source,
            revision,
            breakpoints,
        },
        None => SessionEvent::Breakpoints {
            session,
            source,
            breakpoints,
        },
    });
}

fn decode_field<T: DeserializeOwned>(mut body: Value, field: &str) -> Result<T, String> {
    let value = body
        .as_object_mut()
        .and_then(|object| object.remove(field))
        .ok_or_else(|| format!("missing {field}"))?;
    decode_value(value)
}

fn decode_value<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn evaluate_arguments(frame_id: Option<i64>, expression: &str, context: &str) -> Value {
    let mut arguments = json!({"expression": expression, "context": context});
    if let Some(frame_id) = frame_id {
        arguments["frameId"] = json!(frame_id);
    }
    arguments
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
            let variables_reference = body["variablesReference"].as_i64().unwrap_or(0);
            let text = body["output"].as_str();
            if text.is_none() && variables_reference == 0 {
                return None;
            }
            SessionEvent::Output {
                session,
                category,
                text: text.unwrap_or_default().to_owned(),
                source: body["source"]["path"].as_str().map(PathBuf::from),
                line: body["line"].as_u64().and_then(|line| line.try_into().ok()),
                variables_reference,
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
            self.start_with_exception_filters(connect, request, breakpoints, process, Vec::new())
        }

        fn start_with_exception_filters(
            &self,
            connect: Box<dyn FnMut() -> io::Result<UnixStream> + Send>,
            request: &'static str,
            breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
            process: Option<Running>,
            exception_filters: Vec<String>,
        ) -> (Session, mpsc::Receiver<SessionEvent>) {
            Session::start(
                Transport {
                    connect,
                    process,
                    socket_dir: None,
                    js_debug: false,
                    browser: None,
                },
                Start {
                    adapter_id: "pwa-node",
                    request,
                    arguments: json!({"name": "Tempest"}),
                    breakpoints,
                    exception_filters,
                    project_root: self.root.path().canonicalize().unwrap(),
                    trust_directory: self.support.path().to_owned(),
                },
            )
            .unwrap()
        }
    }

    fn launch() -> (Project, FakeAdapter, Session, mpsc::Receiver<SessionEvent>) {
        launch_with(|_| {})
    }

    fn launch_with(
        configure: impl FnOnce(&FakeAdapter),
    ) -> (Project, FakeAdapter, Session, mpsc::Receiver<SessionEvent>) {
        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        configure(&fake);
        let (session, events) = project.start(connect, "launch", Vec::new(), None);
        (project, fake, session, events)
    }

    fn line_breakpoint(line: u32) -> SourceBreakpoint {
        SourceBreakpoint::line(line)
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
        loop {
            let event = events.recv_timeout(WAIT).unwrap();
            if !matches!(event, SessionEvent::Capabilities { .. }) {
                return event;
            }
        }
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
    fn initialize_reports_the_completions_capability() {
        let (_project, _fake, _session, events) = launch_with(|fake| {
            fake.set_capabilities(0, json!({"supportsCompletionsRequest": true}));
        });
        assert!(matches!(
            events.recv_timeout(WAIT),
            Ok(SessionEvent::Capabilities { session: ROOT, capabilities })
                if capabilities.completions
        ));
    }

    #[test]
    fn a_capabilities_event_can_turn_completions_on() {
        let (_project, fake, _session, events) = launch_with(|fake| {
            fake.set_capabilities(0, json!({"supportsLogPoints": true}));
        });
        assert!(matches!(
            events.recv_timeout(WAIT),
            Ok(SessionEvent::Capabilities { session: ROOT, capabilities })
                if !capabilities.completions
        ));
        fake.connection(0).send_event(
            "capabilities",
            json!({"capabilities": {"supportsCompletionsRequest": true}}),
        );
        assert!(matches!(
            events.recv_timeout(WAIT),
            Ok(SessionEvent::Capabilities { session: ROOT, capabilities })
                if capabilities.completions && capabilities.log_points
        ));
    }

    #[test]
    fn initialize_capabilities_are_emitted_for_the_root_and_each_child() {
        let (_project, fake, _session, events) = launch_with(|fake| {
            fake.set_capabilities(0, json!({"supportsConditionalBreakpoints": true}));
            fake.set_capabilities(1, json!({"supportsHitConditionalBreakpoints": true}));
            fake.set_capabilities(2, json!({"supportsLogPoints": true}));
        });
        assert_eq!(
            events.recv_timeout(WAIT),
            Ok(SessionEvent::Capabilities {
                session: ROOT,
                capabilities: Capabilities {
                    conditional: true,
                    ..Capabilities::default()
                },
            })
        );

        for (index, capabilities) in [
            (
                1,
                Capabilities {
                    hit_conditional: true,
                    ..Capabilities::default()
                },
            ),
            (
                2,
                Capabilities {
                    log_points: true,
                    ..Capabilities::default()
                },
            ),
        ] {
            let id = SessionId(index as u32);
            start_child(&fake.connection(0));
            assert!(matches!(
                events.recv_timeout(WAIT),
                Ok(SessionEvent::ChildStarted { session, parent: ROOT, .. }) if session == id
            ));
            assert_eq!(
                events.recv_timeout(WAIT),
                Ok(SessionEvent::Capabilities {
                    session: id,
                    capabilities
                })
            );
        }
    }

    #[test]
    fn a_capabilities_event_updates_the_connection_and_is_emitted() {
        let (_project, fake, _session, events) = launch_with(|fake| {
            fake.set_capabilities(
                0,
                json!({
                    "supportsConditionalBreakpoints": true,
                    "supportsLogPoints": true,
                    "exceptionBreakpointFilters": [{"filter": "all", "label": "Caught"}],
                }),
            );
        });
        // Discard the initialization snapshot to inspect the next update.
        assert!(matches!(
            events.try_recv(),
            Ok(SessionEvent::Capabilities { session: ROOT, .. })
        ));
        fake.connection(0).send_event(
            "capabilities",
            json!({
                "capabilities": {
                    "supportsLogPoints": false,
                    "supportsHitConditionalBreakpoints": true,
                    "exceptionBreakpointFilters": [],
                },
            }),
        );
        assert_eq!(
            events.recv_timeout(WAIT),
            Ok(SessionEvent::Capabilities {
                session: ROOT,
                capabilities: Capabilities {
                    conditional: true,
                    hit_conditional: true,
                    ..Capabilities::default()
                },
            })
        );
    }

    #[test]
    fn startup_replays_capability_changes_before_launch() {
        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        let (_session, events) = project.start_with_exception_filters(
            connect,
            "launch",
            vec![(
                PathBuf::from(SOURCE),
                vec![SourceBreakpoint {
                    condition: Some("ready".into()),
                    ..line_breakpoint(3)
                }],
            )],
            None,
            vec!["caught".into()],
        );
        let configuration_done = fake.hold(1, "configurationDone");
        let launch = fake.hold(1, "launch");
        start_child(&fake.connection(0));
        configuration_done.wait_for_request();
        let child = fake.connection(1);
        assert_eq!(
            child.received("setBreakpoints"),
            [json!({"source": {"path": SOURCE}, "breakpoints": []})]
        );
        assert_eq!(
            child.received("setExceptionBreakpoints"),
            [json!({"filters": []})]
        );
        child.send_event(
            "capabilities",
            json!({"capabilities": {
                "supportsConditionalBreakpoints": true,
                "exceptionBreakpointFilters": [{"filter": "caught", "label": "Caught"}],
            }}),
        );
        while !matches!(
            events.recv_timeout(WAIT).unwrap(),
            SessionEvent::Capabilities { session: CHILD, capabilities }
                if capabilities.conditional
        ) {}
        configuration_done.release();
        launch.wait_for_request();
        assert_eq!(
            child.received("setBreakpoints").last(),
            Some(&json!({"source": {"path": SOURCE}, "breakpoints": [
                {"line": 3, "condition": "ready"}
            ]}))
        );
        assert_eq!(
            child.received("setExceptionBreakpoints").last(),
            Some(&json!({"filters": ["caught"]}))
        );
        launch.release();
    }

    #[test]
    fn capabilities_updates_replay_breakpoints_and_exception_filters_without_edits() {
        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        let (_session, events) = project.start_with_exception_filters(
            connect,
            "launch",
            vec![(
                PathBuf::from(SOURCE),
                vec![SourceBreakpoint {
                    condition: Some("ready".into()),
                    ..line_breakpoint(3)
                }],
            )],
            None,
            vec!["caught".into()],
        );
        let root = fake.connection(0);
        assert!(matches!(
            events.recv_timeout(WAIT),
            Ok(SessionEvent::Capabilities { .. })
        ));
        assert!(matches!(
            event(&events),
            SessionEvent::Breakpoints { breakpoints, .. }
                if breakpoints.len() == 1 && !breakpoints[0].verified
        ));
        assert_eq!(
            root.received("setBreakpoints"),
            [json!({"source": {"path": SOURCE}, "breakpoints": []})]
        );
        assert_eq!(
            root.received("setExceptionBreakpoints"),
            [json!({"filters": []})]
        );

        let exception_replay = fake.hold(0, "setExceptionBreakpoints");
        root.send_event(
            "capabilities",
            json!({"capabilities": {
                "supportsConditionalBreakpoints": true,
                "exceptionBreakpointFilters": [{"filter": "caught", "label": "Caught"}],
            }}),
        );
        assert!(matches!(
            events.recv_timeout(WAIT),
            Ok(SessionEvent::Capabilities { .. })
        ));
        assert!(matches!(
            event(&events),
            SessionEvent::Breakpoints { breakpoints, .. }
                if breakpoints.len() == 1 && breakpoints[0].id == Some(1)
        ));
        exception_replay.wait_for_request();
        assert_eq!(
            root.received("setBreakpoints").last(),
            Some(
                &json!({"source": {"path": SOURCE}, "breakpoints": [{"line": 3, "condition": "ready"}]})
            )
        );
        assert_eq!(
            root.received("setExceptionBreakpoints").last(),
            Some(&json!({"filters": ["caught"]}))
        );
        exception_replay.release();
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

    fn start_browser(
        project: &Project,
        connect: Box<dyn FnMut() -> io::Result<UnixStream> + Send>,
        browser: BrowserKind,
        breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
    ) -> (Session, mpsc::Receiver<SessionEvent>) {
        Session::start(
            Transport {
                connect,
                process: None,
                socket_dir: None,
                js_debug: true,
                browser: None,
            },
            Start {
                adapter_id: browser.adapter_id(),
                request: "launch",
                arguments: json!({"type": browser.adapter_id(), "url": "http://localhost:5173"}),
                breakpoints,
                exception_filters: Vec::new(),
                project_root: project.root.path().canonicalize().unwrap(),
                trust_directory: project.support.path().to_owned(),
            },
        )
        .unwrap()
    }

    fn browser_child(root: &FakeConnection, browser: BrowserKind) {
        root.wait_for("launch");
        assert_eq!(
            root.received("launch"),
            [json!({"type": browser.adapter_id(), "url": "http://localhost:5173"})]
        );
        let reply = root.send_reverse("startDebugging", json!({
            "request": "attach",
            "configuration": {
                "type": browser.adapter_id(), "name": "Browser tab", "__pendingTargetId": "tab-1",
            },
        }));
        assert!(reply.success, "{reply:?}");
    }

    #[test]
    fn a_browser_session_initializes_root_and_child_with_its_adapter_id() {
        for (browser, adapter_id) in [
            (BrowserKind::Chrome, "pwa-chrome"),
            (BrowserKind::Edge, "pwa-msedge"),
        ] {
            let project = Project::trusted();
            let (fake, connect) = FakeAdapter::new();
            let (_session, _events) = start_browser(&project, connect, browser, Vec::new());
            let root = fake.connection(0);
            browser_child(&root, browser);
            let child = fake.connection(1);
            child.wait_for("attach");
            for connection in [root, child] {
                assert_eq!(
                    connection.received("initialize")[0]["adapterID"],
                    adapter_id
                );
            }
        }
    }

    #[test]
    fn a_browser_child_verifies_a_typescript_breakpoint_and_reports_the_ts_pause() {
        use crate::framing::{FrameReader, write_frame};
        use crate::protocol::{Message, Response};

        const TS_SOURCE: &str = "/work/src/main.ts";
        let project = Project::trusted();
        let (fake, mut connect) = FakeAdapter::new();
        let (child_stream, mut peer) = UnixStream::pair().unwrap();
        let mut reader = FrameReader::new(peer.try_clone().unwrap());
        // FakeAdapter's stackTrace response is fixed to app.js. Script the child wire here.
        let child = thread::spawn(move || {
            let mut seq = 1;
            while let Some(frame) = reader.read_frame().unwrap() {
                let Message::Request(request) = serde_json::from_slice(&frame).unwrap() else {
                    panic!("expected a child request");
                };
                let body = match request.command.as_str() {
                    "setBreakpoints" => {
                        assert_eq!(
                            request.arguments,
                            json!({
                                "source": {"path": TS_SOURCE}, "breakpoints": [{"line": 4}],
                            })
                        );
                        json!({"breakpoints": [{
                            "id": 1, "verified": false, "line": 4, "source": {"path": TS_SOURCE},
                        }]})
                    }
                    "attach" => {
                        assert_eq!(request.arguments["__pendingTargetId"], "tab-1");
                        json!({})
                    }
                    "stackTrace" => {
                        assert_eq!(request.arguments["threadId"], 1);
                        json!({"stackFrames": [{
                            "id": 0, "name": "render", "line": 5, "column": 1,
                            "source": {"path": TS_SOURCE},
                        }]})
                    }
                    "initialize" | "setExceptionBreakpoints" | "configurationDone" => json!({}),
                    command => panic!("unexpected child command: {command}"),
                };
                let response = Message::Response(Response {
                    seq,
                    request_seq: request.seq,
                    command: request.command.clone(),
                    success: true,
                    message: None,
                    body,
                });
                write_frame(&mut peer, &serde_json::to_vec(&response).unwrap()).unwrap();
                seq += 1;
                match request.command.as_str() {
                    "attach" => {
                        for (event, body) in [
                            (
                                "breakpoint",
                                json!({"reason": "changed", "breakpoint": {
                                    "id": 1, "verified": true, "line": 5, "source": {"path": TS_SOURCE},
                                }}),
                            ),
                            ("stopped", json!({"reason": "breakpoint", "threadId": 1})),
                        ] {
                            let event = Message::Event(crate::protocol::Event {
                                seq,
                                event: event.into(),
                                body,
                            });
                            write_frame(&mut peer, &serde_json::to_vec(&event).unwrap()).unwrap();
                            seq += 1;
                        }
                    }
                    "stackTrace" => break,
                    _ => {}
                }
            }
        });
        let mut child_stream = Some(child_stream);
        let mut root_pending = true;
        let (session, events) = start_browser(
            &project,
            Box::new(move || {
                if std::mem::take(&mut root_pending) {
                    connect()
                } else {
                    Ok(child_stream.take().expect("one browser child"))
                }
            }),
            BrowserKind::Chrome,
            vec![(TS_SOURCE.into(), vec![line_breakpoint(4)])],
        );
        browser_child(&fake.connection(0), BrowserKind::Chrome);
        assert!(matches!(
            event(&events),
            SessionEvent::Breakpoints { session: ROOT, .. }
        ));
        assert!(matches!(
            event(&events),
            SessionEvent::ChildStarted { session: CHILD, .. }
        ));
        assert!(
            matches!(event(&events), SessionEvent::Breakpoints { session: CHILD, source, breakpoints }
            if source == Path::new(TS_SOURCE) && breakpoints[0].line == Some(4) && !breakpoints[0].verified)
        );
        assert!(
            matches!(event(&events), SessionEvent::BreakpointChanged { session: CHILD, reason, breakpoint }
            if reason == "changed" && breakpoint.verified && breakpoint.line == Some(5))
        );
        assert!(
            matches!(event(&events), SessionEvent::Stopped { session: CHILD, reason, thread_id: Some(1), .. }
            if reason == "breakpoint")
        );
        let frames = session.stack_trace(CHILD, 1).wait(WAIT).unwrap();
        assert_eq!(frames[0].line, 5);
        assert_eq!(
            frames[0].source.as_ref().unwrap().path.as_deref(),
            Some(TS_SOURCE)
        );
        child.join().unwrap();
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
    fn an_output_event_keeps_its_variables_reference() {
        let (_project, fake, _session, events) = launch();
        fake.connection(0)
            .send_event("output", json!({"output": "", "variablesReference": 7}));
        assert!(matches!(
            event(&events),
            SessionEvent::Output { text, variables_reference: 7, .. } if text.is_empty()
        ));
    }

    #[test]
    fn an_output_event_without_a_reference_reads_zero() {
        let (_project, fake, _session, events) = launch();
        fake.connection(0)
            .send_event("output", json!({"output": "hello"}));
        assert!(matches!(
            event(&events),
            SessionEvent::Output {
                variables_reference: 0,
                ..
            }
        ));
    }

    #[test]
    fn an_output_event_with_a_reference_and_no_text_is_kept() {
        let (_project, fake, _session, events) = launch();
        let root = fake.connection(0);
        root.send_event("output", json!({}));
        root.send_event("output", json!({"variablesReference": 7}));
        assert!(matches!(
            event(&events),
            SessionEvent::Output { text, variables_reference: 7, .. } if text.is_empty()
        ));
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
                line: Some(4),
                variables_reference: 0,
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

    #[test]
    fn drop_preempts_a_stalled_child_handshake() {
        let (_project, fake, session, events) = launch();
        let hold = fake.hold(1, "configurationDone");
        start_child(&fake.connection(0));
        hold.wait_for_request();
        drop(session);

        assert_eq!(end_reason(&events), EndReason::Disconnected);
        assert_events_closed(&events);
        hold.release();
        assert!(fake.connection(1).received("launch").is_empty());
    }

    #[test]
    fn revoking_trust_during_child_configuration_prevents_launch() {
        let (project, fake, _session, events) = launch();
        let hold = fake.hold(1, "configurationDone");
        start_child(&fake.connection(0));
        hold.wait_for_request();
        std::fs::write(project.support.path().join("trust.json"), "[]").unwrap();
        hold.release();

        assert_eq!(end_reason(&events), EndReason::Untrusted);
        assert_events_closed(&events);
        assert!(fake.connection(1).received("launch").is_empty());
    }

    #[test]
    fn cancelling_a_stalled_root_handshake_prevents_launch() {
        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        let hold = fake.hold(0, "configurationDone");
        let cancelled = Arc::new(AtomicBool::new(false));
        let signal = cancelled.clone();
        let (finished, result) = mpsc::channel();
        let worker = thread::spawn(move || {
            let cancelled = || signal.load(Ordering::Acquire);
            let started = Session::start_cancellable(
                Transport {
                    connect,
                    process: None,
                    socket_dir: None,
                    js_debug: false,
                    browser: None,
                },
                Start {
                    adapter_id: "pwa-node",
                    request: "launch",
                    arguments: json!({}),
                    breakpoints: Vec::new(),
                    exception_filters: Vec::new(),
                    project_root: project.root.path().canonicalize().unwrap(),
                    trust_directory: project.support.path().to_owned(),
                },
                Some(&cancelled),
            );
            finished
                .send(matches!(started, Err(SessionError::Cancelled)))
                .unwrap();
        });
        hold.wait_for_request();
        cancelled.store(true, Ordering::Release);
        assert!(result.recv_timeout(WAIT).unwrap());
        worker.join().unwrap();
        hold.release();
        assert!(fake.connection(0).received("launch").is_empty());
    }

    #[test]
    fn revoking_trust_during_root_configuration_prevents_attach() {
        let project = Project::trusted();
        let support = project.support.path().join("trust.json");
        let (fake, connect) = FakeAdapter::new();
        let hold = fake.hold(0, "configurationDone");
        thread::scope(|scope| {
            let started = scope.spawn(move || {
                Session::start(
                    Transport {
                        connect,
                        process: None,
                        socket_dir: None,
                        js_debug: false,
                        browser: None,
                    },
                    Start {
                        adapter_id: "pwa-node",
                        request: "attach",
                        arguments: json!({}),
                        breakpoints: Vec::new(),
                        exception_filters: Vec::new(),
                        project_root: project.root.path().canonicalize().unwrap(),
                        trust_directory: project.support.path().to_owned(),
                    },
                )
            });
            hold.wait_for_request();
            std::fs::write(support, "[]").unwrap();
            hold.release();
            let result = started.join().unwrap();
            assert!(matches!(result, Err(SessionError::Untrusted)));
        });
        assert!(fake.connection(0).received("attach").is_empty());
    }

    #[test]
    fn ending_a_child_closes_all_descendants_and_keeps_its_sibling() {
        let (_project, fake, session, events) = launch();
        let root = fake.connection(0);
        let mut parent = root.clone();
        for (id, parent_id) in [
            (CHILD, ROOT),
            (SessionId(2), CHILD),
            (SessionId(3), SessionId(2)),
        ] {
            start_child(&parent);
            assert!(
                matches!(event(&events), SessionEvent::ChildStarted { session, parent, .. }
                if session == id && parent == parent_id)
            );
            parent = fake.connection(id.0 as usize);
            parent.wait_for("launch");
        }
        start_child(&root);
        assert!(matches!(
            event(&events),
            SessionEvent::ChildStarted {
                session: SessionId(4),
                parent: ROOT,
                ..
            }
        ));
        fake.connection(4).wait_for("launch");

        fake.connection(1).send_event("terminated", Value::Null);
        let mut ended = [event(&events), event(&events), event(&events)].map(|event| {
            let SessionEvent::ChildEnded { session } = event else {
                panic!("Expected child end: {event:?}");
            };
            session
        });
        ended.sort();
        assert_eq!(ended, [CHILD, SessionId(2), SessionId(3)]);
        for id in ended {
            assert_eq!(
                session.threads(id).wait(WAIT),
                Err(RequestError::UnknownSession)
            );
        }
        assert!(!session.threads(SessionId(4)).wait(WAIT).unwrap().is_empty());
        assert!(!session.threads(ROOT).wait(WAIT).unwrap().is_empty());
    }

    #[test]
    fn set_breakpoints_reaches_the_root_and_every_child() {
        let (_project, fake, session, events) = launch();
        let root = fake.connection(0);
        start_child(&root);
        assert!(matches!(
            event(&events),
            SessionEvent::ChildStarted { session: CHILD, .. }
        ));
        let child = fake.connection(1);
        child.wait_for("launch");
        start_child(&child);
        assert!(matches!(
            event(&events),
            SessionEvent::ChildStarted {
                session: SessionId(2),
                ..
            }
        ));
        let grandchild = fake.connection(2);
        session
            .set_breakpoints(Path::new(SOURCE), vec![line_breakpoint(3)])
            .unwrap();
        let expected = json!({"source": {"path": SOURCE}, "breakpoints": [{"line": 3}]});
        for connection in [&root, &child, &grandchild] {
            assert_eq!(
                connection.received("setBreakpoints"),
                std::slice::from_ref(&expected)
            );
        }
    }

    #[test]
    fn line_conditional_and_logpoint_breakpoints_serialise_their_fields() {
        let (_project, fake, session, _events) = launch_with(|fake| {
            fake.set_capabilities(
                0,
                json!({
                    "supportsConditionalBreakpoints": true,
                    "supportsHitConditionalBreakpoints": true,
                    "supportsLogPoints": true,
                }),
            );
        });
        session
            .set_breakpoints(
                Path::new(SOURCE),
                vec![
                    line_breakpoint(2),
                    SourceBreakpoint {
                        condition: Some("x > 2".into()),
                        ..line_breakpoint(3)
                    },
                    SourceBreakpoint {
                        log_message: Some("x = {x}".into()),
                        ..line_breakpoint(4)
                    },
                ],
            )
            .unwrap();
        assert_eq!(
            fake.connection(0).received("setBreakpoints"),
            [json!({
                "source": {"path": SOURCE},
                "breakpoints": [{"line": 2}, {"line": 3, "condition": "x > 2"}, {"line": 4, "logMessage": "x = {x}"}]
            })]
        );
    }

    #[test]
    fn unsupported_breakpoints_are_not_sent_and_their_replies_are_padded_in_order() {
        use crate::protocol::{
            UNSUPPORTED_CONDITIONAL_BREAKPOINTS, UNSUPPORTED_HIT_CONDITIONAL_BREAKPOINTS,
        };

        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        fake.set_capabilities(0, json!({"supportsLogPoints": true}));
        let rows = vec![
            line_breakpoint(2),
            SourceBreakpoint {
                condition: Some("x > 2".into()),
                ..line_breakpoint(3)
            },
            SourceBreakpoint {
                log_message: Some("x = {x}".into()),
                ..line_breakpoint(4)
            },
            SourceBreakpoint {
                hit_condition: Some("2".into()),
                ..line_breakpoint(5)
            },
        ];
        let (session, events) =
            project.start(connect, "launch", vec![(SOURCE.into(), rows.clone())], None);
        session
            .set_breakpoints_revisioned(Path::new(SOURCE), rows, 7)
            .unwrap();
        let request = json!({
            "source": {"path": SOURCE},
            "breakpoints": [{"line": 2}, {"line": 4, "logMessage": "x = {x}"}],
        });
        assert_eq!(
            fake.connection(0).received("setBreakpoints"),
            [request.clone(), request]
        );

        let SessionEvent::Breakpoints {
            session: ROOT,
            source,
            breakpoints,
        } = event(&events)
        else {
            panic!("expected startup breakpoint reply");
        };
        assert_eq!(source, Path::new(SOURCE));
        assert_eq!(
            breakpoints
                .iter()
                .map(|row| (row.line, row.id))
                .collect::<Vec<_>>(),
            [
                (Some(2), Some(1)),
                (Some(3), None),
                (Some(4), Some(2)),
                (Some(5), None)
            ]
        );
        assert!(!breakpoints[1].verified);
        assert_eq!(
            breakpoints[1].message.as_deref(),
            Some(UNSUPPORTED_CONDITIONAL_BREAKPOINTS)
        );
        assert!(!breakpoints[3].verified);
        assert_eq!(
            breakpoints[3].message.as_deref(),
            Some(UNSUPPORTED_HIT_CONDITIONAL_BREAKPOINTS)
        );
        assert_eq!(
            event(&events),
            SessionEvent::BreakpointsRevision {
                session: ROOT,
                source,
                revision: 7,
                breakpoints,
            }
        );
    }

    #[test]
    fn a_source_with_only_unsupported_breakpoints_still_sends_an_empty_list() {
        let (_project, fake, session, _events) = launch();
        let source = Path::new(SOURCE);
        session
            .set_breakpoints(source, vec![line_breakpoint(2)])
            .unwrap();
        let row = SourceBreakpoint {
            log_message: Some("x = {x}".into()),
            ..line_breakpoint(2)
        };
        session.set_breakpoints(source, vec![row]).unwrap();
        assert_eq!(
            fake.connection(0).received("setBreakpoints"),
            [
                json!({"source": {"path": SOURCE}, "breakpoints": [{"line": 2}]}),
                json!({"source": {"path": SOURCE}, "breakpoints": []}),
            ]
        );
        start_child(&fake.connection(0));
        let child = fake.connection(1);
        child.wait_for("launch");
        assert_eq!(
            child.received("setBreakpoints"),
            [json!({"source": {"path": SOURCE}, "breakpoints": []})]
        );
    }

    #[test]
    fn gating_is_decided_per_connection() {
        let (_project, fake, session, events) = launch_with(|fake| {
            fake.set_capabilities(0, json!({"supportsConditionalBreakpoints": true}));
            fake.set_capabilities(1, json!({"supportsLogPoints": true}));
        });
        let root = fake.connection(0);
        start_child(&root);
        let child = fake.connection(1);
        child.wait_for("launch");
        assert!(matches!(
            events.recv_timeout(WAIT),
            Ok(SessionEvent::Capabilities { session: ROOT, .. })
        ));
        assert!(matches!(
            events.recv_timeout(WAIT),
            Ok(SessionEvent::ChildStarted { session: CHILD, .. })
        ));
        assert!(matches!(
            events.recv_timeout(WAIT),
            Ok(SessionEvent::Capabilities { session: CHILD, .. })
        ));

        let rows = vec![
            SourceBreakpoint {
                condition: Some("x > 2".into()),
                ..line_breakpoint(3)
            },
            SourceBreakpoint {
                log_message: Some("x = {x}".into()),
                ..line_breakpoint(4)
            },
        ];
        session.set_breakpoints(Path::new(SOURCE), rows).unwrap();
        let expected = [
            json!({"source": {"path": SOURCE}, "breakpoints": [{"line": 3, "condition": "x > 2"}]}),
            json!({"source": {"path": SOURCE}, "breakpoints": [{"line": 4, "logMessage": "x = {x}"}]}),
        ];
        assert_eq!(root.received("setBreakpoints"), [expected[0].clone()]);
        assert_eq!(child.received("setBreakpoints"), [expected[1].clone()]);
        for id in [ROOT, CHILD] {
            assert!(
                matches!(event(&events), SessionEvent::Breakpoints { session, .. } if session == id)
            );
        }

        root.send_event(
            "capabilities",
            json!({"capabilities": {
                "supportsConditionalBreakpoints": false, "supportsLogPoints": true,
            }}),
        );
        assert!(matches!(
            events.recv_timeout(WAIT),
            Ok(SessionEvent::Capabilities { session: ROOT, .. })
        ));
        assert!(matches!(
            event(&events),
            SessionEvent::Breakpoints { session: ROOT, .. }
        ));
        assert_eq!(root.received("setBreakpoints"), expected);
        assert_eq!(child.received("setBreakpoints"), [expected[1].clone()]);
    }

    #[test]
    fn the_handshake_sends_the_stored_exception_filters_the_connection_advertises() {
        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        fake.set_capabilities(
            0,
            json!({"exceptionBreakpointFilters": [
                {"filter": "uncaught", "label": "Uncaught"},
                {"filter": "all", "label": "Caught", "default": true},
            ]}),
        );
        let (_session, _events) = project.start_with_exception_filters(
            connect,
            "launch",
            Vec::new(),
            None,
            vec!["uncaught".into(), "unknown".into()],
        );
        assert_eq!(
            fake.connection(0).received("setExceptionBreakpoints"),
            [json!({"filters": ["uncaught"]})]
        );
    }

    #[test]
    fn set_exception_filters_reaches_live_connections_and_is_replayed_to_a_new_child() {
        let (_project, fake, session, _events) = launch_with(|fake| {
            for (index, filter) in [(0, "uncaught"), (1, "all"), (2, "uncaught")] {
                fake.set_capabilities(
                    index,
                    json!({
                        "exceptionBreakpointFilters": [{"filter": filter, "label": filter}],
                    }),
                );
            }
        });
        let root = fake.connection(0);
        start_child(&root);
        let child = fake.connection(1);
        child.wait_for("launch");
        session
            .set_exception_filters(vec!["all".into(), "uncaught".into()])
            .unwrap();
        assert_eq!(
            root.received("setExceptionBreakpoints"),
            [json!({"filters": []}), json!({"filters": ["uncaught"]})]
        );
        assert_eq!(
            child.received("setExceptionBreakpoints"),
            [json!({"filters": []}), json!({"filters": ["all"]})]
        );
        start_child(&root);
        let later_child = fake.connection(2);
        later_child.wait_for("launch");
        assert_eq!(
            later_child.received("setExceptionBreakpoints"),
            [json!({"filters": ["uncaught"]})]
        );
        session.set_exception_filters(Vec::new()).unwrap();
        for connection in [&root, &child, &later_child] {
            assert_eq!(
                connection.received("setExceptionBreakpoints").last(),
                Some(&json!({"filters": []}))
            );
        }
    }

    #[test]
    fn an_unadvertised_exception_filter_is_never_sent() {
        let (_project, fake, session, _events) = launch_with(|fake| {
            fake.set_capabilities(
                0,
                json!({"exceptionBreakpointFilters": [
                    {"filter": "all", "label": "Caught"}
                ]}),
            );
        });
        let root = fake.connection(0);
        session
            .set_exception_filters(vec!["unknown".into()])
            .unwrap();
        assert_eq!(
            root.received("setExceptionBreakpoints"),
            [json!({"filters": []}), json!({"filters": []})]
        );
        session
            .set_exception_filters(vec!["all".into(), "unknown".into()])
            .unwrap();
        assert_eq!(
            root.received("setExceptionBreakpoints").last(),
            Some(&json!({"filters": ["all"]}))
        );
    }

    #[test]
    fn breakpoints_set_before_a_child_starts_are_replayed_to_it() {
        let (_project, fake, session, _events) = launch();
        session
            .set_breakpoints(Path::new(SOURCE), vec![line_breakpoint(2)])
            .unwrap();
        start_child(&fake.connection(0));
        let child = fake.connection(1);
        child.wait_for("launch");
        assert_eq!(
            child.received("setBreakpoints"),
            [json!({
                "source": {"path": SOURCE}, "breakpoints": [{"line": 2}]
            })]
        );
        assert_eq!(
            child.commands(),
            [
                "initialize",
                "setBreakpoints",
                "setExceptionBreakpoints",
                "configurationDone",
                "launch"
            ]
        );
    }

    #[test]
    fn an_edit_during_child_start_reaches_the_child() {
        let (_project, fake, session, _events) = launch();
        let hold = fake.hold(1, "initialize");
        session
            .set_breakpoints(Path::new(SOURCE), vec![line_breakpoint(2)])
            .unwrap();
        start_child(&fake.connection(0));
        hold.wait_for_request();
        assert!(matches!(
            session.shared.configuration.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
        thread::scope(|scope| {
            let (editing, started) = mpsc::sync_channel(0);
            let (finished, result) = mpsc::channel();
            let session = &session;
            scope.spawn(move || {
                editing.send(()).unwrap();
                let result = session.set_breakpoints(Path::new(SOURCE), vec![line_breakpoint(7)]);
                let _ = finished.send(result);
            });
            started.recv_timeout(WAIT).unwrap();
            let early = result.recv_timeout(Duration::from_millis(50));
            hold.release();
            assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
            result.recv_timeout(WAIT).unwrap().unwrap();
        });
        assert_eq!(
            fake.connection(1).received("setBreakpoints"),
            [
                json!({"source": {"path": SOURCE}, "breakpoints": [{"line": 2}]}),
                json!({"source": {"path": SOURCE}, "breakpoints": [{"line": 7}]}),
            ]
        );
    }

    #[test]
    fn clearing_a_source_sends_an_empty_list() {
        let (_project, fake, session, _events) = launch();
        session
            .set_breakpoints(Path::new(SOURCE), vec![line_breakpoint(2)])
            .unwrap();
        session
            .set_breakpoints(Path::new(SOURCE), Vec::new())
            .unwrap();
        let root = fake.connection(0);
        assert_eq!(
            root.received("setBreakpoints").last(),
            Some(&json!({"source": {"path": SOURCE}, "breakpoints": []}))
        );
        start_child(&root);
        let child = fake.connection(1);
        child.wait_for("launch");
        assert!(child.received("setBreakpoints").is_empty());
    }

    #[test]
    fn each_connection_reports_its_own_breakpoints_event() {
        let (_project, fake, session, events) = launch();
        start_child(&fake.connection(0));
        assert!(matches!(
            event(&events),
            SessionEvent::ChildStarted { session: CHILD, .. }
        ));
        session
            .set_breakpoints(Path::new(SOURCE), vec![line_breakpoint(4)])
            .unwrap();
        for id in [ROOT, CHILD] {
            assert!(
                matches!(event(&events), SessionEvent::Breakpoints { session, source, breakpoints }
                if session == id && source == Path::new(SOURCE) && breakpoints.len() == 1 &&
                    breakpoints[0].id == Some(1) && !breakpoints[0].verified && breakpoints[0].line == Some(4))
            );
        }
    }

    #[test]
    fn threads_stack_scopes_and_variables_decode() {
        let (_project, fake, session, _events) = launch();
        assert_eq!(
            session.threads(ROOT).wait(WAIT).unwrap(),
            [Thread {
                id: 0,
                name: "app.js [1]".into()
            }]
        );
        let frames = session.stack_trace(ROOT, 0).wait(WAIT).unwrap();
        assert_eq!(
            frames,
            [StackFrame {
                id: 0,
                name: "global.add".into(),
                line: 2,
                column: 15,
                source: Some(crate::protocol::Source {
                    name: Some("app.js".into()),
                    path: Some(SOURCE.into())
                }),
            }]
        );
        let scopes = session.scopes(ROOT, frames[0].id).wait(WAIT).unwrap();
        assert_eq!(
            scopes,
            [Scope {
                name: "Local: add".into(),
                variables_reference: 1,
                expensive: false
            }]
        );
        let variables = session
            .variables(ROOT, scopes[0].variables_reference)
            .wait(WAIT)
            .unwrap();
        assert_eq!(
            variables,
            [
                Variable {
                    name: "a".into(),
                    value: "0".into(),
                    type_name: Some("number".into()),
                    variables_reference: 0
                },
                Variable {
                    name: "b".into(),
                    value: "1".into(),
                    type_name: Some("number".into()),
                    variables_reference: 0
                },
            ]
        );
        let root = fake.connection(0);
        assert_eq!(
            root.received("stackTrace"),
            [json!({"threadId": 0, "startFrame": 0, "levels": 50})]
        );
        assert_eq!(root.received("scopes"), [json!({"frameId": 0})]);
        assert_eq!(
            root.received("variables"),
            [json!({"variablesReference": 1})]
        );
    }

    #[test]
    fn evaluate_still_sends_the_repl_context() {
        let (_project, fake, session, _events) = launch();
        let result = session.evaluate(ROOT, Some(0), "a + b").wait(WAIT).unwrap();
        assert_eq!(
            result,
            EvaluateResult {
                result: "1".into(),
                type_name: Some("number".into()),
                variables_reference: 0
            }
        );
        session.evaluate(ROOT, None, "1").wait(WAIT).unwrap();
        assert_eq!(
            fake.connection(0).received("evaluate"),
            [
                json!({"expression": "a + b", "frameId": 0, "context": "repl"}),
                json!({"expression": "1", "context": "repl"}),
            ]
        );
    }

    #[test]
    fn evaluate_in_sends_the_watch_context() {
        let (_project, fake, session, _events) = launch();
        session
            .evaluate_in(ROOT, Some(0), "a + b", EvaluateContext::Watch)
            .wait(WAIT)
            .unwrap();
        assert_eq!(
            fake.connection(0).received("evaluate"),
            [json!({"expression": "a + b", "frameId": 0, "context": "watch"})]
        );
    }

    #[test]
    fn evaluate_in_sends_the_hover_context() {
        let (_project, fake, session, _events) = launch();
        session
            .evaluate_in(ROOT, Some(0), "a + b", EvaluateContext::Hover)
            .wait(WAIT)
            .unwrap();
        assert_eq!(
            fake.connection(0).received("evaluate"),
            [json!({"expression": "a + b", "frameId": 0, "context": "hover"})]
        );
    }

    #[test]
    fn a_failed_evaluate_returns_the_body_error_format() {
        let (_project, _fake, session, _events) = launch();
        assert_eq!(
            session.evaluate(ROOT, None, "boom").wait(WAIT),
            Err(RequestError::Failed {
                command: "evaluate".into(),
                message: "Uncaught ReferenceError".into(),
            })
        );
    }

    #[test]
    fn completions_sends_text_line_and_a_utf16_column() {
        let (_project, fake, session, _events) = launch_with(|fake| {
            fake.set_capabilities(0, json!({"supportsCompletionsRequest": true}));
        });
        let text = "const tiếng = 1;\n😀.na";
        session
            .completions(ROOT, Some(4), text, text.len())
            .wait(WAIT)
            .unwrap();
        assert_eq!(
            fake.connection(0).received("completions"),
            [json!({"text": text, "line": 2, "column": 6, "frameId": 4})]
        );
    }

    #[test]
    fn completions_omits_frame_id_when_none() {
        let (_project, fake, session, _events) = launch();
        session
            .completions(ROOT, None, "pro", 2)
            .wait(WAIT)
            .unwrap();
        assert_eq!(
            fake.connection(0).received("completions"),
            [json!({"text": "pro", "line": 1, "column": 3})]
        );
    }

    #[test]
    fn completions_decode_label_type_sort_text_and_range() {
        let (_project, _fake, session, _events) = launch();
        assert_eq!(
            session
                .completions(ROOT, None, "o.na", 4)
                .wait(WAIT)
                .unwrap(),
            [
                crate::protocol::CompletionItem {
                    label: "name".into(),
                    text: Some("name".into()),
                    sort_text: None,
                    kind: Some("property".into()),
                    start: Some(2),
                    length: Some(2),
                },
                crate::protocol::CompletionItem {
                    label: "namespace".into(),
                    text: None,
                    sort_text: Some("z".into()),
                    kind: None,
                    start: None,
                    length: None,
                }
            ]
        );
    }

    #[test]
    fn step_requests_send_the_thread_id() {
        let (_project, fake, session, _events) = launch();
        for request in [
            session.continue_(ROOT, 1),
            session.next(ROOT, 2),
            session.step_in(ROOT, 3),
            session.step_out(ROOT, 4),
            session.pause(ROOT, 5),
        ] {
            request.wait(WAIT).unwrap();
        }
        let root = fake.connection(0);
        for (id, command) in (1..=5).zip(["continue", "next", "stepIn", "stepOut", "pause"]) {
            assert_eq!(root.received(command), [json!({"threadId": id})]);
        }
    }

    #[test]
    fn a_request_for_an_unknown_session_fails_without_writing() {
        let (_project, fake, session, _events) = launch();
        let root = fake.connection(0);
        root.wait_for("launch");
        assert_eq!(
            session.threads(SessionId(99)).wait(Duration::ZERO),
            Err(RequestError::UnknownSession)
        );
        session.terminate().wait(WAIT).unwrap();
        assert_eq!(root.received("terminate"), [json!({})]);
        assert!(root.received("threads").is_empty());
    }

    #[test]
    fn disconnect_terminates_a_launched_debuggee() {
        let (_project, fake, session, _events) = launch();
        session.disconnect().unwrap();
        assert_eq!(
            fake.connection(0).received("disconnect"),
            [json!({"terminateDebuggee": true})]
        );
    }

    #[test]
    fn disconnect_leaves_an_attached_debuggee_running() {
        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        let (session, _events) = project.start(connect, "attach", Vec::new(), None);
        session.disconnect().unwrap();
        assert_eq!(
            fake.connection(0).received("disconnect"),
            [json!({"terminateDebuggee": false})]
        );
    }

    #[test]
    fn disconnect_ends_the_session_with_disconnected() {
        let (_project, _fake, session, events) = launch();
        session.disconnect().unwrap();
        assert_eq!(end_reason(&events), EndReason::Disconnected);
        assert_events_closed(&events);
    }

    #[test]
    fn terminated_during_disconnect_still_ends_disconnected() {
        let (_project, fake, session, events) = launch();
        let hold = fake.hold(0, "disconnect");
        let disconnect = thread::spawn(move || session.disconnect());
        hold.wait_for_request();
        fake.connection(0).send_event("terminated", json!({}));
        assert_eq!(end_reason(&events), EndReason::Disconnected);
        assert_events_closed(&events);
        hold.release();
        assert_eq!(disconnect.join().unwrap(), Err(RequestError::Closed));
    }

    #[test]
    fn shutdown_disconnect_sends_terminate_debuggee_false_then_ends_disconnected() {
        let project = Project::trusted();
        let (fake, connect) = FakeAdapter::new();
        let (session, events) = project.start(connect, "attach", Vec::new(), None);
        let shutdown = session.shutdown_handle();
        assert_eq!(shutdown.adapter_pid(), None);
        shutdown.disconnect(false, WAIT);
        assert_eq!(
            fake.connection(0).received("disconnect"),
            [json!({"terminateDebuggee": false})]
        );
        assert_eq!(end_reason(&events), EndReason::Disconnected);
        assert_events_closed(&events);
    }

    #[test]
    fn shutdown_disconnect_gives_up_after_the_wait_when_the_reply_is_held() {
        let (_project, fake, session, events) = launch();
        let hold = fake.hold(0, "disconnect");
        let wait = Duration::from_millis(50);
        let started = std::time::Instant::now();
        session.shutdown_handle().disconnect(false, wait);
        let elapsed = started.elapsed();
        hold.wait_for_request();
        assert!(
            elapsed >= wait && elapsed < Duration::from_secs(1),
            "{elapsed:?}"
        );
        assert_eq!(end_reason(&events), EndReason::Disconnected);
        assert_events_closed(&events);
    }

    #[test]
    fn shutdown_disconnect_reaches_the_adapter_while_a_variables_request_is_held() {
        let (_project, fake, session, events) = launch();
        fake.suppress_reply(0, "variables");
        let root = fake.connection(0);
        let pending = session.variables(ROOT, 1);
        root.wait_for("variables");
        let worker = thread::spawn(move || pending.wait(WAIT));

        session.shutdown_handle().disconnect(false, WAIT);

        assert_eq!(
            root.received("disconnect"),
            [json!({"terminateDebuggee": false})]
        );
        assert_eq!(end_reason(&events), EndReason::Disconnected);
        assert_eq!(worker.join().unwrap(), Err(RequestError::Closed));
    }

    #[test]
    fn terminated_during_shutdown_disconnect_still_ends_disconnected() {
        let (_project, fake, session, events) = launch();
        let hold = fake.hold(0, "disconnect");
        let shutdown = session.shutdown_handle();
        let worker = thread::spawn(move || shutdown.disconnect(false, WAIT));
        hold.wait_for_request();
        fake.connection(0).send_event("terminated", Value::Null);
        assert_eq!(end_reason(&events), EndReason::Disconnected);
        assert_events_closed(&events);
        hold.release();
        worker.join().unwrap();
    }

    #[test]
    fn shutdown_disconnect_after_the_root_closed_only_ends_the_session() {
        let (_project, fake, session, events) = launch();
        let root = fake.connection(0);
        root.close();
        assert_eq!(end_reason(&events), EndReason::ConnectionClosed);
        session.shutdown_handle().disconnect(false, WAIT);
        assert!(root.received("disconnect").is_empty());
        assert_events_closed(&events);
    }

    #[test]
    fn shutdown_disconnect_kills_on_time_when_the_adapter_stops_reading() {
        let project = Project::trusted();
        let (fake, mut connect) = FakeAdapter::new();
        let (capture, captured) = mpsc::sync_channel(1);
        let connect = Box::new(move || {
            let client = connect()?;
            let _ = capture.try_send(client.try_clone()?);
            Ok(client)
        });
        let process = tempest_process::spawn(&tempest_process::Spec {
            program: "/bin/sleep".into(),
            args: vec!["30".into()],
            cwd: project.root.path().into(),
            env: Vec::new(),
            env_remove: Vec::new(),
        })
        .unwrap();
        let killer = process.killer();
        let (session, events) = project.start(connect, "attach", Vec::new(), Some(process));
        let client = captured.recv_timeout(WAIT).unwrap();
        let hold = fake.hold(0, "threads");
        let pending = session.threads(ROOT);
        hold.fill_socket_while_reader_is_held(&client);

        let shutdown = session.shutdown_handle();
        assert_eq!(shutdown.adapter_pid(), Some(killer.pid()));
        let (finished, completion) = mpsc::channel();
        let worker = thread::spawn(move || {
            shutdown.disconnect(false, Duration::from_millis(50));
            let _ = finished.send(());
        });
        let result = completion.recv_timeout(Duration::from_secs(1));
        if result.is_err() {
            // Unblock a synchronous write before joining the worker on failure.
            client.shutdown(std::net::Shutdown::Both).unwrap();
        }
        worker.join().unwrap();
        assert_eq!(result, Ok(()), "disconnect stayed blocked on the write");
        assert_eq!(end_reason(&events), EndReason::Disconnected);
        assert_eq!(pending.wait(WAIT), Err(RequestError::Closed));
        assert!(
            !killer.kill(),
            "shutdown did not request adapter termination"
        );
        session.shutdown_handle().wait_for_adapter(WAIT);
    }
}
