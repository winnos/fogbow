use super::*;
use std::time::Duration;
use tempest_lsp::progress::Token;

#[path = "../../../tests/support/process_groups.rs"]
mod process_groups;
pub(crate) use process_groups::{
    assert_process_groups_stopped, process_group_alive, recorded_pids,
};

pub(crate) fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}
pub(crate) struct Fixture {
    pub temp: tempfile::TempDir,
    pub root: PathBuf,
    pub environment: Environment,
    pub log: PathBuf,
    /// The fake server's script, run by the interpreter; edit this, not the link.
    pub server: PathBuf,
}
// macOS checks every newly written executable before its first run, one file at
// a time across the system, about 0.4 s each. A fresh server executable per test
// queued parallel tests behind each other until their readiness waits ran out.
// Every fixture links this launcher, which runs the fixture's script through
// the interpreter. Warm it once before any fixture's protocol watchdog starts.
fn launcher() -> PathBuf {
    use std::{io::Write, os::unix::fs::PermissionsExt, sync::OnceLock, time::Instant};

    static DIRECTORY: OnceLock<tempfile::TempDir> = OnceLock::new();
    let directory = DIRECTORY.get_or_init(|| {
        let directory = tempfile::Builder::new()
            .prefix("tempest-fake-server-launcher-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let launcher = directory.path().join("server");
        let mut staged = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
        staged
            .write_all(
                b"#!/bin/sh\n\
                if [ \"$1\" = --warm-launcher ]; then\n\
                    printf 'ready\\n' >> warm-starts\n\
                    exit 0\n\
                fi\n\
                exec /usr/bin/python3 \"${PATH%%:*}/fake-server.py\" \"$@\"\n",
            )
            .unwrap();
        staged
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o500))
            .unwrap();
        staged.persist(&launcher).unwrap();

        let started = Instant::now();
        let mut child = std::process::Command::new(&launcher)
            .arg("--warm-launcher")
            .current_dir(directory.path())
            .spawn()
            .unwrap();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(
                    status.success(),
                    "fake server launcher warm-up failed: {status}"
                );
                break;
            }
            if started.elapsed() >= Duration::from_secs(60) {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("fake server launcher warm-up timed out");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        directory
    });
    directory.path().join("server")
}
impl Fixture {
    pub fn new(silent: bool) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::Builder::new()
            .prefix("Dự án thử ")
            .tempdir()
            .unwrap();
        let root = temp.path().join("project");
        let bin = root.join("node_modules/.bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = temp.path().join("messages.jsonl");
        std::fs::create_dir(log.with_extension("jsonl.pids")).unwrap();
        let script = include_str!("fake-server.py")
            .replace("LOG_PATH", &serde_json::to_string(&log).unwrap())
            .replace("SILENT_MODE", if silent { "True" } else { "False" });
        let server = bin.join("fake-server.py");
        std::fs::write(&server, script).unwrap();
        std::os::unix::fs::symlink(launcher(), bin.join("typescript-language-server")).unwrap();
        let node = bin.join("node");
        std::fs::write(&node, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(node, std::fs::Permissions::from_mode(0o755)).unwrap();
        let environment = Environment {
            path: bin.into_os_string(),
            log: Some(temp.path().join("trace.jsonl")),
            memory_mb: 768,
            request_timeout: Duration::from_secs(2),
            vue_typescript_plugin: false,
            python: None,
            ruff_bin: None,
        };
        Self {
            temp,
            root,
            environment,
            log,
            server,
        }
    }
    pub fn messages(&self) -> Vec<serde_json::Value> {
        crate::lsp_trace::complete_records(&std::fs::read(&self.log).unwrap_or_default()).collect()
    }
    pub(crate) fn report_typescript_version(&self) {
        std::fs::write(
            self.log.with_extension("jsonl.version"),
            r#"{"version":"5.9.3","source":"user-setting"}"#,
        )
        .unwrap();
    }
    pub(crate) fn pids(&self) -> Vec<libc::pid_t> {
        recorded_pids(&self.log.with_extension("jsonl.pids"))
    }
}
async fn next(rx: &mut mpsc::UnboundedReceiver<Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(8), rx.recv())
        .await
        .unwrap()
        .unwrap()
}
fn state_event(state: State) -> Event {
    Event::State {
        server: ServerId(1),
        state,
        connection: None,
    }
}
#[test]
fn the_version_event_reaches_the_status_and_a_restart_clears_it() {
    let fixture = Fixture::new(false);
    fixture.report_typescript_version();
    let (reported, status) = runtime().block_on(async {
        let (session, mut rx) =
            Session::start(fixture.root.clone(), true, fixture.environment.clone());
        let mut status = Status::default();
        let reported = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(event) = rx.recv().await {
                status.update(&event);
                if let Event::TypeScriptVersion { server, .. } = event {
                    let reported = status.typescript.clone();
                    status.update(&Event::State {
                        server,
                        state: State::Starting,
                        connection: None,
                    });
                    return reported;
                }
            }
            None
        })
        .await;
        session.shutdown().await;
        (reported, status)
    });
    let pids = fixture.pids();
    assert_eq!(pids.len(), 1);
    assert!(pids.iter().all(|&pid| !process_group_alive(pid)));
    assert_eq!(
        reported.unwrap(),
        Some(("5.9.3".into(), "user-setting".into()))
    );
    assert!(status.typescript.is_none());
}

#[test]
fn fake_servers_share_one_privately_staged_and_warmed_launcher() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let first = Fixture::new(false);
    let link = |fixture: &Fixture| fixture.server.with_file_name("typescript-language-server");
    let first_file = std::fs::File::open(link(&first)).unwrap();
    let second = Fixture::new(true);
    let first_meta = first_file.metadata().unwrap();
    let second_meta = std::fs::metadata(link(&second)).unwrap();
    assert_ne!(first.server, second.server);
    assert_eq!(
        (first_meta.dev(), first_meta.ino()),
        (second_meta.dev(), second_meta.ino())
    );
    assert_eq!(first_meta.permissions().mode() & 0o777, 0o500);
    let path = link(&first).read_link().unwrap();
    let setup = path.parent().unwrap();
    assert_eq!(
        setup.metadata().unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::read_to_string(setup.join("warm-starts"))
            .as_deref()
            .ok(),
        Some("ready\n"),
        "the shared launcher must execute exactly once before either fixture enters the protocol"
    );
}
#[test]
fn status_text_for_each_server_state() {
    let mut status = Status::default();
    assert_eq!(
        status.presentation(None),
        (
            Mark::None,
            "TypeScript not started · waiting for trust".into()
        )
    );
    assert_eq!(
        status.presentation(Some(false)),
        (Mark::None, "TypeScript not started".into())
    );
    for (state, mark, text) in [
        (State::Starting, Mark::Busy, "TypeScript starting…"),
        (
            State::Ready {
                encoding: Encoding::Utf16,
                generation: 1,
            },
            Mark::Ready,
            "TypeScript ready",
        ),
        (
            State::NotFound("node missing".into()),
            Mark::Off,
            "TypeScript server not found — npm i -g typescript-language-server typescript",
        ),
        (
            State::Stopped("crashed".into()),
            Mark::Off,
            "TypeScript stopped",
        ),
    ] {
        status.update(&state_event(state));
        assert_eq!(status.presentation(Some(true)), (mark, text.into()));
    }
}
#[test]
fn status_text_while_a_progress_token_is_open() {
    let mut status = Status::default();
    status.update(&state_event(State::Ready {
        encoding: Encoding::Utf16,
        generation: 1,
    }));
    let mut progress = Progress {
        server: ServerId(1),
        token: Token::String("index".into()),
        title: "Loading project".into(),
        message: Some("files".into()),
        percentage: None,
        done: false,
    };
    status.update(&Event::Progress(progress.clone()));
    assert_eq!(
        status.presentation(Some(false)),
        (Mark::Busy, "TypeScript: Loading project".into())
    );
    progress.percentage = Some(47);
    status.update(&Event::Progress(progress.clone()));
    assert_eq!(
        status.presentation(Some(false)),
        (Mark::Busy, "TypeScript: Loading project · 47%".into())
    );
    let mut other = progress.clone();
    other.server = ServerId(2);
    other.title = "wrong server".into();
    status.update(&Event::Progress(other));
    assert_eq!(
        status.presentation(Some(false)).1,
        "TypeScript: Loading project · 47%"
    );
    progress.done = true;
    status.update(&Event::Progress(progress.clone()));
    assert_eq!(
        status.presentation(Some(false)),
        (Mark::Ready, "TypeScript ready".into())
    );
    progress.done = false;
    status.update(&Event::Progress(progress));
    status.update(&state_event(State::Starting));
    assert_eq!(
        status.presentation(Some(false)),
        (Mark::Busy, "TypeScript starting…".into())
    );
}
#[test]
fn session_sync_reopens_current_snapshots_and_maps_protocol_versions() {
    runtime().block_on(async {
        let fixture = Fixture::new(false);
        let path = fixture.root.join("a.ts");
        std::fs::write(&path, "const n = '😀';\n").unwrap();
        let key = DocumentKey::new(&path).unwrap();
        let mut buffer = Buffer::new("const n = '😀';\n");
        let (session, mut rx) =
            Session::start(fixture.root.clone(), true, fixture.environment.clone());
        session.send(Command::Open {
            key: key.clone(),
            language: "typescript".into(),
            buffer: buffer.snapshot(),
            version: 19,
        });
        let tx = tempest_text::Transaction::new(
            vec![tempest_text::Change::new(0..0, "// before ready\n")],
            tempest_text::SelectionSet::caret(0),
            tempest_text::SelectionSet::caret(0),
        );
        let record = tx
            .apply(&mut buffer, &mut tempest_text::SelectionSet::caret(0))
            .unwrap();
        session.send(Command::Change {
            key: key.clone(),
            records: vec![record],
            version: 20,
        });
        let mut server_id = None;
        let mut first_protocol = None;
        let mut progress = false;
        let mut diagnostic = false;
        let mut first_ready = false;
        while !(first_ready && progress && diagnostic) {
            match next(&mut rx).await {
                Event::State {
                    server,
                    state: State::Ready { generation: 1, .. },
                    connection,
                } => {
                    server_id = Some(server);
                    assert!(connection.is_some());
                    first_ready = true;
                }
                Event::Synced {
                    key: received,
                    local: 20,
                    protocol,
                    ..
                } => {
                    assert_eq!(received, key);
                    first_protocol = Some(protocol);
                }
                Event::Progress(p) => {
                    assert_eq!(p.title, "Loading project");
                    progress = true;
                }
                Event::Diagnostics {
                    batch,
                    key: received,
                    local,
                    buffer: snapshot,
                    encoding,
                } => {
                    assert_eq!(received, key);
                    assert_eq!(local, 20);
                    assert_eq!(snapshot.to_string(), buffer.to_string());
                    assert_eq!(encoding, Encoding::Utf16);
                    assert_eq!(batch.diagnostics[0].message, "real framed diagnostic");
                    diagnostic = true;
                }
                Event::Error(e) => panic!("{e}"),
                _ => (),
            }
        }
        session.send(Command::Save(key.clone()));
        let mut second_protocol = None;
        loop {
            match next(&mut rx).await {
                Event::Synced {
                    local: 20,
                    protocol,
                    ..
                } => second_protocol = Some(protocol),
                Event::State {
                    server,
                    state: State::Ready { generation: 2, .. },
                    ..
                } => {
                    assert_eq!(Some(server), server_id);
                    break;
                }
                _ => (),
            }
        }
        // Finish the new peer's progress setup before asserting adjacent shutdown frames.
        while !matches!(next(&mut rx).await, Event::Progress(progress) if !progress.done) {}
        assert!(second_protocol.unwrap() > first_protocol.unwrap());
        session.send(Command::Save(key.clone()));
        session.send(Command::Close(key));
        session.shutdown().await;
        let messages = fixture.messages();
        let opens: Vec<_> = messages
            .iter()
            .filter(|v| v["method"] == "textDocument/didOpen")
            .collect();
        assert_eq!(opens.len(), 2);
        assert_eq!(
            opens[1]["params"]["textDocument"]["text"],
            buffer.to_string()
        );
        assert_eq!(
            opens[1]["params"]["textDocument"]["languageId"],
            "typescript"
        );
        assert_eq!(
            messages
                .iter()
                .filter(|v| v["method"] == "textDocument/didSave")
                .count(),
            2
        );
        assert_eq!(
            messages
                .iter()
                .filter(|v| v["method"] == "textDocument/didClose")
                .count(),
            1
        );
        let shutdown = messages
            .iter()
            .position(|v| v["method"] == "shutdown")
            .unwrap();
        assert_eq!(messages[shutdown + 1]["method"], "exit");
        let init = messages
            .iter()
            .find(|v| v["method"] == "initialize")
            .unwrap();
        assert_eq!(
            init["params"]["initializationOptions"]["maxTsServerMemory"],
            768
        );
        let trace = std::fs::read_to_string(fixture.temp.path().join("trace.jsonl")).unwrap();
        assert!(trace.contains("stderr") && trace.contains("fake stderr"));
        assert!(
            trace.contains("Sent")
                && trace.contains("Received")
                && trace.contains("publishDiagnostics")
        );
    });
}
#[test]
fn trace_appends_and_unset_creates_nothing() {
    let fixture = Fixture::new(false);
    let path = fixture.temp.path().join("append.jsonl");
    std::fs::write(&path, "existing\n").unwrap();
    let sink = trace(Some(path.clone())).unwrap().unwrap();
    sink(TraceRecord::Stderr("child text".into()));
    drop(sink);
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "existing\n{\"stderr\":\"child text\"}\n"
    );
    assert!(trace(None).unwrap().is_none());
}

#[test]
fn shutdown_is_bounded_when_a_ready_peer_stops_reading() {
    use std::time::Instant;
    runtime().block_on(async {
        let fixture = Fixture::new(false);
        let command = fixture.server.clone();
        let source = std::fs::read_to_string(&command).unwrap().replace(
            "send(dict(id=message['id'], result=dict(capabilities={})))",
            "send(dict(id=message['id'], result=dict(capabilities={})))\n        import time\n        time.sleep(30)"
        );
        std::fs::write(command, source).unwrap();
        let path = fixture.root.join("a.ts");
        std::fs::write(&path,"").unwrap();
        let key = DocumentKey::new(path).unwrap();
        let (session, mut rx) = Session::start(fixture.root.clone(),true,fixture.environment.clone());
        let pid = loop {
            if let Event::State {state:State::Ready {..},connection,..} = next(&mut rx).await {
                break connection.unwrap().process_id;
            }
        };
        session.send(Command::Open {key, language:"typescript".into(), buffer:Buffer::new(&" ".repeat(2_000_000)), version:1});
        // The child's initialize result is real, but its stdin is now left unread.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let start = Instant::now();
        session.shutdown().await;
        assert!(start.elapsed() < Duration::from_secs(10));
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let alive = unsafe { libc::kill(pid as i32,0) } == 0;
            if !alive { break; }
            assert!(Instant::now() < deadline,"shutdown left the non-reading child alive");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
}

#[test]
fn stale_protocol_diagnostics_are_dropped_before_local_version_mapping() {
    runtime().block_on(async {
        let fixture=Fixture::new(false);
        let command=fixture.server.clone();
        let source=std::fs::read_to_string(&command).unwrap().replace(
            "send(dict(method='textDocument/publishDiagnostics', params=dict(uri=doc['uri'], version=doc['version'], diagnostics=[diagnostic])))",
            "old=dict(diagnostic, message='stale')\n        send(dict(method='textDocument/publishDiagnostics', params=dict(uri=doc['uri'], version=doc['version']-1, diagnostics=[old])))\n        send(dict(method='textDocument/publishDiagnostics', params=dict(uri=doc['uri'], version=doc['version'], diagnostics=[diagnostic])))"
        );
        std::fs::write(command,source).unwrap();
        let path=fixture.root.join("a.ts");
        std::fs::write(&path,"abc").unwrap();
        let key=DocumentKey::new(path).unwrap();
        let (session,mut rx)=Session::start(fixture.root.clone(),true,fixture.environment.clone());
        session.send(Command::Open{key,language:"typescript".into(),buffer:Buffer::new("abc"),version:42});
        let (message,local)=loop {
            if let Event::Diagnostics{batch,local,..}=next(&mut rx).await {break (batch.diagnostics[0].message.clone(),local);}
        };
        session.shutdown().await;
        assert_eq!(message,"real framed diagnostic");
        assert_eq!(local,42);
    });
}

fn request_fixture(capable: bool, response: Option<serde_json::Value>) -> Fixture {
    let mut fixture = Fixture::new(false);
    fixture.environment.log = None;
    let command = fixture.server.clone();
    let capabilities = if capable {
        serde_json::json!({"hoverProvider":true,"typeDefinitionProvider":true,"implementationProvider":true,"documentHighlightProvider":true,"documentSymbolProvider":true,"workspaceSymbolProvider":true,"signatureHelpProvider":{"triggerCharacters":["(",","]},"referencesProvider":true})
    } else {
        serde_json::json!({})
    };
    let response_path = fixture.temp.path().join("answer.json");
    std::fs::write(&response_path, serde_json::to_vec(&response).unwrap()).unwrap();
    let source = std::fs::read_to_string(&command).unwrap()
        .replace("result=dict(capabilities={})", &format!("result=dict(capabilities=json.loads({:?}))", capabilities.to_string()))
        .replace("    if method == 'shutdown':", &format!("    if method in ('textDocument/hover','textDocument/documentHighlight','textDocument/documentSymbol','workspace/symbol','textDocument/typeDefinition','textDocument/definition','textDocument/references'):\n        with open({}) as answer: result = json.load(answer)\n        if result is not None: send(dict(id=message['id'], result=result))\n    if method == 'shutdown':", serde_json::to_string(&response_path).unwrap()));
    std::fs::write(command, source).unwrap();
    fixture
}
async fn open_request_session(fixture: &Fixture, text: &str) -> (Session, DocumentKey, u64) {
    let path = fixture.root.join("request.ts");
    std::fs::write(&path, text).unwrap();
    let key = DocumentKey::new(path).unwrap();
    let (session, mut events) =
        Session::start(fixture.root.clone(), true, fixture.environment.clone());
    session.send(Command::Open {
        key: key.clone(),
        language: "typescript".into(),
        buffer: Buffer::new(text),
        version: 7,
    });
    let generation = loop {
        if let Event::State {
            connection: Some(connection),
            ..
        } = next(&mut events).await
        {
            break connection.generation;
        }
    };
    (session, key, generation)
}
async fn query(
    session: &Session,
    key: Option<DocumentKey>,
    version: u64,
    generation: u64,
    query: Query,
) -> Result<Answer, tempest_lsp::rpc::Error> {
    let (reply, incoming) = oneshot::channel();
    session.send(Command::Request {
        key,
        version,
        generation,
        query,
        reply,
    });
    tokio::time::timeout(Duration::from_secs(5), incoming)
        .await
        .unwrap()
        .unwrap()
}

impl Fixture {
    pub(crate) fn exit_on(&self, method: &str, count: u64) {
        assert!(count > 0);
        std::fs::write(
            self.log.with_extension("jsonl.exit-on"),
            serde_json::json!({"method": method, "count": count}).to_string(),
        )
        .unwrap();
    }
}

async fn next_lifecycle(
    events: &mut mpsc::UnboundedReceiver<Event>,
) -> (State, Option<Connection>) {
    loop {
        match next(events).await {
            Event::State {
                state, connection, ..
            } => return (state, connection),
            Event::Error(error) => panic!("session error: {error}"),
            _ => (),
        }
    }
}

async fn exit_test_generation(
    events: &mut mpsc::UnboundedReceiver<Event>,
    expected: u64,
) -> Connection {
    assert!(matches!(
        next_lifecycle(events).await,
        (State::Starting, None)
    ));
    let (state, connection) = next_lifecycle(events).await;
    assert!(
        matches!(state, State::Ready { generation, .. } if generation == expected),
        "expected generation {expected} to become ready: {state:?}"
    );
    connection.unwrap()
}

async fn exit_test_request(
    session: &Session,
    generation: u64,
) -> Result<Answer, tempest_lsp::rpc::Error> {
    query(
        session,
        None,
        0,
        generation,
        Query::WorkspaceSymbols {
            text: "symbol".into(),
        },
    )
    .await
}

#[test]
fn a_server_exiting_mid_request_errors_the_pending_request_and_recovers() {
    runtime().block_on(async {
        let mut fixture = request_fixture(true, Some(serde_json::json!([])));
        fixture.environment.request_timeout = Duration::from_secs(120);
        let (session, mut events) =
            Session::start(fixture.root.clone(), true, fixture.environment.clone());
        let first = exit_test_generation(&mut events, 1).await;
        fixture.exit_on("workspace/symbol", 2);
        assert!(matches!(
            exit_test_request(&session, first.generation).await,
            Ok(Answer::WorkspaceSymbols { .. })
        ));
        let retired = exit_test_request(&session, first.generation).await;
        assert!(
            matches!(retired, Err(tempest_lsp::rpc::Error::Closed)),
            "the in-flight request must fail on transport closure"
        );
        let restarted = exit_test_generation(&mut events, 2).await;
        assert_ne!(restarted.process_id, first.process_id);
        let fresh = exit_test_request(&session, restarted.generation).await;
        assert!(
            matches!(fresh, Ok(Answer::WorkspaceSymbols { .. })),
            "the fresh request must succeed in generation 2"
        );
        session.shutdown().await;
    });
}

#[test]
fn two_server_exits_end_in_a_terminal_stop() {
    runtime().block_on(async {
        let mut fixture = request_fixture(true, Some(serde_json::json!([])));
        fixture.environment.request_timeout = Duration::from_secs(120);
        let (session, mut events) =
            Session::start(fixture.root.clone(), true, fixture.environment.clone());

        for generation in 1..=2 {
            let connection = exit_test_generation(&mut events, generation).await;
            fixture.exit_on("workspace/symbol", 1);
            assert!(matches!(
                exit_test_request(&session, connection.generation).await,
                Err(tempest_lsp::rpc::Error::Closed)
            ));
        }

        let (state, connection) = next_lifecycle(&mut events).await;
        assert!(matches!(state, State::Stopped(reason) if reason != "shutdown"));
        assert!(connection.is_none());
        session.shutdown().await;
    });
}

fn protocol_range(start: usize, end: usize) -> serde_json::Value {
    serde_json::json!({"start":{"line":0,"character":start},"end":{"line":0,"character":end}})
}

#[test]
fn references_are_sent_at_the_caret_and_keep_their_ranges_and_files() {
    runtime().block_on(async {
        let fixture = request_fixture(true, None);
        let target = fixture.root.join("target.ts");
        std::fs::write(&target, "let value = 1;").unwrap();
        let uri = tempest_lsp::sync::path_to_uri(&target).unwrap();
        let range = protocol_range(4, 9);
        std::fs::write(
            fixture.temp.path().join("answer.json"),
            serde_json::json!([{"uri":uri,"range":range}]).to_string(),
        )
        .unwrap();
        let (session, key, generation) = open_request_session(&fixture, "ếvalue").await;
        let Answer::References {
            targets, capped, ..
        } = query(
            &session,
            Some(key),
            7,
            generation,
            Query::References { byte: 3 },
        )
        .await
        .unwrap()
        else {
            panic!("expected references");
        };
        assert!(!capped);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].key, DocumentKey::new(target).unwrap());
        assert_eq!(serde_json::to_value(targets[0].range).unwrap(), range);
        session.shutdown().await;
        let messages = fixture.messages();
        let request = messages
            .iter()
            .find(|m| m["method"] == "textDocument/references")
            .unwrap();
        assert_eq!(
            request["params"]["position"],
            serde_json::json!({"line":0,"character":1})
        );
        assert_eq!(request["params"]["context"]["includeDeclaration"], false);
    });
}

#[test]
fn references_for_an_old_version_or_an_unsupported_server_send_no_request() {
    runtime().block_on(async {
        for capable in [true, false] {
            let fixture = request_fixture(capable, Some(serde_json::json!([])));
            let (session, key, generation) = open_request_session(&fixture, "value").await;
            let version = if capable { 6 } else { 7 };
            let answer = query(
                &session,
                Some(key),
                version,
                generation,
                Query::References { byte: 0 },
            )
            .await;
            if capable {
                assert!(matches!(answer, Ok(Answer::Stale)));
            } else {
                assert!(matches!(answer, Err(tempest_lsp::rpc::Error::Unsupported)));
            }
            session.shutdown().await;
            assert!(
                !fixture
                    .messages()
                    .iter()
                    .any(|m| m["method"] == "textDocument/references")
            );
        }
    });
}

#[test]
fn highlight_requests_batch_ranges_at_the_production_conversion_site() {
    runtime().block_on(async {
        let response = (0..1_000)
            .map(|i| serde_json::json!({"range":protocol_range(i,i+1)}))
            .collect::<Vec<_>>();
        let answer = counted_request(Query::Highlights { byte: 0 }, response).await;
        assert!(matches!(answer, Answer::Highlights(ranges) if ranges.len() == 1_000));
        assert_eq!(
            RANGE_POINT_QUERIES.with(|n| n.get()),
            0,
            "highlight request used per-range rope queries"
        );
        assert_eq!(RANGE_SCALARS_SCANNED.with(|n| n.get()), 1_000);
    });
}
#[test]
fn symbol_requests_batch_ranges_at_the_production_conversion_site() {
    runtime().block_on(async {
        let response = (0..1_000).map(|i| serde_json::json!({"name":i.to_string(),"kind":12,"range":protocol_range(i,i+1),"selectionRange":protocol_range(i,i+1)})).collect::<Vec<_>>();
        let answer = counted_request(Query::DocumentSymbols, response).await;
        assert!(matches!(answer, Answer::DocumentSymbols {nodes,..} if nodes.len() == 1_000));
        assert_eq!(RANGE_POINT_QUERIES.with(|n| n.get()), 0, "symbol request used per-range rope queries");
        assert_eq!(RANGE_SCALARS_SCANNED.with(|n| n.get()), 1_000);
    });
}
// Run the actual request branch on this runtime thread so the conversion counters
// measure that call site, while the scripted peer still travels through the router.
async fn counted_request(query: Query, response: Vec<serde_json::Value>) -> Answer {
    let fixture = request_fixture(true, Some(serde_json::json!(response)));
    let path = fixture.root.join("request.ts");
    std::fs::write(&path, "ế".repeat(1_001)).unwrap();
    let key = DocumentKey::new(path).unwrap();
    let (session, mut events) =
        Session::start(fixture.root.clone(), true, fixture.environment.clone());
    let connection = loop {
        if let Event::State {
            connection: Some(connection),
            ..
        } = next(&mut events).await
        {
            break connection;
        }
    };
    RANGE_POINT_QUERIES.with(|n| n.set(0));
    RANGE_SCALARS_SCANNED.with(|n| n.set(0));
    let answer = request(
        connection,
        Some(key),
        Some(Buffer::new(&"ế".repeat(1_001))),
        query,
    )
    .await
    .unwrap();
    session.shutdown().await;
    answer
}
#[test]
fn range_batches_avoid_repeated_rope_position_queries() {
    let buffer = Buffer::new(&"ế😀".repeat(10_000));
    let ranges = (0..1_000)
        .map(|i| tempest_lsp::sync::Range {
            start: tempest_lsp::sync::Position {
                line: 0,
                character: i,
            },
            end: tempest_lsp::sync::Position {
                line: 0,
                character: i + 1,
            },
        })
        .collect::<Vec<_>>();
    let expected = ranges
        .iter()
        .map(|range| byte_range(&buffer, Encoding::Utf16, *range))
        .collect::<Vec<_>>();
    RANGE_POINT_QUERIES.with(|count| count.set(0));
    let actual = byte_ranges(&buffer, Encoding::Utf16, &ranges);
    assert_eq!(actual, expected);
    assert_eq!(
        RANGE_POINT_QUERIES.with(|count| count.get()),
        0,
        "batch conversion must scan each requested line rather than query the rope for each endpoint"
    );
}

#[test]
fn batched_positions_preserve_encoding_clamps_order_and_reversed_ranges() {
    let buffer = Buffer::new(&format!("ế😀e\u{0302}\n{}\nend", "ế😀".repeat(3_000)));
    for encoding in [Encoding::Utf8, Encoding::Utf16] {
        let mut positions = Vec::new();
        for row in [0, 1, 2, 3, usize::MAX] {
            for column in [
                0,
                1,
                2,
                3,
                4,
                5,
                6,
                7,
                31,
                1023,
                1024,
                8191,
                8192,
                9000,
                usize::MAX,
            ] {
                positions.push(tempest_lsp::sync::Position {
                    line: row,
                    character: column,
                });
            }
        }
        let ranges = positions
            .iter()
            .copied()
            .zip(positions.iter().copied().rev())
            .map(|(start, end)| tempest_lsp::sync::Range { start, end })
            .collect::<Vec<_>>();
        let expected = ranges
            .iter()
            .map(|range| byte_range(&buffer, encoding, *range))
            .collect::<Vec<_>>();
        assert_eq!(byte_ranges(&buffer, encoding, &ranges), expected);
        assert!(byte_ranges(&buffer, encoding, &[]).is_empty());
    }
}

#[test]
fn dense_symbol_ranges_use_a_single_line_scan() {
    let buffer = Buffer::new(&"ế".repeat(50_001));
    let ranges = (0..50_000)
        .flat_map(|i| {
            let range = tempest_lsp::sync::Range {
                start: tempest_lsp::sync::Position {
                    line: 0,
                    character: i,
                },
                end: tempest_lsp::sync::Position {
                    line: 0,
                    character: i + 1,
                },
            };
            [range, range]
        })
        .collect::<Vec<_>>();
    RANGE_POINT_QUERIES.with(|count| count.set(0));
    RANGE_SCALARS_SCANNED.with(|count| count.set(0));
    let converted = byte_ranges(&buffer, Encoding::Utf16, &ranges);
    assert_eq!(converted.len(), 100_000);
    for (index, range) in converted.iter().enumerate() {
        let i = index / 2;
        assert_eq!(range, &(i * 3..(i + 1) * 3));
    }
    assert_eq!(
        converted.iter().map(|range| range.end).sum::<usize>(),
        7_500_150_000
    );
    assert_eq!(RANGE_POINT_QUERIES.with(|count| count.get()), 0);
    assert_eq!(RANGE_SCALARS_SCANNED.with(|count| count.get()), 50_000);
}
#[test]
fn request_for_an_old_document_version_answers_stale() {
    runtime().block_on(async {
        let fixture = request_fixture(true, Some(serde_json::json!({"contents":"current"})));
        let (session, key, generation) = open_request_session(&fixture, "ếx").await;
        assert!(matches!(
            query(
                &session,
                Some(key.clone()),
                6,
                generation,
                Query::Hover { byte: 3 }
            )
            .await
            .unwrap(),
            Answer::Stale
        ));
        assert!(matches!(
            query(&session, Some(key), 7, generation, Query::Hover { byte: 3 })
                .await
                .unwrap(),
            Answer::Hover(Some(_))
        ));
        session.shutdown().await;
        assert_eq!(
            fixture
                .messages()
                .iter()
                .filter(|m| m["method"] == "textDocument/hover")
                .count(),
            1
        );
    });
}
#[test]
fn request_for_an_old_generation_answers_stale() {
    runtime().block_on(async {
        let fixture = request_fixture(true, Some(serde_json::json!({"contents":"current"})));
        let (session, key, generation) = open_request_session(&fixture, "x").await;
        assert!(matches!(
            query(
                &session,
                Some(key),
                7,
                generation + 1,
                Query::Hover { byte: 0 }
            )
            .await
            .unwrap(),
            Answer::Stale
        ));
        session.shutdown().await;
        assert!(
            !fixture
                .messages()
                .iter()
                .any(|m| m["method"] == "textDocument/hover")
        );
    });
}
#[test]
fn request_without_the_capability_answers_unsupported_and_sends_nothing() {
    runtime().block_on(async {
        let fixture = request_fixture(false, Some(serde_json::json!({"contents":"unused"})));
        let (session, key, generation) = open_request_session(&fixture, "x").await;
        assert!(matches!(
            query(&session, Some(key), 7, generation, Query::Hover { byte: 0 }).await,
            Err(tempest_lsp::rpc::Error::Unsupported)
        ));
        session.shutdown().await;
        assert!(
            !fixture
                .messages()
                .iter()
                .any(|m| m["method"] == "textDocument/hover")
        );
    });
}
#[test]
fn hover_position_uses_the_synced_snapshot_and_encoding() {
    runtime().block_on(async {
        let fixture = request_fixture(
            true,
            Some(serde_json::json!({"contents":"doc","range":protocol_range(1,2)})),
        );
        let (session, key, generation) = open_request_session(&fixture, "ếx\n").await;
        let Answer::Hover(Some(answer)) =
            query(&session, Some(key), 7, generation, Query::Hover { byte: 3 })
                .await
                .unwrap()
        else {
            panic!()
        };
        assert_eq!(answer.range, Some(3..4));
        session.shutdown().await;
        let messages = fixture.messages();
        let message = messages
            .iter()
            .find(|m| m["method"] == "textDocument/hover")
            .unwrap();
        assert_eq!(
            message["params"]["position"],
            serde_json::json!({"line":0,"character":1})
        );
    });
}
#[test]
fn highlight_ranges_come_back_as_bytes_on_character_boundaries() {
    runtime().block_on(async {
        let fixture = request_fixture(true, Some(serde_json::json!([{"range":protocol_range(1,2),"kind":3},{"range":protocol_range(3,4),"kind":2}])));
        let (session, key, generation) = open_request_session(&fixture, "ế😀x").await;
        let Answer::Highlights(answer) = query(&session, Some(key), 7, generation, Query::Highlights {byte:0}).await.unwrap() else {panic!()};
        assert_eq!(answer, [(3..3, highlight::Kind::Write), (7..8, highlight::Kind::Read)]);
        session.shutdown().await;
    });
}
#[test]
fn a_position_past_the_line_end_is_clamped() {
    runtime().block_on(async {
        for range in [
            protocol_range(100, 999),
            serde_json::json!({"start":{"line":99,"character":99},"end":{"line":0,"character":0}}),
        ] {
            let fixture = request_fixture(
                true,
                Some(serde_json::json!({"contents":"doc","range":range})),
            );
            let (session, key, generation) = open_request_session(&fixture, "ếx").await;
            let Answer::Hover(Some(answer)) = query(
                &session,
                Some(key),
                7,
                generation,
                Query::Hover { byte: 100 },
            )
            .await
            .unwrap() else {
                panic!()
            };
            assert_eq!(answer.range, Some(4..4));
            session.shutdown().await;
        }
    });
}
#[test]
fn highlights_are_sorted_then_cut_then_converted() {
    runtime().block_on(async {
        let response: Vec<_> = (0..20_001)
            .rev()
            .map(|i| serde_json::json!({"range":protocol_range(i,i+1)}))
            .collect();
        let fixture = request_fixture(true, Some(serde_json::json!(response)));
        let (session, key, generation) = open_request_session(&fixture, &"ế".repeat(20_001)).await;
        let Answer::Highlights(answer) = query(
            &session,
            Some(key),
            7,
            generation,
            Query::Highlights { byte: 0 },
        )
        .await
        .unwrap() else {
            panic!()
        };
        assert_eq!(answer.len(), 20_000);
        for (i, (range, _)) in answer.iter().enumerate() {
            assert_eq!(range, &(i * 3..(i + 1) * 3));
        }
        session.shutdown().await;
    });
}
#[test]
fn document_symbols_are_flattened_depth_first_and_stop_at_the_limit() {
    runtime().block_on(async {
        let node = |name: String, start| serde_json::json!({"name":name,"kind":12,"range":protocol_range(start,start+1),"selectionRange":protocol_range(start,start+1)});
        let mut parent = node("parent".into(), 0);
        parent["children"] = serde_json::json!([node("child".into(),1)]);
        let mut response = vec![parent];
        response.extend((2..50_001).rev().map(|i| node(i.to_string(),i)));
        let mut fixture = request_fixture(true, Some(serde_json::json!(response)));
        // The large reply needs a watchdog for the flattening assertions.
        fixture.environment.request_timeout = Duration::from_secs(60);
        let (session, key, generation) = open_request_session(&fixture, &"ế".repeat(50_001)).await;
        let (reply, incoming) = oneshot::channel();
        let started = std::time::Instant::now();
        session.send(Command::Request {key:Some(key),version:7,generation,query:Query::DocumentSymbols,reply});
        let result = tokio::time::timeout(Duration::from_secs(120), incoming).await;
        println!("50001-symbol reply wait: {:?}", started.elapsed());
        let Answer::DocumentSymbols {nodes,truncated} = result.unwrap().unwrap().unwrap() else {panic!()};
        assert!(truncated);
        assert_eq!(nodes.len(), 50_000);
        assert_eq!((&*nodes[0].name,nodes[0].depth), ("parent",0));
        assert_eq!((&*nodes[1].name,nodes[1].depth), ("child",1));
        assert_eq!((&*nodes[49_999].name,nodes[49_999].depth), ("49999",0));
        assert_eq!(nodes[1].selection, 3..6);
        session.shutdown().await;
    });
}
fn workspace_row(name: &str, uri: &str) -> serde_json::Value {
    serde_json::json!({"name":name,"kind":12,"location":{"uri":uri,"range":protocol_range(0,1)}})
}
#[test]
fn workspace_rows_are_cut_to_the_limit_before_conversion() {
    runtime().block_on(async {
        let fixture = request_fixture(true, None);
        let path = fixture.root.join("target.ts");
        std::fs::write(&path, "x").unwrap();
        let uri = tempest_lsp::sync::path_to_uri(&path).unwrap();
        let mut response: Vec<_> = (0..500)
            .map(|i| workspace_row(&i.to_string(), &uri))
            .collect();
        response.push(workspace_row("bad", "zipfile:bad"));
        std::fs::write(
            fixture.temp.path().join("answer.json"),
            serde_json::to_vec(&response).unwrap(),
        )
        .unwrap();
        let (session, _, generation) = open_request_session(&fixture, "x").await;
        let Answer::WorkspaceSymbols { rows, truncated } = query(
            &session,
            None,
            999,
            generation,
            Query::WorkspaceSymbols { text: "x".into() },
        )
        .await
        .unwrap() else {
            panic!()
        };
        assert!(truncated);
        assert_eq!(rows.len(), 500);
        assert_eq!(rows[499].name, "499");
        session.shutdown().await;
    });
}
#[test]
fn one_bad_uri_drops_only_its_row() {
    runtime().block_on(async {
        let fixture = request_fixture(true, None);
        let path = fixture.root.join("target.ts");
        std::fs::write(&path, "x").unwrap();
        let uri = tempest_lsp::sync::path_to_uri(&path).unwrap();
        let deleted_path = fixture.root.join("deleted.ts");
        std::fs::write(&deleted_path, "x").unwrap();
        let deleted = tempest_lsp::sync::path_to_uri(&deleted_path).unwrap();
        std::fs::remove_file(deleted_path).unwrap();
        let mut response = vec![
            workspace_row("first", &uri),
            workspace_row("zip", "zipfile:bad"),
            workspace_row("deleted", &deleted),
            workspace_row("last", &uri),
        ];
        response.extend((4..500).map(|_| workspace_row("padding", "zipfile:bad")));
        response.push(workspace_row("beyond-cut", &uri));
        std::fs::write(
            fixture.temp.path().join("answer.json"),
            serde_json::to_vec(&response).unwrap(),
        )
        .unwrap();
        let (session, _, generation) = open_request_session(&fixture, "x").await;
        let Answer::WorkspaceSymbols { rows, truncated } = query(
            &session,
            None,
            0,
            generation,
            Query::WorkspaceSymbols { text: "x".into() },
        )
        .await
        .unwrap() else {
            panic!()
        };
        assert!(truncated);
        assert_eq!(
            rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["first", "last"]
        );
        session.shutdown().await;
    });
}
#[test]
fn a_location_with_a_bad_uri_is_dropped_and_the_rest_kept() {
    runtime().block_on(async {
        let fixture = request_fixture(true, None);
        let path = fixture.root.join("target.ts");
        std::fs::write(&path, "x").unwrap();
        let uri = tempest_lsp::sync::path_to_uri(&path).unwrap();
        let good = serde_json::json!({"uri":uri,"range":protocol_range(0,1)});
        let response =
            serde_json::json!([{"uri":"zipfile:bad","range":protocol_range(0,1)},good,good]);
        std::fs::write(
            fixture.temp.path().join("answer.json"),
            serde_json::to_vec(&response).unwrap(),
        )
        .unwrap();
        let (session, key, generation) = open_request_session(&fixture, "x").await;
        let Answer::Locations(targets) = query(
            &session,
            Some(key),
            7,
            generation,
            Query::Locations {
                kind: locations::Kind::TypeDefinition,
                byte: 0,
            },
        )
        .await
        .unwrap() else {
            panic!()
        };
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].key.path(), path.canonicalize().unwrap());
        session.shutdown().await;
    });
}
#[test]
fn dropping_the_reply_sends_cancel_request() {
    runtime().block_on(async {
        let fixture = request_fixture(true, None);
        let (session, key, generation) = open_request_session(&fixture, "x").await;
        let (reply, incoming) = oneshot::channel();
        session.send(Command::Request {
            key: Some(key),
            version: 7,
            generation,
            query: Query::Hover { byte: 0 },
            reply,
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while !fixture
                .messages()
                .iter()
                .any(|m| m["method"] == "textDocument/hover")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        drop(incoming);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !fixture
                .messages()
                .iter()
                .any(|m| m["method"] == "$/cancelRequest")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        session.shutdown().await;
        let messages = fixture.messages();
        assert_eq!(
            messages
                .iter()
                .find(|m| m["method"] == "$/cancelRequest")
                .unwrap()["params"]["id"],
            messages
                .iter()
                .find(|m| m["method"] == "textDocument/hover")
                .unwrap()["id"]
        );
    });
}
#[test]
fn a_request_times_out_as_an_error() {
    runtime().block_on(async {
        let mut fixture = request_fixture(true,None);
        fixture.environment.request_timeout = Duration::from_millis(50);
        let (session,key,generation) = open_request_session(&fixture,"x").await;
        let started=std::time::Instant::now();
        let answer=query(&session,Some(key),7,generation,Query::Hover {byte:0}).await;
        assert!(matches!(answer,Err(tempest_lsp::rpc::Error::Protocol(message)) if message.contains("timed out")));
        assert!(started.elapsed()<Duration::from_secs(1));
        session.shutdown().await;
    });
}
#[test]
fn the_definition_request_uses_the_same_timeout() {
    runtime().block_on(async {
        let mut fixture = request_fixture(true,None);
        fixture.environment.request_timeout = Duration::from_millis(50);
        let (session,key,generation) = open_request_session(&fixture,"x").await;
        let (reply,incoming)=oneshot::channel();
        let started=std::time::Instant::now();
        session.send(Command::Definition {key,version:7,generation,byte:0,reply});
        let answer=tokio::time::timeout(Duration::from_secs(1),incoming).await.unwrap().unwrap();
        assert!(matches!(answer,Err(tempest_lsp::rpc::Error::Protocol(message)) if message.contains("timed out")));
        assert!(started.elapsed()<Duration::from_secs(1));
        session.shutdown().await;
    });
}

mod completion_tests {
    use super::*;
    use serde_json::{Value, json};

    fn item() -> completion::Item {
        completion::Item {
            label: "name".into(),
            label_detail: None,
            label_description: None,
            kind: 6,
            detail: None,
            documentation: None,
            deprecated: false,
            preselect: false,
            sort_text: None,
            filter_text: None,
            insert: "name".into(),
            snippet: false,
            edit: None,
            additional: vec![],
            raw: Arc::new(json!({"label":"name"})),
        }
    }
    fn range(start: usize, end: usize) -> tempest_lsp::sync::Range {
        serde_json::from_value(protocol_range(start, end)).unwrap()
    }
    fn convert(text: &str, byte: usize, items: Vec<completion::Item>) -> CompletionAnswer {
        convert_completion(
            &Buffer::new(text),
            Encoding::Utf16,
            7,
            byte,
            completion::List {
                items,
                incomplete: false,
            },
        )
    }
    fn with_main(text: &str, byte: usize, range: tempest_lsp::sync::Range) -> ItemAnswer {
        let mut value = item();
        value.edit = Some((range, "new".into()));
        convert(text, byte, vec![value]).items.remove(0)
    }
    fn invalid(value: ItemAnswer) {
        assert_eq!(value.ranges.main, MainEdit::Default { invalid: true });
    }
    fn fixture(response: Value, wait_for_change: bool) -> Fixture {
        let fixture = Fixture::new(false);
        let path = fixture.temp.path().join("completion.json");
        std::fs::write(&path, serde_json::to_vec(&response).unwrap()).unwrap();
        let source = std::fs::read_to_string(&fixture.server)
            .unwrap()
            .replace(
                "result=dict(capabilities={})",
                "result=dict(capabilities={'completionProvider':{'resolveProvider':True}})",
            )
            .replacen(
                "while True:",
                "pending_completion = None\nchanged = False\nwhile True:",
                1,
            )
            .replace(
                "    if method == 'shutdown':",
                &format!(
                    r#"    if method == 'textDocument/didChange':
        changed = True
        if pending_completion is not None:
            with open({path}) as answer: result = json.load(answer)
            send(dict(id=pending_completion, result=result))
            pending_completion = None
    if method in ('textDocument/completion', 'completionItem/resolve'):
        if {wait} and not changed:
            pending_completion = message['id']
        else:
            with open({path}) as answer: result = json.load(answer)
            send(dict(id=message['id'], result=result))
    if method == 'shutdown':"#,
                    path = serde_json::to_string(&path).unwrap(),
                    wait = if wait_for_change { "True" } else { "False" }
                ),
            );
        std::fs::write(&fixture.server, source).unwrap();
        fixture
    }
    #[test]
    fn completion_ranges_become_byte_ranges_of_the_requested_snapshot() {
        runtime().block_on(async {
            let fixture = fixture(
                json!([{"label":"new","textEdit":{"range":protocol_range(1,3),"newText":"new"}}]),
                true,
            );
            let (session, key, generation) = open_request_session(&fixture, "ếab").await;
            let (reply, answer) = oneshot::channel();
            session.send(Command::Request {
                key: Some(key.clone()),
                version: 7,
                generation,
                query: Query::Completion {
                    byte: 5,
                    trigger: completion::Trigger::Invoked,
                },
                reply,
            });
            let mut buffer = Buffer::new("ếab");
            let tx = tempest_text::Transaction::new(
                vec![tempest_text::Change::new(0..3, "longer")],
                tempest_text::SelectionSet::caret(0),
                tempest_text::SelectionSet::caret(0),
            );
            let record = tx
                .apply(&mut buffer, &mut tempest_text::SelectionSet::caret(0))
                .unwrap();
            session.send(Command::Change {
                key,
                records: vec![record],
                version: 8,
            });
            let Answer::Completion(answer) = answer.await.unwrap().unwrap() else {
                panic!()
            };
            assert_eq!(answer.version, 7);
            assert_eq!(answer.items[0].ranges.main, MainEdit::Range(3..5));
            session.shutdown().await;
        });
    }
    #[test]
    fn every_converted_range_is_tagged_with_the_requested_version() {
        let mut value = item();
        value.edit = Some((range(2, 3), "x".into()));
        value.additional = vec![(range(0, 0), "import".into())];
        let answer = convert("  a", 3, vec![value]);
        assert_eq!(answer.version, 7);
        assert_eq!(answer.items[0].ranges.version, 7);
        assert_eq!(answer.items[0].ranges.main, MainEdit::Range(2..3));
        assert_eq!(
            answer.items[0].ranges.additional,
            Additional::Valid(vec![(0..0, "import".into())])
        );
    }
    #[test]
    fn a_main_edit_past_the_line_end_is_invalid_not_clamped() {
        invalid(with_main("ab", 2, range(0, 9)));
    }
    #[test]
    fn a_reversed_main_edit_is_invalid() {
        invalid(with_main("ab", 1, range(2, 0)));
    }
    #[test]
    fn a_multi_line_main_edit_is_invalid() {
        let mut r = range(0, 1);
        r.end.line = 1;
        invalid(with_main("a\nb", 1, r));
    }
    #[test]
    fn a_main_edit_not_containing_the_request_position_is_invalid() {
        invalid(with_main("abc", 3, range(0, 1)));
    }
    #[test]
    fn a_main_edit_edge_inside_a_grapheme_is_invalid() {
        invalid(with_main("e\u{302}x", 3, range(1, 2)));
        invalid(with_main("😀x", 4, range(1, 2)));
    }
    #[test]
    fn one_invalid_additional_edit_rejects_the_whole_set() {
        let mut value = item();
        value.additional = vec![(range(0, 0), "valid".into()), (range(99, 99), "bad".into())];
        assert_eq!(
            convert("abc", 3, vec![value]).items[0].ranges.additional,
            Additional::Rejected(AdditionalReason::InvalidRange)
        );
    }
    #[test]
    fn two_additional_insertions_at_one_offset_reject_the_set() {
        let mut value = item();
        value.additional = vec![(range(0, 0), "a".into()), (range(0, 0), "b".into())];
        assert_eq!(
            convert("abc", 3, vec![value]).items[0].ranges.additional,
            Additional::Rejected(AdditionalReason::Overlap)
        );
    }
    #[test]
    fn an_additional_edit_touching_the_main_edit_rejects_the_set() {
        for position in [1, 3] {
            let mut value = item();
            value.edit = Some((range(1, 3), "main".into()));
            value.additional = vec![(range(position, position), "x".into())];
            assert_eq!(
                convert("abc", 3, vec![value]).items[0].ranges.additional,
                Additional::Rejected(AdditionalReason::MainConflict)
            );
        }
    }
    #[test]
    fn a_valid_additional_set_is_kept_in_server_order() {
        let mut value = item();
        value.additional = vec![(range(2, 3), "b".into()), (range(0, 1), "a".into())];
        let raw = value.raw.clone();
        let answer = convert("abcd", 4, vec![value]);
        assert_eq!(
            answer.items[0].ranges.additional,
            Additional::Valid(vec![(2..3, "b".into()), (0..1, "a".into())])
        );
        assert!(Arc::ptr_eq(&raw, &answer.items[0].payload.raw));
    }
    #[test]
    fn the_list_is_cut_at_the_item_limit_in_server_order() {
        let items = (0..20_001)
            .map(|i| {
                let mut v = item();
                v.label = i.to_string();
                v
            })
            .collect();
        let answer = convert("", 0, items);
        assert!(answer.truncated);
        assert_eq!(answer.items.len(), CompletionAnswer::LIMIT);
        for (i, value) in answer.items.iter().enumerate() {
            assert_eq!(value.payload.label, i.to_string());
        }
    }
    #[test]
    fn the_list_is_cut_at_the_payload_budget() {
        let mut value = item();
        value.insert = "x".repeat(65_536);
        let answer = convert("", 0, vec![value; 200]);
        assert!(answer.truncated);
        assert_eq!(answer.items.len(), 127);
    }
    #[test]
    fn a_giant_label_is_cut_on_a_character_boundary() {
        let mut value = item();
        value.label = "ế".repeat(300);
        value.detail = Some("x".repeat(5000));
        let answer = convert("", 0, vec![value]);
        assert_eq!(answer.items[0].payload.label.len(), 510);
        assert_eq!(answer.items[0].payload.detail.as_ref().unwrap().len(), 4096);
    }
    #[test]
    fn an_item_with_insert_text_over_the_limit_is_dropped() {
        let mut value = item();
        value.insert = "x".repeat(65_537);
        let answer = convert("", 0, vec![value, item()]);
        assert!(answer.truncated);
        assert_eq!(answer.items.len(), 1);
        let mut value = item();
        value.edit = Some((range(0, 0), "x".repeat(65_537)));
        assert!(convert("", 0, vec![value]).items.is_empty());
    }
    #[test]
    fn an_additional_set_over_its_bounds_is_rejected() {
        for edits in [
            vec![(range(0, 0), String::new()); 65],
            vec![(range(0, 0), "x".repeat(65_537))],
        ] {
            let mut value = item();
            value.additional = edits;
            assert_eq!(
                convert("", 0, vec![value]).items[0].ranges.additional,
                Additional::Rejected(AdditionalReason::Bounds)
            );
        }
    }
    #[test]
    fn filter_text_defaults_to_the_label() {
        assert_eq!(
            convert("", 0, vec![item()]).items[0].payload.filter_text,
            "name"
        );
    }
    #[test]
    fn a_stale_version_answers_stale() {
        runtime().block_on(async {
            let fixture = fixture(json!([]), false);
            let (session, key, generation) = open_request_session(&fixture, "a").await;
            assert!(matches!(
                query(
                    &session,
                    Some(key),
                    6,
                    generation,
                    Query::Completion {
                        byte: 1,
                        trigger: completion::Trigger::Invoked
                    }
                )
                .await
                .unwrap(),
                Answer::Stale
            ));
            session.shutdown().await;
            assert!(
                !fixture
                    .messages()
                    .iter()
                    .any(|m| m["method"] == "textDocument/completion")
            );
        });
    }
    async fn resolved() -> ResolvedAnswer {
        let fixture = fixture(
            json!({"label":"new","insertText":"new($0)","insertTextFormat":2,
            "textEdit":{"range":protocol_range(1,3),"newText":"new($0)"},
            "additionalTextEdits":[{"range":protocol_range(0,0),"newText":"import"}]}),
            false,
        );
        let (session, key, generation) = open_request_session(&fixture, "ếab").await;
        let Answer::Resolved(answer) = query(
            &session,
            Some(key),
            7,
            generation,
            Query::Resolve {
                raw: Arc::new(json!({"label":"new"})),
                identity: ItemIdentity { list: 42, index: 9 },
            },
        )
        .await
        .unwrap() else {
            panic!()
        };
        session.shutdown().await;
        answer
    }
    #[test]
    fn a_resolve_converts_against_its_sent_version() {
        runtime().block_on(async {
            let answer = resolved().await;
            assert_eq!(answer.version, 7);
            assert_eq!(answer.edit_range, Some(3..5));
            assert_eq!(
                answer.additional,
                Additional::Valid(vec![(0..0, "import".into())])
            );
            assert_eq!(answer.text, Some(("new($0)".into(), true)));
        });
    }
    #[test]
    fn a_resolve_carries_its_item_identity() {
        runtime().block_on(async {
            assert_eq!(
                resolved().await.identity,
                ItemIdentity { list: 42, index: 9 }
            );
        });
    }
}

/// Drives reference commands through the real request decoder and RPC router,
/// with the test owning the peer's replies on the other end of an in-memory pipe.
pub(crate) struct ReferencePeer {
    pub connection: Connection,
    pub messages: std::sync::mpsc::Receiver<serde_json::Value>,
    pub replies: mpsc::UnboundedSender<serde_json::Value>,
}

impl ReferencePeer {
    pub(crate) fn start(buffer: Buffer) -> (Self, Session) {
        Self::start_with_capabilities(buffer, serde_json::json!({"referencesProvider":true}))
    }

    pub(crate) fn start_with_capabilities(
        buffer: Buffer,
        capabilities: serde_json::Value,
    ) -> (Self, Session) {
        let (commands, mut incoming) = mpsc::unbounded_channel();
        let (shutdown, quit) = oneshot::channel();
        let (done, finished) = oneshot::channel();
        let (setup, setup_result) = std::sync::mpsc::sync_channel(1);
        let (messages, message_rx) = std::sync::mpsc::channel();
        let (replies, mut reply_rx) = mpsc::unbounded_channel::<serde_json::Value>();
        std::thread::spawn(move || {
            runtime().block_on(async move {
                use tempest_lsp::framing::{FrameReader, write_frame};
                let (client, peer) = tokio::io::duplex(4096);
                let (reader, writer) = tokio::io::split(client);
                let (router, _events) = tempest_lsp::rpc::Router::start(reader, writer, None);
                let (reader, mut writer) = tokio::io::split(peer);
                let mut reader = FrameReader::new(reader);
                tokio::spawn(async move {
                    while let Ok(Some(frame)) = reader.read_frame().await {
                        let message = serde_json::from_slice(&frame).unwrap();
                        if messages.send(message).is_err() {
                            break;
                        }
                    }
                });
                tokio::spawn(async move {
                    while let Some(reply) = reply_rx.recv().await {
                        let bytes = serde_json::to_vec(&reply).unwrap();
                        if write_frame(&mut writer, &bytes).await.is_err() {
                            break;
                        }
                    }
                });
                let connection = Connection {
                    router,
                    encoding: Encoding::Utf16,
                    capabilities: Arc::new(tempest_lsp::capabilities::ServerCapabilities::parse(
                        &capabilities,
                    )),
                    generation: 1,
                    process_id: 0,
                };
                setup.send(connection.clone()).unwrap();
                let serve = async {
                    while let Some(command) = incoming.recv().await {
                        if let Command::Request {
                            key,
                            version,
                            query,
                            mut reply,
                            ..
                        } = command
                        {
                            let request = request_at_version(
                                connection.clone(),
                                key,
                                Some(buffer.snapshot()),
                                query,
                                version,
                                &[],
                                None,
                            );
                            tokio::spawn(async move {
                                let result =
                                    match select(Box::pin(request), Box::pin(reply.closed())).await
                                    {
                                        Either::Left((result, _)) => result,
                                        Either::Right(_) => return,
                                    };
                                let _ = reply.send(result);
                            });
                        }
                    }
                };
                futures::future::select(Box::pin(serve), quit).await;
            });
            let _ = done.send(());
        });
        (
            Self {
                connection: setup_result.recv_timeout(Duration::from_secs(5)).unwrap(),
                messages: message_rx,
                replies,
            },
            Session {
                commands,
                finished,
                shutdown,
                vue_plugin_status: None,
            },
        )
    }
}

fn call_hierarchy_fixture(response: Value) -> Fixture {
    let fixture = request_fixture(true, Some(response));
    let source = std::fs::read_to_string(&fixture.server)
        .unwrap()
        .replace(
            r#"\"hoverProvider\":true"#,
            r#"\"callHierarchyProvider\":true,\"hoverProvider\":true"#,
        )
        .replace(
            "'textDocument/references'):",
            "'textDocument/references','textDocument/prepareCallHierarchy','callHierarchy/incomingCalls','callHierarchy/outgoingCalls'):",
        );
    std::fs::write(&fixture.server, source).unwrap();
    fixture
}

fn call_hierarchy_item(uri: &str) -> Value {
    serde_json::json!({
        "name":"probe","kind":12,"uri":uri,
        "range":{"start":{"line":0,"character":0},"end":{"line":0,"character":8}},
        "selectionRange":{"start":{"line":0,"character":2},"end":{"line":0,"character":7}},
        "data":{"handle":"probe"}
    })
}

fn call_hierarchy_target() -> (tempfile::TempDir, DocumentKey, Value) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("target.ts");
    std::fs::write(&path, "function probe() {}").unwrap();
    let key = DocumentKey::new(path).unwrap();
    let uri = tempest_lsp::sync::key_to_uri(&key).unwrap();
    (directory, key, call_hierarchy_item(&uri))
}

#[test]
fn call_hierarchy_prepare_uses_the_negotiated_caret_encoding() {
    runtime().block_on(async {
        let (_directory, target, item) = call_hierarchy_target();
        let fixture = call_hierarchy_fixture(serde_json::json!([item]));
        let (session, key, generation) = open_request_session(&fixture, "😀probe").await;
        assert!(matches!(
            query(
                &session,
                Some(key.clone()),
                6,
                generation,
                Query::PrepareCallHierarchy { byte: 4 }
            )
            .await
            .unwrap(),
            Answer::Stale
        ));
        let answer = query(
            &session,
            Some(key.clone()),
            7,
            generation,
            Query::PrepareCallHierarchy { byte: 4 },
        )
        .await
        .unwrap();
        session.shutdown().await;
        let Answer::CallHierarchyItems { items, encoding } = answer else {
            panic!("unexpected prepare response: {answer:?}");
        };
        assert_eq!(encoding, Encoding::Utf16);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, target);
        assert_eq!(*items[0].raw, item);
        let messages = fixture.messages();
        let requests = messages
            .iter()
            .filter(|message| message["method"] == "textDocument/prepareCallHierarchy")
            .collect::<Vec<_>>();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0]["params"],
            serde_json::json!({
                "textDocument":{"uri":tempest_lsp::sync::key_to_uri(&key).unwrap()},
                "position":{"line":0,"character":2}
            })
        );
    });
}

#[test]
fn call_hierarchy_calls_work_without_a_document_key_and_reject_an_old_generation() {
    runtime().block_on(async {
        let (_directory, target, item) = call_hierarchy_target();
        let range = &item["selectionRange"];
        let fixture =
            call_hierarchy_fixture(serde_json::json!([{"from":item,"fromRanges":[range]}]));
        let (session, _, generation) = open_request_session(&fixture, "").await;
        let calls_query = || Query::CallHierarchyCalls {
            item: Arc::new(item.clone()),
            direction: CallDirection::Incoming,
        };
        assert!(matches!(
            query(&session, None, 0, generation + 1, calls_query())
                .await
                .unwrap(),
            Answer::Stale
        ));
        let answer = query(&session, None, 0, generation, calls_query())
            .await
            .unwrap();
        session.shutdown().await;
        let Answer::CallHierarchyCalls {
            calls,
            truncated,
            encoding,
        } = answer
        else {
            panic!("unexpected incoming response: {answer:?}");
        };
        assert_eq!(encoding, Encoding::Utf16);
        assert!(!truncated);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].item.key, target);
        assert_eq!(
            serde_json::json!(calls[0].from_ranges),
            serde_json::json!([range])
        );
        let messages = fixture.messages();
        let requests = messages
            .iter()
            .filter(|message| message["method"] == "callHierarchy/incomingCalls")
            .collect::<Vec<_>>();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["params"], serde_json::json!({"item":item}));
    });
}

#[test]
fn call_hierarchy_drops_non_file_uris() {
    runtime().block_on(async {
        let (_directory, target, item) = call_hierarchy_target();
        let fixture = call_hierarchy_fixture(serde_json::json!([
            {"to":call_hierarchy_item("untitled:unsaved"),"fromRanges":[]},
            {"to":item,"fromRanges":[]}
        ]));
        let (session, _, generation) = open_request_session(&fixture, "").await;
        let answer = query(
            &session,
            None,
            0,
            generation,
            Query::CallHierarchyCalls {
                item: Arc::new(item),
                direction: CallDirection::Outgoing,
            },
        )
        .await
        .unwrap();
        session.shutdown().await;
        let Answer::CallHierarchyCalls {
            calls, truncated, ..
        } = answer
        else {
            panic!("unexpected outgoing response: {answer:?}");
        };
        assert!(!truncated);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].item.key, target);
    });
}

#[test]
fn call_hierarchy_truncates_calls_over_the_limit() {
    runtime().block_on(async {
        let (_directory, _, item) = call_hierarchy_target();
        let mut excess = item.clone();
        excess["name"] = serde_json::json!("over the limit");
        let mut calls = vec![serde_json::json!({"to":item,"fromRanges":[]}); CALL_LIMIT];
        calls.push(serde_json::json!({"to":excess,"fromRanges":[]}));
        let mut fixture = call_hierarchy_fixture(serde_json::json!(calls));
        fixture.environment.request_timeout = Duration::from_secs(10);
        let (session, _, generation) = open_request_session(&fixture, "").await;
        let answer = query(
            &session,
            None,
            0,
            generation,
            Query::CallHierarchyCalls {
                item: Arc::new(item),
                direction: CallDirection::Outgoing,
            },
        )
        .await
        .unwrap();
        session.shutdown().await;
        let Answer::CallHierarchyCalls {
            calls, truncated, ..
        } = answer
        else {
            panic!("unexpected outgoing response: {answer:?}");
        };
        assert!(truncated);
        assert_eq!(calls.len(), CALL_LIMIT);
        assert!(calls.iter().all(|call| call.item.name == "probe"));
    });
}

fn inlay_fixture(encoding: &str, response: serde_json::Value) -> Fixture {
    let fixture = request_fixture(false, Some(response));
    let source = std::fs::read_to_string(&fixture.server)
        .unwrap()
        .replace(
            r#"capabilities=json.loads("{}")"#,
            &format!("capabilities=dict(inlayHintProvider=True, positionEncoding={encoding:?})"),
        )
        .replace(
            "'textDocument/references'):",
            "'textDocument/references','textDocument/inlayHint'):",
        );
    std::fs::write(&fixture.server, source).unwrap();
    fixture
}

#[test]
fn inlay_positions_use_the_negotiated_encoding_and_arrive_in_byte_order() {
    runtime().block_on(async {
        let text = "Việt😀 Nam";
        let start = "Việt".len();
        let end = "Việt😀 ".len();
        for (encoding, start_column, end_column) in [("utf-16", 4, 7), ("utf-8", start, end)] {
            let fixture = inlay_fixture(
                encoding,
                serde_json::json!([
                    {"position":{"line":0,"character":end_column},"label":"name:","kind":2,"paddingRight":true},
                    {"position":{"line":0,"character":start_column},"label":": string","kind":1,"paddingLeft":true}
                ]),
            );
            let (session, key, generation) = open_request_session(&fixture, text).await;
            let answer = query(
                &session,
                Some(key),
                7,
                generation,
                Query::InlayHints { range: start..end },
            )
            .await
            .unwrap();
            session.shutdown().await;
            let Answer::InlayHints(hints) = answer else {
                panic!("expected inlay hints: {answer:?}");
            };
            assert_eq!(
                hints,
                [
                    InlayHint {
                        byte: start,
                        label: ": string".into(),
                        kind: tempest_lsp::inlay_hints::Kind::Type,
                        padding_left: true,
                        padding_right: false,
                    },
                    InlayHint {
                        byte: end,
                        label: "name:".into(),
                        kind: tempest_lsp::inlay_hints::Kind::Parameter,
                        padding_left: false,
                        padding_right: true,
                    },
                ]
            );
            let messages = fixture.messages();
            let request = messages.iter().find(|msg| msg["method"] == "textDocument/inlayHint").unwrap();
            assert_eq!(request["params"]["range"], serde_json::json!({
                "start":{"line":0,"character":start_column},
                "end":{"line":0,"character":end_column}
            }));
        }
    });
}

#[test]
fn inlay_request_for_a_stale_version_sends_nothing() {
    runtime().block_on(async {
        let fixture = inlay_fixture("utf-16", serde_json::json!([]));
        let (session, key, generation) = open_request_session(&fixture, "const x = 1;").await;
        let answer = query(
            &session,
            Some(key),
            6,
            generation,
            Query::InlayHints { range: 0..12 },
        )
        .await
        .unwrap();
        session.shutdown().await;
        assert!(matches!(answer, Answer::Stale), "{answer:?}");
        assert!(
            !fixture
                .messages()
                .iter()
                .any(|msg| msg["method"] == "textDocument/inlayHint")
        );
    });
}

#[test]
fn inlay_configure_sends_one_full_settings_notification() {
    runtime().block_on(async {
        use tempest_lsp::inlay_hints::{Preferences, configuration};

        let fixture = inlay_fixture("utf-16", serde_json::json!([]));
        let (session, key, generation) = open_request_session(&fixture, "const x = 1;").await;
        let preferences = Preferences {
            return_types: true,
            ..Default::default()
        };
        session.send(Command::Configure(preferences.clone()));
        let answer = query(
            &session,
            Some(key),
            7,
            generation,
            Query::InlayHints { range: 0..12 },
        )
        .await
        .unwrap();
        session.shutdown().await;
        assert!(matches!(answer, Answer::InlayHints(hints) if hints.is_empty()));
        let configurations: Vec<_> = fixture
            .messages()
            .into_iter()
            .filter(|msg| msg["method"] == "workspace/didChangeConfiguration")
            .collect();
        assert_eq!(configurations.len(), 2, "{configurations:?}");
        assert_eq!(
            configurations[1],
            serde_json::json!({
                "jsonrpc":"2.0","method":"workspace/didChangeConfiguration",
                "params":configuration(&preferences)
            })
        );
    });
}

#[test]
fn inlay_refresh_reaches_the_session_with_the_current_generation() {
    runtime().block_on(async {
        let fixture = inlay_fixture("utf-16", serde_json::json!([]));
        let source = std::fs::read_to_string(&fixture.server).unwrap().replace(
            "    if method == 'shutdown':",
            r#"    if method == 'textDocument/didOpen':
        send(dict(id='refresh', method='workspace/inlayHint/refresh'))
    if method == 'shutdown':"#,
        );
        std::fs::write(&fixture.server, source).unwrap();
        let path = fixture.root.join("refresh.ts");
        std::fs::write(&path, "").unwrap();
        let (session, mut events) =
            Session::start(fixture.root.clone(), true, fixture.environment.clone());
        session.send(Command::Open {
            key: DocumentKey::new(path).unwrap(),
            language: "typescript".into(),
            buffer: Buffer::new(""),
            version: 7,
        });
        let (expected_server, expected_generation) = loop {
            if let Event::State {
                server,
                connection: Some(connection),
                ..
            } = next(&mut events).await
            {
                break (server, connection.generation);
            }
        };
        let (server, generation) = loop {
            if let Event::InlayHintRefresh { server, generation } = next(&mut events).await {
                break (server, generation);
            }
        };
        session.shutdown().await;
        assert_eq!((server, generation), (expected_server, expected_generation));
    });
}

fn definition_response(fixture: &Fixture, response: Value) {
    std::fs::write(
        fixture.temp.path().join("answer.json"),
        serde_json::to_vec(&response).unwrap(),
    )
    .unwrap();
}

#[test]
fn definitions_return_locations_and_links_in_server_order() {
    runtime().block_on(async {
        let fixture = request_fixture(false, None);
        let path = fixture.root.join("target.d.ts");
        std::fs::write(&path, "declare const target: string;").unwrap();
        let uri = tempest_lsp::sync::path_to_uri(&path).unwrap();
        definition_response(
            &fixture,
            serde_json::json!([
                {"uri":uri,"range":protocol_range(14,20)},
                {"uri":uri,"range":protocol_range(21,27)},
                {"targetUri":uri,"targetRange":protocol_range(0,20),
                    "targetSelectionRange":protocol_range(8,14)}
            ]),
        );
        let source = "'😀'; target;";
        let (session, key, generation) = open_request_session(&fixture, source).await;
        let source_uri = tempest_lsp::sync::key_to_uri(&key).unwrap();
        let answer = query(
            &session,
            Some(key),
            7,
            generation,
            Query::Definitions {
                byte: source.find("target").unwrap(),
            },
        )
        .await
        .unwrap();
        session.shutdown().await;
        let Answer::Definitions(definitions) = answer else {
            panic!("expected definition targets, got {answer:?}");
        };
        let targets: Vec<_> = definitions
            .into_iter()
            .map(|definition| definition.target)
            .collect();
        assert_eq!(
            targets
                .iter()
                .map(|target| target.position.character)
                .collect::<Vec<_>>(),
            [14, 21, 8],
        );
        let expected_key = DocumentKey::new(path).unwrap();
        assert!(targets.iter().all(|target| {
            target.key == expected_key
                && target.position.line == 0
                && target.encoding == Encoding::Utf16
        }));
        let messages = fixture.messages();
        let request = messages
            .iter()
            .find(|message| message["method"] == "textDocument/definition")
            .unwrap();
        assert_eq!(
            request["params"],
            serde_json::json!({
                "textDocument": {"uri":source_uri},
                "position":{"line":0,"character":6}
            })
        );
    });
}

#[test]
fn definitions_reject_an_old_version_or_generation_before_sending() {
    runtime().block_on(async {
        let fixture = request_fixture(false, None);
        let (session, key, generation) = open_request_session(&fixture, "target").await;
        for (version, generation) in [(6, generation), (7, generation + 1)] {
            let answer = query(
                &session,
                Some(key.clone()),
                version,
                generation,
                Query::Definitions { byte: 0 },
            )
            .await
            .unwrap();
            assert!(matches!(answer, Answer::Stale), "{answer:?}");
        }
        session.shutdown().await;
        assert!(
            !fixture
                .messages()
                .iter()
                .any(|message| message["method"] == "textDocument/definition")
        );
    });
}

#[test]
fn definitions_drop_non_file_uris_and_keep_file_targets() {
    runtime().block_on(async {
        let fixture = request_fixture(false, None);
        let path = fixture.root.join("target.ts");
        std::fs::write(&path, "const target = 1;").unwrap();
        let uri = tempest_lsp::sync::path_to_uri(&path).unwrap();
        definition_response(
            &fixture,
            serde_json::json!([
                {"uri":"zipfile:target.ts","range":protocol_range(0,6)},
                {"uri":uri,"range":protocol_range(6,12)}
            ]),
        );
        let (session, key, generation) = open_request_session(&fixture, "target").await;
        let answer = query(
            &session,
            Some(key),
            7,
            generation,
            Query::Definitions { byte: 0 },
        )
        .await
        .unwrap();
        session.shutdown().await;
        let Answer::Definitions(targets) = answer else {
            panic!("expected definition targets, got {answer:?}");
        };
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].target.key, DocumentKey::new(path).unwrap());
        assert_eq!(targets[0].target.position.character, 6);
        assert_eq!(targets[0].end.character, 12);
    });
}

/// Feed repeatable process readings through the session with a live protocol peer.
pub(crate) fn memory_events(sizes_mb: &[u64]) -> Vec<Event> {
    use tempest_lsp::memory::{Member, Sample};

    let fixture = Fixture::new(false);
    runtime().block_on(async {
        let environment = fixture.environment.clone();
        let mut options = Options::new(fixture.root.clone(), "file:///test".into());
        options.path = environment.path.clone();
        options.memory_limit_mb = environment.memory_mb;
        let (mut server, mut peer_events) = Server::start(
            tempest_lsp::discovery::discover(&fixture.root, true, &environment.path, None),
            options,
        );
        let ready = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let event = peer_events.recv().await.unwrap();
                if matches!(
                    event,
                    ServerEvent::State {
                        state: State::Ready { .. },
                        ..
                    }
                ) {
                    break event;
                }
            }
        })
        .await
        .expect("fake server did not become Ready");
        let connection = server.connection().unwrap();
        let (input, incoming) = mpsc::unbounded_channel();
        let (keep_commands_open, commands) = mpsc::unbounded_channel();
        let (output, mut received) = mpsc::unbounded_channel();
        input.send(ready).unwrap();
        for &size in sizes_mb {
            input
                .send(ServerEvent::Memory {
                    server: server.id(),
                    sample: Sample {
                        leader: connection.process_id,
                        members: vec![
                            Member {
                                pid: connection.process_id,
                                resident_bytes: 60 * 1024 * 1024,
                                footprint_bytes: 60 * 1024 * 1024,
                            },
                            Member {
                                pid: connection.process_id + 1,
                                resident_bytes: size * 1024 * 1024,
                                footprint_bytes: size * 1024 * 1024,
                            },
                        ],
                    },
                })
                .unwrap();
        }
        input
            .send(ServerEvent::TypeScriptVersion {
                server: server.id(),
                params: serde_json::json!({"version": "5.9.3", "source": "bundled"}),
            })
            .unwrap();
        let collect = async {
            let mut events = Vec::new();
            loop {
                let event = next(&mut received).await;
                let finished = matches!(event, Event::TypeScriptVersion { .. });
                events.push(event);
                if finished {
                    break events;
                }
            }
        };
        let events = {
            let session = sync_documents(
                &server,
                commands,
                incoming,
                output,
                &environment,
                Arc::new(ApplyCommands::default()),
                None,
                None,
                None,
            );
            match select(Box::pin(session), Box::pin(collect)).await {
                Either::Right((events, _)) => events,
                Either::Left(_) => panic!("session closed before the event barrier"),
            }
        };
        drop(keep_commands_open);
        server.shutdown().await;
        events
    })
}

#[test]
fn memory_is_forwarded_only_when_the_readout_changes() {
    let displays = memory_events(&[352, 353, 371, 371])
        .into_iter()
        .filter_map(|event| match event {
            Event::Memory {
                generation: 1,
                readout,
                ..
            } => Some(readout.text),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(displays, ["410 MB", "430 MB"]);
}
fn style_fixture(primer_response: &str) -> Fixture {
    let fixture = Fixture::new(false);
    let source = std::fs::read_to_string(&fixture.server)
        .unwrap()
        .replace(
            "result=dict(capabilities={})",
            "result=dict(capabilities=dict(completionProvider=dict(resolveProvider=True), documentFormattingProvider=True, documentRangeFormattingProvider=True, hoverProvider=True))",
        )
        .replace(
            "    if method == 'shutdown':",
            &format!(
                "    if method == 'textDocument/rangeFormatting':\n        {primer_response}\n    \
                 if method in ('textDocument/completion', 'textDocument/formatting', 'textDocument/codeAction', 'textDocument/definition', 'textDocument/hover'): send(dict(id=message['id'], result=None))\n    \
                 if method == 'completionItem/resolve': send(dict(id=message['id'], result=message['params']))\n    \
                 if method == 'shutdown':"
            ),
        );
    std::fs::write(&fixture.server, source).unwrap();
    fixture
}

const ANSWER_PRIMER: &str = "send(dict(id=message['id'], result=[]))";
const CONFIGURATION: &str = "workspace/didChangeConfiguration";
const PRIMER: &str = "textDocument/rangeFormatting";
const COMPLETE: &str = "textDocument/completion";
const RESOLVE: &str = "completionItem/resolve";
const CODE_ACTIONS: &str = "textDocument/codeAction";
const FORMAT: &str = "textDocument/formatting";

fn example_style(indent_size: u32) -> tempest_lsp::configuration::Style {
    use tempest_lsp::configuration::{ImportPath, Quote, Semicolons, Style};
    Style {
        indent_size,
        tab_size: 8,
        insert_spaces: true,
        semicolons: Semicolons::Insert,
        quote: Quote::Single,
        space_inside_braces: true,
        space_inside_brackets: false,
        type_only_imports: true,
        import_path: ImportPath::Relative,
    }
}

fn set_style(session: &Session, key: &DocumentKey, indent_size: u32) {
    session.send(Command::Style {
        key: key.clone(),
        style: Arc::new(example_style(indent_size)),
    });
}

fn completion_query() -> Query {
    Query::Completion {
        byte: 0,
        trigger: completion::Trigger::Invoked,
    }
}

fn resolve_query() -> Query {
    Query::Resolve {
        raw: Arc::new(serde_json::json!({"label":"item"})),
        identity: ItemIdentity { list: 0, index: 0 },
    }
}

fn action_query(only: Vec<String>) -> Query {
    Query::CodeActions {
        range: 0..0,
        only,
        trigger: code_action::Trigger::Invoked,
    }
}

fn style_frames(fixture: &Fixture) -> Vec<Value> {
    fixture
        .messages()
        .into_iter()
        .filter(|msg| {
            matches!(
                msg["method"].as_str(),
                Some(CONFIGURATION | PRIMER | COMPLETE | RESOLVE | CODE_ACTIONS | FORMAT)
                    | Some("textDocument/definition" | "textDocument/hover" | "test/barrier")
            )
        })
        .collect()
}

fn assert_style_frames(frames: &[Value], expected: &[&str]) {
    let methods: Vec<_> = frames
        .iter()
        .map(|msg| msg["method"].as_str().unwrap())
        .collect();
    assert_eq!(methods, expected);
}

fn open_style_file(fixture: &Fixture, session: &Session, name: &str) -> DocumentKey {
    let path = fixture.root.join(name);
    std::fs::write(&path, "").unwrap();
    let key = DocumentKey::new(path).unwrap();
    session.send(Command::Open {
        key: key.clone(),
        language: "typescript".into(),
        buffer: Buffer::new(""),
        version: 7,
    });
    key
}

fn submit_style_query(
    session: &Session,
    key: &DocumentKey,
    generation: u64,
    query: Query,
) -> oneshot::Receiver<Result<Answer, Error>> {
    let (reply, incoming) = oneshot::channel();
    session.send(Command::Request {
        key: Some(key.clone()),
        version: 7,
        generation,
        query,
        reply,
    });
    incoming
}

async fn style_query(
    session: &Session,
    key: &DocumentKey,
    generation: u64,
    query: Query,
) -> Result<Answer, Error> {
    style_answer(submit_style_query(session, key, generation, query)).await
}

async fn style_answer(incoming: oneshot::Receiver<Result<Answer, Error>>) -> Result<Answer, Error> {
    tokio::time::timeout(Duration::from_secs(5), incoming)
        .await
        .unwrap()
        .unwrap()
}

#[test]
fn a_style_is_pushed_once_before_the_first_style_sensitive_request() {
    runtime().block_on(async {
        let fixture = style_fixture(ANSWER_PRIMER);
        let (session, key, generation) = open_request_session(&fixture, "").await;
        set_style(&session, &key, 2);
        for _ in 0..2 {
            style_query(&session, &key, generation, completion_query())
                .await
                .unwrap();
        }
        session.shutdown().await;
        let frames = style_frames(&fixture);
        assert_style_frames(
            &frames,
            &[CONFIGURATION, CONFIGURATION, PRIMER, COMPLETE, COMPLETE],
        );
        assert_eq!(
            frames[1]["params"]["settings"]["typescript"]["format"]["indentSize"],
            2
        );
    });
}

#[test]
fn an_inlay_change_resends_the_style_in_the_same_payload() {
    runtime().block_on(async {
        use tempest_lsp::inlay_hints::Preferences;

        let fixture = style_fixture(ANSWER_PRIMER);
        let (session, key, generation) = open_request_session(&fixture, "").await;
        set_style(&session, &key, 2);
        style_query(&session, &key, generation, completion_query())
            .await
            .unwrap();
        session.send(Command::Configure(Preferences {
            return_types: true,
            ..Preferences::default()
        }));
        style_query(&session, &key, generation, resolve_query())
            .await
            .unwrap();
        session.shutdown().await;
        let frames = style_frames(&fixture);
        assert_style_frames(
            &frames,
            &[
                CONFIGURATION,
                CONFIGURATION,
                PRIMER,
                COMPLETE,
                CONFIGURATION,
                PRIMER,
                RESOLVE,
            ],
        );
        for language in ["typescript", "javascript"] {
            let original = &frames[1]["params"]["settings"][language];
            let updated = &frames[4]["params"]["settings"][language];
            let mut expected = original.clone();
            expected["inlayHints"]["includeInlayFunctionLikeReturnTypeHints"] = true.into();
            assert_eq!(updated, &expected);
            assert_eq!(updated["inlayHints"]["quotePreference"], "single");
            assert_eq!(updated["format"]["indentSize"], 2);
        }
    });
}

#[test]
fn a_document_is_ensured_once_per_push_before_resolve_code_action_and_refactor() {
    runtime().block_on(async {
        let fixture = style_fixture(ANSWER_PRIMER);
        let (session, key, generation) = open_request_session(&fixture, "").await;
        for (indent, request) in [
            (2, resolve_query()),
            (4, action_query(vec![])),
            (6, action_query(vec!["refactor.extract".into()])),
        ] {
            set_style(&session, &key, indent);
            style_query(&session, &key, generation, request)
                .await
                .unwrap();
            style_query(&session, &key, generation, completion_query())
                .await
                .unwrap();
        }
        session.shutdown().await;
        let frames = style_frames(&fixture);
        assert_style_frames(
            &frames,
            &[
                CONFIGURATION,
                CONFIGURATION,
                PRIMER,
                RESOLVE,
                COMPLETE,
                CONFIGURATION,
                PRIMER,
                CODE_ACTIONS,
                COMPLETE,
                CONFIGURATION,
                PRIMER,
                CODE_ACTIONS,
                COMPLETE,
            ],
        );
        let uri = tempest_lsp::sync::key_to_uri(&key).unwrap();
        for (index, indent) in [(2, 2), (6, 4), (10, 6)] {
            assert_eq!(
                frames[index]["params"],
                serde_json::json!({
                    "textDocument":{"uri":uri},
                    "range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},
                    "options":{"tabSize":8,"indentSize":indent,"insertSpaces":true}
                })
            );
        }
        assert_eq!(
            frames[11]["params"]["context"]["only"],
            serde_json::json!(["refactor.extract"])
        );
    });
}

#[test]
fn formatting_pushes_but_is_not_primed() {
    runtime().block_on(async {
        let fixture = style_fixture(ANSWER_PRIMER);
        let (session, key, generation) = open_request_session(&fixture, "").await;
        set_style(&session, &key, 4);
        let result = style_query(
            &session,
            &key,
            generation,
            Query::Formatting {
                range: None,
                options: Default::default(),
            },
        )
        .await
        .unwrap();
        assert!(matches!(result, Answer::TextEdits(edits) if edits.is_empty()));
        session.shutdown().await;
        assert_style_frames(
            &style_frames(&fixture),
            &[CONFIGURATION, CONFIGURATION, FORMAT],
        );
    });
}

#[test]
fn two_files_with_different_styles_each_get_their_own_push() {
    runtime().block_on(async {
        let fixture = style_fixture(ANSWER_PRIMER);
        let (session, a, generation) = open_request_session(&fixture, "").await;
        let b = open_style_file(&fixture, &session, "second.ts");
        set_style(&session, &a, 2);
        set_style(&session, &b, 4);
        for key in [&a, &b, &a] {
            style_query(&session, key, generation, completion_query())
                .await
                .unwrap();
        }
        session.shutdown().await;
        let frames = style_frames(&fixture);
        assert_style_frames(
            &frames,
            &[
                CONFIGURATION,
                CONFIGURATION,
                PRIMER,
                COMPLETE,
                CONFIGURATION,
                PRIMER,
                COMPLETE,
                CONFIGURATION,
                PRIMER,
                COMPLETE,
            ],
        );
        for (index, key, indent) in [(1, &a, 2), (4, &b, 4), (7, &a, 2)] {
            let uri = tempest_lsp::sync::key_to_uri(key).unwrap();
            assert_eq!(
                frames[index]["params"]["settings"]["typescript"]["format"]["indentSize"],
                indent
            );
            assert_eq!(frames[index + 1]["params"]["textDocument"]["uri"], uri);
            assert_eq!(frames[index + 2]["params"]["textDocument"]["uri"], uri);
        }
    });
}

#[test]
fn a_new_server_generation_pushes_and_ensures_again() {
    runtime().block_on(async {
        let fixture = style_fixture(ANSWER_PRIMER);
        let (session, mut events) =
            Session::start(fixture.root.clone(), true, fixture.environment.clone());
        let key = open_style_file(&fixture, &session, "restart.ts");
        let first = exit_test_generation(&mut events, 1).await;
        set_style(&session, &key, 2);
        style_query(&session, &key, first.generation, completion_query())
            .await
            .unwrap();
        session.send(Command::Save(key.clone()));
        let second = exit_test_generation(&mut events, 2).await;
        style_query(&session, &key, second.generation, resolve_query())
            .await
            .unwrap();
        session.shutdown().await;
        assert_style_frames(
            &style_frames(&fixture),
            &[
                CONFIGURATION,
                CONFIGURATION,
                PRIMER,
                COMPLETE,
                CONFIGURATION,
                CONFIGURATION,
                PRIMER,
                RESOLVE,
            ],
        );
    });
}

#[test]
fn without_any_style_no_extra_traffic_is_sent() {
    runtime().block_on(async {
        let fixture = style_fixture(ANSWER_PRIMER);
        let (session, key, generation) = open_request_session(&fixture, "").await;
        style_query(&session, &key, generation, resolve_query())
            .await
            .unwrap();
        session.shutdown().await;
        let frames = style_frames(&fixture);
        assert_style_frames(&frames, &[CONFIGURATION, RESOLVE]);
        assert_eq!(
            frames[0]["params"],
            tempest_lsp::inlay_hints::configuration(&Default::default())
        );
    });
}

#[test]
fn hover_and_definition_are_never_primed() {
    runtime().block_on(async {
        let fixture = style_fixture(ANSWER_PRIMER);
        let (session, key, generation) = open_request_session(&fixture, "").await;
        set_style(&session, &key, 2);
        style_query(&session, &key, generation, Query::Hover { byte: 0 })
            .await
            .unwrap();
        style_query(&session, &key, generation, Query::Definitions { byte: 0 })
            .await
            .unwrap();
        session.shutdown().await;
        assert_style_frames(
            &style_frames(&fixture),
            &[
                CONFIGURATION,
                "textDocument/hover",
                "textDocument/definition",
            ],
        );
    });
}

#[test]
fn a_push_for_another_file_never_lands_between_a_primer_and_its_query() {
    runtime().block_on(async {
        // Hold the first primer until an unrelated document notification reaches the peer.
        let fixture = style_fixture(
            r#"if message['params']['textDocument']['uri'].endswith('/request.ts'):
            first_primer = message['id']
        else: send(dict(id=message['id'], result=[]))
    if method == 'textDocument/didOpen' and message['params']['textDocument']['uri'].endswith('/release.ts'):
        send(dict(id=first_primer, result=[]))"#,
        );
        let (session, a, generation) = open_request_session(&fixture, "").await;
        let b = open_style_file(&fixture, &session, "second.ts");
        set_style(&session, &a, 2);
        set_style(&session, &b, 4);
        let a_answer = submit_style_query(&session, &a, generation, completion_query());
        let b_answer = submit_style_query(&session, &b, generation, completion_query());
        open_style_file(&fixture, &session, "release.ts");
        style_answer(a_answer).await.unwrap();
        style_answer(b_answer).await.unwrap();
        session.shutdown().await;
        let frames = style_frames(&fixture);
        assert_style_frames(
            &frames,
            &[
                CONFIGURATION,
                CONFIGURATION,
                PRIMER,
                COMPLETE,
                CONFIGURATION,
                PRIMER,
                COMPLETE,
            ],
        );
        for (index, key, indent) in [(1, &a, 2), (4, &b, 4)] {
            let uri = tempest_lsp::sync::key_to_uri(key).unwrap();
            assert_eq!(
                frames[index]["params"]["settings"]["typescript"]["format"]["indentSize"],
                indent
            );
            assert_eq!(frames[index + 1]["params"]["textDocument"]["uri"], uri);
            assert_eq!(frames[index + 2]["params"]["textDocument"]["uri"], uri);
        }
    });
}

#[test]
fn a_primer_is_enqueued_before_a_later_frame_without_polling_the_task() {
    runtime().block_on(async {
        let fixture = style_fixture(ANSWER_PRIMER);
        let (session, mut events) =
            Session::start(fixture.root.clone(), true, fixture.environment.clone());
        let connection = exit_test_generation(&mut events, 1).await;
        let path = fixture.root.join("primer.ts");
        std::fs::write(&path, "").unwrap();
        let key = DocumentKey::new(path).unwrap();
        let mut styles = super::super::style_sync::StyleSync::default();
        styles.set(key.clone(), Arc::new(example_style(2)));
        let reservation = styles
            .before(&connection, Some(&key), &resolve_query())
            .await
            .unwrap();
        connection
            .router
            .notify("test/barrier", Value::Null)
            .await
            .unwrap();
        drop(reservation);
        session.shutdown().await;
        assert_style_frames(
            &style_frames(&fixture),
            &[CONFIGURATION, CONFIGURATION, PRIMER, "test/barrier"],
        );
    });
}

#[test]
fn a_failed_primer_is_traced_once_per_push_and_does_not_block_queries() {
    runtime().block_on(async {
        let fixture = style_fixture(
            "send(dict(id=message['id'], error=dict(code=-32602, message='primer rejected')))",
        );
        let (session, a, generation) = open_request_session(&fixture, "").await;
        let b = open_style_file(&fixture, &session, "second.ts");
        for indent in [2, 4] {
            for key in [&a, &b] {
                set_style(&session, key, indent);
                style_query(&session, key, generation, resolve_query())
                    .await
                    .unwrap();
            }
            style_query(&session, &a, generation, resolve_query())
                .await
                .unwrap();
        }
        session.shutdown().await;
        let frames = style_frames(&fixture);
        assert_eq!(
            frames
                .iter()
                .filter(|frame| frame["method"] == PRIMER)
                .count(),
            6
        );
        let trace = std::fs::read_to_string(fixture.environment.log.as_ref().unwrap()).unwrap();
        let failures: Vec<_> = trace
            .lines()
            .filter_map(|line| {
                let record: Value = serde_json::from_str(line).unwrap();
                record["client"]
                    .as_str()
                    .filter(|line| line.starts_with("style ensure failed:"))
                    .map(str::to_owned)
            })
            .collect();
        assert_eq!(failures.len(), 2, "{failures:?}");
        assert!(failures.iter().all(|line| line.contains("primer rejected")));
    });
}

#[test]
fn a_primer_that_uses_the_timeout_budget_leaves_no_time_to_send_the_query() {
    runtime().block_on(async {
        let mut fixture = style_fixture(
            "if globals().setdefault('seen_primer', False): send(dict(id=message['id'], result=[]))\n        seen_primer = True",
        );
        fixture.environment.request_timeout = Duration::from_millis(100);
        let (session, key, generation) = open_request_session(&fixture, "").await;
        set_style(&session, &key, 2);
        assert_eq!(
            style_query(&session, &key, generation, resolve_query())
                .await
                .unwrap_err(),
            request_timeout_error()
        );
        style_query(&session, &key, generation, resolve_query())
            .await
            .unwrap();
        session.shutdown().await;
        assert_style_frames(
            &style_frames(&fixture),
            &[CONFIGURATION, CONFIGURATION, PRIMER, PRIMER, RESOLVE],
        );
    });
}

#[test]
fn rust_discovery_uses_the_run_path_and_reaps_rustup_on_quit() {
    use crate::state::run_environment::Resolution;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let login_bin = root.join("login-bin");
    let app_bin = root.join("app-bin");
    let pids = root.join("pids");
    for directory in [&login_bin, &app_bin, &pids] {
        fs::create_dir(directory).unwrap();
    }
    symlink("/usr/bin/false", app_bin.join("rustup")).unwrap();
    let rustup = login_bin.join("rustup");
    fs::write(
        &rustup,
        r#"#!/bin/sh
[ "$1" != warm ] || exit 0
[ "$1" = which ] && [ "$2" = rust-analyzer ] || exit 2
[ "$PATH" = "${0%/*}" ] || exit 3
/bin/sleep 60 &
child=$!
: > "pids/rustup-$$.pid"
wait "$child"
"#,
    )
    .unwrap();
    fs::set_permissions(&rustup, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        std::process::Command::new(rustup)
            .arg("warm")
            .status()
            .unwrap()
            .success()
    );
    let environment = Environment {
        path: app_bin.into_os_string(),
        ..Environment::default()
    };
    let login_path = futures::future::ready(Resolution {
        path: login_bin.into_os_string(),
        used_fallback: false,
    })
    .boxed()
    .shared();

    runtime().block_on(async {
        let (session, _events) = Session::start_rust(
            root,
            true,
            environment,
            Some(login_path),
            Default::default(),
            true,
        );
        let groups = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let groups = recorded_pids(&pids);
                if !groups.is_empty() {
                    break groups;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("rustup never started from the Run PATH");
        assert_eq!(groups.len(), 1);
        assert!(process_group_alive(groups[0]));
        tokio::time::timeout(Duration::from_secs(1), session.shutdown())
            .await
            .expect("quit waited for the rustup probe timeout");
        assert_process_groups_stopped(&groups);
    });
}
