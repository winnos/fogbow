use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

use tempest_db::{
    EngineKind, Error, Gate, PageError, PrivateStore, SafeMode, Service, Sources, Tls, introspect,
};

use crate::support::{Project, SOURCE_ID, assert_no_live_threads, expect_rows, with_thread_check};

const WAIT: Duration = Duration::from_secs(5);
const SSL_REQUEST: u32 = 80877103;
const CANCEL_REQUEST: u32 = 80877102;
const STARTUP: u32 = 196608;

#[test]
fn changed_credential_host_is_refused_before_opening_a_socket() {
    with_thread_check(|| {
        let listener = listen();
        let project = Project::postgres_with(
            "127.0.0.2",
            listener.local_addr().unwrap().port(),
            Tls::Disable,
            "loopback".into(),
            None,
        );
        project.trust();
        let sources = Sources::new(project.root.path());
        let private = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
        let credentials = project.credentials();
        let mut retargeted = project.source();
        private.save(SOURCE_ID, &retargeted, &credentials).unwrap();
        retargeted.host = Some("127.0.0.1".into());
        sources
            .save(project.app_support.path(), SOURCE_ID, &retargeted)
            .unwrap();

        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        let error = service.open(project.root.path(), SOURCE_ID).unwrap_err();
        assert!(
            accept(&listener, Duration::ZERO).is_none(),
            "retargeting must not open a socket"
        );
        assert!(matches!(error, Error::CredentialsEndpointChanged));

        private.save(SOURCE_ID, &retargeted, &credentials).unwrap();
        with_server(
            || {
                let mut stream = accept(&listener, WAIT).expect("startup after saving credentials");
                startup(&mut stream);
                expect_eof(&mut stream);
                no_pending_connection(&listener);
            },
            || {
                service
                    .open(project.root.path(), SOURCE_ID)
                    .unwrap()
                    .close()
                    .unwrap()
            },
        );
    });
}

#[test]
fn safe_mode_closes_a_pending_dedicated_postgres_connection() {
    with_thread_check(|| {
        let listener = listen();
        let project = Project::postgres(listener.local_addr().unwrap().port(), Tls::Disable);
        project.trust();
        let safe_mode = SafeMode::default();
        let gate = Gate::new(project.app_support.path(), safe_mode.clone());
        with_server(
            || {
                let mut stream = accept(&listener, WAIT).expect("dedicated startup");
                assert_eq!(request_code(&mut stream), STARTUP);
                safe_mode.set_enabled(true);
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                expect_eof(&mut stream);
                no_pending_connection(&listener);
            },
            || {
                assert!(matches!(
                    introspect(&gate, project.root.path(), SOURCE_ID),
                    Err(Error::SafeMode)
                ));
            },
        );
    });
}

#[test]
fn mysql_a_refused_admission_opens_no_socket() {
    with_thread_check(|| {
        let listener = listen();
        let project = mysql_project(&listener);
        let safe_mode = SafeMode::default();
        let service = Service::new(project.app_support.path(), safe_mode.clone()).unwrap();
        let untrusted = service.open(project.root.path(), SOURCE_ID);
        no_pending_connection(&listener);
        assert!(matches!(untrusted, Err(Error::Untrusted)));

        project.trust();
        safe_mode.set_enabled(true);
        let refused = service.open(project.root.path(), SOURCE_ID);
        no_pending_connection(&listener);
        assert!(matches!(refused, Err(Error::SafeMode)));

        safe_mode.set_enabled(false);
        with_server(
            || {
                drop(accept(&listener, WAIT).expect("admitted MySQL startup"));
                no_pending_connection(&listener);
            },
            || {
                assert!(matches!(
                    service.open(project.root.path(), SOURCE_ID),
                    Err(Error::MysqlConnect(None))
                ));
            },
        );
    });
}

#[test]
fn mysql_a_connect_failure_never_shows_the_password() {
    with_thread_check(|| {
        let listener = listen();
        let project = mysql_project(&listener);
        project.trust();
        PrivateStore::new(project.root.path(), project.app_support.path())
            .unwrap()
            .save(SOURCE_ID, &project.source(), &project.credentials())
            .unwrap();
        let marker = project.marker();
        let server_marker = "server-controlled-fixture-message";
        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        with_server(
            || {
                let mut stream = accept(&listener, WAIT).expect("MySQL startup");
                // An ERR packet before the greeting. No authentication takes place.
                let mut packet = vec![(3 + server_marker.len()) as u8, 0, 0, 0, 0xff, 0x15, 0x04];
                packet.extend_from_slice(server_marker.as_bytes());
                stream.write_all(&packet).unwrap();
            },
            || {
                let error = service.open(project.root.path(), SOURCE_ID).unwrap_err();
                assert!(!error.to_string().contains(&marker));
                assert!(!format!("{error:?}").contains(&marker));
                assert!(!error.to_string().contains(server_marker));
                assert!(!format!("{error:?}").contains(server_marker));
                assert!(
                    error.to_string().contains("1045"),
                    "MySQL connect error must retain the server code"
                );
                assert!(matches!(error, Error::MysqlConnect(Some(1045))));
            },
        );
    });
}

fn mysql_project(listener: &TcpListener) -> Project {
    Project::network(
        EngineKind::Mysql,
        "127.0.0.1",
        listener.local_addr().unwrap().port(),
        Tls::Disable,
        "loopback".into(),
        None,
    )
}

#[test]
fn postgres_a_refused_admission_opens_no_socket() {
    with_thread_check(|| {
        let listener = listen();
        let project = Project::postgres(listener.local_addr().unwrap().port(), Tls::Disable);
        let safe_mode = SafeMode::default();
        let service = Service::new(project.app_support.path(), safe_mode.clone()).unwrap();
        let untrusted = service.open(project.root.path(), "sample");
        no_pending_connection(&listener);
        assert!(matches!(untrusted, Err(Error::Untrusted)));

        project.trust();
        safe_mode.set_enabled(true);
        let refused = service.open(project.root.path(), "sample");
        no_pending_connection(&listener);
        assert!(matches!(refused, Err(Error::SafeMode)));

        safe_mode.set_enabled(false);
        with_server(
            || {
                let mut stream = accept(&listener, WAIT).expect("admitted startup");
                startup(&mut stream);
                expect_eof(&mut stream);
                no_pending_connection(&listener);
            },
            || {
                let session = service.open(project.root.path(), "sample").unwrap();
                assert!(session.is_open());
                session.close().unwrap();
            },
        );
    });
}

#[test]
fn postgres_a_connect_failure_never_shows_the_password() {
    with_thread_check(|| {
        let listener = listen();
        let project = Project::postgres(listener.local_addr().unwrap().port(), Tls::Disable);
        project.trust();
        PrivateStore::new(project.root.path(), project.app_support.path())
            .unwrap()
            .save("sample", &project.source(), &project.credentials())
            .unwrap();
        let marker = project.marker();
        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        with_server(
            || {
                let mut stream = accept(&listener, WAIT).expect("authentication startup");
                assert_eq!(request_code(&mut stream), STARTUP);
                send(&mut stream, b'R', &3_u32.to_be_bytes());
                let (tag, password) = frame(&mut stream);
                assert_eq!(tag, b'p');
                assert!(password.strip_suffix(&[0]) == Some(marker.as_bytes()));
                let mut error = b"SFATAL\0VFATAL\0C28P01\0MRejected credential: ".to_vec();
                error.extend_from_slice(marker.as_bytes());
                error.extend_from_slice(&[0, 0]);
                send(&mut stream, b'E', &error);
            },
            || {
                let error = service.open(project.root.path(), "sample").unwrap_err();
                assert!(!error.to_string().contains(&marker));
                assert!(!format!("{error:?}").contains(&marker));
                assert!(
                    error.to_string().contains("28P01"),
                    "PostgreSQL connect error must retain SQLSTATE"
                );
                assert!(matches!(error, Error::PostgresConnect(Some(code)) if code == *b"28P01"));
            },
        );
    });
}

#[test]
fn postgres_connect_keeps_only_valid_sqlstates() {
    with_thread_check(|| {
        let listener = listen();
        let project = Project::postgres(listener.local_addr().unwrap().port(), Tls::Disable);
        project.trust();
        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        let generic = "Could not connect to the PostgreSQL database";
        for (code, valid) in [
            ("3D000", true),
            ("28p01", false),
            ("28!01", false),
            ("1234", false),
            ("123456", false),
        ] {
            with_server(
                || {
                    let mut stream = accept(&listener, WAIT).expect("PostgreSQL startup");
                    assert_eq!(request_code(&mut stream), STARTUP);
                    let error = format!("SFATAL\0VFATAL\0C{code}\0Mserver message\0\0");
                    send(&mut stream, b'E', error.as_bytes());
                },
                || {
                    let error = service.open(project.root.path(), SOURCE_ID).unwrap_err();
                    if valid {
                        assert_eq!(error.to_string(), format!("{generic} (SQLSTATE {code})"));
                    } else {
                        assert_eq!(
                            error.to_string(),
                            generic,
                            "invalid SQLSTATE must be discarded"
                        );
                        assert!(matches!(error, Error::PostgresConnect(None)));
                    }
                    assert!(!format!("{error:?}").contains("server message"));
                },
            );
        }
    });
}

#[test]
fn postgres_tls_require_does_not_fall_back_to_plaintext() {
    with_thread_check(|| {
        let listener = listen();
        let project = Project::postgres(listener.local_addr().unwrap().port(), Tls::Require);
        project.trust();
        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        with_server(
            || {
                let mut stream = accept(&listener, WAIT).expect("TLS negotiation startup");
                assert_eq!(request_code(&mut stream), SSL_REQUEST);
                stream.write_all(b"N").unwrap();
                expect_eof(&mut stream);
                no_pending_connection(&listener);
            },
            || {
                assert!(matches!(
                    service.open(project.root.path(), "sample"),
                    Err(Error::PostgresConnect(None))
                ));
            },
        );
    });
}

#[test]
fn postgres_safe_mode_close_opens_no_cancel_socket() {
    for safe in [false, true] {
        with_thread_check(|| {
            let listener = listen();
            let project = Project::postgres(listener.local_addr().unwrap().port(), Tls::Disable);
            project.trust();
            let safe_mode = SafeMode::default();
            let service = Service::new(project.app_support.path(), safe_mode.clone()).unwrap();
            with_server(
                || {
                    let mut stream = accept(&listener, WAIT).expect("console startup");
                    startup(&mut stream);
                    begin_result(&mut stream);
                    let wait = if safe {
                        Duration::from_millis(250)
                    } else {
                        WAIT
                    };
                    let cancel = accept(&listener, wait);
                    assert_eq!(
                        cancel.is_some(),
                        !safe,
                        "unexpected number of cancel sockets"
                    );
                    if let Some(mut cancel) = cancel {
                        assert_eq!(request_code(&mut cancel), CANCEL_REQUEST);
                        drop(cancel);
                        send(
                            &mut stream,
                            b'E',
                            b"SERROR\0VERROR\0C57014\0Mquery cancelled\0\0",
                        );
                        send(&mut stream, b'Z', b"I");
                        assert_eq!(frame(&mut stream).0, b'S');
                        send(&mut stream, b'Z', b"I");
                    }
                    expect_eof(&mut stream);
                    no_pending_connection(&listener);
                },
                || {
                    let session = service.open(project.root.path(), "sample").unwrap();
                    let mut run = session.console().start("SELECT 1;");
                    let result = expect_rows(run.next_statement().unwrap().unwrap().status);
                    if safe {
                        safe_mode.set_enabled(true);
                        assert!(matches!(
                            result.next_page(1),
                            Err(PageError::Session(Error::SafeMode))
                        ));
                        assert_no_live_threads();
                    } else {
                        run.canceller().cancel();
                        assert!(matches!(
                            result.next_page(1),
                            Err(PageError::Cancelled { .. })
                        ));
                        assert!(session.is_open());
                    }
                    drop(service);
                    assert!(!session.is_open());
                    assert_no_live_threads();
                },
            );
        });
    }
}

fn listen() -> TcpListener {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

fn no_pending_connection(listener: &TcpListener) {
    assert!(matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
}

fn accept(listener: &TcpListener, wait: Duration) -> Option<TcpStream> {
    let deadline = Instant::now() + wait;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(WAIT)).unwrap();
                stream.set_write_timeout(Some(WAIT)).unwrap();
                return Some(stream);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("loopback accept failed: {error}"),
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn with_server(server: impl FnOnce() + Send, client: impl FnOnce()) {
    thread::scope(|scope| {
        let thread = scope.spawn(server);
        let client_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(client));
        let server_result = thread.join();
        assert!(server_result.is_ok(), "loopback worker failed");
        if let Err(failure) = client_result {
            std::panic::resume_unwind(failure);
        }
    });
}

fn expect_eof(stream: &mut TcpStream) {
    // A successful client may send Terminate before closing.
    let mut tag = [0];
    match stream.read(&mut tag) {
        Ok(0) => {}
        Ok(1) if tag[0] == b'X' => {
            assert!(body(stream).is_empty());
            assert_eq!(stream.read(&mut tag).unwrap(), 0);
        }
        _ => panic!("expected the client socket to close without further requests"),
    }
}

fn request_code(stream: &mut TcpStream) -> u32 {
    let packet = body(stream);
    u32::from_be_bytes(packet[..4].try_into().unwrap())
}

fn frame(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut tag = [0];
    stream.read_exact(&mut tag).unwrap();
    (tag[0], body(stream))
}

fn body(stream: &mut TcpStream) -> Vec<u8> {
    let mut length = [0; 4];
    stream.read_exact(&mut length).unwrap();
    let length = u32::from_be_bytes(length) as usize;
    assert!((4..=16384).contains(&length));
    let mut body = vec![0; length - 4];
    stream.read_exact(&mut body).unwrap();
    body
}

fn send(stream: &mut TcpStream, tag: u8, body: &[u8]) {
    let mut frame = vec![tag];
    frame.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
    frame.extend_from_slice(body);
    stream.write_all(&frame).unwrap();
}

fn startup(stream: &mut TcpStream) {
    assert_eq!(request_code(stream), STARTUP);
    send(stream, b'R', &[0; 4]);
    send(stream, b'K', &[0, 0, 0, 1, 0, 0, 0, 2]);
    send(stream, b'Z', b"I");
}

fn begin_result(stream: &mut TcpStream) {
    // Describe one integer expression through the extended protocol.
    assert_eq!(frame(stream).0, b'P');
    assert_eq!(frame(stream).0, b'D');
    assert_eq!(frame(stream).0, b'S');
    let description = [
        0, 1, b'n', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 23, 0, 4, 255, 255, 255, 255, 0, 0,
    ];
    send(stream, b'1', &[]);
    send(stream, b't', &[0, 0]);
    send(stream, b'T', &description);
    send(stream, b'Z', b"I");

    assert_eq!(frame(stream).0, b'C');
    assert_eq!(frame(stream).0, b'S');
    send(stream, b'3', &[]);
    send(stream, b'Z', b"I");

    assert_eq!(frame(stream).0, b'Q');
    send(stream, b'T', &description);
    send(stream, b'D', &[0, 1, 0, 0, 0, 1, b'1']);
}

#[test]
fn postgres_late_cancel_is_absorbed_before_the_next_statement() {
    for user_cancel in [false, true] {
        with_thread_check(|| {
            let listener = listen();
            let project = Project::postgres(listener.local_addr().unwrap().port(), Tls::Disable);
            project.trust();
            let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
            with_server(
                || {
                    let mut stream = accept(&listener, WAIT).expect("console startup");
                    startup(&mut stream);
                    begin_result(&mut stream);
                    send(&mut stream, b'C', b"SELECT 1\0");
                    send(&mut stream, b'Z', b"I");
                    let mut cancel = accept(&listener, WAIT).expect("read-only result cancel");
                    assert_eq!(request_code(&mut cancel), CANCEL_REQUEST);
                    stream
                        .set_read_timeout(Some(Duration::from_millis(100)))
                        .unwrap();
                    assert!(
                        matches!(stream.peek(&mut [0]), Err(error) if matches!(
                            error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        )),
                        "a barrier must wait until the cancel socket closes"
                    );
                    stream.set_read_timeout(Some(WAIT)).unwrap();
                    drop(cancel);
                    let (tag, body) = frame(&mut stream);
                    if tag == b'S' {
                        // The old sync does not consume the late cancel. It hits the next parse.
                        send(&mut stream, b'Z', b"I");
                        assert_eq!(frame(&mut stream).0, b'P');
                        assert_eq!(frame(&mut stream).0, b'D');
                        assert_eq!(frame(&mut stream).0, b'S');
                        send_query_cancelled(&mut stream);
                    } else {
                        assert_eq!((tag, body.as_slice()), (b'Q', b"SELECT 1\0".as_slice()));
                        send_query_cancelled(&mut stream);
                        assert_eq!(frame(&mut stream), (b'Q', b"SELECT 1\0".to_vec()));
                        send(&mut stream, b'C', b"SELECT 1\0");
                        send(&mut stream, b'Z', b"I");
                        begin_result(&mut stream);
                        send(&mut stream, b'C', b"SELECT 1\0");
                        send(&mut stream, b'Z', b"I");
                    }
                    expect_eof(&mut stream);
                    no_pending_connection(&listener);
                },
                || {
                    let session = service.open(project.root.path(), SOURCE_ID).unwrap();
                    let mut run = session.console().start("SELECT 1;");
                    let result = expect_rows(run.next_statement().unwrap().unwrap().status);
                    if user_cancel {
                        run.canceller().cancel();
                        let page = result
                            .next_page(10)
                            .expect("the completed SELECT must keep its result");
                        assert_eq!(page.rows, [vec![tempest_db::Value::Int(1)]]);
                        assert!(page.exhausted);
                    } else {
                        result.close().unwrap();
                    }
                    let status = session
                        .console()
                        .start("SELECT 2;")
                        .next_statement()
                        .unwrap()
                        .unwrap()
                        .status;
                    assert!(
                        matches!(status, tempest_db::StatementStatus::Rows(_)),
                        "next statement was {status:?}"
                    );
                    let result = expect_rows(status);
                    assert!(result.next_page(10).unwrap().exhausted);
                    session.close().unwrap();
                },
            );
        });
    }
}

fn send_query_cancelled(stream: &mut TcpStream) {
    send(
        stream,
        b'E',
        b"SERROR\0VERROR\0C57014\0Mquery cancelled\0\0",
    );
    send(stream, b'Z', b"I");
}

#[test]
fn postgres_closing_returning_rows_drains_the_write() {
    for (write, close) in [
        ("INSERT INTO t VALUES (1) RETURNING 1", true),
        (
            "WITH added AS (INSERT INTO t VALUES (1) RETURNING 1) SELECT * FROM added",
            false,
        ),
    ] {
        with_thread_check(|| {
            let listener = listen();
            let project = Project::postgres(listener.local_addr().unwrap().port(), Tls::Disable);
            project.trust();
            let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
            with_server(
                || {
                    let mut stream = accept(&listener, WAIT).expect("console startup");
                    startup(&mut stream);
                    begin_result(&mut stream);
                    send(&mut stream, b'C', b"INSERT 0 1\0");
                    send(&mut stream, b'Z', b"I");
                    // Observe the following statement before checking the side socket.
                    begin_result(&mut stream);
                    send(&mut stream, b'C', b"SELECT 1\0");
                    send(&mut stream, b'Z', b"I");
                    expect_eof(&mut stream);
                    no_pending_connection(&listener);
                },
                || {
                    let session = service.open(project.root.path(), SOURCE_ID).unwrap();
                    let script = format!("{write}; SELECT 2;");
                    let mut run = session.console().start(&script);
                    let result = expect_rows(run.next_statement().unwrap().unwrap().status);
                    if close {
                        result.close().unwrap();
                    }
                    let result = expect_rows(run.next_statement().unwrap().unwrap().status);
                    assert!(result.next_page(10).unwrap().exhausted);
                    session.close().unwrap();
                },
            );
        });
    }
}
