use super::*;
use std::time::Duration;
use tempest_lsp::progress::Token;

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
        let script = include_str!("fake-server.py")
            .replace("LOG_PATH", &serde_json::to_string(&log).unwrap())
            .replace("SILENT_MODE", if silent { "True" } else { "False" });
        for (name, source) in [
            ("typescript-language-server", script.as_str()),
            ("node", "#!/bin/sh\nexit 0\n"),
        ] {
            let path = bin.join(name);
            std::fs::write(&path, source).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let environment = Environment {
            path: bin.into_os_string(),
            log: Some(temp.path().join("trace.jsonl")),
            memory_mb: 768,
        };
        Self {
            temp,
            root,
            environment,
            log,
        }
    }
    pub fn messages(&self) -> Vec<serde_json::Value> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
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
        let command = fixture.root.join("node_modules/.bin/typescript-language-server");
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
        let command=fixture.root.join("node_modules/.bin/typescript-language-server");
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
