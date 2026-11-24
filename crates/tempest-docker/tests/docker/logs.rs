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
const FOLLOW: &str = "/v1.47/containers/web/logs?follow=1&stdout=1&stderr=1&timestamps=1&tail=";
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
fn streams_raw_output_for_a_tty_container() {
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
    Docker::connect(&endpoint, &cli.env()).unwrap()
}

#[test]
fn a_dropped_log_stream_reaps_its_own_tunnel() {
    let cli = Cli::new(true);
    let docker = tunnel(&cli);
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
    let logs = docker.logs("web", Tail::All).unwrap();
    assert_eq!(cli.children.pids().len(), 2);
    drop(docker);
    assert_client_closed(&logs);
    cli.children.assert_gone();
}
