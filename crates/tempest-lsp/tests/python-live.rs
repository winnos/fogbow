//! Opt-in stdio contracts for the pinned Python language servers.

#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tempest_lsp::{
    capabilities,
    framing::{FrameReader, write_frame},
    sync::path_to_uri,
};
use tokio::{
    process::{Child, ChildStdin, ChildStdout, Command},
    time::{Instant, timeout, timeout_at},
};

const WAIT: Duration = Duration::from_secs(15);
const SAMPLE: &str = include_str!("../../../fixtures/python-live/app.py");

fn executable(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/python-live/.venv/bin")
        .join(name);
    assert!(path.is_file(), "Run fixtures/python-live/prepare.sh first");
    path
}

struct Server {
    group: i32,
    child: Child,
    stdin: ChildStdin,
    frames: FrameReader<ChildStdout>,
    settings: Value,
    sections: BTreeSet<String>,
}

impl Server {
    fn start(name: &str, args: &[&str], cwd: &Path, settings: Value) -> Self {
        let mut child = Command::new(executable(name))
            .args(args)
            .current_dir(cwd)
            .env_remove("PYTHONPATH")
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        Self {
            group: child.id().unwrap() as i32,
            stdin: child.stdin.take().unwrap(),
            frames: FrameReader::new(child.stdout.take().unwrap()),
            child,
            settings,
            sections: BTreeSet::new(),
        }
    }

    async fn send(&mut self, mut frame: Value) {
        frame["jsonrpc"] = json!("2.0");
        timeout(
            WAIT,
            write_frame(&mut self.stdin, &serde_json::to_vec(&frame).unwrap()),
        )
        .await
        .unwrap()
        .unwrap();
    }

    async fn wait_for(&mut self, description: &str, matches: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            let bytes = timeout_at(deadline, self.frames.read_frame())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {description}"))
                .unwrap()
                .unwrap_or_else(|| panic!("stdio closed while waiting for {description}"));
            let frame: Value = serde_json::from_slice(&bytes).unwrap();
            if let (Some(method), Some(id)) = (frame["method"].as_str(), frame.get("id")) {
                let result = if method == "workspace/configuration" {
                    let answers = frame["params"]["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|item| {
                            let section = item["section"].as_str().unwrap();
                            self.sections.insert(section.to_owned());
                            section
                                .split('.')
                                .try_fold(&self.settings, Value::get)
                                .cloned()
                                .unwrap_or(Value::Null)
                        })
                        .collect::<Vec<_>>();
                    json!(answers)
                } else {
                    Value::Null
                };
                self.send(json!({"id": id, "result": result})).await;
            } else if matches(&frame) {
                return frame;
            }
        }
    }

    async fn reply(&mut self, id: u64) -> Value {
        let frame = self
            .wait_for(&format!("response {id}"), |frame| frame["id"] == id)
            .await;
        assert!(frame["error"].is_null(), "{frame}");
        frame["result"].clone()
    }

    async fn initialize(&mut self, root: &Path) {
        let mut capabilities = capabilities::client();
        capabilities["workspace"]["configuration"] = json!(true);
        let uri = path_to_uri(root).unwrap();
        self.send(json!({"id": 1, "method": "initialize", "params": {
            "processId": std::process::id(),
            "rootUri": uri,
            "workspaceFolders": [{ "uri": uri, "name": "python-live" }],
            "capabilities": capabilities
        }}))
        .await;
        self.reply(1).await;
        self.send(json!({"method": "initialized", "params": {}}))
            .await;
    }

    async fn open(&mut self, uri: &str, text: &str) {
        self.send(
            json!({"method": "textDocument/didOpen", "params": {"textDocument": {
                "uri": uri, "languageId": "python", "version": 1, "text": text
            }}}),
        )
        .await;
    }

    async fn diagnostics(
        &mut self,
        uri: &str,
        description: &str,
        matches: impl Fn(&[Value]) -> bool,
    ) -> Value {
        self.wait_for(description, |frame| {
            frame["method"] == "textDocument/publishDiagnostics"
                && frame["params"]["uri"] == uri
                && frame["params"]["diagnostics"]
                    .as_array()
                    .is_some_and(|items| matches(items))
        })
        .await["params"]["diagnostics"]
            .clone()
    }

    async fn shutdown(mut self) -> BTreeSet<String> {
        self.send(json!({"id": 100, "method": "shutdown"})).await;
        self.reply(100).await;
        self.send(json!({"method": "exit"})).await;
        assert!(
            timeout(WAIT, self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        self.group = 0;
        std::mem::take(&mut self.sections)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.group != 0 {
            // The PyPI entry point can start a Node child in the same group.
            unsafe { libc::killpg(self.group, libc::SIGKILL) };
        }
    }
}

fn run(probe: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(probe);
}

#[test]
#[ignore = "requires the pinned Ruff installation"]
fn ruff_server_pushes_diagnostics_fixes_and_formats() {
    run(async {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let app = root.join("app.py");
        let source = "import os\nx=1\n";
        fs::write(&app, source).unwrap();
        let uri = path_to_uri(&app).unwrap();
        let flag_check = Command::new(executable("ruff"))
            .args(["server", "--stdio"])
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let flag_check = timeout(WAIT, flag_check).await.unwrap().unwrap();
        println!(
            "P0b ruff server --stdio: {}; {}",
            flag_check.status,
            String::from_utf8_lossy(&flag_check.stderr).trim()
        );
        let mut server = Server::start("ruff", &["server"], &root, Value::Null);
        server.initialize(&root).await;
        server.open(&uri, source).await;
        let opened = server
            .diagnostics(&uri, "Ruff didOpen push diagnostics", |items| {
                items.iter().any(|item| item["code"] == "F401")
            })
            .await;
        println!("P0b ruff server: didOpen pushed F401");

        server.send(json!({"id": 2, "method": "textDocument/codeAction", "params": {
            "textDocument": {"uri": uri},
            "range": opened[0]["range"], "context": {"diagnostics": opened, "only": ["quickfix"]}
        }})).await;
        let actions = server.reply(2).await;
        let fix = actions
            .as_array()
            .unwrap()
            .iter()
            .find(|action| action["kind"] == "quickfix")
            .expect("missing Ruff quick fix");
        let inline = !fix["edit"].is_null();
        if !inline {
            server
                .send(json!({"id": 3, "method": "codeAction/resolve", "params": fix}))
                .await;
            assert!(!server.reply(3).await["edit"].is_null());
        }
        println!("P0b Ruff quick fix includes inline edit: {inline}");

        server
            .send(json!({"method": "textDocument/didChange", "params": {
                "textDocument": {"uri": uri, "version": 2},
                "contentChanges": [{"text": "x=1\n\nimport sys\n"}]
            }}))
            .await;
        server
            .diagnostics(&uri, "Ruff didChange push diagnostics", |items| {
                items
                    .iter()
                    .any(|item| item["code"] == "F401" && item["range"]["start"]["line"] == 2)
            })
            .await;
        println!("P0b ruff server: didChange pushed F401 at the new location");
        server
            .send(
                json!({"id": 4, "method": "textDocument/formatting", "params": {
                    "textDocument": {"uri": uri}, "options": {"tabSize": 4, "insertSpaces": true}
                }}),
            )
            .await;
        let edits = server.reply(4).await;
        assert!(
            edits.as_array().unwrap().iter().any(|edit| edit["newText"]
                .as_str()
                .is_some_and(|text| text.contains("x = 1"))),
            "{edits}"
        );
        println!("P0b Ruff formatting returned text edits");
        server.shutdown().await;
    });
}

async fn sample_group(group: i32) -> BTreeSet<String> {
    let mut commands = BTreeSet::new();
    // Only executable names from the server's group are retained, never environment or argv.
    for _ in 0..60 {
        let result = timeout(
            WAIT,
            Command::new("/bin/ps")
                .args(["-axo", "pid=,ppid=,pgid=,comm="])
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(result.status.success());
        let output = String::from_utf8_lossy(&result.stdout);
        let processes: BTreeMap<_, _> = output
            .lines()
            .filter_map(|row| {
                let mut row = row.trim();
                let mut next_pid = || {
                    let (value, rest) = row.split_once(char::is_whitespace)?;
                    row = rest.trim_start();
                    value.parse::<i32>().ok()
                };
                let pid = next_pid()?;
                let parent = next_pid()?;
                let pgid = next_pid()?;
                let name = Path::new(row).file_name()?.to_str()?;
                (pgid == group).then_some((pid, (parent, name)))
            })
            .collect();
        for &(parent, name) in processes.values() {
            let command = processes.get(&parent).map_or_else(
                || name.to_owned(),
                |(_, parent)| format!("{parent} -> {name}"),
            );
            commands.insert(command);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    commands
}

#[test]
#[ignore = "requires the pinned basedpyright installation"]
fn basedpyright_serves_a_document_with_the_configured_interpreter() {
    run(async {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let app = root.join("app.py");
        let clean = root.join("clean.py");
        fs::write(&clean, SAMPLE).unwrap();
        let clean_uri = path_to_uri(&clean).unwrap();
        let text = "import os\n\ndef greeting(name: str) -> str:\n    return name.upper()\n\nvalue = greeting(1)\n";
        fs::write(&app, text).unwrap();
        let uri = path_to_uri(&app).unwrap();
        let settings = json!({
            "python": {"pythonPath": executable("python")},
            "basedpyright": {"analysis": {"diagnosticMode": "openFilesOnly"}}
        });
        let mut server = Server::start("basedpyright-langserver", &["--stdio"], &root, settings);
        let processes = tokio::spawn(sample_group(server.group));
        server.initialize(&root).await;
        server.open(&uri, text).await;
        let diagnostics = server
            .diagnostics(&uri, "basedpyright didOpen push diagnostics", |items| {
                items
                    .iter()
                    .any(|item| item["code"] == "reportArgumentType")
            })
            .await;
        let codes: Vec<_> = diagnostics
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["code"].as_str())
            .collect();
        println!("P0c basedpyright didOpen pushed {codes:?} before didChangeConfiguration");
        server.open(&clean_uri, SAMPLE).await;
        let clean_diagnostics = server
            .diagnostics(&clean_uri, "basedpyright clean-file diagnostics", |_| true)
            .await;
        println!(
            "P0c basedpyright clean sample diagnostic count: {}",
            clean_diagnostics.as_array().unwrap().len()
        );

        for (id, method, line, character) in [
            (2, "completion", 3, 16),
            (3, "hover", 5, 10),
            (4, "definition", 5, 10),
        ] {
            server.send(json!({"id": id, "method": format!("textDocument/{method}"), "params": {
                "textDocument": {"uri": uri}, "position": {"line": line, "character": character}
            }})).await;
            let result = server.reply(id).await;
            match method {
                "completion" => assert!(
                    result["items"]
                        .as_array()
                        .is_some_and(|items| items.iter().any(|item| item["label"] == "upper")),
                    "{result}"
                ),
                "hover" => assert!(
                    result["contents"].to_string().contains("greeting"),
                    "{result}"
                ),
                "definition" => assert!(result.to_string().contains(&uri), "{result}"),
                _ => unreachable!(),
            }
            println!("P0c basedpyright {method} returned the expected result");
        }
        println!(
            "P0c basedpyright process-group commands sampled during indexing: {:?}",
            processes.await.unwrap()
        );
        println!(
            "P0c basedpyright workspace/configuration sections: {:?}",
            server.shutdown().await
        );
    });
}
