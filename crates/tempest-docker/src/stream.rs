use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvError, RecvTimeoutError, TryRecvError};
use std::task::Poll;
use std::time::Duration;

use bytes::{Buf, Bytes, BytesMut};
use http_body_util::BodyExt;
use hyper::{Response, body::Incoming};
use tokio::sync::{Semaphore, oneshot, watch};
use tokio::time::{Instant, timeout_at};

use crate::api::{Command, DEADLINE, api_error, closed_client};
use crate::transport::{Connector, EngineRequest, collect, http_error, report};
use crate::{Docker, DockerError};

const EVENT_CAPACITY: usize = 64;
const MAX_LOG_FRAME_BYTES: usize = 1024 * 1024;
const MAX_JSON_LINE_BYTES: usize = 1024 * 1024;

/// A bounded synchronous receiver for Docker stream events.
pub struct Receiver<T> {
    events: mpsc::Receiver<T>,
    space: Arc<Semaphore>,
}

impl<T> Receiver<T> {
    pub fn recv(&self) -> Result<T, RecvError> {
        self.events.recv().inspect(|_| self.space.add_permits(1))
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<T, RecvTimeoutError> {
        self.events
            .recv_timeout(timeout)
            .inspect(|_| self.space.add_permits(1))
    }

    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        self.events
            .try_recv()
            .inspect(|_| self.space.add_permits(1))
    }
}

pub(crate) struct Stream<T> {
    pub(crate) events: Receiver<T>,
    _open: oneshot::Sender<()>,
}

pub(crate) type StreamJob = Box<
    dyn FnOnce(Connector, watch::Receiver<()>) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send,
>;

pub(crate) trait Decoder: Send + 'static {
    type Event: Send + 'static;

    fn feed(&mut self, bytes: Bytes, events: &mut Vec<Self::Event>) -> Result<(), DockerError>;
    fn finish(&mut self, events: &mut Vec<Self::Event>) -> Result<(), DockerError>;
    fn failed(&self, error: DockerError) -> Self::Event;
    fn ended(&self) -> Self::Event;

    fn request_error(&self, response: &Response<Bytes>) -> DockerError {
        api_error(response)
    }

    fn sanitize_error(&self, error: DockerError) -> DockerError {
        error
    }
}

impl Docker {
    pub(crate) fn stream<D: Decoder>(
        &self,
        request: EngineRequest,
        decoder: D,
    ) -> Result<Stream<D::Event>, DockerError> {
        // Reserve one channel slot for the terminal event, even while the data queue is full.
        let (send, events) = mpsc::sync_channel(EVENT_CAPACITY + 1);
        let space = Arc::new(Semaphore::new(EVENT_CAPACITY));
        let (open, dropped) = oneshot::channel();
        let (started, result) = mpsc::sync_channel(1);
        let deadline = Instant::now() + DEADLINE;
        let receiver = Receiver {
            events,
            space: Arc::clone(&space),
        };
        let stream = Stream {
            events: receiver,
            _open: open,
        };
        self.submit(Command::Stream(Box::new(
            move |connector, client_closed| {
                Box::pin(
                    StreamTask {
                        decoder,
                        send,
                        space,
                        started,
                        dropped,
                        client_closed,
                    }
                    .run(connector, request, deadline),
                )
            },
        )))?;
        result.recv().map_err(|_| closed_client())??;
        Ok(stream)
    }
}

struct StreamTask<D: Decoder> {
    decoder: D,
    send: mpsc::SyncSender<D::Event>,
    space: Arc<Semaphore>,
    started: mpsc::SyncSender<Result<(), DockerError>>,
    dropped: oneshot::Receiver<()>,
    client_closed: watch::Receiver<()>,
}

impl<D: Decoder> StreamTask<D> {
    async fn run(mut self, connector: Connector, request: EngineRequest, deadline: Instant) {
        let (conn, response) = match connector.open_stream(request, deadline).await {
            Ok(stream) => stream,
            Err(error) => {
                let _ = self.started.send(Err(self.decoder.sanitize_error(error)));
                return;
            }
        };
        if !response.status().is_success() {
            let response = timeout_at(deadline, collect(response)).await;
            let exit = conn.close().await;
            let error = match response {
                Ok(Ok(response)) => self.decoder.request_error(&response),
                Ok(Err(error)) => report(exit, error),
                Err(_) => report(exit, DockerError::Timeout),
            };
            let _ = self.started.send(Err(self.decoder.sanitize_error(error)));
            return;
        }
        if self.started.send(Ok(())).is_err() {
            conn.close().await;
            return;
        }

        let outcome = read_until_closed(
            response.into_body(),
            &mut self.decoder,
            &self.send,
            &self.space,
            &mut self.dropped,
            &mut self.client_closed,
        )
        .await;
        let exit = conn.close().await;
        let terminal = match outcome {
            Ok(Ok(())) => self.decoder.ended(),
            Ok(Err(error)) => self
                .decoder
                .failed(self.decoder.sanitize_error(report(exit, error))),
            Err(Closed::Client) => self.decoder.failed(closed_client()),
            Err(Closed::Handle) => return,
        };
        let _ = self.send.try_send(terminal);
    }
}

enum Closed {
    Client,
    Handle,
}

async fn read_until_closed<D: Decoder>(
    body: Incoming,
    decoder: &mut D,
    send: &mpsc::SyncSender<D::Event>,
    space: &Semaphore,
    dropped: &mut oneshot::Receiver<()>,
    client_closed: &mut watch::Receiver<()>,
) -> Result<Result<(), DockerError>, Closed> {
    let read = read_body(body, decoder, send, space);
    let closed = client_closed.changed();
    tokio::pin!(read, closed);
    poll_fn(|cx| {
        if Pin::new(&mut *dropped).poll(cx).is_ready() {
            Poll::Ready(Err(Closed::Handle))
        } else if closed.as_mut().poll(cx).is_ready() {
            Poll::Ready(Err(Closed::Client))
        } else {
            read.as_mut().poll(cx).map(Ok)
        }
    })
    .await
}

async fn read_body<D: Decoder>(
    mut body: Incoming,
    decoder: &mut D,
    send: &mpsc::SyncSender<D::Event>,
    space: &Semaphore,
) -> Result<(), DockerError> {
    let mut events = Vec::new();
    loop {
        let (finished, result) = match body.frame().await {
            Some(Ok(frame)) => {
                let Ok(bytes) = frame.into_data() else {
                    continue;
                };
                (false, decoder.feed(bytes, &mut events))
            }
            Some(Err(error)) => return Err(http_error(error)),
            None => (true, decoder.finish(&mut events)),
        };
        for event in events.drain(..) {
            let permit = space.acquire().await.map_err(|_| closed_client())?;
            send.try_send(event).map_err(|_| closed_client())?;
            permit.forget();
        }
        result?;
        if finished {
            return Ok(());
        }
    }
}

#[derive(Default)]
pub(crate) struct Multiplex {
    pending: BytesMut,
}

impl Multiplex {
    pub(crate) fn feed(
        &mut self,
        bytes: Bytes,
        mut output: impl FnMut(u8, Vec<u8>),
    ) -> Result<(), DockerError> {
        self.pending.extend_from_slice(&bytes);
        while self.pending.len() >= 8 {
            let stream = self.pending[0];
            if !matches!(stream, 1 | 2) || self.pending[1..4] != [0; 3] {
                return Err(DockerError::Decode(
                    "invalid Docker log stream frame header".into(),
                ));
            }
            let length = u32::from_be_bytes(self.pending[4..8].try_into().unwrap()) as usize;
            if length > MAX_LOG_FRAME_BYTES {
                return Err(DockerError::Decode(
                    "Docker log frame exceeds the 1 MiB limit".into(),
                ));
            }
            if self.pending.len() < 8 + length {
                break;
            }
            self.pending.advance(8);
            output(stream, self.pending.split_to(length).to_vec());
        }
        Ok(())
    }

    pub(crate) fn finish(&self) -> Result<(), DockerError> {
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err(DockerError::Decode("truncated Docker log frame".into()))
        }
    }
}

#[derive(Default)]
pub(crate) struct JsonLines {
    pending: Vec<u8>,
}

impl JsonLines {
    pub(crate) fn feed(
        &mut self,
        mut bytes: &[u8],
        mut parse: impl FnMut(&[u8]) -> Result<(), DockerError>,
    ) -> Result<(), DockerError> {
        while let Some(end) = bytes.iter().position(|byte| *byte == b'\n') {
            self.append(&bytes[..end])?;
            self.finish(&mut parse)?;
            bytes = &bytes[end + 1..];
        }
        self.append(bytes)
    }

    pub(crate) fn finish(
        &mut self,
        mut parse: impl FnMut(&[u8]) -> Result<(), DockerError>,
    ) -> Result<(), DockerError> {
        if !self.pending.iter().all(u8::is_ascii_whitespace) {
            parse(&self.pending)?;
        }
        self.pending.clear();
        Ok(())
    }

    fn append(&mut self, bytes: &[u8]) -> Result<(), DockerError> {
        if bytes.len() > MAX_JSON_LINE_BYTES - self.pending.len() {
            return Err(DockerError::Decode(
                "Docker progress line exceeds the 1 MiB limit".into(),
            ));
        }
        self.pending.extend_from_slice(bytes);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_json_lines_split_across_chunks() {
        let mut decoder = JsonLines::default();
        let mut ids = Vec::new();
        let mut parse = |line: &[u8]| {
            let value: serde_json::Value = serde_json::from_slice(line).unwrap();
            ids.push(value["id"].as_str().unwrap().to_owned());
            Ok(())
        };
        for chunk in [
            b"{\"id".as_slice(),
            b"\":\"one\"}\r\n\n{",
            b"\"id\":\"two\"}",
        ] {
            decoder.feed(chunk, &mut parse).unwrap();
        }
        decoder.finish(parse).unwrap();
        assert_eq!(ids, ["one", "two"]);
    }

    #[test]
    fn decodes_frames_fed_one_byte_at_a_time() {
        let mut decoder = Multiplex::default();
        let mut output = Vec::new();
        for &byte in b"\x01\0\0\0\0\0\0\x03one\x02\0\0\0\0\0\0\x03two" {
            decoder
                .feed(Bytes::copy_from_slice(&[byte]), |id, bytes| {
                    output.push((id, bytes))
                })
                .unwrap();
        }
        decoder.finish().unwrap();
        assert_eq!(output, [(1, b"one".to_vec()), (2, b"two".to_vec())]);
    }

    #[test]
    fn fails_on_an_unknown_stream_id() {
        let mut decoder = Multiplex::default();
        let result = decoder.feed(Bytes::from_static(b"\x09\0\0\0\0\0\0\x01x"), |_, _| {
            panic!("invalid frame emitted")
        });
        assert!(matches!(result, Err(DockerError::Decode(_))));
    }
}
