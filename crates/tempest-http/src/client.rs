use std::{
    cell::RefCell,
    collections::HashMap,
    fmt,
    future::{Future, poll_fn},
    io,
    path::PathBuf,
    rc::Rc,
    task::Poll,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Request, Response, StatusCode, Version, body::Incoming};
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
    ResolvedRequest, redirect,
    timeout::{PhaseConnector, idle_before, is_connect_timeout, response_head},
    tls::{NativeRoots, TlsFingerprint, TlsMaterial},
};

pub const EVENT_CAPACITY: usize = 16;
pub const RETAINED_BODY_CAPACITY: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError {
    Cancelled,
    RuntimeClosed,
    InvalidRequest,
    EventBuffer(String),
    EventBufferFull { max: u64 },
    ConnectTimedOut,
    IdleTimedOut,
    RedirectDowngrade,
    InvalidRedirectLocation,
    RedirectLimit { max: usize },
    TlsFile { path: PathBuf, message: String },
    TlsConfiguration(String),
    Transport(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("request cancelled"),
            Self::RuntimeClosed => f.write_str("HTTP runtime closed"),
            Self::InvalidRequest => f.write_str("invalid HTTP request"),
            Self::EventBuffer(error) => write!(f, "response event buffer: {error}"),
            Self::EventBufferFull { max } => {
                write!(f, "response event buffer exceeded {max} spill bytes")
            }
            Self::ConnectTimedOut => f.write_str("connection timed out"),
            Self::IdleTimedOut => f.write_str("response idle timeout reached"),
            Self::RedirectDowngrade => f.write_str("refused a redirect from HTTPS to HTTP"),
            Self::InvalidRedirectLocation => f.write_str("redirect location is missing or invalid"),
            Self::RedirectLimit { max } => write!(f, "redirect limit reached ({max})"),
            Self::TlsFile { path, message } => write!(f, "TLS file {}: {message}", path.display()),
            Self::TlsConfiguration(error) => write!(f, "TLS configuration: {error}"),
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
    pub insecure: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Timings {
    pub first_head: Duration,
    pub total: Duration,
}

#[derive(Debug)]
pub enum Event {
    Warning(String),
    Redirected {
        status: StatusCode,
        location: url::Url,
    },
    Head(Head),
    Body(Bytes),
    Finished {
        timings: Timings,
        bytes: u64,
    },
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
            .await
            .and_then(|(response, buffer_error)| buffer_error.map_or(Ok(response), Err));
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
    roots: NativeRoots,
    clients: RefCell<HashMap<(Protocol, crate::TlsOptions), CachedClient>>,
}

struct CachedClient {
    fingerprint: TlsFingerprint,
    client: ConnectionClient,
}

impl Transport {
    fn new() -> Self {
        Self {
            roots: NativeRoots::load(),
            clients: RefCell::default(),
        }
    }

    fn client(
        &self,
        version: Option<Version>,
        tls: &crate::TlsOptions,
    ) -> Result<ConnectionClient, HttpError> {
        let protocol = match version {
            None => Protocol::Automatic,
            Some(Version::HTTP_11) => Protocol::Http1,
            Some(Version::HTTP_2) => Protocol::Http2,
            _ => return Err(HttpError::InvalidRequest),
        };
        let files = TlsMaterial::load(tls)?;
        let fingerprint = files.fingerprint();
        let key = (protocol, tls.clone());
        if let Some(cached) = self.clients.borrow().get(&key)
            && cached.fingerprint == fingerprint
        {
            return Ok(cached.client.clone());
        }
        let config = self.roots.config(tls.verify, &files)?;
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
        self.clients.borrow_mut().insert(
            key,
            CachedClient {
                fingerprint,
                client: client.clone(),
            },
        );
        Ok(client)
    }

    pub(crate) async fn exchange<F, Fut>(
        &self,
        request: &ResolvedRequest,
        mut emit: F,
    ) -> Result<(CollectedResponse, Option<HttpError>), HttpError>
    where
        F: FnMut(Event) -> Fut,
        Fut: Future<Output = Result<(), HttpError>>,
    {
        let started = Instant::now();
        if let Some(warning) = &self.roots.warning {
            emit(Event::Warning(warning.clone())).await?;
        }
        let mut request = request.clone();
        let mut hops = 0;
        let response = loop {
            let response = self.send_one(&request).await?;
            let status = response.status();
            let Some(location) = redirect::follow(&mut request, status, response.headers(), hops)?
            else {
                break response;
            };
            drop(response);
            hops += 1;
            emit(Event::Redirected { status, location }).await?;
        };
        let head_at = started.elapsed();
        let (parts, mut incoming) = response.into_parts();
        let head = Head {
            status: parts.status,
            version: parts.version,
            headers: parts.headers,
            insecure: !request.tls.verify,
        };
        emit(Event::Head(head.clone())).await?;
        let mut retained = Vec::new();
        let mut bytes = 0;
        let mut buffer_error = None;
        while let Some(frame) = idle_before(request.options.idle_timeout, incoming.frame()).await? {
            if let Ok(chunk) = frame.map_err(|error| transport_error(&error))?.into_data() {
                match emit(Event::Body(chunk.clone())).await {
                    Ok(()) => {}
                    Err(error @ HttpError::EventBufferFull { .. }) => {
                        buffer_error = Some(error);
                        break;
                    }
                    Err(error) => return Err(error),
                }
                bytes += chunk.len() as u64;
                let remaining = RETAINED_BODY_CAPACITY - retained.len();
                retained.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            }
        }
        let truncated = buffer_error.is_some() || bytes > retained.len() as u64;
        let response = CollectedResponse {
            head,
            body: retained.into(),
            truncated,
            timings: Timings {
                first_head: head_at,
                total: started.elapsed(),
            },
            bytes,
        };
        Ok((response, buffer_error))
    }

    async fn send_one(&self, request: &ResolvedRequest) -> Result<Response<Incoming>, HttpError> {
        let client = self.client(request.version, &request.tls)?;
        let mut outgoing = Request::builder()
            .method(request.method.clone())
            .uri(request.url.as_str())
            .version(request.version.unwrap_or(Version::HTTP_11))
            .body(Full::new(request.body.clone()))
            .map_err(|_| HttpError::InvalidRequest)?;
        for (name, value) in &request.headers {
            outgoing.headers_mut().append(name.clone(), value.clone());
        }
        response_head(
            request.options.connect_timeout,
            request.options.idle_timeout,
            client.request(outgoing),
            |error| transport_error(&error),
        )
        .await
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
