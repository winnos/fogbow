use std::{
    cell::RefCell,
    collections::HashMap,
    fmt,
    future::{Future, poll_fn},
    io,
    rc::Rc,
    sync::Arc,
    task::Poll,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Request, StatusCode, Version};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinSet,
};

use crate::{
    ResolvedRequest,
    timeout::{PhaseConnector, idle_before, is_connect_timeout, response_head},
};

pub const EVENT_CAPACITY: usize = 16;
pub const RETAINED_BODY_CAPACITY: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError {
    Cancelled,
    RuntimeClosed,
    InvalidRequest,
    ConnectTimedOut,
    IdleTimedOut,
    Transport(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("request cancelled"),
            Self::RuntimeClosed => f.write_str("HTTP runtime closed"),
            Self::InvalidRequest => f.write_str("invalid HTTP request"),
            Self::ConnectTimedOut => f.write_str("connection timed out"),
            Self::IdleTimedOut => f.write_str("response idle timeout reached"),
            Self::Transport(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for HttpError {}

#[derive(Clone, Debug)]
pub struct Head {
    pub status: StatusCode,
    pub version: Version,
    pub headers: HeaderMap,
}

#[derive(Clone, Copy, Debug)]
pub struct Timings {
    pub first_head: Duration,
    pub total: Duration,
}

#[derive(Debug)]
pub enum Event {
    Head(Head),
    Body(Bytes),
    Finished { timings: Timings, bytes: u64 },
    Failed(HttpError),
}

pub struct CollectedResponse {
    pub head: Head,
    pub body: Bytes,
    pub truncated: bool,
    pub timings: Timings,
    pub bytes: u64,
}

#[derive(Clone)]
pub struct Canceller(watch::Sender<bool>);

impl Canceller {
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub(crate) fn new() -> (Self, watch::Receiver<bool>) {
        let (sender, receiver) = watch::channel(false);
        (Self(sender), receiver)
    }
}

pub struct Exchange {
    events: mpsc::Receiver<Event>,
    collected: oneshot::Receiver<Result<CollectedResponse, HttpError>>,
    canceller: Canceller,
}

impl Exchange {
    pub fn events(&mut self) -> &mut mpsc::Receiver<Event> {
        &mut self.events
    }

    pub fn canceller(&self) -> Canceller {
        self.canceller.clone()
    }

    /// Drain the event stream before awaiting this result.
    pub async fn collected(&mut self) -> Result<CollectedResponse, HttpError> {
        (&mut self.collected)
            .await
            .unwrap_or(Err(HttpError::RuntimeClosed))
    }
}

impl Drop for Exchange {
    fn drop(&mut self) {
        self.canceller.cancel();
    }
}

type RequestJob =
    Box<dyn FnOnce(Rc<Transport>) -> std::pin::Pin<Box<dyn Future<Output = ()>>> + Send>;

pub struct HttpClient {
    sender: Option<mpsc::UnboundedSender<RequestJob>>,
    thread: Option<JoinHandle<()>>,
}

impl HttpClient {
    pub fn new() -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (sender, mut commands) = mpsc::unbounded_channel::<RequestJob>();
        let thread = thread::Builder::new()
            .name("tempest-http".into())
            .spawn(move || {
                let local = tokio::task::LocalSet::new();
                local.block_on(&runtime, async move {
                    let transport = Rc::new(Transport::new());
                    let mut jobs = JoinSet::new();
                    while let Some(job) = poll_fn(|cx| {
                        while let Poll::Ready(Some(_)) = jobs.poll_join_next(cx) {}
                        commands.poll_recv(cx)
                    })
                    .await
                    {
                        jobs.spawn_local(job(Rc::clone(&transport)));
                    }
                    jobs.shutdown().await;
                });
            })?;
        Ok(Self {
            sender: Some(sender),
            thread: Some(thread),
        })
    }

    pub(crate) fn submit<F, Fut>(&self, job: F)
    where
        F: FnOnce(Rc<Transport>) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + 'static,
    {
        let _ = self
            .sender
            .as_ref()
            .expect("live HTTP client")
            .send(Box::new(move |transport| Box::pin(job(transport))));
    }

    pub fn send(&self, request: ResolvedRequest) -> Exchange {
        let (canceller, cancelled) = Canceller::new();
        let (events, receiver) = mpsc::channel(EVENT_CAPACITY);
        let (collected, result) = oneshot::channel();
        self.submit(move |transport| async move {
            let output = cancellable(
                cancelled,
                transport.exchange(&request, |event| async {
                    events.send(event).await.map_err(|_| HttpError::Cancelled)
                }),
            )
            .await;
            let terminal = match &output {
                Ok(response) => Event::Finished {
                    timings: response.timings,
                    bytes: response.bytes,
                },
                Err(error) => Event::Failed(error.clone()),
            };
            let _ = collected.send(output);
            let _ = events.send(terminal).await;
        });
        Exchange {
            events: receiver,
            collected: result,
            canceller,
        }
    }
}

impl Drop for HttpClient {
    fn drop(&mut self) {
        drop(self.sender.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(crate) async fn cancellable<T>(
    mut cancelled: watch::Receiver<bool>,
    future: impl Future<Output = Result<T, HttpError>>,
) -> Result<T, HttpError> {
    let cancelled = cancelled.wait_for(|cancelled| *cancelled);
    tokio::pin!(future, cancelled);
    poll_fn(|cx| {
        if cancelled.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(HttpError::Cancelled));
        }
        future.as_mut().poll(cx)
    })
    .await
}

type ConnectionClient = Client<PhaseConnector<HttpsConnector<HttpConnector>>, Full<Bytes>>;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Protocol {
    Automatic,
    Http1,
    Http2,
}

pub(crate) struct Transport {
    roots: rustls::RootCertStore,
    clients: RefCell<HashMap<Protocol, ConnectionClient>>,
}

impl Transport {
    fn new() -> Self {
        let mut roots = rustls::RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        Self {
            roots,
            clients: RefCell::default(),
        }
    }

    fn client(&self, version: Option<Version>) -> Result<ConnectionClient, HttpError> {
        let protocol = match version {
            None => Protocol::Automatic,
            Some(Version::HTTP_11) => Protocol::Http1,
            Some(Version::HTTP_2) => Protocol::Http2,
            _ => return Err(HttpError::InvalidRequest),
        };
        if let Some(client) = self.clients.borrow().get(&protocol) {
            return Ok(client.clone());
        }
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|error| transport_error(&error))?
        .with_root_certificates(self.roots.clone())
        .with_no_client_auth();
        let connector = HttpsConnectorBuilder::new()
            .with_tls_config(config)
            .https_or_http();
        let connector = match protocol {
            Protocol::Automatic => connector.enable_http1().enable_http2().build(),
            Protocol::Http1 => connector.enable_http1().build(),
            Protocol::Http2 => connector.enable_http2().build(),
        };
        let client = Client::builder(TokioExecutor::new())
            .http2_only(protocol == Protocol::Http2)
            .pool_max_idle_per_host(0)
            .retry_canceled_requests(false)
            .build(PhaseConnector(connector));
        self.clients.borrow_mut().insert(protocol, client.clone());
        Ok(client)
    }

    pub(crate) async fn exchange<F, Fut>(
        &self,
        request: &ResolvedRequest,
        mut emit: F,
    ) -> Result<CollectedResponse, HttpError>
    where
        F: FnMut(Event) -> Fut,
        Fut: Future<Output = Result<(), HttpError>>,
    {
        let started = Instant::now();
        let client = self.client(request.version)?;
        let mut outgoing = Request::builder()
            .method(request.method.clone())
            .uri(request.url.as_str())
            .version(request.version.unwrap_or(Version::HTTP_11))
            .body(Full::new(request.body.clone()))
            .map_err(|_| HttpError::InvalidRequest)?;
        for (name, value) in &request.headers {
            outgoing.headers_mut().append(name.clone(), value.clone());
        }
        let response = response_head(
            request.options.connect_timeout,
            request.options.idle_timeout,
            client.request(outgoing),
            |error| transport_error(&error),
        )
        .await?;
        let head_at = started.elapsed();
        let (parts, mut incoming) = response.into_parts();
        let head = Head {
            status: parts.status,
            version: parts.version,
            headers: parts.headers,
        };
        emit(Event::Head(head.clone())).await?;
        let mut retained = Vec::new();
        let mut bytes = 0;
        while let Some(frame) = idle_before(request.options.idle_timeout, incoming.frame()).await? {
            if let Ok(chunk) = frame.map_err(|error| transport_error(&error))?.into_data() {
                bytes += chunk.len() as u64;
                let remaining = RETAINED_BODY_CAPACITY - retained.len();
                retained.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
                emit(Event::Body(chunk)).await?;
            }
        }
        let truncated = bytes > retained.len() as u64;
        Ok(CollectedResponse {
            head,
            body: retained.into(),
            truncated,
            timings: Timings {
                first_head: head_at,
                total: started.elapsed(),
            },
            bytes,
        })
    }
}

pub(crate) fn transport_error(error: &(dyn std::error::Error + 'static)) -> HttpError {
    let mut description = error.to_string();
    let mut source = Some(error);
    while let Some(error) = source {
        if is_connect_timeout(error) {
            return HttpError::ConnectTimedOut;
        }
        source = error.source();
        if let Some(next) = source {
            description.push_str(": ");
            description.push_str(&next.to_string());
        }
    }
    HttpError::Transport(description)
}
