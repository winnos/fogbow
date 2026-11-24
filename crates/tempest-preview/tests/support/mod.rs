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
