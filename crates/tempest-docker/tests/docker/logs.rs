use std::io;
use std::time::Duration;

use bytes::Bytes;
use hyper::{Method, Response, StatusCode};
use tempest_docker::{Docker, DockerError, Endpoint, LogEvent, Logs, Tail};
use tempest_project::TrustStore;

use crate::ssh::PING;
use crate::support::{
    cli::{Cli, dial_stdio_cases},
    engine::{Engine, TestBody, body, chunks},
    env,
};

const PLAIN: &str = include_str!("../../../../fixtures/docker/container-inspect-plain.json");
const TTY: &str = include_str!("../../../../fixtures/docker/container-inspect-tty.json");
const INSPECT: &str = "/v1.47/containers/web/json";
const FOLLOW: &str =
    "/v1.47/containers/4bed2ccf5299/logs?follow=1&stdout=1&stderr=1&timestamps=1&tail=";
const WAIT: Duration = Duration::from_secs(2);

fn daemon(inspect: &'static str, stream: impl Fn() -> TestBody + Send + Sync + 'static) -> Engine {
    Engine::unix(move |request| {
        assert_eq!(request.method(), Method::GET);
        match request.uri().path_and_query().unwrap().as_str() {
            "/_ping" => Response::new(body("OK")),
            INSPECT => Response::new(body(inspect)),
            path if path.starts_with(FOLLOW) => Response::new(stream()),
            path => panic!("unexpected request path {path}"),
        }
    })
}

fn connect(engine: &Engine) -> Docker {
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    Docker::connect(&engine.endpoint(), &env(project.path(), &trust)).unwrap()
}

fn next(logs: &Logs) -> LogEvent {
    logs.events().recv_timeout(WAIT).unwrap()
}

fn assert_client_closed(logs: &Logs) {
    loop {
        match next(logs) {
            LogEvent::Failed(DockerError::Io(error))
                if error.kind() == io::ErrorKind::BrokenPipe =>
            {
                break;
            }
            LogEvent::Terminal(_) | LogEvent::Stdout(_) | LogEvent::Stderr(_) => continue,
            event => panic!("unexpected terminal event {event:?}"),
        }
    }
}

#[test]
fn streams_multiplexed_stdout_and_stderr() {
    let engine = daemon(PLAIN, || {
        chunks(
            [
                Bytes::from_static(b"\x01\0\0"),
                Bytes::from_static(b"\0\0\0\0\x06hel"),
                Bytes::from_static(b"lo\n\x02\0\0\0\0\0"),
                Bytes::from_static(b"\0\x04err\n"),
            ],
            false,
        )
    });
    let docker = connect(&engine);
    let logs = docker.logs("web", Tail::Last(5)).unwrap();
    assert!(matches!(next(&logs), LogEvent::Stdout(bytes) if bytes == b"hello\n"));
    assert!(matches!(next(&logs), LogEvent::Stderr(bytes) if bytes == b"err\n"));
    assert!(matches!(next(&logs), LogEvent::Ended));
    assert_eq!(engine.requests()[2].path, format!("{FOLLOW}5"));
}

#[test]
fn follows_the_inspected_id_and_streams_raw_output_for_a_tty_container() {
    let engine = daemon(TTY, || body(b"\x1b[0mtty\r\n".as_slice()));
    let docker = connect(&engine);
    let logs = docker.logs("web", Tail::All).unwrap();
    assert!(matches!(next(&logs), LogEvent::Terminal(bytes) if bytes == b"\x1b[0mtty\r\n"));
    assert!(matches!(next(&logs), LogEvent::Ended));
    assert_eq!(engine.requests()[2].path, format!("{FOLLOW}all"));
}

#[test]
fn ends_when_the_daemon_closes_the_stream() {
    let engine = daemon(PLAIN, || body(""));
    let docker = connect(&engine);
    let logs = docker.logs("web", Tail::All).unwrap();
    assert!(matches!(next(&logs), LogEvent::Ended));
    assert_eq!(
        logs.events().recv_timeout(WAIT).unwrap_err(),
        std::sync::mpsc::RecvTimeoutError::Disconnected
    );
}

#[test]
fn reports_a_missing_container() {
    let engine = Engine::unix(|request| match request.uri().path() {
        "/_ping" => Response::new(body("OK")),
        INSPECT => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(body(r#"{"message":"no such container"}"#))
            .unwrap(),
        path => panic!("unexpected request path {path}"),
    });
    assert!(
        matches!(connect(&engine).logs("web", Tail::All), Err(DockerError::NotFound(message)) if message == "no such container")
    );
}

#[test]
fn dropping_the_logs_closes_the_connection() {
    let engine = daemon(TTY, || chunks([], true));
    let docker = connect(&engine);
    let logs = docker.logs("web", Tail::All).unwrap();
    assert_eq!(engine.active_connections(), 2);
    drop(logs);
    engine.wait_for_connections(1);
}

fn tunnel(cli: &Cli) -> Docker {
    let inspect = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{TTY}",
        TTY.len()
    );
    let follow = format!("GET {FOLLOW}all HTTP/1.1");
    cli.install(
        "docker",
        &dial_stdio_cases(&[
            &[
                ("GET /_ping HTTP/1.1", PING),
                ("GET /v1.47/containers/web/json HTTP/1.1", &inspect),
            ],
            &[(
                &follow,
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
            )],
        ]),
    );
    let endpoint = Endpoint::parse("ssh://test@engine.example.invalid").unwrap();
    cli.children.expect_spawns(1);
    Docker::connect(&endpoint, &cli.env()).unwrap()
}

#[test]
fn a_dropped_log_stream_reaps_its_own_tunnel() {
    let cli = Cli::new(true);
    let docker = tunnel(&cli);
    cli.children.expect_spawns(2);
    let logs = docker.logs("web", Tail::All).unwrap();
    let [pooled, stream] = cli.children.pids().try_into().unwrap();
    drop(logs);
    cli.children.assert_pid_gone(stream);
    assert_eq!(unsafe { libc::kill(pooled, 0) }, 0);
    drop(docker);
    cli.children.assert_gone();
}

#[test]
fn dropping_the_client_ends_open_streams() {
    let engine = daemon(TTY, || {
        chunks((0..128).map(|_| Bytes::from_static(b"abcdefgh")), true)
    });
    let docker = connect(&engine);
    let first = docker.logs("web", Tail::All).unwrap();
    let second = docker.logs("web", Tail::All).unwrap();
    assert_eq!(engine.active_connections(), 3);
    drop(docker);
    assert_client_closed(&first);
    assert_client_closed(&second);
    engine.wait_for_idle();
}

#[test]
fn dropping_the_client_ends_open_streams_over_ssh() {
    let cli = Cli::new(true);
    let docker = tunnel(&cli);
    cli.children.expect_spawns(2);
    let logs = docker.logs("web", Tail::All).unwrap();
    assert_eq!(cli.children.pids().len(), 2);
    drop(docker);
    assert_client_closed(&logs);
    cli.children.assert_gone();
}

/// Serves one Engine connection per thread from raw bytes, so a test can end a body mid-chunk.
struct RawDaemon {
    _directory: tempfile::TempDir,
    endpoint: Endpoint,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    accept: Option<std::thread::JoinHandle<()>>,
}

impl RawDaemon {
    fn start(inspect: &'static str, logs: &'static [u8]) -> Self {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::Ordering;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("d");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = std::sync::Arc::clone(&stop);
        let accept = std::thread::spawn(move || {
            let mut connections = Vec::new();
            while !stopping.load(Ordering::SeqCst) {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("raw daemon accept failed: {error}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(WAIT)).unwrap();
                connections.push(std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut writer = stream;
                    loop {
                        let mut request = String::new();
                        if reader.read_line(&mut request).unwrap_or(0) == 0 {
                            return;
                        }
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                                return;
                            }
                            if line == "\r\n" {
                                break;
                            }
                        }
                        let target = request.split_whitespace().nth(1).unwrap_or_default();
                        if target == "/_ping" {
                            writer
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nApi-Version: 1.47\r\nContent-Length: 2\r\n\r\nOK",
                                )
                                .unwrap();
                        } else if target == INSPECT {
                            write!(
                                writer,
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{inspect}",
                                inspect.len()
                            )
                            .unwrap();
                        } else if target.starts_with(FOLLOW) {
                            writer.write_all(logs).unwrap();
                            // Close without the terminating chunk, as a daemon that dies would.
                            let _ = writer.shutdown(std::net::Shutdown::Both);
                            return;
                        } else {
                            panic!("unexpected request target {target}");
                        }
                    }
                }));
            }
            for connection in connections {
                connection.join().unwrap();
            }
        });
        Self {
            _directory: directory,
            endpoint: Endpoint::Unix(path),
            stop,
            accept: Some(accept),
        }
    }
}

impl Drop for RawDaemon {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let result = self.accept.take().unwrap().join();
        if !std::thread::panicking() {
            result.unwrap();
        }
    }
}

fn collect_until_terminal(logs: &Logs) -> (Vec<LogEvent>, LogEvent) {
    let mut data = Vec::new();
    loop {
        match next(logs) {
            event @ (LogEvent::Stdout(_) | LogEvent::Stderr(_) | LogEvent::Terminal(_)) => {
                data.push(event)
            }
            terminal => return (data, terminal),
        }
    }
}

#[test]
fn reports_a_daemon_that_drops_the_connection_mid_stream() {
    let daemon = RawDaemon::start(
        PLAIN,
        b"HTTP/1.1 200 OK\r\nContent-Type: application/vnd.docker.multiplexed-stream\r\nTransfer-Encoding: chunked\r\n\r\ne\r\n\x01\0\0\0\0\0\0\x06hello\n\r\n20\r\n\x01\0\0",
    );
    let project = tempfile::tempdir().unwrap();
    let trust = TrustStore::load(project.path());
    let docker = Docker::connect(&daemon.endpoint, &env(project.path(), &trust)).unwrap();
    let logs = docker.logs("web", Tail::All).unwrap();
    let (data, terminal) = collect_until_terminal(&logs);
    assert!(matches!(data.as_slice(), [LogEvent::Stdout(bytes)] if bytes == b"hello\n"));
    assert!(
        matches!(terminal, LogEvent::Failed(DockerError::Connect(_))),
        "{terminal:?}"
    );
    assert_eq!(
        logs.events().recv_timeout(WAIT).unwrap_err(),
        std::sync::mpsc::RecvTimeoutError::Disconnected
    );
    drop(logs);
    drop(docker);
}

#[test]
fn reports_a_frame_cut_off_when_the_stream_ends() {
    let engine = daemon(PLAIN, || {
        body(b"\x01\0\0\0\0\0\0\x03one\x02\0\0\0\0\0\0\x09cut".as_slice())
    });
    let docker = connect(&engine);
    let logs = docker.logs("web", Tail::All).unwrap();
    let (data, terminal) = collect_until_terminal(&logs);
    assert!(matches!(data.as_slice(), [LogEvent::Stdout(bytes)] if bytes == b"one"));
    assert!(
        matches!(&terminal, LogEvent::Failed(DockerError::Decode(message)) if message.contains("truncated")),
        "{terminal:?}"
    );
}

#[test]
fn reports_a_header_cut_off_when_the_stream_ends() {
    let engine = daemon(PLAIN, || body(b"\x01\0\0\0".as_slice()));
    let docker = connect(&engine);
    let logs = docker.logs("web", Tail::All).unwrap();
    let (data, terminal) = collect_until_terminal(&logs);
    assert!(data.is_empty());
    assert!(
        matches!(&terminal, LogEvent::Failed(DockerError::Decode(message)) if message.contains("truncated")),
        "{terminal:?}"
    );
}

#[test]
fn refuses_frame_headers_with_nonzero_padding_or_unknown_streams() {
    for frame in [
        b"\x01\x01\0\0\0\0\0\x01x".as_slice(),
        b"\x02\0\0\x01\0\0\0\x01x",
        b"\x00\0\0\0\0\0\0\x01x",
        b"\x03\0\0\0\0\0\0\x01x",
    ] {
        let engine = daemon(PLAIN, move || body(frame));
        let docker = connect(&engine);
        let logs = docker.logs("web", Tail::All).unwrap();
        let (data, terminal) = collect_until_terminal(&logs);
        assert!(data.is_empty(), "{frame:?}");
        assert!(
            matches!(&terminal, LogEvent::Failed(DockerError::Decode(message)) if message.contains("header")),
            "{frame:?} {terminal:?}"
        );
    }
}

#[test]
fn refuses_an_oversized_frame_without_waiting_for_its_bytes() {
    // The header claims 1 MiB + 1 bytes and the daemon keeps the connection open.
    let engine = daemon(PLAIN, || {
        chunks([Bytes::from_static(b"\x01\0\0\0\0\x10\0\x01")], true)
    });
    let docker = connect(&engine);
    let logs = docker.logs("web", Tail::All).unwrap();
    let (data, terminal) = collect_until_terminal(&logs);
    assert!(data.is_empty());
    assert!(
        matches!(&terminal, LogEvent::Failed(DockerError::Decode(message)) if message.contains("1 MiB")),
        "{terminal:?}"
    );
    engine.wait_for_connections(1);
}

#[test]
fn accepts_empty_and_exactly_one_mib_frames() {
    let mut payload = b"\x01\0\0\0\0\0\0\0\x02\0\0\0\0\x10\0\0".to_vec();
    payload.extend(std::iter::repeat_n(b'z', 1024 * 1024));
    let payload: &'static [u8] = payload.leak();
    let engine = daemon(PLAIN, move || body(payload));
    let docker = connect(&engine);
    let logs = docker.logs("web", Tail::All).unwrap();
    let (data, terminal) = collect_until_terminal(&logs);
    assert!(matches!(terminal, LogEvent::Ended), "{terminal:?}");
    assert!(matches!(&data[0], LogEvent::Stdout(bytes) if bytes.is_empty()));
    assert!(
        matches!(&data[1], LogEvent::Stderr(bytes) if bytes.len() == 1024 * 1024 && bytes.iter().all(|byte| *byte == b'z'))
    );
    assert_eq!(data.len(), 2);
}

#[test]
fn delivers_every_frame_in_order_when_the_reader_falls_behind() {
    const FRAMES: usize = 300;
    let engine = daemon(PLAIN, || {
        chunks(
            (0..FRAMES).map(|index| {
                let text = format!("{index:04}");
                let mut frame = vec![1, 0, 0, 0, 0, 0, 0, text.len() as u8];
                frame.extend(text.into_bytes());
                Bytes::from(frame)
            }),
            false,
        )
    });
    let docker = connect(&engine);
    let logs = docker.logs("web", Tail::All).unwrap();
    // Let the daemon fill the bounded queue before reading anything.
    std::thread::sleep(Duration::from_millis(200));
    let (data, terminal) = collect_until_terminal(&logs);
    assert!(matches!(terminal, LogEvent::Ended), "{terminal:?}");
    let lines: Vec<_> = data
        .into_iter()
        .map(|event| match event {
            LogEvent::Stdout(bytes) => String::from_utf8(bytes).unwrap(),
            event => panic!("unexpected event {event:?}"),
        })
        .collect();
    let expected: Vec<_> = (0..FRAMES).map(|index| format!("{index:04}")).collect();
    assert_eq!(lines, expected);
}
