use crate::framing::{FrameReader, write_frame};
use crate::protocol::{Event, Message, Request, Response};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Adapter {
    connections: Mutex<Vec<Arc<FakeConnection>>>,
    accepted: Condvar,
    start_failure: Mutex<Option<String>>,
    capabilities: Mutex<HashMap<usize, Value>>,
    gates: Mutex<HashMap<(usize, String), Gate>>,
}

#[derive(Clone)]
pub(crate) struct FakeAdapter(Arc<Adapter>);

impl FakeAdapter {
    pub(crate) fn new() -> (Self, Box<dyn FnMut() -> io::Result<UnixStream> + Send>) {
        let adapter = Arc::new(Adapter::default());
        let fake = Self(Arc::clone(&adapter));
        let connect = Box::new(move || {
            let (client, peer) = UnixStream::pair()?;
            let reader = FrameReader::new(peer.try_clone()?);
            let connection = Arc::new(FakeConnection {
                wire: Mutex::new((peer, 1)),
                requests: Mutex::new(Vec::new()),
                received: Condvar::new(),
                replies: Mutex::new(HashMap::new()),
            });
            let mut connections = adapter.connections.lock().unwrap();
            let index = connections.len();
            let server = Arc::clone(&connection);
            let shared = Arc::clone(&adapter);
            thread::Builder::new().spawn(move || server.serve(reader, &shared, index))?;
            connections.push(connection);
            adapter.accepted.notify_all();
            Ok(client)
        });
        (fake, connect)
    }

    pub(crate) fn connection(&self, index: usize) -> Arc<FakeConnection> {
        let connections = self.0.connections.lock().unwrap();
        let (connections, _) = self
            .0
            .accepted
            .wait_timeout_while(connections, TIMEOUT, |connections| {
                connections.len() <= index
            })
            .unwrap();
        Arc::clone(
            connections
                .get(index)
                .expect("adapter did not accept connection"),
        )
    }

    pub(crate) fn fail_start(&self, message: &str) {
        self.0
            .start_failure
            .lock()
            .unwrap()
            .replace(message.to_owned());
    }

    pub(crate) fn set_capabilities(&self, index: usize, capabilities: Value) {
        self.0
            .capabilities
            .lock()
            .unwrap()
            .insert(index, capabilities);
    }

    pub(crate) fn hold(&self, index: usize, command: &str) -> HeldRequest {
        let (arrival, arrived) = mpsc::channel();
        let (resume, resumed) = mpsc::channel();
        self.0
            .gates
            .lock()
            .unwrap()
            .insert((index, command.to_owned()), Gate::Held { arrival, resumed });
        HeldRequest { arrived, resume }
    }

    /// Leave a request pending while the reader continues to serve other commands.
    pub(crate) fn suppress_reply(&self, index: usize, command: &str) {
        self.0
            .gates
            .lock()
            .unwrap()
            .insert((index, command.to_owned()), Gate::Suppressed);
    }
}

enum Gate {
    Held {
        arrival: mpsc::Sender<()>,
        resumed: mpsc::Receiver<()>,
    },
    Suppressed,
}

pub(crate) struct HeldRequest {
    arrived: mpsc::Receiver<()>,
    resume: mpsc::Sender<()>,
}

impl HeldRequest {
    pub(crate) fn wait_for_request(&self) {
        self.arrived
            .recv_timeout(TIMEOUT)
            .expect("held request did not arrive");
    }

    pub(crate) fn release(self) {
        self.resume
            .send(())
            .expect("adapter stopped holding the request");
    }

    pub(crate) fn fill_socket_while_reader_is_held(&self, mut client: &UnixStream) {
        self.wait_for_request();
        // Changing the socket's blocking mode would also affect its live reader.
        let original_timeout = client.write_timeout().unwrap();
        client
            .set_write_timeout(Some(Duration::from_millis(1)))
            .unwrap();
        let bytes = [0; 4096];
        let mut size = bytes.len();
        loop {
            match client.write(&bytes[..size]) {
                Ok(count) => assert!(count > 0),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    if size == 1 {
                        break;
                    }
                    size = 1;
                }
                Err(error) => panic!("could not fill client socket: {error}"),
            }
        }
        client.set_write_timeout(original_timeout).unwrap();
    }
}

pub(crate) struct FakeConnection {
    wire: Mutex<(UnixStream, i64)>,
    requests: Mutex<Vec<Request>>,
    received: Condvar,
    replies: Mutex<HashMap<i64, mpsc::Sender<Response>>>,
}

impl FakeConnection {
    pub(crate) fn received(&self, command: &str) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.command == command)
            .map(|request| request.arguments.clone())
            .collect()
    }

    pub(crate) fn commands(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.command.clone())
            .collect()
    }

    pub(crate) fn wait_for(&self, command: &str) {
        let requests = self.requests.lock().unwrap();
        let (_requests, timeout) = self
            .received
            .wait_timeout_while(requests, TIMEOUT, |requests| {
                !requests.iter().any(|request| request.command == command)
            })
            .unwrap();
        assert!(!timeout.timed_out(), "adapter did not receive {command}");
    }

    pub(crate) fn send_event(&self, event: &str, body: Value) {
        self.event(event, body).unwrap();
    }

    pub(crate) fn event(&self, event: &str, body: Value) -> io::Result<()> {
        self.send(|seq| {
            Message::Event(Event {
                seq,
                event: event.into(),
                body,
            })
        })
    }

    pub(crate) fn send_reverse(&self, command: &str, arguments: Value) -> Response {
        let (sender, receiver) = mpsc::channel();
        self.send(|seq| {
            self.replies.lock().unwrap().insert(seq, sender);
            Message::Request(Request {
                seq,
                command: command.into(),
                arguments,
            })
        })
        .unwrap();
        receiver
            .recv_timeout(TIMEOUT)
            .expect("client did not answer reverse request")
    }

    pub(crate) fn close(&self) {
        self.wire
            .lock()
            .unwrap()
            .0
            .shutdown(Shutdown::Both)
            .unwrap();
    }

    fn send(&self, message: impl FnOnce(i64) -> Message) -> io::Result<()> {
        let (wire, seq) = &mut *self.wire.lock().unwrap();
        let message = message(*seq);
        *seq += 1;
        write_frame(wire, &serde_json::to_vec(&message)?)
    }

    fn serve(&self, mut reader: FrameReader<UnixStream>, adapter: &Adapter, index: usize) {
        while let Ok(Some(frame)) = reader.read_frame() {
            match serde_json::from_slice(&frame).unwrap() {
                Message::Request(request) => {
                    self.requests.lock().unwrap().push(request.clone());
                    self.received.notify_all();
                    let gate = adapter
                        .gates
                        .lock()
                        .unwrap()
                        .remove(&(index, request.command.clone()));
                    match gate {
                        Some(Gate::Held { arrival, resumed }) => {
                            let _ = arrival.send(());
                            let _ = resumed.recv();
                        }
                        Some(Gate::Suppressed) => continue,
                        None => {}
                    }
                    if self.answer(adapter, index, request).is_err() {
                        break;
                    }
                }
                Message::Response(response) => {
                    if let Some(reply) = self.replies.lock().unwrap().remove(&response.request_seq)
                    {
                        let _ = reply.send(response);
                    }
                }
                Message::Event(event) => panic!("unexpected client event: {event:?}"),
            }
        }
    }

    fn answer(&self, adapter: &Adapter, index: usize, request: Request) -> io::Result<()> {
        let mut success = true;
        let mut message = None;
        let body = match request.command.as_str() {
            "initialize" => adapter
                .capabilities
                .lock()
                .unwrap()
                .get(&index)
                .cloned()
                .unwrap_or_else(|| json!({})),
            "setExceptionBreakpoints"
            | "configurationDone"
            | "continue"
            | "next"
            | "stepIn"
            | "stepOut"
            | "pause"
            | "disconnect"
            | "terminate" => json!({}),
            "launch" | "attach" => {
                message = adapter.start_failure.lock().unwrap().clone();
                success = message.is_none();
                json!({})
            }
            "setBreakpoints" => {
                let breakpoints: Vec<_> = request.arguments["breakpoints"].as_array().unwrap()
                    .iter().enumerate().map(|(index, breakpoint)| json!({
                        "id": index + 1, "verified": false, "line": breakpoint["line"],
                        "message": "breakpoint.provisionalBreakpoint", "source": request.arguments["source"],
                    })).collect();
                json!({"breakpoints": breakpoints})
            }
            "threads" => json!({"threads": [{"id": 0, "name": "app.js [1]"}]}),
            "stackTrace" => json!({"stackFrames": [{
                "id": 0, "name": "global.add", "line": 2, "column": 15,
                "source": {"name": "app.js", "path": "/work/app.js"}
            }]}),
            "scopes" => {
                json!({"scopes": [{"name": "Local: add", "variablesReference": 1, "expensive": false}]})
            }
            "variables" => json!({"variables": [
                {"name": "a", "value": "0", "type": "number", "variablesReference": 0},
                {"name": "b", "value": "1", "type": "number", "variablesReference": 0},
            ]}),
            "evaluate" if request.arguments["expression"] == "boom" => {
                success = false;
                json!({"error": {"format": "Uncaught ReferenceError"}})
            }
            "evaluate" => json!({"result": "1", "type": "number", "variablesReference": 0}),
            "completions" => json!({"targets": [
                {"label": "name", "text": "name", "type": "property", "start": 2, "length": 2},
                {"label": "namespace", "sortText": "z"},
            ]}),
            command => panic!("unexpected client command: {command}"),
        };
        let initialized = request.command == "initialize";
        self.send(|seq| {
            Message::Response(Response {
                seq,
                request_seq: request.seq,
                command: request.command,
                success,
                message,
                body,
            })
        })?;
        if initialized {
            self.event("initialized", Value::Null)?;
        }
        Ok(())
    }
}
