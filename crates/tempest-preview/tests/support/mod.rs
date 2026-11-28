use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::{Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};
use tempest_preview::PreviewServer;

static SERVERS: Mutex<()> = Mutex::new(());
const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub fn serialize_servers() -> MutexGuard<'static, ()> {
    SERVERS.lock().unwrap_or_else(|error| error.into_inner())
}

pub fn connect(addr: SocketAddr) -> TcpStream {
    let stream = TcpStream::connect_timeout(&addr, IO_TIMEOUT).unwrap();
    stream.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
    stream.set_write_timeout(Some(IO_TIMEOUT)).unwrap();
    stream
}

pub fn wait_for_listener_to_close(addr: SocketAddr) {
    // A concurrently spawned child can still hold the listener until exec.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "preview listener still open after 2 s"
        );
        match TcpStream::connect_timeout(&addr, remaining) {
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => return,
            Err(error)
                if !matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::TimedOut
                ) =>
            {
                panic!("preview listener closure probe failed: {error}");
            }
            _ => {}
        }
        thread::sleep(
            Duration::from_millis(25).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}

pub fn start(root: &Path) -> (PreviewServer, MutexGuard<'static, ()>) {
    let lock = serialize_servers();
    (PreviewServer::start(root).unwrap(), lock)
}

pub struct Response {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

pub fn request_line(addr: SocketAddr, method: &str, target: &str) -> String {
    format!("{method} {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")
}

pub fn get(server: &PreviewServer, target: &str) -> Response {
    request(server.addr(), &request_line(server.addr(), "GET", target))
}

pub fn request(addr: SocketAddr, raw: &str) -> Response {
    let mut stream = connect(addr);
    stream.write_all(raw.as_bytes()).unwrap();
    let mut reader = BufReader::new(stream);
    let (status, headers) = read_head(&mut reader);
    let mut body = Vec::new();
    reader.read_to_end(&mut body).unwrap();
    Response {
        status,
        headers,
        body,
    }
}

pub fn read_head(reader: &mut impl BufRead) -> (u16, BTreeMap<String, String>) {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let status = line.split_whitespace().nth(1).unwrap().parse().unwrap();
    let mut headers = BTreeMap::new();
    loop {
        line.clear();
        assert_ne!(
            reader.read_line(&mut line).unwrap(),
            0,
            "incomplete headers"
        );
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }
    (status, headers)
}

pub struct Sse {
    reader: BufReader<TcpStream>,
}

impl Sse {
    pub fn open(server: &PreviewServer) -> Self {
        let addr = server.addr();
        let mut stream = connect(addr);
        stream
            .write_all(request_line(addr, "GET", "/__tempest/reload").as_bytes())
            .unwrap();
        let mut reader = BufReader::new(stream);
        let (status, headers) = read_head(&mut reader);
        assert_eq!(status, 200);
        assert_eq!(headers["content-type"], "text/event-stream");
        assert_eq!(headers["transfer-encoding"], "chunked");
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["cross-origin-resource-policy"], "same-origin");
        let mut sse = Self { reader };
        assert_eq!(sse.read_chunk().unwrap().unwrap(), b": ready\n\n");
        sse
    }

    pub fn read_chunk(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut size = String::new();
        if self.reader.read_line(&mut size)? == 0 {
            return Ok(None);
        }
        let size = usize::from_str_radix(size.trim_end(), 16).unwrap();
        if size == 0 {
            return Ok(None);
        }
        let mut chunk = vec![0; size];
        self.reader.read_exact(&mut chunk)?;
        let mut delimiter = [0; 2];
        self.reader.read_exact(&mut delimiter)?;
        assert_eq!(&delimiter, b"\r\n");
        Ok(Some(chunk))
    }

    pub fn paths(&mut self) -> Vec<String> {
        let message = self.read_chunk().unwrap().expect("reload event");
        let json = message
            .strip_prefix(b"data: ")
            .and_then(|message| message.strip_suffix(b"\n\n"))
            .expect("SSE data");
        serde_json::from_slice(json).unwrap()
    }

    pub fn wait_for_path(&mut self, expected: &str, excluded: &[&str]) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "no reload for {expected}");
            self.reader
                .get_ref()
                .set_read_timeout(Some(remaining))
                .unwrap();
            let paths = self.paths();
            for path in &paths {
                assert!(
                    !excluded.contains(&path.as_str()),
                    "reload included ignored path {path}"
                );
            }
            if paths.iter().any(|path| path == expected) {
                return;
            }
        }
    }
}

#[cfg(unix)]
pub mod opener;
