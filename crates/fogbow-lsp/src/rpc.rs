//! Bidirectional JSON-RPC routing over an owned asynchronous transport.
use crate::framing::{FrameReader, Line, LineReader, write_frame, write_line};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fmt,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, oneshot},
    task::AbortHandle,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResponseError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    Unsupported,
    Closed,
    Transport(String),
    Protocol(String),
    Remote(ResponseError),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Sent,
    Received,
}
#[derive(Clone, Debug, PartialEq)]
pub enum TraceRecord {
    Message {
        direction: Direction,
        message: Value,
    },
    Stderr(String),
    Client(String),
}
pub type TraceSink = Arc<dyn Fn(TraceRecord) + Send + Sync>;
type Handler = Arc<dyn Fn(Value, Value, &Arc<State>) -> Result<(), Error> + Send + Sync>;
type NotificationHandler = Arc<dyn Fn(Value) + Send + Sync>;
#[derive(Debug, PartialEq)]
pub enum Event {
    Notification { method: String, params: Value },
    Closed(Error),
}
struct Outgoing {
    message: Value,
    sent: Option<oneshot::Sender<Result<(), Error>>>,
}
#[derive(Default)]
struct Pending {
    next_id: u64,
    closed: Option<Error>,
    requests: HashMap<u64, oneshot::Sender<Result<Value, Error>>>,
}
struct State {
    pending: Mutex<Pending>,
    handlers: Mutex<HashMap<String, Handler>>,
    notification_handlers: Mutex<HashMap<String, NotificationHandler>>,
    outgoing: mpsc::UnboundedSender<Outgoing>,
    events: mpsc::UnboundedSender<Event>,
    tasks: Mutex<Vec<AbortHandle>>,
    lines: bool,
    skipped_lines: AtomicUsize,
}

enum Framing<R> {
    ContentLength(FrameReader<R>),
    Lines(LineReader<R>),
}
impl State {
    fn close(&self, error: Error) {
        let mut pending = self.pending.lock().unwrap();
        if pending.closed.is_some() {
            return;
        }
        pending.closed = Some(error.clone());
        for (_, request) in pending.requests.drain() {
            let _ = request.send(Err(error.clone()));
        }
        let _ = self.events.send(Event::Closed(error));
        for task in self.tasks.lock().unwrap().iter() {
            task.abort();
        }
    }
    fn enqueue(&self, outgoing: Outgoing) -> Result<(), Error> {
        let pending = self.pending.lock().unwrap();
        if let Some(error) = &pending.closed {
            return Err(error.clone());
        }
        self.outgoing.send(outgoing).map_err(|_| Error::Closed)
    }
    fn dispatch(self: &Arc<Self>, mut message: Value) -> Result<(), Error> {
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err(Error::Protocol("expected JSON-RPC 2.0 object".into()));
        }
        if let Some(method) = message.get("method") {
            let method = method
                .as_str()
                .ok_or_else(|| Error::Protocol("invalid method".into()))?;
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            if let Some(id) = message.get("id") {
                if !(id.is_null() || id.is_string() || id.is_i64() || id.is_u64()) {
                    return Err(Error::Protocol("invalid request id".into()));
                }
                let handler = self.handlers.lock().unwrap().get(method).cloned();
                if let Some(handler) = handler {
                    handler(params, id.clone(), self)?;
                } else {
                    answer(
                        self,
                        id.clone(),
                        Err(ResponseError {
                            code: -32601,
                            message: "Method not found".into(),
                            data: None,
                        }),
                    )?;
                }
            } else {
                let handler = self
                    .notification_handlers
                    .lock()
                    .unwrap()
                    .get(method)
                    .cloned();
                if let Some(handler) = handler {
                    handler(params);
                } else {
                    let _ = self.events.send(Event::Notification {
                        method: method.into(),
                        params,
                    });
                }
            }
        } else {
            if message.get("id").is_some_and(Value::is_null)
                && message.get("result").is_none()
                && let Some(error) = message.get("error")
            {
                let _: ResponseError = serde_json::from_value(error.clone())
                    .map_err(|error| Error::Protocol(error.to_string()))?;
                // The transport trace already records this uncorrelated error.
                return Ok(());
            }
            let id = message
                .get("id")
                .and_then(Value::as_u64)
                .ok_or_else(|| Error::Protocol("invalid response id".into()))?;
            let result = match (
                message.get("result").is_some(),
                message.get("error").is_some(),
            ) {
                (true, false) => Ok(message.get_mut("result").unwrap().take()),
                (false, true) => Err(Error::Remote(
                    serde_json::from_value(message.get_mut("error").unwrap().take())
                        .map_err(|e| Error::Protocol(e.to_string()))?,
                )),
                _ => {
                    return Err(Error::Protocol(
                        "response needs exactly one result or error".into(),
                    ));
                }
            };
            if let Some(request) = self.pending.lock().unwrap().requests.remove(&id) {
                let _ = request.send(result);
            }
        }
        Ok(())
    }
}
impl Drop for State {
    fn drop(&mut self) {
        for task in self.tasks.get_mut().unwrap().drain(..) {
            task.abort();
        }
    }
}

#[derive(Clone)]
pub struct Router {
    state: Arc<State>,
}
impl Router {
    pub fn start<R, W>(
        reader: R,
        writer: W,
        trace: Option<TraceSink>,
    ) -> (Self, mpsc::UnboundedReceiver<Event>)
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self::start_transport(
            Framing::ContentLength(FrameReader::new(reader)),
            writer,
            trace,
        )
    }

    /// Starts a newline-delimited transport with no protocol tracing or LSP cancellation.
    pub fn start_lines<R, W>(reader: R, writer: W) -> (Self, mpsc::UnboundedReceiver<Event>)
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self::start_transport(Framing::Lines(LineReader::new(reader)), writer, None)
    }

    fn start_transport<R, W>(
        mut reader: Framing<R>,
        mut writer: W,
        trace: Option<TraceSink>,
    ) -> (Self, mpsc::UnboundedReceiver<Event>)
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let lines = matches!(reader, Framing::Lines(_));
        let (outgoing, mut rx) = mpsc::unbounded_channel::<Outgoing>();
        let (events, event_rx) = mpsc::unbounded_channel();
        let state = Arc::new(State {
            pending: Mutex::default(),
            handlers: Mutex::default(),
            notification_handlers: Mutex::default(),
            outgoing,
            events,
            tasks: Mutex::default(),
            lines,
            skipped_lines: AtomicUsize::new(0),
        });
        let weak = Arc::downgrade(&state);
        let writer_trace = trace.clone();
        let write = tokio::spawn(async move {
            while let Some(outgoing) = rx.recv().await {
                let bytes = serde_json::to_vec(&outgoing.message).expect("JSON value serializes");
                let result = if lines {
                    write_line(&mut writer, &bytes).await
                } else {
                    write_frame(&mut writer, &bytes).await
                }
                .map_err(|e| Error::Transport(e.to_string()));
                if result.is_ok() {
                    record(&writer_trace, Direction::Sent, outgoing.message);
                }
                if let Some(sent) = outgoing.sent {
                    let _ = sent.send(result.clone());
                }
                if let Err(error) = result {
                    if let Some(state) = weak.upgrade() {
                        state.close(error);
                    }
                    break;
                }
            }
        });
        let weak = Arc::downgrade(&state);
        let read = tokio::spawn(async move {
            let error = loop {
                let frame = match &mut reader {
                    Framing::ContentLength(reader) => reader.read_frame().await.map_err(|error| {
                        if error.kind() == std::io::ErrorKind::InvalidData {
                            Error::Protocol(error.to_string())
                        } else {
                            Error::Transport(error.to_string())
                        }
                    }),
                    Framing::Lines(reader) => match reader.read_line().await {
                        Ok(Some(Line::Body(body))) => Ok(Some(body)),
                        Ok(Some(Line::Oversized)) => {
                            Err(Error::Protocol("line exceeds size limit".into()))
                        }
                        Ok(None) => Ok(None),
                        Err(error) => Err(Error::Transport(error.to_string())),
                    },
                };
                let Some(state) = weak.upgrade() else {
                    return;
                };
                let result = match frame {
                    Ok(Some(bytes)) => match serde_json::from_slice::<Value>(&bytes) {
                        Ok(message) => {
                            if trace.is_some() {
                                #[cfg(test)]
                                RECEIVED_TRACE_COPIES.with(|count| count.set(count.get() + 1));
                                record(&trace, Direction::Received, message.clone());
                            }
                            state.dispatch(message)
                        }
                        Err(error) => Err(Error::Protocol(error.to_string())),
                    },
                    Ok(None) => break Error::Closed,
                    Err(error) => Err(error),
                };
                match result {
                    Err(Error::Protocol(_)) if lines => {
                        state.skipped_lines.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(error) => break error,
                    Ok(()) => {}
                }
            };
            if let Some(state) = weak.upgrade() {
                state.close(error);
            }
        });
        {
            // Register while holding the same lock as close, including a peer
            // that exits before these tasks have finished being installed.
            let pending = state.pending.lock().unwrap();
            let mut tasks = state.tasks.lock().unwrap();
            tasks.extend([read.abort_handle(), write.abort_handle()]);
            if pending.closed.is_some() {
                for task in tasks.iter() {
                    task.abort();
                }
            }
        }
        (Self { state }, event_rx)
    }
    /// Number of malformed or oversized records discarded in newline mode.
    pub fn skipped_lines(&self) -> usize {
        self.state.skipped_lines.load(Ordering::Relaxed)
    }
    /// Handlers run on the transport executor and must return without blocking.
    pub fn register_request_handler(
        &self,
        method: impl Into<String>,
        handler: impl Fn(Value) -> Result<Value, ResponseError> + Send + Sync + 'static,
    ) {
        self.state.handlers.lock().unwrap().insert(
            method.into(),
            Arc::new(move |params, id, state| answer(state, id, handler(params))),
        );
    }
    /// The handler may forward its responder to another task before returning.
    pub fn register_deferred_request_handler(
        &self,
        method: impl Into<String>,
        on_drop: Result<Value, ResponseError>,
        handler: impl Fn(Value, Responder) + Send + Sync + 'static,
    ) {
        self.state.handlers.lock().unwrap().insert(
            method.into(),
            Arc::new(move |params, id, state| {
                handler(
                    params,
                    Responder {
                        state: Arc::downgrade(state),
                        pending: Some((id, on_drop.clone())),
                        received_at: Instant::now(),
                    },
                );
                Ok(())
            }),
        );
    }
    /// Routes a notification through a nonblocking handler instead of the event receiver.
    /// The handler runs in wire order with any request handlers.
    pub fn register_notification_handler(
        &self,
        method: impl Into<String>,
        handler: impl Fn(Value) + Send + Sync + 'static,
    ) {
        self.state
            .notification_handlers
            .lock()
            .unwrap()
            .insert(method.into(), Arc::new(handler));
    }
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, Error> {
        let (tx, rx) = oneshot::channel();
        let id = {
            let mut pending = self.state.pending.lock().unwrap();
            if let Some(error) = &pending.closed {
                return Err(error.clone());
            }
            pending.next_id += 1;
            let id = pending.next_id;
            pending.requests.insert(id, tx);
            id
        };
        let _guard = RequestGuard {
            id,
            state: Arc::downgrade(&self.state),
        };
        let mut message = call(method, params);
        message["id"] = id.into();
        self.state.enqueue(Outgoing {
            message,
            sent: None,
        })?;
        rx.await.unwrap_or(Err(Error::Closed))
    }
    /// Resolves after the complete frame is written, including for exit at shutdown.
    pub async fn notify(&self, method: &str, params: Value) -> Result<(), Error> {
        self.send_notification(call(method, params)).await
    }
    /// Sends a notification with an explicit params field, including JSON null.
    pub async fn notify_with_params(&self, method: &str, params: Value) -> Result<(), Error> {
        self.send_notification(json!({"jsonrpc":"2.0", "method":method, "params":params}))
            .await
    }
    async fn send_notification(&self, message: Value) -> Result<(), Error> {
        let (sent, rx) = oneshot::channel();
        self.state.enqueue(Outgoing {
            message,
            sent: Some(sent),
        })?;
        rx.await.unwrap_or(Err(Error::Closed))
    }
    pub fn close(&self) {
        self.state.close(Error::Closed);
    }
}
struct RequestGuard {
    id: u64,
    state: Weak<State>,
}
impl Drop for RequestGuard {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            let cancelled = state
                .pending
                .lock()
                .unwrap()
                .requests
                .remove(&self.id)
                .is_some();
            if cancelled && !state.lines {
                let _ = state.enqueue(Outgoing {
                    message: call("$/cancelRequest", json!({"id": self.id})),
                    sent: None,
                });
            }
        }
    }
}
fn call(method: &str, params: Value) -> Value {
    let mut message = json!({"jsonrpc":"2.0", "method":method});
    if !params.is_null() {
        message["params"] = params;
    }
    message
}
fn record(trace: &Option<TraceSink>, direction: Direction, message: Value) {
    if let Some(trace) = trace {
        trace(TraceRecord::Message { direction, message });
    }
}

#[cfg(test)]
thread_local! { static RECEIVED_TRACE_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
mod tests;

/// Owns the single response to a server request.
#[derive(Debug)]
pub struct Responder {
    state: Weak<State>,
    pending: Option<(Value, Result<Value, ResponseError>)>,
    received_at: Instant,
}

impl PartialEq for Responder {
    fn eq(&self, other: &Self) -> bool {
        self.state.ptr_eq(&other.state) && self.pending == other.pending
    }
}

impl Responder {
    /// Check whether the responder came from this exact transport.
    pub fn belongs_to(&self, router: &Router) -> bool {
        self.state.ptr_eq(&Arc::downgrade(&router.state))
    }

    /// When the deferred request reached its transport's handler.
    pub fn received_at(&self) -> Instant {
        self.received_at
    }

    pub fn respond(mut self, result: Result<Value, ResponseError>) {
        if let Some((id, _)) = self.pending.take()
            && let Some(state) = self.state.upgrade()
        {
            let _ = answer(&state, id, result);
        }
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        if let Some((id, result)) = self.pending.take()
            && let Some(state) = self.state.upgrade()
        {
            let _ = answer(&state, id, result);
        }
    }
}

fn answer(state: &State, id: Value, result: Result<Value, ResponseError>) -> Result<(), Error> {
    let message = match result {
        Ok(result) => json!({"jsonrpc":"2.0", "id":id, "result":result}),
        Err(error) => json!({"jsonrpc":"2.0", "id":id, "error":error}),
    };
    state.enqueue(Outgoing {
        message,
        sent: None,
    })
}

#[cfg(test)]
pub(crate) fn exchange<F, T>(
    steps: Vec<crate::test_support::Step>,
    client: impl FnOnce(crate::lifecycle::Connection) -> F,
) -> T
where
    F: std::future::Future<Output = T>,
{
    use crate::{
        lifecycle::{Connection, Encoding},
        test_support::FakeServer,
    };
    use std::time::Duration;
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            let (transport, peer) = FakeServer::pair();
            let (reader, writer) = tokio::io::split(transport);
            let (router, _events) = Router::start(reader, writer, None);
            tokio::time::timeout(Duration::from_secs(3), async {
                let (result, server) = futures::join!(
                    client(Connection {
                        router,
                        capabilities: Arc::default(),
                        encoding: Encoding::Utf16,
                        generation: 1,
                        process_id: 0,
                    }),
                    peer.run(steps),
                );
                server.unwrap();
                result
            })
            .await
            .expect("fake exchange timed out")
        })
}
