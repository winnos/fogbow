use std::convert::Infallible;
use std::future::{Future, poll_fn};
use std::io;
use std::os::unix::net::{UnixListener as StdListener, UnixStream as StdStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::server::conn::http1;
use hyper::{Method, Request, Response, StatusCode, body::Incoming, header, service::service_fn};
use hyper_util::rt::TokioIo;
use tempfile::TempDir;
use tokio::net::UnixListener;
use tokio::sync::oneshot;
use tokio::task::JoinSet;

// The same fixture is compiled in the library's unit tests and the integration binary.
use crate::Endpoint;

pub type TestBody = UnsyncBoxBody<Bytes, Infallible>;
type Handler = dyn Fn(Request<Incoming>) -> Response<TestBody> + Send + Sync;

pub fn body(bytes: impl Into<Bytes>) -> TestBody {
    Full::new(bytes.into()).boxed_unsync()
}

#[derive(Clone, Debug)]
pub struct SeenRequest {
    pub method: Method,
    pub path: String,
    pub host: Option<String>,
}

pub struct Engine {
    path: PathBuf,
    _directory: TempDir,
    requests: Arc<Mutex<Vec<SeenRequest>>>,
    active: Arc<AtomicUsize>,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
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
        let handler: Arc<Handler> = Arc::new(handler);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("d");
        let listener = StdListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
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
                    let listener = UnixListener::from_std(listener).unwrap();
                    let mut connections = JoinSet::new();
                    tokio::pin!(stop);
                    while let Some(stream) = poll_fn(|cx| {
                        if stop.as_mut().poll(cx).is_ready() {
                            return Poll::Ready(None);
                        }
                        while let Poll::Ready(Some(result)) = connections.poll_join_next(cx) {
                            result.unwrap();
                        }
                        listener
                            .poll_accept(cx)
                            .map(|accepted| Some(accepted.unwrap().0))
                    })
                    .await
                    {
                        let handler = Arc::clone(&handler);
                        let log = Arc::clone(&log);
                        let active = ActiveConnection::new(Arc::clone(&active_connections));
                        connections.spawn(async move {
                            let _active = active;
                            serve(stream, handler, log, advertised, minimum).await;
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
            path,
            _directory: directory,
            requests,
            active,
            shutdown: Some(shutdown),
            thread: Some(worker),
        }
    }

    pub fn endpoint(&self) -> Endpoint {
        Endpoint::Unix(self.path.clone())
    }

    pub fn requests(&self) -> Vec<SeenRequest> {
        self.requests.lock().unwrap().clone()
    }

    pub fn active_connections(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    pub fn wait_for_idle(&self) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.active_connections() != 0 {
            assert!(Instant::now() < deadline, "Engine connection still open");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

async fn serve(
    stream: tokio::net::UnixStream,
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
            assert_eq!(
                StdStream::connect(&self.path).unwrap_err().kind(),
                io::ErrorKind::ConnectionRefused
            );
        }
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
