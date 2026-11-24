use std::collections::VecDeque;
use std::convert::Infallible;
use std::future::{Future, poll_fn};
use std::net::TcpListener as StdTcpListener;
use std::net::{SocketAddr, TcpStream as StdTcpStream};
use std::os::unix::net::{UnixListener as StdUnixListener, UnixStream as StdUnixStream};
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{fs, io};

use bytes::Bytes;
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::server::conn::http1;
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Body, Frame, Incoming},
    header,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};
use rustls::{RootCertStore, ServerConfig, server::WebPkiClientVerifier};
use rustls_pki_types::PrivatePkcs8KeyDer;
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;

// The same fixture is compiled in the library's unit tests and the integration binary.
use crate::{Endpoint, TlsFiles};

pub type TestBody = UnsyncBoxBody<Bytes, Infallible>;
type Handler = dyn Fn(Request<Incoming>) -> Response<TestBody> + Send + Sync;

pub fn body(bytes: impl Into<Bytes>) -> TestBody {
    Full::new(bytes.into()).boxed_unsync()
}

pub fn body_after(ready: impl Future<Output = ()> + Send + 'static) -> TestBody {
    chunks([], false)
        .with_trailers(async move {
            ready.await;
            None
        })
        .boxed_unsync()
}

pub fn chunks(data: impl IntoIterator<Item = Bytes>, keep_open: bool) -> TestBody {
    Chunks {
        data: data.into_iter().collect(),
        keep_open,
    }
    .boxed_unsync()
}

struct Chunks {
    data: VecDeque<Bytes>,
    keep_open: bool,
}

impl Body for Chunks {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        match self.data.pop_front() {
            Some(bytes) => Poll::Ready(Some(Ok(Frame::data(bytes)))),
            None if self.keep_open => Poll::Pending,
            None => Poll::Ready(None),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SeenRequest {
    pub method: Method,
    pub path: String,
    pub host: Option<String>,
}

pub struct Engine {
    endpoint: Endpoint,
    _directory: Option<TempDir>,
    requests: Arc<Mutex<Vec<SeenRequest>>>,
    active: Arc<AtomicUsize>,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

enum Listener {
    Unix(UnixListener),
    Tcp(TcpListener, Option<TlsAcceptor>),
}

enum Accepted {
    Unix(UnixStream),
    Tcp(TcpStream, Option<TlsAcceptor>),
}

impl Listener {
    fn accept(&self, cx: &mut std::task::Context<'_>) -> Poll<Accepted> {
        match self {
            Self::Unix(listener) => listener
                .poll_accept(cx)
                .map(|result| Accepted::Unix(result.unwrap().0)),
            Self::Tcp(listener, tls) => listener
                .poll_accept(cx)
                .map(|result| Accepted::Tcp(result.unwrap().0, tls.clone())),
        }
    }
}

impl Engine {
    pub fn unix(
        handler: impl Fn(Request<Incoming>) -> Response<TestBody> + Send + Sync + 'static,
    ) -> Self {
        Self::unix_versioned("1.47", (1, 41), handler)
    }

    pub fn unix_versioned(
        advertised: &'static str,
        minimum: (u16, u16),
        handler: impl Fn(Request<Incoming>) -> Response<TestBody> + Send + Sync + 'static,
    ) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("d");
        let listener = StdUnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self::start(
            Endpoint::Unix(path),
            Some(directory),
            advertised,
            minimum,
            Arc::new(handler),
            move || Listener::Unix(UnixListener::from_std(listener).unwrap()),
        )
    }

    pub fn tcp(
        tls: Option<ServerConfig>,
        handler: impl Fn(Request<Incoming>) -> Response<TestBody> + Send + Sync + 'static,
    ) -> Self {
        let listener = StdTcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = Endpoint::Tcp {
            host: address.ip().to_string(),
            port: address.port(),
            tls: None,
        };
        Self::start(
            endpoint,
            None,
            "1.47",
            (1, 41),
            Arc::new(handler),
            move || {
                let tls = tls.map(|config| TlsAcceptor::from(Arc::new(config)));
                Listener::Tcp(TcpListener::from_std(listener).unwrap(), tls)
            },
        )
    }

    fn start(
        endpoint: Endpoint,
        directory: Option<TempDir>,
        advertised: &'static str,
        minimum: (u16, u16),
        handler: Arc<Handler>,
        listen: impl FnOnce() -> Listener + Send + 'static,
    ) -> Self {
        let (shutdown, stop) = oneshot::channel();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let active = Arc::new(AtomicUsize::new(0));
        let log = Arc::clone(&requests);
        let active_connections = Arc::clone(&active);
        let worker = thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    let listener = listen();
                    let mut connections = JoinSet::new();
                    tokio::pin!(stop);
                    while let Some(stream) = poll_fn(|cx| {
                        if stop.as_mut().poll(cx).is_ready() {
                            return Poll::Ready(None);
                        }
                        while let Poll::Ready(Some(result)) = connections.poll_join_next(cx) {
                            result.unwrap();
                        }
                        listener.accept(cx).map(Some)
                    })
                    .await
                    {
                        let handler = Arc::clone(&handler);
                        let log = Arc::clone(&log);
                        let active = ActiveConnection::new(Arc::clone(&active_connections));
                        connections.spawn(async move {
                            let _active = active;
                            match stream {
                                Accepted::Unix(stream) => {
                                    serve(stream, handler, log, advertised, minimum).await
                                }
                                Accepted::Tcp(stream, None) => {
                                    serve(stream, handler, log, advertised, minimum).await
                                }
                                Accepted::Tcp(stream, Some(tls)) => {
                                    if let Ok(stream) = tls.accept(stream).await {
                                        serve(stream, handler, log, advertised, minimum).await;
                                    }
                                }
                            }
                        });
                    }
                    connections.abort_all();
                    while let Some(result) = connections.join_next().await {
                        if let Err(error) = result {
                            assert!(error.is_cancelled(), "{error}");
                        }
                    }
                });
        });
        Self {
            endpoint,
            _directory: directory,
            requests,
            active,
            shutdown: Some(shutdown),
            thread: Some(worker),
        }
    }

    pub fn endpoint(&self) -> Endpoint {
        self.endpoint.clone()
    }

    pub fn requests(&self) -> Vec<SeenRequest> {
        self.requests.lock().unwrap().clone()
    }

    pub fn active_connections(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    pub fn wait_for_idle(&self) {
        self.wait_for_connections(0);
    }

    pub fn wait_for_connections(&self, expected: usize) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.active_connections() != expected {
            assert!(
                Instant::now() < deadline,
                "expected {expected} Engine connections, got {}",
                self.active_connections()
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
}

async fn serve(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    handler: Arc<Handler>,
    log: Arc<Mutex<Vec<SeenRequest>>>,
    advertised: &'static str,
    minimum: (u16, u16),
) {
    let service = service_fn(move |request: Request<Incoming>| {
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|value| value.to_str().ok());
        log.lock().unwrap().push(SeenRequest {
            method: request.method().clone(),
            path: request.uri().to_string(),
            host: host.map(str::to_owned),
        });
        let response = match request.uri().path() {
            _ if host.is_none() => bad_request("Host header required"),
            "/_ping" => {
                let mut response = handler(request);
                response
                    .headers_mut()
                    .insert("api-version", advertised.parse().unwrap());
                response
            }
            path if request_version(path).is_some_and(|version| version < minimum) => {
                bad_request("client API version below daemon minimum")
            }
            _ => handler(request),
        };
        async { Ok::<_, Infallible>(response) }
    });
    let _ = http1::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.shutdown.take().unwrap().send(());
        let result = self.thread.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
            assert_eq!(self.active_connections(), 0);
            wait_for_listener_to_close(&self.endpoint);
        }
    }
}

fn wait_for_listener_to_close(endpoint: &Endpoint) {
    // A concurrently spawned child can still hold the listener until exec.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "Engine listener still open after 2 s");
        let result = match endpoint {
            Endpoint::Unix(path) => StdUnixStream::connect(path).map(drop),
            Endpoint::Tcp { host, port, .. } => {
                let address = SocketAddr::new(host.parse().unwrap(), *port);
                StdTcpStream::connect_timeout(&address, remaining).map(drop)
            }
            _ => unreachable!(),
        };
        match result {
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => return,
            // TCP can reset a queued connection when the last listener closes.
            Err(error)
                if matches!(endpoint, Endpoint::Tcp { .. })
                    && error.kind() == io::ErrorKind::ConnectionReset =>
            {
                return;
            }
            Err(error) if error.kind() != io::ErrorKind::TimedOut => {
                panic!("Engine listener closure probe failed: {error}");
            }
            _ => {}
        }
        // Keep the probes from filling the backlog of a leaked listener.
        thread::sleep(
            Duration::from_millis(25).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}

struct ActiveConnection(Arc<AtomicUsize>);

impl ActiveConnection {
    fn new(active: Arc<AtomicUsize>) -> Self {
        active.fetch_add(1, Ordering::SeqCst);
        Self(active)
    }
}

impl Drop for ActiveConnection {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn request_version(path: &str) -> Option<(u16, u16)> {
    let (version, _) = path.strip_prefix("/v")?.split_once('/')?;
    let (major, minor) = version.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

fn bad_request(message: &'static str) -> Response<TestBody> {
    Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .body(body(message))
        .unwrap()
}

pub fn mutual_tls(directory: &Path) -> (ServerConfig, TlsFiles) {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages.push(KeyUsagePurpose::KeyCertSign);
    let issuer = CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap();
    let server_key = KeyPair::generate().unwrap();
    let client_key = KeyPair::generate().unwrap();
    let mut server = CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
    server
        .extended_key_usages
        .push(ExtendedKeyUsagePurpose::ServerAuth);
    let server = server.signed_by(&server_key, &issuer).unwrap();
    let mut client = CertificateParams::default();
    client
        .extended_key_usages
        .push(ExtendedKeyUsagePurpose::ClientAuth);
    let client = client.signed_by(&client_key, &issuer).unwrap();

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = RootCertStore::empty();
    roots.add(issuer.der().clone()).unwrap();
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
            .build()
            .unwrap();
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![server.der().clone()],
            PrivatePkcs8KeyDer::from(server_key.serialize_der()).into(),
        )
        .unwrap();

    fs::create_dir_all(directory).unwrap();
    let files = TlsFiles {
        ca: directory.join("ca.pem"),
        cert: directory.join("cert.pem"),
        key: directory.join("key.pem"),
    };
    fs::write(&files.ca, issuer.pem()).unwrap();
    fs::write(&files.cert, client.pem()).unwrap();
    fs::write(&files.key, client_key.serialize_pem()).unwrap();
    (config, files)
}
