use crate::SessionId;
use crate::framing::{FrameReader, write_frame};
use crate::protocol::{Message, Request, Response};
use crate::session::{CANCELLATION_POLL, REQUEST_TIMEOUT, SessionError, check_cancelled};
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::io;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq)]
pub enum RequestError {
    Timeout,
    Closed,
    UnknownSession,
    Failed { command: String, message: String },
    Decode(String),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => f.write_str("debug adapter request timed out"),
            Self::Closed => f.write_str("debug adapter connection closed"),
            Self::UnknownSession => f.write_str("unknown debug session"),
            Self::Failed { command, message } => write!(f, "{command}: {message}"),
            Self::Decode(message) => write!(f, "invalid debug adapter response: {message}"),
        }
    }
}

impl std::error::Error for RequestError {}

type WaitResult = Result<Value, RequestError>;
type Waiters = Arc<Mutex<Option<HashMap<i64, Waiter>>>>;

enum Waiter {
    Pending {
        sender: mpsc::Sender<WaitResult>,
        console_entry: Option<u64>,
    },
    Forward,
}

pub struct Pending<T> {
    result: mpsc::Receiver<WaitResult>,
    registration: Option<(Waiters, i64)>,
    decode: fn(Value) -> Result<T, String>,
}

impl<T> Pending<T> {
    pub(crate) fn failed(error: RequestError, decode: fn(Value) -> Result<T, String>) -> Self {
        let (sender, result) = mpsc::channel();
        let _ = sender.send(Err(error));
        Self {
            result,
            registration: None,
            decode,
        }
    }

    pub fn wait(self, timeout: Duration) -> Result<T, RequestError> {
        let value = self
            .result
            .recv_timeout(timeout)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => RequestError::Timeout,
                mpsc::RecvTimeoutError::Disconnected => RequestError::Closed,
            })??;
        (self.decode)(value).map_err(RequestError::Decode)
    }
    pub(crate) fn wait_cancellable(self, cancelled: &dyn Fn() -> bool) -> Result<T, SessionError> {
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        loop {
            check_cancelled(cancelled)?;
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or(SessionError::Request(RequestError::Timeout))?;
            match self.result.recv_timeout(remaining.min(CANCELLATION_POLL)) {
                Ok(value) => {
                    let value = value.map_err(SessionError::Request)?;
                    return (self.decode)(value)
                        .map_err(|error| SessionError::Request(RequestError::Decode(error)));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(SessionError::Request(RequestError::Closed));
                }
            }
        }
    }
}

impl<T> Drop for Pending<T> {
    fn drop(&mut self) {
        if let Some((waiters, seq)) = &self.registration
            && let Some(entries) = waiters.lock().unwrap().as_mut()
        {
            entries.remove(seq);
        }
    }
}

impl Pending<()> {
    /// Drain the supervisor's events queued before the last response woke the handshake.
    pub(crate) fn startup_barrier(incoming: &mpsc::Sender<Incoming>) -> Self {
        let (sender, result) = mpsc::channel();
        let _ = incoming.send(Incoming::StartupBarrier(sender));
        Self {
            result,
            registration: None,
            decode: |_| Ok(()),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Incoming {
    End(crate::EndReason),
    StartupBarrier(mpsc::Sender<WaitResult>),
    ConsoleEvaluation {
        entry: u64,
        result: WaitResult,
    },
    Process(tempest_process::Event),
    Event {
        session: SessionId,
        event: String,
        body: Value,
    },
    Reverse {
        session: SessionId,
        seq: i64,
        command: String,
        arguments: Value,
    },
    Reply {
        session: SessionId,
        command: String,
        result: Result<Value, String>,
    },
    Closed {
        session: SessionId,
    },
}

pub(crate) struct Connection {
    initialized: Mutex<Option<Pending<()>>>,
    stream: UnixStream,
    next_seq: Mutex<i64>,
    waiters: Waiters,
}

impl Connection {
    pub(crate) fn start(
        id: SessionId,
        stream: UnixStream,
        incoming: mpsc::Sender<Incoming>,
    ) -> io::Result<Arc<Self>> {
        stream.set_write_timeout(Some(REQUEST_TIMEOUT))?;
        let reader = stream.try_clone()?;
        let waiters = Arc::new(Mutex::new(Some(HashMap::new())));
        let shared = Arc::clone(&waiters);
        let (initialized, initialization) = mpsc::channel();
        thread::Builder::new()
            .spawn(move || read_messages(id, reader, &incoming, &shared, initialized))?;
        Ok(Arc::new(Self {
            initialized: Mutex::new(Some(Pending {
                result: initialization,
                registration: None,
                decode: |_| Ok(()),
            })),
            stream,
            next_seq: Mutex::new(1),
            waiters,
        }))
    }

    pub(crate) fn set_write_timeout(&self, timeout: Duration) -> io::Result<()> {
        self.stream.set_write_timeout(Some(timeout))
    }

    pub(crate) fn initialized(&self) -> Pending<()> {
        self.initialized
            .lock()
            .unwrap()
            .take()
            .expect("startup waits for initialized once")
    }

    pub(crate) fn request<T>(
        &self,
        command: &str,
        arguments: Value,
        decode: fn(Value) -> Result<T, String>,
    ) -> Pending<T> {
        self.pending_request(command, arguments, decode, None)
    }

    pub(crate) fn request_console_evaluation(&self, arguments: Value, entry: u64) -> Pending<()> {
        self.pending_request("evaluate", arguments, |_| Ok(()), Some(entry))
    }

    fn pending_request<T>(
        &self,
        command: &str,
        arguments: Value,
        decode: fn(Value) -> Result<T, String>,
        console_entry: Option<u64>,
    ) -> Pending<T> {
        let (sender, result) = mpsc::channel();
        let registration = self
            .send_request(
                command,
                arguments,
                Waiter::Pending {
                    sender,
                    console_entry,
                },
            )
            .map(|seq| (Arc::clone(&self.waiters), seq));
        Pending {
            result,
            registration,
            decode,
        }
    }

    pub(crate) fn request_forwarded(&self, command: &str, arguments: Value) {
        self.send_request(command, arguments, Waiter::Forward);
    }

    fn send_request(&self, command: &str, arguments: Value, waiter: Waiter) -> Option<i64> {
        let mut next_seq = self.next_seq.lock().unwrap();
        let seq = *next_seq;
        self.waiters.lock().unwrap().as_mut()?.insert(seq, waiter);
        *next_seq += 1;
        let message = Message::Request(Request {
            seq,
            command: command.to_owned(),
            arguments,
        });
        if let Err(error) = self.write(&message) {
            if let Some(entries) = self.waiters.lock().unwrap().as_mut()
                && let Some(Waiter::Pending { sender, .. }) = entries.remove(&seq)
            {
                let failure = match error.kind() {
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => RequestError::Timeout,
                    _ => RequestError::Closed,
                };
                let _ = sender.send(Err(failure));
            }
            self.close();
            return None;
        }
        Some(seq)
    }

    pub(crate) fn respond(
        &self,
        request_seq: i64,
        command: &str,
        success: bool,
        message: Option<&str>,
    ) -> io::Result<()> {
        let mut next_seq = self.next_seq.lock().unwrap();
        let seq = *next_seq;
        *next_seq += 1;
        let result = self.write(&Message::Response(Response {
            seq,
            request_seq,
            success,
            command: command.to_owned(),
            message: message.map(str::to_owned),
            body: Value::Null,
        }));
        if result.is_err() {
            self.close();
        }
        result
    }

    fn write(&self, message: &Message) -> io::Result<()> {
        let bytes = serde_json::to_vec(message)?;
        write_frame(&mut &self.stream, &bytes)
    }

    pub(crate) fn close(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

fn read_messages(
    id: SessionId,
    stream: UnixStream,
    incoming: &mpsc::Sender<Incoming>,
    waiters: &Waiters,
    initialized: mpsc::Sender<WaitResult>,
) {
    let mut reader = FrameReader::new(stream);
    while let Ok(Some(frame)) = reader.read_frame() {
        let Ok(message) = serde_json::from_slice(&frame) else {
            break;
        };
        let notification = match message {
            Message::Response(response) => {
                if response.command == "launch" && !response.success {
                    let _ = initialized.send(Err(RequestError::Failed {
                        message: response.error_text(),
                        command: response.command.clone(),
                    }));
                }
                let waiter = waiters
                    .lock()
                    .unwrap()
                    .as_mut()
                    .and_then(|entries| entries.remove(&response.request_seq));
                match waiter {
                    Some(Waiter::Pending {
                        sender,
                        console_entry,
                    }) => {
                        let result = if response.success {
                            Ok(response.body)
                        } else {
                            let message = response.error_text();
                            Err(RequestError::Failed {
                                command: response.command,
                                message,
                            })
                        };
                        if let Some(entry) = console_entry {
                            // Acknowledge receipt to the timeout waiter. The actual
                            // reply goes through the same queue as adapter output.
                            if sender.send(Ok(Value::Null)).is_err() {
                                continue;
                            }
                            Incoming::ConsoleEvaluation { entry, result }
                        } else {
                            let _ = sender.send(result);
                            continue;
                        }
                    }
                    Some(Waiter::Forward) => {
                        let result = if response.success {
                            Ok(response.body)
                        } else {
                            Err(response.error_text())
                        };
                        Incoming::Reply {
                            session: id,
                            command: response.command,
                            result,
                        }
                    }
                    None => continue,
                }
            }
            Message::Event(event) => {
                if event.event == "initialized" {
                    let _ = initialized.send(Ok(Value::Null));
                }
                Incoming::Event {
                    session: id,
                    event: event.event,
                    body: event.body,
                }
            }
            Message::Request(request) => Incoming::Reverse {
                session: id,
                seq: request.seq,
                command: request.command,
                arguments: request.arguments,
            },
        };
        if incoming.send(notification).is_err() {
            break;
        }
    }
    if let Some(entries) = waiters.lock().unwrap().take() {
        for waiter in entries.into_values() {
            if let Waiter::Pending { sender, .. } = waiter {
                let _ = sender.send(Err(RequestError::Closed));
            }
        }
    }
    let _ = incoming.send(Incoming::Closed { session: id });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Event;
    use serde_json::json;

    const TIMEOUT: Duration = Duration::from_secs(2);
    const ID: SessionId = SessionId(5);

    fn pair() -> (
        Arc<Connection>,
        FrameReader<UnixStream>,
        UnixStream,
        mpsc::Receiver<Incoming>,
    ) {
        let (client, peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(TIMEOUT)).unwrap();
        let reader = FrameReader::new(peer.try_clone().unwrap());
        let (sender, receiver) = mpsc::channel();
        (
            Connection::start(ID, client, sender).unwrap(),
            reader,
            peer,
            receiver,
        )
    }

    fn read(reader: &mut FrameReader<UnixStream>) -> Message {
        serde_json::from_slice(&reader.read_frame().unwrap().unwrap()).unwrap()
    }

    fn request(reader: &mut FrameReader<UnixStream>) -> Request {
        let Message::Request(request) = read(reader) else {
            panic!("expected request")
        };
        request
    }

    fn send(peer: &mut UnixStream, message: Message) {
        write_frame(peer, &serde_json::to_vec(&message).unwrap()).unwrap();
    }

    fn reply(peer: &mut UnixStream, request: Request, result: Result<Value, &str>) {
        let success = result.is_ok();
        let (body, message) = match result {
            Ok(body) => (body, None),
            Err(message) => (Value::Null, Some(message.to_owned())),
        };
        send(
            peer,
            Message::Response(Response {
                seq: 100 + request.seq,
                request_seq: request.seq,
                command: request.command,
                success,
                body,
                message,
            }),
        );
    }

    #[test]
    fn a_stalled_socket_write_times_out_and_closes_the_connection() {
        let (client, _, _unread_peer, incoming) = pair();
        assert_eq!(
            client.stream.write_timeout().unwrap(),
            Some(crate::session::REQUEST_TIMEOUT)
        );
        client
            .stream
            .set_write_timeout(Some(Duration::from_millis(40)))
            .unwrap();
        let response = client.request(
            "evaluate",
            json!({"expression": "x".repeat(2 * 1024 * 1024)}),
            Ok,
        );
        assert_eq!(response.wait(TIMEOUT), Err(RequestError::Timeout));
        assert!(matches!(
            incoming.recv_timeout(TIMEOUT),
            Ok(Incoming::Closed { session: ID })
        ));
        assert_eq!(
            client.request("threads", Value::Null, Ok).wait(TIMEOUT),
            Err(RequestError::Closed)
        );
    }

    #[test]
    fn responses_arriving_out_of_order_reach_their_own_requests() {
        let (client, mut reader, mut peer, _) = pair();
        let first = client.request("threads", Value::Null, Ok);
        let second = client.request("stackTrace", json!({"threadId": 3}), Ok);
        let a = request(&mut reader);
        let b = request(&mut reader);
        assert_eq!((a.seq, b.seq), (1, 2));
        reply(&mut peer, b, Ok(json!({"stackFrames": []})));
        reply(&mut peer, a, Ok(json!({"threads": []})));
        assert_eq!(first.wait(TIMEOUT), Ok(json!({"threads": []})));
        assert_eq!(second.wait(TIMEOUT), Ok(json!({"stackFrames": []})));
    }

    #[test]
    fn a_failed_response_carries_the_adapter_message() {
        let (client, mut reader, mut peer, _) = pair();
        let pending = client.request("evaluate", Value::Null, Ok);
        reply(&mut peer, request(&mut reader), Err("invalid expression"));
        assert_eq!(
            pending.wait(TIMEOUT),
            Err(RequestError::Failed {
                command: "evaluate".into(),
                message: "invalid expression".into(),
            })
        );
    }

    #[test]
    fn events_are_delivered_with_the_session_id() {
        let (_client, _, mut peer, incoming) = pair();
        send(
            &mut peer,
            Message::Event(Event {
                seq: 1,
                event: "stopped".into(),
                body: json!({"threadId": 3}),
            }),
        );
        assert!(matches!(incoming.recv_timeout(TIMEOUT).unwrap(),
            Incoming::Event { session: ID, event, body } if event == "stopped" && body == json!({"threadId": 3})));
    }

    #[test]
    fn reverse_requests_are_delivered_and_can_be_answered() {
        let (client, mut reader, mut peer, incoming) = pair();
        send(
            &mut peer,
            Message::Request(Request {
                seq: 12,
                command: "startDebugging".into(),
                arguments: json!({"request": "launch"}),
            }),
        );
        assert!(matches!(incoming.recv_timeout(TIMEOUT).unwrap(),
            Incoming::Reverse { session: ID, seq: 12, command, arguments }
                if command == "startDebugging" && arguments == json!({"request": "launch"})));
        client
            .respond(12, "startDebugging", false, Some("unsupported"))
            .unwrap();
        assert_eq!(
            read(&mut reader),
            Message::Response(Response {
                seq: 1,
                request_seq: 12,
                command: "startDebugging".into(),
                success: false,
                message: Some("unsupported".into()),
                body: Value::Null,
            })
        );
        let _pending = client.request("threads", Value::Null, Ok);
        assert_eq!(request(&mut reader).seq, 2);
    }

    #[test]
    fn forwarded_requests_reply_through_the_incoming_channel() {
        let (client, mut reader, mut peer, incoming) = pair();
        client.request_forwarded("launch", json!({}));
        reply(&mut peer, request(&mut reader), Err("could not launch"));
        assert!(matches!(incoming.recv_timeout(TIMEOUT).unwrap(),
            Incoming::Reply { session: ID, command, result: Err(message) }
                if command == "launch" && message == "could not launch"));
    }

    #[test]
    fn closing_the_peer_fails_every_pending_request_and_reports_closed_once() {
        let (client, mut reader, peer, incoming) = pair();
        let first = client.request("threads", Value::Null, Ok);
        let second = client.request("evaluate", Value::Null, Ok);
        request(&mut reader);
        request(&mut reader);
        drop(reader);
        drop(peer);
        assert_eq!(first.wait(TIMEOUT), Err(RequestError::Closed));
        assert_eq!(second.wait(TIMEOUT), Err(RequestError::Closed));
        assert!(matches!(
            incoming.recv_timeout(TIMEOUT),
            Ok(Incoming::Closed { session: ID })
        ));
        assert!(matches!(
            incoming.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn a_request_after_close_fails_immediately() {
        let (client, _, peer, incoming) = pair();
        drop(peer);
        assert!(matches!(
            incoming.recv_timeout(TIMEOUT),
            Ok(Incoming::Closed { session: ID })
        ));
        assert_eq!(
            client
                .request("threads", Value::Null, Ok)
                .wait(Duration::ZERO),
            Err(RequestError::Closed)
        );
    }

    #[test]
    fn wait_times_out_when_no_response_arrives() {
        let (client, mut reader, mut peer, _) = pair();
        let pending = client.request("threads", Value::Null, Ok);
        let old = request(&mut reader);
        assert_eq!(
            pending.wait(Duration::from_millis(10)),
            Err(RequestError::Timeout)
        );
        assert!(client.waiters.lock().unwrap().as_ref().unwrap().is_empty());
        let next = client.request("threads", Value::Null, Ok);
        reply(&mut peer, old, Ok(json!({"old": true})));
        reply(&mut peer, request(&mut reader), Ok(json!({"new": true})));
        assert_eq!(next.wait(TIMEOUT), Ok(json!({"new": true})));
    }

    #[test]
    fn invalid_json_closes_the_connection() {
        let (client, mut reader, mut peer, incoming) = pair();
        let pending = client.request("threads", Value::Null, Ok);
        request(&mut reader);
        write_frame(&mut peer, b"!").unwrap();
        assert_eq!(pending.wait(TIMEOUT), Err(RequestError::Closed));
        assert!(matches!(
            incoming.recv_timeout(TIMEOUT),
            Ok(Incoming::Closed { session: ID })
        ));
    }

    #[test]
    fn a_response_written_before_wait_is_called_is_not_lost() {
        let (client, mut reader, mut peer, _incoming) = pair();
        let (answered, response_written) = mpsc::channel();
        let server = thread::spawn(move || {
            reply(&mut peer, request(&mut reader), Ok(json!({"threads": []})));
            answered.send(()).unwrap();
        });
        let pending = client.request("threads", Value::Null, Ok);
        response_written.recv_timeout(TIMEOUT).unwrap();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(pending.wait(TIMEOUT), Ok(json!({"threads": []})));
        server.join().unwrap();
    }
}
