use super::*;
use crate::test_support::FakeServer;
use std::{future::Future, path::Path};

fn run(future: impl Future<Output = ()>) {
    run_with_budget(Duration::from_secs(10), future);
}
fn run_with_budget(budget: Duration, future: impl Future<Output = ()>) {
    process_peer_launcher();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(budget, future)
                .await
                .expect("server test timed out");
        });
}
fn options(root: &Path) -> Options {
    let mut options = Options::new(root.into(), "file:///test".into());
    options.memory_limit_mb = 4096;
    options
}
fn found() -> Found {
    Found {
        command: "unused".into(),
        tsserver_path: None,
        forced_tsserver_path: None,
    }
}
async fn handshake_with(capabilities: Value) -> Encoding {
    let (client, mut peer) = FakeServer::pair();
    let (reader, writer) = tokio::io::split(client);
    let (router, _) = Router::start(reader, writer, None);
    let task = tokio::spawn(async move {
        let init = peer.receive().await.unwrap().unwrap();
        assert_eq!(init["method"], "initialize");
        peer.send(json!({"jsonrpc":"2.0","id":init["id"],"result":{"capabilities":capabilities}}))
            .await
            .unwrap();
        assert_eq!(
            peer.receive().await.unwrap().unwrap()["method"],
            "initialized"
        );
        peer
    });
    let (encoding, _) = handshake(&router, &options(Path::new("/test")), &found())
        .await
        .unwrap();
    task.await.unwrap();
    encoding
}
#[test]
fn handshake_uses_utf16_when_server_silent() {
    run(async {
        assert_eq!(handshake_with(json!({})).await, Encoding::Utf16);
    });
}
#[test]
fn handshake_uses_utf8_when_server_picks_it() {
    run(async {
        assert_eq!(
            handshake_with(json!({"positionEncoding":"utf-8"})).await,
            Encoding::Utf8
        );
    });
}
#[test]
fn initialize_advertises_exactly_the_supported_capabilities() {
    assert_eq!(
        initialize_params(&options(Path::new("/test")), &found())["capabilities"],
        json!({
            "general":{"positionEncodings":["utf-8","utf-16"]},
            "textDocument":{
                "synchronization":{"didSave":true},
                "publishDiagnostics":{"versionSupport":true,"tagSupport":{"valueSet":[1,2]}},
                "definition":{"linkSupport":true},
                "hover":{"contentFormat":["markdown","plaintext"]},
                "inlayHint":{},
                "completion":{
                    "completionItem":{
                        "snippetSupport":true,
                        "documentationFormat":["markdown","plaintext"],
                        "deprecatedSupport":true,
                        "tagSupport":{"valueSet":[1]},
                        "labelDetailsSupport":true,
                        "insertReplaceSupport":false
                    },
                    "contextSupport":true
                },
                "signatureHelp":{
                    "signatureInformation":{
                        "documentationFormat":["markdown","plaintext"],
                        "parameterInformation":{"labelOffsetSupport":true},
                        "activeParameterSupport":true
                    },
                    "contextSupport":true
                },
                "typeDefinition":{"linkSupport":true},
                "implementation":{"linkSupport":true},
                "documentHighlight":{},
                "documentSymbol":{"hierarchicalDocumentSymbolSupport":true},
                "references":{},
                "codeAction":{
                    "codeActionLiteralSupport":{"codeActionKind":{"valueSet":[
                        "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                        "refactor.rewrite", "source", "source.organizeImports", "source.fixAll"
                    ]}},
                    "isPreferredSupport":true,
                    "disabledSupport":true,
                    "dataSupport":true,
                    "resolveSupport":{"properties":["edit"]},
                    "honorsChangeAnnotations":true
                },
                "rename":{"prepareSupport":true,"honorsChangeAnnotations":true},
                "formatting":{},
                "callHierarchy":{},
                "rangeFormatting":{}
            },
            "workspace":{
                "symbol":{}, "applyEdit":true,
                "workspaceEdit":{
                    "documentChanges":true, "resourceOperations":["create","rename"],
                    "failureHandling":"undo", "changeAnnotationSupport":{"groupsOnLabel":false}
                },
                "inlayHint":{"refreshSupport":true},
                "fileOperations":{"willRename":true}, "executeCommand":{}
            },
            "window":{"workDoneProgress":true}
        })
    );
}
#[test]
fn initialize_carries_forced_tsserver_path_when_given() {
    let mut server = found();
    server.forced_tsserver_path = Some("/external/TypeScript/lib/tsserver.js".into());
    assert_eq!(
        initialize_params(&options(Path::new("/test")), &server)["initializationOptions"],
        json!({"maxTsServerMemory":4096,"supportsMoveToFileCodeAction":true,"tsserver":{"path":"/external/TypeScript/lib/tsserver.js"}})
    );
    assert!(
        initialize_params(&options(Path::new("/test")), &found())["initializationOptions"]
            .get("tsserver")
            .is_none()
    );
}
#[test]
fn initialize_opts_in_to_move_to_file() {
    assert_eq!(
        initialize_params(&options(Path::new("/test")), &found())["initializationOptions"]["supportsMoveToFileCodeAction"],
        true
    );
}
#[test]
fn initialize_carries_the_tsserver_memory_limit() {
    let mut options = options(Path::new("/test"));
    assert_eq!(
        initialize_params(&options, &found())["initializationOptions"]["maxTsServerMemory"],
        4096
    );
    options.memory_limit_mb = 768;
    assert_eq!(
        initialize_params(&options, &found())["initializationOptions"]["maxTsServerMemory"],
        768
    );
}
#[test]
fn memory_limit_override_must_be_a_positive_number() {
    for input in [
        None,
        Some(""),
        Some("0"),
        Some("-1"),
        Some("no"),
        Some("1.5"),
        Some("4294967296"),
    ] {
        assert_eq!(parse_memory_override(input), None, "{input:?}");
    }
    assert_eq!(parse_memory_override(Some("768")), Some(768));
}

fn received(root: &Path) -> Vec<Value> {
    std::fs::read_to_string(root.join("received.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
fn assert_function_call_setting(message: &Value) {
    assert_eq!(message["method"], "workspace/didChangeConfiguration");
    assert_eq!(
        message["params"],
        json!({"settings":{
            "completions":{"completeFunctionCalls":true},
            "typescript":{"inlayHints":{
                "includeInlayParameterNameHints":"none",
                "includeInlayParameterNameHintsWhenArgumentMatchesName":false,
                "includeInlayVariableTypeHints":false,
                "includeInlayVariableTypeHintsWhenTypeMatchesName":false,
                "includeInlayFunctionParameterTypeHints":false,
                "includeInlayPropertyDeclarationTypeHints":false,
                "includeInlayFunctionLikeReturnTypeHints":false,
                "includeInlayEnumMemberValueHints":false
            }},
            "javascript":{"inlayHints":{
                "includeInlayParameterNameHints":"none",
                "includeInlayParameterNameHintsWhenArgumentMatchesName":false,
                "includeInlayVariableTypeHints":false,
                "includeInlayVariableTypeHintsWhenTypeMatchesName":false,
                "includeInlayFunctionParameterTypeHints":false,
                "includeInlayPropertyDeclarationTypeHints":false,
                "includeInlayFunctionLikeReturnTypeHints":false,
                "includeInlayEnumMemberValueHints":false
            }}
        }})
    );
}
#[test]
fn function_call_setting_is_sent_once_after_initialized_and_before_ready() {
    run(async {
        let handshake_root = tempfile::tempdir().unwrap();
        let found = process_peer(handshake_root.path(), "silent", false);
        let mut child = Command::new(&found.command)
            .current_dir(handshake_root.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let trace: TraceSink = Arc::new(move |record| {
            if let TraceRecord::Message {
                direction: rpc::Direction::Sent,
                message,
            } = record
            {
                log.lock().unwrap().push(message);
            }
        });
        let (router, _) = Router::start(
            child.stdout.take().unwrap(),
            child.stdin.take().unwrap(),
            Some(trace),
        );
        handshake(&router, &options(handshake_root.path()), &found)
            .await
            .unwrap();
        // Returning the capabilities is the boundary before Ready can be published.
        assert_eq!(sent.lock().unwrap().len(), 3);
        assert_function_call_setting(&sent.lock().unwrap()[2]);
        router.close();
        child.kill().await.unwrap();
        child.wait().await.unwrap();

        let root = tempfile::tempdir().unwrap();
        let (mut server, mut events) = Server::start(
            Discovery::Found(process_peer(root.path(), "silent", false)),
            options(root.path()),
        );
        ready(&mut events, server.id(), 1).await;
        // The first request is sent as soon as Ready is observed.
        server
            .connection()
            .unwrap()
            .router
            .request("shutdown", Value::Null)
            .await
            .unwrap();
        let messages = received(root.path());
        assert_eq!(
            messages
                .iter()
                .map(|message| message["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "initialize",
                "initialized",
                "workspace/didChangeConfiguration",
                "shutdown"
            ]
        );
        assert_function_call_setting(&messages[2]);
        server.shutdown().await;
    });
}
#[test]
fn function_call_setting_is_sent_again_for_the_second_generation() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let (mut server, mut events) = Server::start(
            Discovery::Found(process_peer(root.path(), "silent", false)),
            options(root.path()),
        );
        for generation in 1..=2 {
            ready(&mut events, server.id(), generation).await;
            assert!(matches!(
                next_protocol_event(&mut events).await.unwrap(),
                Event::TypeScriptVersion { .. }
            ));
            let connection = server.connection().unwrap();
            connection
                .router
                .request("shutdown", Value::Null)
                .await
                .unwrap();
            if generation == 1 {
                connection
                    .router
                    .notify("test/crash", json!({}))
                    .await
                    .unwrap();
            }
        }
        server.shutdown().await;
        let messages = received(root.path());
        let generations: Vec<_> = messages
            .split(|message| message["method"] == "initialize")
            .skip(1)
            .collect();
        assert_eq!(generations.len(), 2);
        for generation in generations {
            assert_eq!(generation[0]["method"], "initialized");
            assert_function_call_setting(&generation[1]);
            assert_eq!(generation[2]["method"], "shutdown");
            assert_eq!(
                generation
                    .iter()
                    .filter(|message| message["method"] == "workspace/didChangeConfiguration")
                    .count(),
                1
            );
        }
    });
}
#[test]
fn a_failed_configuration_notification_fails_the_handshake() {
    use std::{
        pin::Pin,
        task::{Context, Poll},
    };
    use tokio::io::AsyncWrite;
    struct FailConfiguration(tokio::process::ChildStdin);
    impl AsyncWrite for FailConfiguration {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            if bytes
                .windows(b"workspace/didChangeConfiguration".len())
                .any(|window| window == b"workspace/didChangeConfiguration")
            {
                return Poll::Ready(Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "configuration send failed",
                )));
            }
            Pin::new(&mut self.0).poll_write(cx, bytes)
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.0).poll_flush(cx)
        }
        fn poll_shutdown(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.0).poll_shutdown(cx)
        }
    }
    run(async {
        let root = tempfile::tempdir().unwrap();
        let found = process_peer(root.path(), "silent", false);
        let mut child = Command::new(&found.command)
            .current_dir(root.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let trace: TraceSink = Arc::new(move |record| {
            if let TraceRecord::Message {
                direction: rpc::Direction::Sent,
                message,
            } = record
            {
                log.lock().unwrap().push(message);
            }
        });
        let (router, _) = Router::start(
            child.stdout.take().unwrap(),
            FailConfiguration(child.stdin.take().unwrap()),
            Some(trace),
        );
        let error = handshake(&router, &options(root.path()), &found)
            .await
            .unwrap_err();
        assert!(
            matches!(error, rpc::Error::Transport(ref message) if message.contains("configuration send failed")),
            "{error:?}"
        );
        assert_eq!(
            sent.lock()
                .unwrap()
                .iter()
                .map(|message| message["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["initialize", "initialized"]
        );
        child.kill().await.unwrap();
        child.wait().await.unwrap();
    });
}

// A real subprocess with framed stdio; no Node installation is needed for these tests.
fn process_peer(root: &Path, encoding: &str, flood: bool) -> Found {
    write_process_peer(root, encoding, flood);
    Found {
        command: process_peer_launcher(),
        tsserver_path: None,
        forced_tsserver_path: None,
    }
}

#[cfg(target_os = "macos")]
#[test]
fn language_server_does_not_inherit_a_foreign_descriptor() {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    run(async {
        let root = tempfile::tempdir().unwrap();
        let peer = process_peer(root.path(), "silent", false);
        let script = process_peer_source(root.path());
        let source = std::fs::read_to_string(&script).unwrap();
        std::fs::write(
            script,
            format!(
                "import os, json\nwith open('descriptors.json', 'w') as out:\n    json.dump(os.listdir('/dev/fd'), out)\n{source}"
            ),
        )
        .unwrap();

        let (reader, _writer) = std::io::pipe().unwrap();
        // F_DUPFD leaves CLOEXEC clear. A high number keeps the peer's own
        // descriptor operations away from this slot.
        let raw = unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_DUPFD, 64) };
        assert!(
            raw >= 0,
            "duplicate foreign fd: {}",
            std::io::Error::last_os_error()
        );
        let foreign = unsafe { OwnedFd::from_raw_fd(raw) };

        let (mut server, mut events) = Server::start(Discovery::Found(peer), options(root.path()));
        ready(&mut events, server.id(), 1).await;
        let descriptors: Vec<String> =
            serde_json::from_slice(&std::fs::read(root.path().join("descriptors.json")).unwrap())
                .unwrap();
        server.shutdown().await;

        for expected in ["0", "1", "2"] {
            assert!(
                descriptors.iter().any(|fd| fd == expected),
                "{descriptors:?}"
            );
        }
        let number = foreign.as_raw_fd().to_string();
        assert!(
            !descriptors.contains(&number),
            "language-server child inherited fd {number}: {descriptors:?}"
        );
    });
}

#[cfg(target_os = "macos")]
#[test]
fn rust_cargo_group_spawned_after_the_last_snapshot_is_reaped() {
    use std::os::unix::process::ExitStatusExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new("/usr/bin/python3");
        command.current_dir(root.path()).arg("-c").arg(
            r#"
import subprocess, sys
sys.stdin.buffer.read(1)
cargo = subprocess.Popen(
    ["/bin/sleep", "30"],
    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    start_new_session=True,
)
print(cargo.pid, flush=True)
sys.stdin.buffer.read(1)
"#,
        );
        let (mut child, mut stdin, stdout, _stderr) = spawn_server(command).unwrap();
        child.separate_groups = Some(Default::default());
        let server = child.id().unwrap();
        // Take the final snapshot before the peer is allowed to start Cargo.
        child.remember_descendants();
        stdin.write_all(b"c").await.unwrap();
        let cargo: libc::pid_t = BufReader::new(stdout)
            .lines()
            .next_line()
            .await
            .unwrap()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::getpgid(cargo) }, cargo);
        assert_eq!(
            unsafe { libc::kill(server as libc::pid_t, libc::SIGKILL) },
            0
        );
        // Wait for the kernel to orphan Cargo without polling the sampler.
        while !ServerChild::has_exited(server).unwrap() {
            child.exited.recv().await.unwrap();
        }
        assert_eq!(unsafe { libc::killpg(cargo, 0) }, 0);
        let status = child.wait().await.unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        let survived = unsafe { libc::killpg(cargo, 0) } == 0;
        if survived {
            unsafe { libc::killpg(cargo, libc::SIGKILL) };
        }
        assert!(
            !survived,
            "the unsampled Cargo group survived server cleanup"
        );
    });
}

fn process_peer_launcher() -> PathBuf {
    use std::{io::Write, os::unix::fs::PermissionsExt, sync::OnceLock, time::Instant};

    static DIRECTORY: OnceLock<tempfile::TempDir> = OnceLock::new();
    let directory = DIRECTORY.get_or_init(|| {
        let directory = tempfile::Builder::new()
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
            exec /usr/bin/python3 -B ./server.py \"$@\"\n",
            )
            .unwrap();
        staged
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o500))
            .unwrap();
        staged.persist(&launcher).unwrap();

        // Pay the first execution cost before the peer's protocol watchdog starts.
        let started = Instant::now();
        let mut child = std::process::Command::new(&launcher)
            .arg("--warm-launcher")
            .current_dir(directory.path())
            .spawn()
            .unwrap();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "server launcher warm-up failed: {status}");
                break;
            }
            if started.elapsed() >= Duration::from_secs(60) {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("server launcher warm-up timed out");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        directory
    });
    directory.path().join("server")
}

fn process_peer_source(root: &Path) -> PathBuf {
    root.join("server.py")
}

fn write_process_peer(root: &Path, encoding: &str, flood: bool) -> PathBuf {
    let path = process_peer_source(root);
    std::fs::write(
        root.join("config.json"),
        json!({"encoding":encoding,"flood":flood}).to_string(),
    )
    .unwrap();
    std::fs::write(&path, r#"import sys, json, os, time
config = json.load(open('config.json'))
open('pid', 'w').write(str(os.getpid()))
def send(message):
    body = json.dumps(message).encode()
    sys.stdout.buffer.write(('Content-Length: %d\r\n\r\n' % len(body)).encode() + body)
    sys.stdout.buffer.flush()
while True:
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            time.sleep(30)
            sys.exit(0)
        if line == b'\r\n': break
        if line.lower().startswith(b'content-length:'): length = int(line.split(b':')[1])
    message = json.loads(sys.stdin.buffer.read(length))
    with open('received.jsonl', 'a') as log: log.write(json.dumps(message) + '\n')
    method = message.get('method')
    if method == 'initialize':
        if config['flood']:
            sys.stderr.buffer.write(b'x' * (2 * 1024 * 1024))
            sys.stderr.buffer.flush()
        if config['encoding'] == 'never': continue
        caps = {} if config['encoding'] == 'silent' else {'positionEncoding':config['encoding']}
        send({'jsonrpc':'2.0','id':message['id'],'result':{'capabilities':caps}})
    elif method == 'initialized':
        send({'jsonrpc':'2.0','method':'$/typescriptVersion','params':{'version':'5.9.3','source':'user-setting'}})
    elif method == 'test/crash': sys.exit(7)
    elif method == 'test/progress':
        send({'jsonrpc':'2.0','id':'create','method':'window/workDoneProgress/create','params':{'token':'load'}})
        send({'jsonrpc':'2.0','method':'$/progress','params':{'token':'load','value':{'kind':'begin','title':'Loading project','percentage':10}}})
    elif method in ['textDocument/didOpen', 'textDocument/didChange']:
        document = message['params']['textDocument']
        send({'jsonrpc':'2.0','method':'textDocument/publishDiagnostics','params':{'uri':document['uri'],'version':document['version'],'diagnostics':[{'range':{'start':{'line':0,'character':0},'end':{'line':0,'character':1}},'severity':1,'message':'Scripted diagnostic'}]}})
    elif method == 'textDocument/didClose':
        send({'jsonrpc':'2.0','method':'textDocument/publishDiagnostics','params':{'uri':message['params']['textDocument']['uri'],'diagnostics':[]}})
    elif method == 'shutdown': send({'jsonrpc':'2.0','id':message['id'],'result':None})
    elif method == 'exit':
        open('exited', 'w').write('yes')
        sys.exit(0)
"#).unwrap();
    path
}
async fn ready(events: &mut mpsc::UnboundedReceiver<Event>, id: ServerId, generation: u64) {
    assert_eq!(
        next_protocol_event(events).await.unwrap(),
        Event::State {
            server: id,
            state: State::Starting
        }
    );
    assert_eq!(
        next_protocol_event(events).await.unwrap(),
        Event::State {
            server: id,
            state: State::Ready {
                encoding: Encoding::Utf16,
                generation
            }
        }
    );
}
#[test]
fn shared_launcher_is_one_file_for_every_peer() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    run(async {
        let first_root = tempfile::tempdir().unwrap();
        let second_root = tempfile::tempdir().unwrap();
        let first = process_peer(first_root.path(), "silent", false);
        let first_file = std::fs::File::open(&first.command).unwrap();
        let first_id = first_file.metadata().unwrap();
        let second = process_peer(second_root.path(), "silent", false);
        let second_id = std::fs::metadata(&second.command).unwrap();
        assert_eq!(
            (first_id.dev(), first_id.ino()),
            (second_id.dev(), second_id.ino()),
            "trusted peers must share the launcher inode"
        );
        let setup = first.command.parent().unwrap();
        assert_eq!(
            setup.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::read_to_string(setup.join("warm-starts")).unwrap(),
            "ready\n"
        );

        for (root, peer, label) in [
            (first_root.path(), first, "first peer"),
            (second_root.path(), second, "second peer"),
        ] {
            let path = process_peer_source(root);
            let source = std::fs::read_to_string(&path).unwrap();
            std::fs::write(
                path,
                format!("open('source-ran', 'w').write({label:?})\n{source}"),
            )
            .unwrap();
            let (mut server, mut events) = Server::start(Discovery::Found(peer), options(root));
            ready(&mut events, server.id(), 1).await;
            assert_eq!(
                std::fs::read_to_string(root.join("source-ran")).unwrap(),
                label
            );
            server.shutdown().await;
        }
    });
}

#[test]
fn state_goes_starting_then_ready() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let (mut server, mut events) = Server::start(
            Discovery::Found(process_peer(root.path(), "silent", false)),
            options(root.path()),
        );
        ready(&mut events, server.id(), 1).await;
        assert_eq!(server.connection().unwrap().encoding, Encoding::Utf16);
        assert_eq!(
            next_protocol_event(&mut events).await.unwrap(),
            Event::TypeScriptVersion {
                server: server.id(),
                params: json!({"version":"5.9.3","source":"user-setting"})
            }
        );
        server.shutdown().await;
    });
}
#[test]
fn crash_restarts_once_then_stays_stopped() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let (mut server, mut events) = Server::start(
            Discovery::Found(process_peer(root.path(), "silent", false)),
            options(root.path()),
        );
        for generation in 1..=2 {
            ready(&mut events, server.id(), generation).await;
            assert!(matches!(
                next_protocol_event(&mut events).await.unwrap(),
                Event::TypeScriptVersion { .. }
            ));
            server
                .connection()
                .unwrap()
                .router
                .notify("test/crash", json!({}))
                .await
                .unwrap();
        }
        assert!(matches!(
            next_protocol_event(&mut events).await.unwrap(),
            Event::State {
                state: State::Stopped(_),
                ..
            }
        ));
        assert!(
            events.recv().await.is_none(),
            "a third server must not start"
        );
        assert!(server.connection().is_none());
        server.shutdown().await;
    });
}
#[test]
fn shutdown_sends_shutdown_then_exit() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let (mut server, mut events) = Server::start(
            Discovery::Found(process_peer(root.path(), "silent", false)),
            options(root.path()),
        );
        ready(&mut events, server.id(), 1).await;
        server.shutdown().await;
        let messages: Vec<Value> = std::fs::read_to_string(root.path().join("received.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            messages
                .iter()
                .map(|m| m["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "initialize",
                "initialized",
                "workspace/didChangeConfiguration",
                "shutdown",
                "exit"
            ]
        );
        assert!(root.path().join("exited").exists());
        assert!(server.connection().is_none());
    });
}
#[test]
fn stderr_flood_does_not_block_the_server() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let bytes = Arc::new(AtomicU64::new(0));
        let mut opts = options(root.path());
        let seen = bytes.clone();
        opts.trace = Some(Arc::new(move |record| {
            if let TraceRecord::Stderr(text) = record {
                seen.fetch_add(text.len() as u64, Ordering::Relaxed);
            }
        }));
        let (mut server, mut events) = Server::start(
            Discovery::Found(process_peer(root.path(), "silent", true)),
            opts,
        );
        ready(&mut events, server.id(), 1).await;
        assert_eq!(bytes.load(Ordering::Relaxed), 2 * 1024 * 1024);
        server.shutdown().await;
    });
}
fn alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}
#[test]
fn trusted_tsserver_path_reaches_initialization_options_without_safe_mode() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let selected = root.path().join("selected/lib/tsserver.js");
        let mut found = process_peer(root.path(), "silent", false);
        found.tsserver_path = Some(selected.clone());
        let options = options(root.path());
        let command = launch_command(&found, &options.root, &options.path).unwrap();
        assert_eq!(command.as_std().get_program(), found.command.as_os_str());
        assert_eq!(command.as_std().get_current_dir(), Some(root.path()));
        let (mut server, mut events) = Server::start(Discovery::Found(found), options);
        let ready = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(event) = events.recv().await {
                if let Event::State { state, .. } = event {
                    match state {
                        State::Ready { .. } => return true,
                        State::NotFound(_) | State::Stopped(_) => return false,
                        State::Starting => (),
                    }
                }
            }
            false
        })
        .await;
        server.shutdown().await;
        let pid = std::fs::read_to_string(root.path().join("pid")).unwrap();
        assert!(!alive(pid.parse().unwrap()));
        assert!(
            ready.unwrap(),
            "trusted initialization needs no package version check"
        );
        let messages = std::fs::read_to_string(root.path().join("received.jsonl")).unwrap();
        let init: Value = serde_json::from_str(messages.lines().next().unwrap()).unwrap();
        assert_eq!(init["method"], "initialize");
        assert_eq!(
            init["params"]["initializationOptions"]["tsserver"]["path"],
            json!(selected)
        );
    });
}

#[test]
fn dropping_the_handle_kills_the_child() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let (server, mut events) = Server::start(
            Discovery::Found(process_peer(root.path(), "silent", false)),
            options(root.path()),
        );
        ready(&mut events, server.id(), 1).await;
        let connection = server.connection().unwrap();
        let pid = connection.process_id;
        assert!(alive(pid));
        drop(server);
        for _ in 0..100 {
            if !alive(pid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let survived = alive(pid);
        if survived {
            let _ = std::process::Command::new("kill")
                .args(["-9", &pid.to_string()])
                .status();
        }
        assert!(!survived, "child survives handle drop");
        assert!(
            connection
                .router
                .request("anything", Value::Null)
                .await
                .is_err()
        );
    });
}
#[test]
fn not_found_and_shutdown_before_ready_do_not_restart() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let (mut server, mut events) =
            Server::start(Discovery::NotFound("missing".into()), options(root.path()));
        assert_eq!(
            events.recv().await.unwrap(),
            Event::State {
                server: server.id(),
                state: State::NotFound("missing".into())
            }
        );
        server.shutdown().await;
        let (mut server, mut events) = Server::start(
            Discovery::Found(process_peer(root.path(), "never", false)),
            options(root.path()),
        );
        assert!(matches!(
            events.recv().await.unwrap(),
            Event::State {
                state: State::Starting,
                ..
            }
        ));
        let pid = loop {
            if root.path().join("pid").exists() {
                let pid = std::fs::read_to_string(root.path().join("pid")).unwrap();
                if !pid.is_empty() {
                    break pid;
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let pid: u32 = pid.parse().unwrap();
        server.shutdown().await;
        assert!(!alive(pid));
        assert!(matches!(
            events.recv().await.unwrap(),
            Event::State {
                state: State::Stopped(_),
                ..
            }
        ));
        assert!(events.recv().await.is_none());
    });
}

#[test]
fn server_stop_closes_open_progress() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let (mut server, mut events) = Server::start(
            Discovery::Found(process_peer(root.path(), "silent", false)),
            options(root.path()),
        );
        ready(&mut events, server.id(), 1).await;
        assert!(matches!(
            next_protocol_event(&mut events).await.unwrap(),
            Event::TypeScriptVersion { .. }
        ));
        server
            .connection()
            .unwrap()
            .router
            .notify("test/progress", Value::Null)
            .await
            .unwrap();
        let Event::Progress(mut progress) = next_protocol_event(&mut events).await.unwrap() else {
            panic!("expected progress begin")
        };
        assert_eq!(progress.server, server.id());
        assert_eq!(progress.title, "Loading project");
        assert!(!progress.done);
        server
            .connection()
            .unwrap()
            .router
            .notify("test/crash", Value::Null)
            .await
            .unwrap();
        progress.done = true;
        assert_eq!(
            next_protocol_event(&mut events).await.unwrap(),
            Event::Progress(progress)
        );
        ready(&mut events, server.id(), 2).await;
        server.shutdown().await;
    });
}

#[test]
fn two_servers_on_one_document_both_get_sync_and_diagnostics_stay_tagged_by_server() {
    use crate::sync::{Documents, key_to_uri};
    use tempest_project::DocumentKey;
    use tempest_text::{Buffer, Change, SelectionSet, Transaction};
    run(async {
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join("tiếng shared.ts");
        let mut buffer = Buffer::new("a😀\n");
        std::fs::write(&path, buffer.to_string()).unwrap();
        let key = DocumentKey::new(path).unwrap();
        let uri = key_to_uri(&key).unwrap();
        let roots = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let mut servers = Vec::new();
        let mut receivers = Vec::new();
        let mut documents = Vec::new();
        for root in &roots {
            let (server, mut events) = Server::start(
                Discovery::Found(process_peer(root.path(), "silent", false)),
                options(root.path()),
            );
            ready(&mut events, server.id(), 1).await;
            assert!(matches!(
                next_protocol_event(&mut events).await.unwrap(),
                Event::TypeScriptVersion { .. }
            ));
            let mut docs = Documents::new(server.id());
            docs.ready(server.connection().unwrap()).await.unwrap();
            docs.open(key.clone(), "typescript", buffer.clone())
                .await
                .unwrap();
            let Event::Diagnostics(batch) = next_protocol_event(&mut events).await.unwrap() else {
                panic!("expected open diagnostics");
            };
            assert_eq!(batch.server, server.id());
            assert_eq!(batch.uri, uri);
            assert_eq!(batch.version, docs.version(&key));
            assert_eq!(batch.diagnostics.len(), 1);
            servers.push(server);
            receivers.push(events);
            documents.push(docs);
        }
        assert_ne!(servers[0].id(), servers[1].id());
        let record = Transaction::new(
            vec![Change::new(1..5, "tiếng")],
            SelectionSet::caret(0),
            SelectionSet::caret(0),
        )
        .apply(&mut buffer, &mut SelectionSet::caret(0))
        .unwrap();
        for index in 0..2 {
            let version = documents[index].change(&key, &record).await.unwrap();
            let Event::Diagnostics(batch) =
                next_protocol_event(&mut receivers[index]).await.unwrap()
            else {
                panic!("expected change diagnostics");
            };
            assert_eq!(batch.server, servers[index].id());
            assert_eq!(batch.uri, uri);
            assert_eq!(batch.version, Some(version));
            assert_eq!(
                documents[index].buffer(&key).unwrap().to_string(),
                buffer.to_string()
            );
            documents[index].save(&key).await.unwrap();
            documents[index].close(&key).await.unwrap();
            let Event::Diagnostics(batch) =
                next_protocol_event(&mut receivers[index]).await.unwrap()
            else {
                panic!("expected close diagnostics");
            };
            assert_eq!(batch.server, servers[index].id());
            assert!(batch.diagnostics.is_empty());
            servers[index].shutdown().await;
            let messages: Vec<Value> =
                std::fs::read_to_string(roots[index].path().join("received.jsonl"))
                    .unwrap()
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect();
            let sync: Vec<_> = messages
                .iter()
                .filter(|message| {
                    message["method"]
                        .as_str()
                        .is_some_and(|method| method.starts_with("textDocument/"))
                })
                .collect();
            assert_eq!(
                sync.iter()
                    .map(|message| message["method"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                [
                    "textDocument/didOpen",
                    "textDocument/didChange",
                    "textDocument/didSave",
                    "textDocument/didClose"
                ]
            );
            assert!(
                sync.iter()
                    .all(|message| message["params"]["textDocument"]["uri"] == uri)
            );
            assert_eq!(sync[0]["params"]["textDocument"]["text"], "a😀\n");
            assert_eq!(
                sync[1]["params"]["contentChanges"],
                json!([{"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":3}},"text":"tiếng"}])
            );
        }
    });
}
#[test]
fn handshake_rejects_an_unsupported_position_encoding() {
    run(async {
        let (client, mut peer) = FakeServer::pair();
        let (reader, writer) = tokio::io::split(client);
        let (router, _) = Router::start(reader, writer, None);
        let handshake = tokio::spawn(async move {
            handshake(&router, &options(Path::new("/test")), &found()).await
        });
        let init = peer.receive().await.unwrap().unwrap();
        peer.send(json!({"jsonrpc":"2.0","id":init["id"],"result":{"capabilities":{"positionEncoding":"utf-32"}}}))
            .await
            .unwrap();
        assert!(matches!(
            handshake.await.unwrap(),
            Err(rpc::Error::Protocol(message)) if message.contains("utf-32")
        ));
        assert!(
            !matches!(peer.receive().await, Ok(Some(message)) if message["method"] == "initialized"),
            "initialized must not follow a rejected handshake"
        );
    });
}

#[test]
fn untrusted_launch_excludes_project_interpreters_and_relative_path() {
    use std::os::unix::fs::PermissionsExt;
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let tools = project.join("tools");
        let external = temp.path().join("external");
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::create_dir_all(&external).unwrap();
        let marker = project.join("executed");
        let fake = tools.join("node");
        std::fs::write(&fake, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let node = std::process::Command::new("which")
            .arg("node")
            .output()
            .unwrap();
        let node = PathBuf::from(String::from_utf8(node.stdout).unwrap().trim())
            .canonicalize()
            .unwrap();
        std::os::unix::fs::symlink(node, external.join("node")).unwrap();
        let script = external.join("typescript-language-server");
        std::fs::write(&script, "#!/usr/bin/env node\nconsole.log(JSON.stringify({cwd:process.cwd(),path:process.env.PATH}));\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths([
            PathBuf::from("tools"),
            tools,
            external.clone(),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ])
        .unwrap();
        let found = Found {
            command: script,
            tsserver_path: None,
            forced_tsserver_path: Some(external.join("tsserver.js")),
        };
        let output = launch_command(&found, &project, &path)
            .unwrap()
            .output()
            .await
            .unwrap();
        assert!(!marker.exists(), "project-owned node executed");
        assert!(output.status.success());
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(
            !Path::new(result["cwd"].as_str().unwrap())
                .starts_with(project.canonicalize().unwrap())
        );
        for entry in std::env::split_paths(std::ffi::OsStr::new(result["path"].as_str().unwrap())) {
            assert!(entry.is_absolute());
            assert!(!entry.starts_with(project.canonicalize().unwrap()));
        }
    });
}

fn check_untrusted_typescript_verification(source: &str) {
    let budget = Duration::from_secs(if source == "missing" { 20 } else { 10 });
    run_with_budget(budget, async {
        let external = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let path = write_process_peer(external.path(), "silent", false);
        let mut script = std::fs::read_to_string(&path).unwrap();
        script = script.replace("'source':'user-setting'", &format!("'source':'{source}'"));
        if source == "missing" {
            script = script.replace("send({'jsonrpc':'2.0','method':'$/typescriptVersion','params':{'version':'5.9.3','source':'missing'}})", "pass");
        }
        std::fs::write(&path, script).unwrap();
        let lib = external.path().join("typescript/lib");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join("tsserver.js"), "").unwrap();
        std::fs::write(
            lib.parent().unwrap().join("package.json"),
            r#"{"version":"5.9.3"}"#,
        )
        .unwrap();
        let peer = Found {
            command: path,
            tsserver_path: None,
            forced_tsserver_path: Some(lib.join("tsserver.js")),
        };
        link_python_node(external.path());
        let mut opts = options(project.path());
        opts.path =
            std::env::join_paths([external.path(), Path::new("/usr/bin"), Path::new("/bin")])
                .unwrap();
        let (mut server, mut events) = Server::start(Discovery::Found(peer), opts);
        let outcome = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                if let Event::State { state, .. } = events.recv().await.unwrap() {
                    match state {
                        State::Ready { .. } => break true,
                        State::Stopped(_) => break false,
                        _ => (),
                    }
                }
            }
        })
        .await
        .unwrap();
        server.shutdown().await;
        assert_eq!(
            outcome,
            source == "user-setting",
            "reported source {source}"
        );
    });
}

fn link_python_node(external: &Path) {
    std::os::unix::fs::symlink("/usr/bin/python3", external.join("node")).unwrap();
}

#[test]
fn forced_peers_execute_the_same_installed_interpreter() {
    use std::os::unix::fs::MetadataExt;

    run(async {
        let project = tempfile::tempdir().unwrap();
        let first_root = tempfile::tempdir().unwrap();
        let second_root = tempfile::tempdir().unwrap();
        let mut executables = Vec::new();
        for (external, label) in [
            (first_root.path(), "first peer"),
            (second_root.path(), "second peer"),
        ] {
            link_python_node(external);
            let path = process_peer_source(external);
            std::fs::write(
                &path,
                format!("import os\nprint({label:?})\nprint(os.getcwd())\n"),
            )
            .unwrap();
            let found = Found {
                command: path,
                tsserver_path: None,
                forced_tsserver_path: Some(external.join("tsserver.js")),
            };
            let mut cmd = launch_command(&found, project.path(), external.as_os_str()).unwrap();
            let metadata = std::fs::metadata(cmd.as_std().get_program()).unwrap();
            executables.push((metadata.dev(), metadata.ino()));
            let output = cmd.kill_on_drop(true).output().await.unwrap();
            assert!(output.status.success());
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                format!("{label}\n{}\n", external.canonicalize().unwrap().display())
            );
        }
        assert_eq!(
            executables[0], executables[1],
            "forced peers must share the interpreter inode"
        );
        let installed = std::fs::metadata("/usr/bin/python3").unwrap();
        assert_eq!(executables[0], (installed.dev(), installed.ino()));
    });
}

#[test]
fn untrusted_server_rejects_unverified_typescript_before_ready() {
    check_untrusted_typescript_verification("workspace");
}
#[test]
fn untrusted_server_accepts_verified_typescript_before_ready() {
    check_untrusted_typescript_verification("user-setting");
}
#[test]
fn untrusted_server_stops_when_typescript_verification_is_missing() {
    check_untrusted_typescript_verification("missing");
}

#[test]
fn server_cleanup_kills_descendants_on_drop_shutdown_and_restart() {
    run(async {
        for action in ["drop", "shutdown", "restart"] {
            let root = tempfile::tempdir().unwrap();
            let peer = process_peer(root.path(), "silent", false);
            let path = process_peer_source(root.path());
            let script = std::fs::read_to_string(&path).unwrap().replace("config = json.load", "import subprocess\ndescendant = subprocess.Popen(['/bin/sleep', '60'])\nwith open('descendants', 'a') as out: out.write(str(descendant.pid) + '\\n')\nconfig = json.load");
            std::fs::write(&path, script).unwrap();
            let (mut server, mut events) =
                Server::start(Discovery::Found(peer), options(root.path()));
            ready(&mut events, server.id(), 1).await;
            if action == "restart" {
                server
                    .connection()
                    .unwrap()
                    .router
                    .notify("test/crash", Value::Null)
                    .await
                    .unwrap();
                loop {
                    if matches!(
                        events.recv().await.unwrap(),
                        Event::State {
                            state: State::Ready { generation: 2, .. },
                            ..
                        }
                    ) {
                        break;
                    }
                }
            }
            if action != "drop" {
                server.shutdown().await;
            }
            drop(server);
            let pids: Vec<u32> = std::fs::read_to_string(root.path().join("descendants"))
                .unwrap()
                .lines()
                .map(|line| line.parse().unwrap())
                .collect();
            for _ in 0..100 {
                if pids.iter().all(|&pid| !alive(pid)) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let survivors: Vec<_> = pids.into_iter().filter(|&pid| alive(pid)).collect();
            for pid in &survivors {
                let _ = std::process::Command::new("kill")
                    .args(["-9", &pid.to_string()])
                    .status();
            }
            assert!(
                survivors.is_empty(),
                "descendants survived {action}: {survivors:?}"
            );
        }
    });
}

#[test]
fn ready_connection_carries_the_server_capabilities() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let peer = process_peer(root.path(), "silent", false);
        let path = process_peer_source(root.path());
        let script = std::fs::read_to_string(&path).unwrap().replace(
            "caps = {} if config['encoding'] == 'silent' else {'positionEncoding':config['encoding']}",
            "caps = {'hoverProvider': True}",
        );
        std::fs::write(&path, script).unwrap();
        let (mut server, mut events) = Server::start(Discovery::Found(peer), options(root.path()));
        ready(&mut events, server.id(), 1).await;
        let capabilities = server.connection().unwrap().capabilities;
        assert!(capabilities.hover);
        assert!(!capabilities.implementation);
        server.shutdown().await;
    });
}

#[test]
fn inlay_hint_refresh_is_acknowledged_and_reported_by_the_lifecycle() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let peer = process_peer(root.path(), "silent", false);
        let path = process_peer_source(root.path());
        let source = std::fs::read_to_string(&path).unwrap().replace(
            "    elif method == 'test/crash':",
            r#"    elif method == 'test/refresh':
        send({'jsonrpc':'2.0','id':'refresh','method':'workspace/inlayHint/refresh'})
    elif message.get('id') == 'refresh':
        send({'jsonrpc':'2.0','method':'test/refreshReply','params':message})
    elif method == 'test/crash':"#,
        );
        std::fs::write(path, source).unwrap();
        let (mut server, mut events) = Server::start(Discovery::Found(peer), options(root.path()));
        ready(&mut events, server.id(), 1).await;
        server
            .connection()
            .unwrap()
            .router
            .notify("test/refresh", Value::Null)
            .await
            .unwrap();
        let mut refresh = None;
        let reply = loop {
            match events.recv().await.unwrap() {
                Event::InlayHintRefresh { server } => refresh = Some(server),
                Event::Notification { method, params, .. } if method == "test/refreshReply" => {
                    break params;
                }
                _ => (),
            }
        };
        server.shutdown().await;
        assert_eq!(reply, json!({"jsonrpc":"2.0","id":"refresh","result":null}));
        assert_eq!(refresh, Some(server.id()));
    });
}

#[test]
fn auto_sends_no_memory_option() {
    let mut options = options(Path::new("/test"));
    options.memory_limit_mb = 0;
    let mut found = found();
    found.forced_tsserver_path = Some("/external/TypeScript/lib/tsserver.js".into());
    assert_eq!(
        initialize_params(&options, &found)["initializationOptions"],
        json!({"supportsMoveToFileCodeAction":true,"tsserver":{"path":"/external/TypeScript/lib/tsserver.js"}})
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_ready_server_reports_its_group_memory_and_stops_when_it_ends() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let peer = process_peer(root.path(), "silent", false);
        let script = process_peer_source(root.path());
        let source = std::fs::read_to_string(&script).unwrap();
        std::fs::write(
            script,
            format!(
                "import subprocess\nchild = subprocess.Popen(['/bin/sleep', '60'], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n{source}"
            ),
        )
        .unwrap();
        let (mut server, mut events) = Server::start(Discovery::Found(peer), options(root.path()));
        let mut previous_pid = None;
        for generation in 1..=2 {
            let mut starting = false;
            loop {
                match events.recv().await.unwrap() {
                    Event::State {
                        state: State::Starting,
                        ..
                    } => starting = true,
                    Event::State {
                        state:
                            State::Ready {
                                generation: ready, ..
                            },
                        ..
                    } if ready == generation => break,
                    Event::Memory { sample, .. } => {
                        assert!(!starting, "sample before Ready");
                        assert_eq!(Some(sample.leader), previous_pid);
                    }
                    _ => (),
                }
            }
            let connection = server.connection().unwrap();
            assert_ne!(Some(connection.process_id), previous_pid);
            loop {
                if let Event::Memory { server: id, sample } = events.recv().await.unwrap() {
                    assert_eq!(id, server.id());
                    assert_eq!(sample.leader, connection.process_id);
                    assert!(sample.members.iter().any(|m| m.pid == sample.leader));
                    assert!(sample.largest_child() > 0, "{sample:?}");
                    assert!(sample.total() > 0, "{sample:?}");
                    break;
                }
            }
            if generation == 1 {
                connection
                    .router
                    .notify("test/crash", Value::Null)
                    .await
                    .unwrap();
            }
            previous_pid = Some(connection.process_id);
        }
        server.shutdown().await;
        assert!(server.connection().is_none());
        let mut stopped = false;
        while let Some(event) = events.recv().await {
            match event {
                Event::State {
                    state: State::Stopped(_),
                    ..
                } => stopped = true,
                Event::Memory { .. } => assert!(!stopped, "sample after shutdown"),
                _ => (),
            }
        }
        assert!(stopped);
    });
}

async fn next_protocol_event(events: &mut mpsc::UnboundedReceiver<Event>) -> Option<Event> {
    while let Some(event) = events.recv().await {
        if !matches!(event, Event::Memory { .. }) {
            return Some(event);
        }
    }
    None
}

fn crash_peer(root: &Path, setup: &str, crash: &str) -> Found {
    let peer = process_peer(root, "silent", false);
    let path = process_peer_source(root);
    let source = std::fs::read_to_string(&path)
        .unwrap()
        .replace("    elif method == 'test/crash': sys.exit(7)", crash);
    std::fs::write(path, format!("{setup}{source}")).unwrap();
    peer
}

#[cfg(target_os = "macos")]
fn delayed_abort_peer(root: &Path, include_stderr: bool) -> Found {
    if include_stderr {
        std::fs::write(root.join("exit-stderr"), "").unwrap();
    }
    crash_peer(
        root,
        r#"import os
leader = os.getpid()
ready_read, ready_write = os.pipe()
child = os.fork()
if child == 0:
    os.close(ready_read)
    import json, time
    memory = bytearray(b'x') * (32 * 1024 * 1024)
    os.write(ready_write, b'1')
    os.close(ready_write)
    while os.getppid() == leader:
        time.sleep(0.005)
    time.sleep(0.1)
    message = '[lspserver] [tsclient] [tsserver] Exited. Code: null. Signal: SIGABRT'
    body = json.dumps({'jsonrpc':'2.0','method':'window/logMessage','params':{'type':1,'message':message}}).encode()
    os.write(1, ('Content-Length: %d\r\n\r\n' % len(body)).encode() + body)
    if os.path.exists('exit-stderr'):
        os.write(2, b'Error: tsserver process has exited (exit code: null, signal: SIGABRT). Stopping the server.\n')
    os._exit(0)
os.close(ready_write)
assert os.read(ready_read, 1) == b'1'
os.close(ready_read)
open('memory-child', 'w').write(str(child))
"#,
        "    elif method == 'test/crash': os._exit(1)",
    )
}

#[cfg(target_os = "macos")]
async fn abort_after_sampling(
    root: &Path,
    server: &Server,
    events: &mut mpsc::UnboundedReceiver<Event>,
    limit_mb: u32,
) {
    let connection = server.connection().unwrap();
    let child: u32 = std::fs::read_to_string(root.join("memory-child"))
        .unwrap()
        .parse()
        .unwrap();
    while let Some(event) = events.recv().await {
        if let Event::Memory { sample, .. } = event {
            assert_eq!(sample.leader, connection.process_id);
            let member = sample
                .members
                .iter()
                .find(|member| member.pid == child)
                .unwrap();
            assert!(member.resident_bytes >= 32 * 1024 * 1024, "{sample:?}");
            assert_eq!(
                sample.largest_child() * 100 >= u64::from(limit_mb) * 1024 * 1024 * 60,
                limit_mb == 8,
                "{sample:?} against {limit_mb} MB"
            );
            connection
                .router
                .notify("test/crash", Value::Null)
                .await
                .unwrap();
            return;
        }
    }
    panic!("no memory sample before the abort");
}

async fn next_crash_event(events: &mut mpsc::UnboundedReceiver<Event>) -> Option<Event> {
    loop {
        match events.recv().await {
            Some(
                Event::Memory { .. } | Event::TypeScriptVersion { .. } | Event::Notification { .. },
            ) => (),
            other => return other,
        }
    }
}

async fn expect_out_of_memory(
    server: &Server,
    events: &mut mpsc::UnboundedReceiver<Event>,
    limit_mb: u32,
) {
    assert_eq!(
        next_crash_event(events).await,
        Some(Event::OutOfMemory {
            server: server.id(),
            limit_mb
        })
    );
    assert_eq!(
        events.recv().await,
        Some(Event::State {
            server: server.id(),
            state: State::Stopped("out of memory".into()),
        })
    );
    assert!(server.connection().is_none());
    assert!(events.recv().await.is_none(), "an OOM must never retry");
}

#[cfg(target_os = "macos")]
#[test]
fn an_abort_near_the_limit_stops_without_a_retry_and_reports_out_of_memory() {
    run(async {
        for include_stderr in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let mut opts = options(root.path());
            opts.memory_limit_mb = 8;
            let peer = delayed_abort_peer(root.path(), include_stderr);
            let (mut server, mut events) = Server::start(Discovery::Found(peer), opts);
            ready(&mut events, server.id(), 1).await;
            abort_after_sampling(root.path(), &server, &mut events, 8).await;
            expect_out_of_memory(&server, &mut events, 8).await;
            server.shutdown().await;
        }
    });
}

#[test]
fn a_heap_message_alone_reports_out_of_memory() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let peer = crash_peer(
            root.path(),
            "",
            r#"    elif method == 'test/crash':
        send({'jsonrpc':'2.0','method':'window/logMessage','params':{'type':1,'message':'FATAL ERROR: Reached heap limit Allocation failed - JavaScript heap out of memory'}})
        sys.exit(1)"#,
        );
        let mut opts = options(root.path());
        opts.memory_limit_mb = 0;
        let (mut server, mut events) = Server::start(Discovery::Found(peer), opts);
        ready(&mut events, server.id(), 1).await;
        server
            .connection()
            .unwrap()
            .router
            .notify("test/crash", Value::Null)
            .await
            .unwrap();
        expect_out_of_memory(&server, &mut events, 0).await;
        server.shutdown().await;
    });
}

#[cfg(target_os = "macos")]
#[test]
fn an_abort_far_below_the_limit_restarts_once() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let (mut server, mut events) = Server::start(
            Discovery::Found(delayed_abort_peer(root.path(), true)),
            options(root.path()),
        );
        ready(&mut events, server.id(), 1).await;
        abort_after_sampling(root.path(), &server, &mut events, 4096).await;
        assert_eq!(
            next_crash_event(&mut events).await,
            Some(Event::State {
                server: server.id(),
                state: State::Starting
            })
        );
        assert_eq!(
            next_crash_event(&mut events).await,
            Some(Event::State {
                server: server.id(),
                state: State::Ready {
                    encoding: Encoding::Utf16,
                    generation: 2
                }
            })
        );
        abort_after_sampling(root.path(), &server, &mut events, 4096).await;
        let event = next_crash_event(&mut events).await;
        assert!(
            matches!(
                event,
                Some(Event::State {
                    state: State::Stopped(_),
                    ..
                })
            ),
            "{event:?}"
        );
        assert!(events.recv().await.is_none());
        server.shutdown().await;
    });
}

#[cfg(unix)]
#[test]
fn an_out_of_memory_stop_leaves_no_process_in_the_group() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let peer = crash_peer(
            root.path(),
            r#"import subprocess
child = subprocess.Popen(['/bin/sleep', '60'])
open('sleep-child', 'w').write(str(child.pid))
"#,
            r#"    elif method == 'test/crash':
        print('FATAL ERROR: Ineffective mark-compacts near heap limit', file=sys.stderr, flush=True)
        sys.exit(1)"#,
        );
        let (mut server, mut events) = Server::start(Discovery::Found(peer), options(root.path()));
        ready(&mut events, server.id(), 1).await;
        let connection = server.connection().unwrap();
        let child = std::fs::read_to_string(root.path().join("sleep-child"))
            .unwrap()
            .parse()
            .unwrap();
        assert!(alive(child));
        connection
            .router
            .notify("test/crash", Value::Null)
            .await
            .unwrap();
        let group = connection.process_id as libc::pid_t;
        drop(connection);
        expect_out_of_memory(&server, &mut events, 4096).await;
        assert!(!alive(child));
        assert_eq!(unsafe { libc::killpg(group, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        server.shutdown().await;
    });
}

// Keep the existing TypeScript launch tests on the default launch options.
fn launch_command(found: &Found, root: &Path, path: &std::ffi::OsStr) -> io::Result<Command> {
    let mut options = options(root);
    options.path = path.into();
    super::launch_command(found, &options)
}

#[test]
fn web_css_session() {
    check_web_requests(
        Some(crate::web::ServerKind::Css),
        json!({"provideFormatter": true}),
        json!({"css": {"validate": true}, "scss": {"validate": true}, "less": {"validate": true}}),
        ["scss", "css.validate", "less", "unknown"],
        json!([{"validate": true}, true, {"validate": true}, null, null]),
    );
}

#[test]
fn web_html_session() {
    check_web_requests(
        Some(crate::web::ServerKind::Html),
        json!({"provideFormatter": true}),
        json!({"html": {"validate": {"styles": true, "scripts": true}}, "css": {"validate": true}}),
        ["html", "css", "javascript", "unknown"],
        json!([{"validate": {"styles": true, "scripts": true}}, {"validate": true}, null, null, null]),
    );
}

#[test]
fn web_tailwind_session() {
    let tailwind = json!({"classAttributes": ["class", "className", "ngClass", "class:list"]});
    let editor = json!({"tabSize": 2});
    check_web_requests(
        Some(crate::web::ServerKind::Tailwind),
        json!({}),
        json!({"tailwindCSS": tailwind, "editor": editor}),
        ["editor", "tailwindCSS", "editor.tabSize", "unknown"],
        json!([editor, tailwind, 2, null, null]),
    );
}

#[test]
fn web_requests_remain_unhandled_in_a_typescript_session() {
    check_web_requests(
        None,
        json!({"maxTsServerMemory": 4096, "supportsMoveToFileCodeAction": true}),
        crate::inlay_hints::configuration(&Default::default())["settings"].clone(),
        ["typescript", "javascript", "editor", "unknown"],
        Value::Null,
    );
}

fn check_web_requests(
    kind: Option<crate::web::ServerKind>,
    initialization_options: Value,
    settings: Value,
    sections: [&str; 4],
    configuration_reply: Value,
) {
    run(async move {
        let root = tempfile::tempdir().unwrap();
        let peer = process_peer(root.path(), "silent", false);
        let source = process_peer_source(root.path());
        let script = std::fs::read_to_string(&source).unwrap().replace(
            "    elif method == 'test/crash':",
            r#"    elif method == 'test/webRequests':
        send({'jsonrpc':'2.0','id':'configuration','method':'workspace/configuration','params':message['params']})
        send({'jsonrpc':'2.0','id':'register','method':'client/registerCapability','params':{'registrations':[{'id':'hover','method':'textDocument/hover'}]}})
        send({'jsonrpc':'2.0','id':'unregister','method':'client/unregisterCapability','params':{'unregisterations':[{'id':'hover','method':'textDocument/hover'}]}})
    elif message.get('id') == 'unregister':
        send({'jsonrpc':'2.0','method':'test/webReplies'})
    elif method == 'test/crash':"#,
        );
        std::fs::write(source, script).unwrap();
        let options = kind.map_or_else(
            || options(root.path()),
            |kind| crate::web::options(kind, root.path().into(), "file:///test".into(), true),
        );
        let (mut server, mut events) = Server::start(Discovery::Found(peer), options);
        ready(&mut events, server.id(), 1).await;
        let connection = server.connection().unwrap();
        let mut items: Vec<_> = sections
            .into_iter()
            .map(|section| json!({"scopeUri": "file:///test/document", "section": section}))
            .collect();
        items.push(json!({"scopeUri": "file:///test/document"}));
        connection
            .router
            .notify("test/webRequests", json!({"items": items}))
            .await
            .unwrap();
        loop {
            match events.recv().await.unwrap() {
                Event::Notification { method, .. } if method == "test/webReplies" => break,
                Event::State { state, .. } => panic!("fake server changed state: {state:?}"),
                _ => (),
            }
        }
        assert!(!server.connection().unwrap().capabilities.hover);
        server.shutdown().await;
        let messages = received(root.path());
        let mut client = capabilities::client();
        if kind.is_some() {
            client["workspace"]["configuration"] = json!(true);
            assert_eq!(
                messages[0]["params"]["workspaceFolders"][0]["uri"],
                "file:///test"
            );
        }
        assert_eq!(messages[0]["params"]["capabilities"], client);
        assert_eq!(
            messages[0]["params"]["initializationOptions"],
            initialization_options
        );
        assert_eq!(messages[1]["method"], "initialized");
        assert_eq!(messages[2]["method"], "workspace/didChangeConfiguration");
        assert_eq!(messages[2]["params"], json!({"settings": settings}));
        for (id, result) in [
            ("configuration", configuration_reply),
            ("register", Value::Null),
            ("unregister", Value::Null),
        ] {
            let reply = messages.iter().find(|message| message["id"] == id).unwrap();
            if kind.is_some() {
                assert_eq!(
                    *reply,
                    json!({"jsonrpc": "2.0", "id": id, "result": result})
                );
            } else {
                assert_eq!(reply["error"]["code"], -32601);
            }
        }
    });
}

#[cfg(unix)]
#[test]
fn web_external_launch_uses_external_node_and_rechecks_the_script() {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    run(async {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let external = temp.path().join("external");
        for dir in [&root, &external] {
            fs::create_dir(dir).unwrap();
        }
        symlink("/bin/sh", external.join("node")).unwrap();
        let project_node = root.join("node");
        fs::write(&project_node, "#!/bin/sh\nexit 42\n").unwrap();
        fs::set_permissions(project_node, fs::Permissions::from_mode(0o755)).unwrap();
        let script = external.join("vscode-css-language-server");
        fs::write(&script, "printf '%s\\n' \"$PWD\" \"$PATH\" \"$1\"\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let mut options = crate::web::options(
            crate::web::ServerKind::Css,
            root.clone(),
            "file:///test".into(),
            false,
        );
        options.path = std::env::join_paths([&root, &external]).unwrap();
        let Discovery::Found(found) =
            crate::web::discover(crate::web::ServerKind::Css, &root, false, &options.path)
        else {
            panic!("external CSS language server was not discovered");
        };
        let mut command = super::launch_command(&found, &options).unwrap();
        let command_env: std::collections::HashMap<_, _> = command.as_std().get_envs().collect();
        for variable in ["NODE_OPTIONS", "NODE_PATH"] {
            assert_eq!(command_env.get(std::ffi::OsStr::new(variable)), Some(&None));
        }
        let output = command.output().await.unwrap();
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).unwrap();
        let external = external.canonicalize().unwrap();
        assert_eq!(
            stdout.lines().collect::<Vec<_>>(),
            [
                external.to_str().unwrap(),
                external.to_str().unwrap(),
                "--stdio"
            ]
        );

        let swapped_script = root.join("vscode-css-language-server");
        fs::rename(&script, &swapped_script).unwrap();
        symlink(swapped_script, &script).unwrap();
        assert_eq!(
            super::launch_command(&found, &options)
                .unwrap_err()
                .to_string(),
            "Language server is inside untrusted folder"
        );
        options.path = root.into_os_string();
        assert_eq!(
            super::launch_command(&found, &options)
                .unwrap_err()
                .to_string(),
            "No external Node.js on PATH"
        );
    });
}

#[test]
fn launch_args_follow_stdio() {
    let root = tempfile::tempdir().unwrap();
    let mut options = options(root.path());
    options.launch_args = vec!["--tsProbeLocations".into(), "node_modules".into()];
    let found = Found {
        command: root.path().join("ngserver"),
        tsserver_path: None,
        forced_tsserver_path: None,
    };
    let command = super::launch_command(&found, &options).unwrap();
    let args: Vec<_> = command.as_std().get_args().collect();
    assert_eq!(args, ["--stdio", "--tsProbeLocations", "node_modules"]);
}

#[test]
fn typescript_plugins_reach_initialization_options() {
    let root = tempfile::tempdir().unwrap();
    let mut options = options(root.path());
    let plugin =
        json!({"name":"@vue/typescript-plugin", "location":root.path(), "languages":["vue"]});
    options.typescript_plugins.push(plugin.clone());
    let found = Found {
        command: root.path().join("typescript-language-server"),
        tsserver_path: None,
        forced_tsserver_path: None,
    };
    assert_eq!(
        initialize_params(&options, &found)["initializationOptions"]["plugins"],
        json!([plugin])
    );
}

#[cfg(unix)]
#[test]
fn rust_launch_uses_stdio_without_a_flag_and_advertises_completion_resolution() {
    let root = tempfile::tempdir().unwrap();
    let settings = crate::rust::Settings {
        args: vec!["--log-file".into(), "analyzer.log".into()],
        ..Default::default()
    };
    let options = crate::rust::options(root.path().into(), "file:///test".into(), &settings, true);
    let mut found = found();
    found.command = root.path().join("rust-analyzer");
    let command = super::launch_command(&found, &options).unwrap();
    assert_eq!(
        command.as_std().get_args().collect::<Vec<_>>(),
        ["--log-file", "analyzer.log"]
    );
    let params = initialize_params(&options, &found);
    assert_eq!(params["capabilities"]["workspace"]["configuration"], true);
    assert_eq!(
        params["capabilities"]["textDocument"]["completion"]["completionItem"]["resolveSupport"]["properties"],
        json!(["documentation", "detail", "additionalTextEdits"])
    );
    assert_eq!(
        params["initializationOptions"],
        crate::rust::configuration(&settings, true)
    );
}

#[cfg(unix)]
#[test]
fn rust_launch_disables_toolchain_auto_install_for_the_server_and_its_children() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let root = tempfile::tempdir().unwrap();
    let mut found = found();
    found.command = root.path().join("rust-analyzer");
    fs::write(
        &found.command,
        r#"#!/bin/sh
test "$RUSTUP_AUTO_INSTALL" = 0 || exit 31
/bin/sh -c 'test "$RUSTUP_AUTO_INSTALL" = 0' || exit 32
"#,
    )
    .unwrap();
    fs::set_permissions(&found.command, fs::Permissions::from_mode(0o755)).unwrap();
    let options = crate::rust::options(
        root.path().into(),
        "file:///test".into(),
        &Default::default(),
        true,
    );
    run(async {
        let command = super::launch_command(&found, &options).unwrap();
        let auto_install_override = command.as_std().get_envs().any(|(name, value)| {
            name == "RUSTUP_AUTO_INSTALL" && value.is_some_and(|value| value == "0")
        });
        let (mut child, _stdin, _stdout, _stderr) = super::spawn_server(command).unwrap();
        let status = child.wait().await.unwrap();
        assert!(
            status.success(),
            "Rust launch left toolchain auto-install enabled ({status})"
        );
        assert!(
            auto_install_override,
            "Rust launch must override the parent environment"
        );
    });
}

#[test]
fn a_typescript_session_without_plugins_sends_none() {
    let root = tempfile::tempdir().unwrap();
    let options = options(root.path());
    let found = Found {
        command: root.path().join("typescript-language-server"),
        tsserver_path: None,
        forced_tsserver_path: None,
    };
    assert!(
        initialize_params(&options, &found)["initializationOptions"]
            .get("plugins")
            .is_none()
    );
}

#[test]
fn direct_args_replace_stdio_and_skip_the_node_launcher() {
    let root = tempfile::tempdir().unwrap();
    let binary = root.path().join("tool");
    let found = Found {
        command: binary.clone(),
        tsserver_path: None,
        forced_tsserver_path: Some(root.path().join("unused")),
    };
    let mut options = Options::new(root.path().into(), "file:///unused".into());
    options.path.clear();
    options.direct_args = Some(vec!["server".into()]);
    let command = super::launch_command(&found, &options).unwrap();
    assert_eq!(command.as_std().get_program(), binary.as_os_str());
    assert!(command.as_std().get_args().eq(["server"]));
}

#[test]
fn a_web_session_without_direct_args_still_gets_stdio() {
    let root = tempfile::tempdir().unwrap();
    let found = Found {
        command: root.path().join("tool"),
        tsserver_path: None,
        forced_tsserver_path: None,
    };
    let mut options = Options::new(root.path().into(), "file:///unused".into());
    options.launch_args = vec!["existing".into()];
    assert!(
        super::launch_command(&found, &options)
            .unwrap()
            .as_std()
            .get_args()
            .eq(["--stdio", "existing"])
    );
}

#[test]
fn an_untrusted_direct_launch_gets_only_the_external_path() {
    let root = tempfile::tempdir().unwrap();
    let tools = tempfile::tempdir().unwrap();
    let internal = root.path().join("bin");
    std::fs::create_dir(&internal).unwrap();
    let binary = tools.path().join("tool");
    std::fs::write(&binary, "").unwrap();
    let found = Found {
        command: binary.clone(),
        tsserver_path: None,
        forced_tsserver_path: None,
    };
    let mut options = Options::new(root.path().into(), "file:///unused".into());
    options.external_launch = true;
    options.direct_args = Some(vec!["server".into()]);
    options.path =
        std::env::join_paths([internal.as_path(), std::path::Path::new("."), tools.path()])
            .unwrap();
    let command = super::launch_command(&found, &options).unwrap();
    let command = command.as_std();
    let tools = tools.path().canonicalize().unwrap();
    assert_eq!(
        command.get_program(),
        binary.canonicalize().unwrap().as_os_str()
    );
    assert_eq!(command.get_current_dir(), Some(tools.as_path()));
    let env: std::collections::HashMap<_, _> = command.get_envs().collect();
    assert_eq!(env[std::ffi::OsStr::new("PATH")], Some(tools.as_os_str()));
    for name in ["NODE_OPTIONS", "NODE_PATH"] {
        assert_eq!(env[std::ffi::OsStr::new(name)], None);
    }
}

#[cfg(unix)]
#[test]
fn an_untrusted_direct_launch_refuses_a_command_inside_the_root() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let tools = tempfile::tempdir().unwrap();
    let project_alias = tools.path().join("project");
    symlink(root.path(), &project_alias).unwrap();
    let command = tools.path().join("tool");
    let internal = root.path().join("tool");
    std::fs::write(&internal, "").unwrap();
    symlink(&internal, &command).unwrap();
    let found = Found {
        command,
        tsserver_path: None,
        forced_tsserver_path: None,
    };
    let mut options = Options::new(project_alias, "file:///unused".into());
    options.external_launch = true;
    options.direct_args = Some(vec![]);
    let error = super::launch_command(&found, &options).unwrap_err();
    assert!(error.to_string().contains("inside untrusted folder"));
}
