use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tempest_lsp::{
    capabilities,
    rpc::{Event, Router},
};
use tokio::{
    process::{Child, Command},
    sync::mpsc,
    time::{sleep, timeout},
};
use url::Url;

const SERVER: &str = "node_modules/.bin/tailwindcss-language-server";
const PROJECT: &str = "@/tailwindCSS/getProject";
const DEADLINE: Duration = Duration::from_secs(20);
const PROJECTS: [(u8, &str, &str); 2] = [(3, "3.4.19", "#ef4444"), (4, "4.3.5", "#fb2c36")];

fn fixture(major: u8) -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../fixtures/tailwind-v{major}"))
        .canonicalize()
        .unwrap();
    if root.join(SERVER).is_file() {
        Some(root)
    } else {
        eprintln!(
            "Skipping Tailwind v{major} contracts. Run fixtures/web-sample/prepare.sh first."
        );
        None
    }
}

struct Server {
    process: Child,
    rpc: Router,
    events: mpsc::UnboundedReceiver<Event>,
}

impl Server {
    fn spawn(binary: &Path, root: &Path) -> Self {
        let mut process = Command::new(binary)
            .arg("--stdio")
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("launch pinned Tailwind language server");
        // The production router handles Content-Length framing and server-initiated requests.
        let (rpc, events) = Router::start(
            process.stdout.take().unwrap(),
            process.stdin.take().unwrap(),
            None,
        );
        rpc.register_request_handler("workspace/configuration", |params| {
            Ok(json!(vec![
                json!({});
                params["items"].as_array().unwrap().len()
            ]))
        });
        for method in [
            "client/registerCapability",
            "client/unregisterCapability",
            "window/workDoneProgress/create",
        ] {
            rpc.register_request_handler(method, |_| Ok(Value::Null));
        }
        Self {
            process,
            rpc,
            events,
        }
    }

    async fn initialize(&self, root: &Path, capabilities: Value) -> Value {
        let root_uri = uri(root);
        let initialized = self
            .request(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "rootUri": root_uri,
                    "workspaceFolders": [{"uri": root_uri, "name": "fixture"}],
                    "capabilities": capabilities,
                }),
            )
            .await;
        self.notify("initialized", json!({})).await;
        initialized["capabilities"].clone()
    }

    async fn request(&self, method: &str, params: Value) -> Value {
        self.rpc
            .request(method, params)
            .await
            .unwrap_or_else(|error| {
                panic!("Tailwind {method}: {error}");
            })
    }

    async fn notify(&self, method: &str, params: Value) {
        self.rpc.notify(method, params).await.unwrap();
    }

    async fn open(&self, path: &Path, text: &str) -> String {
        let uri = uri(path);
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri, "languageId": "html", "version": 1, "text": text}}),
        )
        .await;
        uri
    }

    async fn hover(&self, uri: &str, text: &str, token: &str) -> Value {
        self.request("textDocument/hover", document_position(uri, text, token, 1))
            .await
    }

    fn tailwind_notifications(&mut self) -> Vec<String> {
        let mut methods = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            if let Event::Notification { method, .. } = event
                && method.starts_with("@/tailwindCSS/")
            {
                methods.push(method);
            }
        }
        methods
    }

    async fn shutdown(&mut self) {
        assert!(self.request("shutdown", Value::Null).await.is_null());
        self.notify("exit", Value::Null).await;
        assert!(self.process.wait().await.unwrap().success());
    }
}

fn uri(path: &Path) -> String {
    Url::from_file_path(path).unwrap().into()
}

fn document_position(uri: &str, text: &str, token: &str, offset: usize) -> Value {
    let (line, character) = text
        .lines()
        .enumerate()
        .find_map(|(line, text)| {
            let byte = text.find(token)? + offset;
            Some((line, text[..byte].encode_utf16().count()))
        })
        .unwrap_or_else(|| panic!("missing fixture token {token}"));
    json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character}})
}

fn client_capabilities() -> Value {
    let mut client = capabilities::client();
    client["workspace"]["configuration"] = json!(true);
    client
}

async fn await_non_null(mut request: impl AsyncFnMut() -> Value) -> Value {
    loop {
        let result = request().await;
        if !result.is_null() {
            return result;
        }
        sleep(Duration::from_millis(25)).await;
    }
}

#[test]
fn tailwind_static_capabilities_hover_completion_and_project_version() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for (major, version, color) in PROJECTS {
        let Some(root) = fixture(major) else {
            continue;
        };
        runtime.block_on(async {
            timeout(DEADLINE, probe_tailwind(&root, major, version, color))
                .await
                .unwrap_or_else(|_| panic!("Tailwind v{major} contract probe timed out"));
        });
    }
}

async fn probe_tailwind(root: &Path, major: u8, version: &str, color: &str) {
    let mut server = Server::spawn(&root.join(SERVER), root);
    let caps = server.initialize(root, client_capabilities()).await;
    for provider in ["hoverProvider", "colorProvider", "codeActionProvider"] {
        assert_eq!(caps[provider], true, "Tailwind v{major} {provider}");
    }
    let completion = &caps["completionProvider"];
    assert_eq!(completion["resolveProvider"], true);
    assert_eq!(
        completion["triggerCharacters"],
        json!([
            "\"", "'", "\x60", " ", ".", "(", "[", "]", "!", "/", "-", ":"
        ])
    );
    println!("Tailwind v{major} Q2 completionProvider: {completion}");

    let path = root.join("src/index.html");
    let text = fs::read_to_string(&path).unwrap();
    let document = server.open(&path, &text).await;
    let project =
        await_non_null(async || server.request(PROJECT, json!({"uri": document})).await).await;
    assert_eq!(project, json!({"version": version}));
    println!("Tailwind v{major} Q6 project: {project}");

    let responsive_color = if major == 4 {
        "background-color: var(--color-red-500) /* oklch("
    } else {
        "background-color:"
    };
    for (token, css) in [
        ("flex", "display: flex"),
        ("w-[3px]", "width: 3px"),
        ("md:hover:bg-red-500", responsive_color),
        ("bg-red-500/50", "background-color:"),
        ("prose", "--tw-prose-body"),
    ] {
        let result = server.hover(&document, &text, token).await;
        assert!(
            result["contents"]["value"]
                .as_str()
                .is_some_and(|value| value.contains(css)),
            "Tailwind v{major} Q3 {token}: {result}"
        );
    }
    assert!(
        server
            .hover(&document, &text, "bg-gren-500")
            .await
            .is_null()
    );
    if major == 4 {
        let result = server.hover(&document, &text, "p-13").await;
        assert!(
            result["contents"]["value"]
                .as_str()
                .is_some_and(|value| value.contains("padding:"))
        );
    } else {
        assert!(server.hover(&document, &text, "dark").await.is_null());
        println!("Tailwind v3 Q4 dark: null");
        let path = root.join("outside.html");
        let outside = fs::read_to_string(&path).unwrap();
        let outside_uri = server.open(&path, &outside).await;
        assert!(!server.hover(&outside_uri, &outside, "flex").await.is_null());
        assert!(
            server
                .hover(&outside_uri, &outside, "bg-gren-500")
                .await
                .is_null()
        );
        println!("Tailwind v3 Q3 outside content: flex non-null, bg-gren-500 null");
    }

    let tokens: Vec<_> = (1..=50).map(|index| format!("w-[{index}px]")).collect();
    let text = format!("<main class=\"{}\"></main>", tokens.join(" "));
    let timed = server.open(&root.join("src/timed.html"), &text).await;
    let start = Instant::now();
    for token in &tokens {
        assert!(
            !server.hover(&timed, &text, token).await.is_null(),
            "{token}"
        );
    }
    let elapsed = start.elapsed();
    println!("Tailwind v{major} Q3 50 unique hovers: {elapsed:.3?}");
    assert!(
        elapsed <= Duration::from_secs(1),
        "Tailwind v{major} Q3 hover ceiling: {elapsed:?}"
    );

    let prefix = "bg-red-50";
    let text = format!("<main class=\"{prefix}\"></main>");
    let document = server.open(&root.join("src/completion.html"), &text).await;
    let completions = server
        .request(
            "textDocument/completion",
            document_position(&document, &text, prefix, prefix.len()),
        )
        .await;
    let items = completions
        .as_array()
        .or_else(|| completions["items"].as_array())
        .unwrap();
    let item = items
        .iter()
        .find(|item| item["label"] == "bg-red-500")
        .unwrap();
    assert_eq!(item["kind"], 16);
    assert_eq!(item["documentation"], color);
    println!(
        "Tailwind v{major} Q5 bg-red-500 documentation: {}",
        item["documentation"]
    );
    server.shutdown().await;
}

#[cfg(unix)]
#[test]
fn tailwind_config_and_theme_edits_refresh_hover() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for (major, version, _) in PROJECTS {
        let Some(source) = fixture(major) else {
            continue;
        };
        runtime.block_on(async {
            timeout(DEADLINE, probe_edit(&source, major, version))
                .await
                .unwrap_or_else(|_| panic!("Tailwind v{major} Q8 edit probe timed out"));
        });
    }
}

#[cfg(unix)]
async fn probe_edit(source: &Path, major: u8, version: &str) {
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    fs::create_dir(root.join("src")).unwrap();
    std::os::unix::fs::symlink(source.join("node_modules"), root.join("node_modules")).unwrap();
    fs::copy(source.join("src/index.html"), root.join("src/index.html")).unwrap();
    let config = if major == 3 {
        "tailwind.config.js"
    } else {
        "src/app.css"
    };
    let path = root.join(config);
    fs::copy(source.join(config), &path).unwrap();

    let mut server = Server::spawn(&source.join(SERVER), &root);
    let mut client = client_capabilities();
    // Deliver a real LSP watched-file event without waiting for the native watcher.
    client["workspace"]["didChangeWatchedFiles"] = json!({"dynamicRegistration": true});
    server.initialize(&root, client).await;
    let text = "<main class=\"flex bg-brand\"></main>";
    let document = server.open(&root.join("src/index.html"), text).await;
    let project_info =
        await_non_null(async || server.request(PROJECT, json!({"uri": document})).await).await;
    assert_eq!(project_info, json!({"version": version}));
    assert!(server.hover(&document, text, "bg-brand").await.is_null());
    assert_eq!(
        server.tailwind_notifications(),
        ["@/tailwindCSS/projectInitialized"]
    );

    let original = fs::read_to_string(&path).unwrap();
    let edited = if major == 3 {
        assert!(original.contains("  darkMode:"));
        original.replace(
            "  darkMode:",
            "  theme: { extend: { colors: { brand: \"#123456\" } } },\n  darkMode:",
        )
    } else {
        format!("{original}\n@theme {{ --color-brand: #123456; }}\n")
    };
    fs::write(&path, edited).unwrap();
    server
        .notify(
            "workspace/didChangeWatchedFiles",
            json!({"changes": [{"uri": uri(&path), "type": 2}]}),
        )
        .await;
    let result = await_non_null(async || server.hover(&document, text, "bg-brand").await).await;
    assert!(
        result["contents"]["value"]
            .as_str()
            .is_some_and(|value| value.contains("#123456"))
    );
    let notifications = server.tailwind_notifications();
    println!(
        "Tailwind v{major} Q8 custom notifications through refreshed hover: {notifications:?}"
    );
    assert!(
        notifications.is_empty(),
        "Tailwind v{major} Q8: {notifications:?}"
    );
    server.shutdown().await;
}

#[test]
fn web_pinned_css_server_contract() {
    let path = "styles/app.css";
    let root = pinned_web_root();
    let text = fs::read_to_string(root.join(path)).unwrap();
    check_pinned_web_contract(
        tempest_lsp::web::ServerKind::Css,
        root,
        path,
        "css",
        format!("{text}\n.card {{ tempest-invalid-property: 1; }}\n"),
    );
}

#[test]
fn web_pinned_html_server_contract() {
    let path = "index.html";
    let root = pinned_web_root();
    let text = fs::read_to_string(root.join(path)).unwrap();
    check_pinned_web_contract(
        tempest_lsp::web::ServerKind::Html,
        root,
        path,
        "html",
        text.replace(
            "</head>",
            "<style>.card { tempest-invalid-property: 1; }</style></head>",
        ),
    );
}

fn pinned_web_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/web-sample")
        .canonicalize()
        .unwrap()
}

fn check_pinned_web_contract(
    kind: tempest_lsp::web::ServerKind,
    root: PathBuf,
    path: &str,
    language_id: &str,
    text: String,
) {
    use tempest_lsp::{discovery::Discovery, lifecycle, web};

    let launcher = root.join(format!(
        "node_modules/.bin/vscode-{language_id}-language-server"
    ));
    assert!(
        launcher.is_file(),
        "Run fixtures/web-sample/prepare.sh first"
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let document = uri(&root.join(path));
    runtime.block_on(async {
        timeout(DEADLINE, async {
            for provide_formatter in [false, true] {
                let mut options = web::options(kind, root.clone(), uri(&root), true);
                if !provide_formatter {
                    options.initialization_options = Some(json!({}));
                }
                let discovery = web::discover(kind, &root, true, &options.path);
                let Discovery::Found(found) = &discovery else {
                    panic!("{kind:?} pinned discovery failed: {discovery:?}");
                };
                assert_eq!(found.command, launcher.canonicalize().unwrap());
                let (mut server, mut events) = lifecycle::Server::start(discovery, options);
                while !matches!(pinned_lifecycle_event(&mut events).await, lifecycle::Event::State { state: lifecycle::State::Ready { .. }, .. }) {}
                let connection = server.connection().unwrap();
                let caps = &connection.capabilities;
                assert!(caps.completion.is_some() && caps.hover);
                assert_eq!(caps.formatting, provide_formatter);
                assert_eq!(caps.range_formatting, provide_formatter);
                let option = if provide_formatter { "true" } else { "absent" };
                println!("{kind:?} provideFormatter={option}: documentFormattingProvider={}, documentRangeFormattingProvider={}", caps.formatting, caps.range_formatting);
                if provide_formatter {
                    connection.router.notify("textDocument/didOpen", json!({"textDocument": {
                        "uri": document, "languageId": language_id, "version": 1, "text": text,
                    }})).await.unwrap();
                    let batch = loop {
                        if let lifecycle::Event::Diagnostics(batch) = pinned_lifecycle_event(&mut events).await {
                            break batch;
                        }
                    };
                    assert_eq!(batch.uri, document);
                    assert_eq!(batch.server, server.id());
                    let diagnostic = batch.diagnostics.iter().find(|item| item.code == Some(json!("unknownProperties")))
                        .unwrap_or_else(|| panic!("{kind:?} pushed diagnostics: {:?}", batch.diagnostics));
                    assert_eq!(diagnostic.message, "Unknown property: 'tempest-invalid-property'");
                    println!("{kind:?} textDocument/publishDiagnostics without client pull capability: unknownProperties — {}", diagnostic.message);
                }
                server.shutdown().await;
            }
        }).await.unwrap_or_else(|_| panic!("{kind:?} pinned server contract timed out"));
    });
}

async fn pinned_lifecycle_event(
    events: &mut mpsc::UnboundedReceiver<tempest_lsp::lifecycle::Event>,
) -> tempest_lsp::lifecycle::Event {
    use tempest_lsp::lifecycle::{Event, State};

    let event = events.recv().await.expect("pinned server ended");
    if let Event::State {
        state: State::Stopped(reason),
        ..
    } = &event
    {
        panic!("pinned server stopped: {reason}");
    }
    event
}
