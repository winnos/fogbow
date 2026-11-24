use crate::{
    PreviewError, mime, port, preferred_port,
    reload::{self, Reload},
    route::{self, Refusal, Target},
    watch::{self, PreviewEvent},
};
use bytes::Bytes;
use futures_util::stream;
use http_body_util::{BodyExt, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Frame, Incoming},
    header::{self, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::{
    convert::Infallible,
    fs::File,
    future::{Future, poll_fn},
    io::{self, Read},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Component, Path, PathBuf},
    sync::{Arc, mpsc::Receiver},
    task::Poll,
    thread::{self, JoinHandle},
    time::Duration,
};
use tempest_project::ProjectWatcher;
use tokio::{net, runtime, sync::oneshot, task::JoinSet};
use url::Url;

const FILE_CHUNK_SIZE: u64 = 64 * 1024;
type Body = UnsyncBoxBody<Bytes, io::Error>;

pub struct PreviewServer {
    addr: SocketAddr,
    reload: Reload,
    _watcher: ProjectWatcher,
    events: Receiver<PreviewEvent>,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl PreviewServer {
    /// Serves a folder on IPv4 loopback at its first available preview port.
    pub fn start(root: &Path) -> Result<Self, PreviewError> {
        let root = root.canonicalize().map_err(PreviewError::Root)?;
        if !root.metadata().map_err(PreviewError::Root)?.is_dir() {
            return Err(PreviewError::Root(io::ErrorKind::NotADirectory.into()));
        }
        let listener = port::claim(
            preferred_port(&root),
            |port| {
                let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
                TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok()
            },
            |port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)),
        )?;
        let addr = listener.local_addr().map_err(PreviewError::Io)?;
        listener.set_nonblocking(true).map_err(PreviewError::Io)?;

        let runtime = runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(PreviewError::Io)?;
        let listener = {
            let _entered = runtime.enter();
            net::TcpListener::from_std(listener).map_err(PreviewError::Io)?
        };
        let (shutdown, stop) = oneshot::channel();
        let reload = Reload::new();
        let (_watcher, events) = watch::start(&root, reload.clone())?;
        let notifications = reload.clone();
        let root = Arc::<Path>::from(root);
        let thread = thread::Builder::new()
            .name("tempest-preview".into())
            .spawn(move || {
                runtime.block_on(serve(listener, stop, root, addr.port(), notifications))
            })
            .map_err(PreviewError::Io)?;
        Ok(Self {
            addr,
            reload,
            _watcher,
            events,
            shutdown: Some(shutdown),
            thread: Some(thread),
        })
    }

    /// Sends a reload event with root-relative paths. An empty slice reloads everything.
    pub fn notify_reload(&self, paths: &[PathBuf]) {
        self.reload.notify(paths);
    }

    /// Reports errors that occur after the filesystem watcher is registered.
    pub fn events(&self) -> &Receiver<PreviewEvent> {
        &self.events
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Builds an IPv4 loopback URL from a root-relative UTF-8 path.
    pub fn url(&self, relative: &Path) -> Option<Url> {
        use std::fmt::Write;

        let mut text = format!("http://{}/", self.addr);
        for (index, part) in relative.components().enumerate() {
            let Component::Normal(segment) = part else {
                return None;
            };
            let segment = segment.to_str()?;
            if segment.contains(['\\', '\0']) || (cfg!(windows) && segment.contains(':')) {
                return None;
            }
            if index != 0 {
                text.push('/');
            }
            write!(text, "{}", route::encode_segment(segment)).ok()?;
        }
        if relative.to_str()?.ends_with(std::path::is_separator) && !text.ends_with('/') {
            text.push('/');
        }
        Url::parse(&text).ok()
    }
}

impl Drop for PreviewServer {
    fn drop(&mut self) {
        let _ = self.shutdown.take().unwrap().send(());
        let _ = self.thread.take().unwrap().join();
    }
}

async fn serve(
    listener: net::TcpListener,
    stop: oneshot::Receiver<()>,
    root: Arc<Path>,
    port: u16,
    reload: Reload,
) {
    let numeric = format!("127.0.0.1:{port}");
    let localhost = format!("localhost:{port}");
    let hosts = Arc::new([numeric, localhost]);
    let mut connections = JoinSet::new();
    tokio::pin!(stop);
    while let Some(accepted) = poll_fn(|cx| {
        if stop.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        while let Poll::Ready(Some(_)) = connections.poll_join_next(cx) {}
        listener.poll_accept(cx).map(Some)
    })
    .await
    {
        let (stream, _) = match accepted {
            Ok(connection) => connection,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let root = Arc::clone(&root);
        let hosts = Arc::clone(&hosts);
        let reload = reload.clone();
        connections.spawn(async move {
            let service = service_fn(move |request| {
                respond(
                    request,
                    Arc::clone(&root),
                    Arc::clone(&hosts),
                    reload.clone(),
                )
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
    drop(listener);
    connections.shutdown().await;
}

async fn respond(
    request: Request<Incoming>,
    root: Arc<Path>,
    hosts: Arc<[String; 2]>,
    reload: Reload,
) -> Result<Response<Body>, Infallible> {
    let mut response = handle(request, root, &hosts, &reload).await;
    response.headers_mut().insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    Ok(response)
}

async fn handle(
    request: Request<Incoming>,
    root: Arc<Path>,
    hosts: &[String; 2],
    reload: &Reload,
) -> Response<Body> {
    let headers = request.headers();
    let mut host_headers = headers.get_all(header::HOST).iter();
    let Some(host) = host_headers
        .next()
        .filter(|host| hosts.iter().any(|expected| *host == expected.as_str()))
    else {
        return empty(StatusCode::MISDIRECTED_REQUEST);
    };
    if host_headers.next().is_some() {
        return empty(StatusCode::MISDIRECTED_REQUEST);
    }

    if headers
        .get_all(header::ORIGIN)
        .iter()
        .any(|origin| origin.as_bytes().strip_prefix(b"http://") != Some(host.as_bytes()))
    {
        return empty(StatusCode::FORBIDDEN);
    }

    let is_top_level_navigation = headers
        .get("sec-fetch-mode")
        .is_some_and(|mode| mode == "navigate")
        && headers
            .get("sec-fetch-dest")
            .is_some_and(|dest| dest == "document");
    if !is_top_level_navigation
        && headers
            .get_all("sec-fetch-site")
            .iter()
            .any(|site| site != "same-origin" && site != "none")
    {
        return empty(StatusCode::FORBIDDEN);
    }

    let head = request.method() == Method::HEAD;
    if !head && request.method() != Method::GET {
        return Response::builder()
            .status(StatusCode::METHOD_NOT_ALLOWED)
            .header(header::ALLOW, "GET, HEAD")
            .body(full(Bytes::new()))
            .unwrap();
    }

    let uri = request.uri();
    if uri.scheme().is_none() && uri.authority().is_none() {
        match uri.path() {
            reload::EVENTS_PATH => {
                let body = if head {
                    full(Bytes::new())
                } else {
                    reload.stream().boxed_unsync()
                };
                return Response::builder()
                    .header(header::CONTENT_TYPE, "text/event-stream")
                    .header(header::CACHE_CONTROL, "no-store")
                    .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                    .body(body)
                    .unwrap();
            }
            reload::SCRIPT_PATH => {
                let body = if head {
                    Bytes::new()
                } else {
                    Bytes::from_static(reload::SCRIPT.as_bytes())
                };
                return typed_response(full(body), reload::SCRIPT.len() as u64, mime::JAVASCRIPT);
            }
            _ => {}
        }
    }

    let target = uri.to_string();
    match tokio::task::spawn_blocking(move || match route::resolve(&root, &target) {
        Ok(Target::Redirect(location)) => Response::builder()
            .status(StatusCode::FOUND)
            .header(header::LOCATION, location)
            .header(header::CACHE_CONTROL, "no-store")
            .body(full(Bytes::new()))
            .unwrap(),
        Ok(Target::File { path, mime }) => match open_file(&root, &path) {
            Ok((file, length)) => file_response(file, length, mime, head)
                .unwrap_or_else(|_| empty(StatusCode::NOT_FOUND)),
            Err(_) => empty(StatusCode::NOT_FOUND),
        },
        Err(Refusal::BadRequest) => empty(StatusCode::BAD_REQUEST),
        Err(Refusal::NotFound) => empty(StatusCode::NOT_FOUND),
    })
    .await
    {
        Ok(response) => response,
        Err(_) => empty(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

fn open_file(root: &Path, path: &Path) -> io::Result<(File, u64)> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        // A path can become a FIFO before open. Get the handle without waiting for a writer.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let length = validate_open_file(root, &file)?;
    Ok((file, length))
}

fn validate_open_file(root: &Path, file: &File) -> io::Result<u64> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    route::check_containment(root, &opened_path(file)?).map_err(|_| io::ErrorKind::NotFound)?;
    Ok(metadata.len())
}

#[cfg(target_os = "macos")]
fn opened_path(file: &File) -> io::Result<PathBuf> {
    use std::{
        ffi::{CStr, OsStr},
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
    };

    let mut path = [0u8; libc::MAXPATHLEN as usize];
    // F_GETPATH writes a NUL-terminated path into a buffer of at least MAXPATHLEN bytes.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let path = CStr::from_bytes_until_nul(&path).map_err(io::Error::other)?;
    Ok(PathBuf::from(OsStr::from_bytes(path.to_bytes())))
}

#[cfg(target_os = "linux")]
fn opened_path(file: &File) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd;

    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

#[cfg(windows)]
fn opened_path(file: &File) -> io::Result<PathBuf> {
    use std::{
        ffi::OsString,
        os::windows::{
            ffi::OsStringExt,
            io::{AsRawHandle, RawHandle},
        },
    };

    #[link(name = "kernel32")]
    unsafe extern "system" {
        #[link_name = "GetFinalPathNameByHandleW"]
        fn get_final_path(handle: RawHandle, path: *mut u16, capacity: u32, flags: u32) -> u32;
    }

    // The default flags request a normalized DOS path, in the form used by canonicalize.
    let handle = file.as_raw_handle();
    let capacity = unsafe { get_final_path(handle, std::ptr::null_mut(), 0, 0) };
    if capacity == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut path = vec![0; capacity as usize];
    let length = unsafe { get_final_path(handle, path.as_mut_ptr(), capacity, 0) };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    if length >= capacity {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(PathBuf::from(OsString::from_wide(&path[..length as usize])))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn opened_path(_file: &File) -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}

fn file_response(
    file: File,
    length: u64,
    mime: &'static str,
    head: bool,
) -> io::Result<Response<Body>> {
    let inject = mime == mime::HTML && length <= reload::HTML_LIMIT;
    let body = if head {
        full(Bytes::new())
    } else if inject {
        full(reload::inject(file, length as usize)?)
    } else if length == 0 {
        full(Bytes::new())
    } else {
        stream_file(file, length)
    };
    let length = length
        + if inject {
            reload::SCRIPT_TAG.len() as u64
        } else {
            0
        };
    Ok(typed_response(body, length, mime))
}

fn typed_response(body: Body, length: u64, mime: &'static str) -> Response<Body> {
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, length)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(body)
        .unwrap()
}

fn stream_file(file: File, length: u64) -> Body {
    let frames = stream::unfold(Some((file, length)), |state| async {
        let (mut file, remaining) = state?;
        if remaining == 0 {
            return None;
        }
        let read = tokio::task::spawn_blocking(move || {
            let size = remaining.min(FILE_CHUNK_SIZE) as usize;
            let mut bytes = vec![0; size];
            file.read_exact(&mut bytes)?;
            Ok((
                Frame::data(Bytes::from(bytes)),
                (file, remaining - size as u64),
            ))
        })
        .await
        .map_err(io::Error::other)
        .and_then(|read| read);
        Some(match read {
            Ok((frame, next)) => (Ok(frame), Some(next)),
            Err(error) => (Err(error), None),
        })
    });
    StreamBody::new(frames).boxed_unsync()
}

fn full(bytes: Bytes) -> Body {
    Full::new(bytes)
        .map_err(|never| match never {})
        .boxed_unsync()
}

fn empty(status: StatusCode) -> Response<Body> {
    Response::builder()
        .status(status)
        .body(full(Bytes::new()))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    #[test]
    fn rejects_an_open_handle_outside_the_root() {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();

        let error = validate_open_file(&root_path, outside.as_file()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn streams_non_html_response_in_fixed_size_frames() {
        let file = tempfile::tempfile().unwrap();
        let tail = 13;
        let length = FILE_CHUNK_SIZE * 2 + tail;
        file.set_len(length).unwrap();
        let runtime = runtime::Builder::new_current_thread().build().unwrap();
        runtime.block_on(async {
            let mut body = file_response(file, length, "application/octet-stream", false)
                .unwrap()
                .into_body();
            for size in [FILE_CHUNK_SIZE, FILE_CHUNK_SIZE, tail] {
                let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
                assert_eq!(frame.len() as u64, size);
            }
            assert!(body.frame().await.is_none());
        });
    }
}
