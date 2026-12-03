//! Offline, opt-in probes against the exact installations prepared for the framework lane.

use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tempest_lsp::{
    framing::{FrameReader, write_frame},
    sync::path_to_uri,
};
use tokio::{
    process::{Child, ChildStdin, Command},
    sync::mpsc,
    time::{Instant, timeout_at},
};

const DEADLINE: Duration = Duration::from_secs(15);

struct Fixture {
    _project: tempfile::TempDir,
    root: PathBuf,
    modules: PathBuf,
}

impl Fixture {
    fn angular() -> Self {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        let modules = fixtures.join("frameworks-live/angular/node_modules");
        assert!(
            modules.join(".bin/ngserver").is_file(),
            "Run fixtures/frameworks-live/prepare.sh first"
        );
        let modules = modules.canonicalize().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        std::os::unix::fs::symlink(&modules, root.join("node_modules")).unwrap();
        fs::create_dir_all(root.join("src/app")).unwrap();
        for file in [
            "tsconfig.json",
            "angular.json",
            "package.json",
            "src/app/hero.component.ts",
            "src/app/hero.component.html",
        ] {
            fs::copy(fixtures.join("angular-sample").join(file), root.join(file)).unwrap();
        }
        Self {
            _project: project,
            root,
            modules,
        }
    }

    fn vue() -> Self {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        let modules = fixtures.join("frameworks-live/vue/node_modules");
        assert!(
            modules.join(".bin/vue-language-server").is_file()
                && modules.join(".bin/typescript-language-server").is_file(),
            "Run fixtures/frameworks-live/prepare.sh first"
        );
        let modules = modules.canonicalize().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        std::os::unix::fs::symlink(&modules, root.join("node_modules")).unwrap();
        let sample = fixtures.join("vue-sample");
        fs::create_dir_all(root.join("src/components")).unwrap();
        for file in [
            "package.json",
            "tsconfig.json",
            "src/App.vue",
            "src/components/HelloCard.vue",
        ] {
            fs::copy(sample.join(file), root.join(file)).unwrap();
        }
        Self {
            _project: project,
            root,
            modules,
        }
    }

    fn uri(&self, relative: &str) -> String {
        path_to_uri(&self.root.join(relative)).unwrap()
    }
}

struct Server {
    child: Child,
    stdin: ChildStdin,
    frames: mpsc::UnboundedReceiver<Value>,
}

impl Server {
    fn spawn(fixture: &Fixture, name: &str, extra_arg: Option<&str>) -> Self {
        let angular_args = (name == "ngserver").then(|| {
            tempest_lsp::web::options(
                tempest_lsp::web::ServerKind::Angular,
                fixture.root.clone(),
                fixture.uri(""),
                true,
            )
            .launch_args
        });
        let mut child = Command::new(fixture.modules.join(".bin").join(name))
            .arg("--stdio")
            .args(extra_arg)
            .args(angular_args.into_iter().flatten())
            .current_dir(&fixture.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut reader = FrameReader::new(child.stdout.take().unwrap());
        let (output, frames) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok(Some(bytes)) = reader.read_frame().await {
                let frame: Value = serde_json::from_slice(&bytes).unwrap();
                if output.send(frame).is_err() {
                    break;
                }
            }
        });
        let stdin = child.stdin.take().unwrap();
        Self {
            child,
            stdin,
            frames,
        }
    }

    async fn write(&mut self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        write_frame(&mut self.stdin, &serde_json::to_vec(&message).unwrap())
            .await
            .unwrap();
    }

    async fn next(&mut self, deadline: Instant) -> Option<Value> {
        loop {
            let frame = timeout_at(deadline, self.frames.recv())
                .await
                .ok()?
                .expect("server closed its stdio");
            if frame.get("method").is_some() && frame.get("id").is_some() {
                let result = if frame["method"] == "workspace/configuration" {
                    json!(vec![
                        Value::Null;
                        frame["params"]["items"].as_array().unwrap().len()
                    ])
                } else {
                    Value::Null
                };
                self.write(json!({"id": frame["id"], "result": result}))
                    .await;
            } else {
                return Some(frame);
            }
        }
    }

    async fn reply(&mut self, id: u64) -> Value {
        let deadline = Instant::now() + DEADLINE;
        while let Some(frame) = self.next(deadline).await {
            if frame["id"] == id {
                assert!(
                    !frame.get("error").is_some_and(|error| !error.is_null()),
                    "{frame}"
                );
                return frame["result"].clone();
            }
        }
        panic!("missing reply {id}");
    }

    async fn initialize(&mut self, fixture: &Fixture, options: Value) -> Value {
        self.write(json!({"id":1, "method":"initialize", "params": {
            "processId":std::process::id(),
            "rootUri":fixture.uri(""),
            "workspaceFolders":[{"uri":fixture.uri(""), "name":"app"}],
            "capabilities":{
                "workspace":{"configuration":true},
                "textDocument":{"publishDiagnostics":{"versionSupport":true}},
            },
            "initializationOptions":options,
        }}))
        .await;
        let ready = self.reply(1).await;
        self.write(json!({"method":"initialized","params":{}}))
            .await;
        ready
    }

    async fn open(&mut self, uri: &str, text: &str) {
        self.write(
            json!({"method":"textDocument/didOpen","params":{"textDocument":{
                "uri":uri, "text":text, "version":1, "languageId":"vue"
            }}}),
        )
        .await;
    }

    async fn shutdown(mut self) {
        self.write(json!({"id":100, "method":"shutdown", "params":null}))
            .await;
        self.reply(100).await;
        self.write(json!({"method":"exit"})).await;
        assert!(
            timeout_at(Instant::now() + DEADLINE, self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

fn position(uri: &str, text: &str, marker: &str) -> Value {
    let prefix = &text[..text.find(marker).unwrap() + marker.len()];
    let (lines, tail) = prefix.rsplit_once('\n').unwrap_or(("", prefix));
    json!({"textDocument":{"uri":uri}, "position": {
        "line":lines.lines().count(), "character":tail.encode_utf16().count()
    }})
}

#[test]
#[ignore = "requires the prepared pinned Vue install"]
fn vue_server_sends_tsserver_request_in_the_recorded_shape() {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
    let fixture = Fixture::vue();
    let tsdk = fixture.root.join("node_modules/typescript/lib");
    let app_path = fixture.root.join("src/App.vue");
    let text = fs::read_to_string(app_path).unwrap();
    let uri = fixture.uri("src/App.vue");
    let mut server = Server::spawn(&fixture, "vue-language-server", Some(&format!("--tsdk={}", tsdk.display())));
    let options = json!({"typescript":{"tsdk":tsdk}});
    let ready = server.initialize(&fixture, options.clone()).await;
    println!("serverInfo: {}; initialize options: {options}", ready["serverInfo"]);
    server.open(&uri, &text).await;
    let completion = position(&uri, &text, "<Hello");
    server.write(json!({"id":2, "method":"textDocument/completion","params":completion})).await;
    let deadline = Instant::now() + DEADLINE;
    let mut first_request = None;
    let mut answered = 0;
    let mut repeat = false;
    let mut stage = 2;
    let mut hover_returned = false;
    while let Some(frame) = server.next(deadline).await {
        if frame["method"] == "tsserver/request" {
            let outer = frame["params"].as_array().expect("bridge params array");
            assert_eq!(outer.len(), 1, "one positional parameter: {frame}");
            let params = outer[0].as_array().expect("bridge request tuple");
            assert_eq!(params.len(), 3, "bridge request tuple: {frame}");
            let [id, command, args] = &params[..] else { unreachable!() };
            if first_request.is_none() {
                println!("first tsserver/request params: {}", frame["params"]);
                assert_eq!(command, "_vue:projectInfo");
                assert_eq!(args["file"], json!(fixture.root.join("src/App.vue")));
                assert_eq!(args["needFileNameList"], false);
                first_request = Some(id.clone());
            } else if command == "_vue:projectInfo" {
                repeat = true;
            }
            server.write(json!({"method":"tsserver/response", "params":[[id,null]]})).await;
            answered += 1;
        }
        if frame["id"] == stage {
            if stage == 3 {
                hover_returned = true;
                break;
            }
            stage = 3;
            server.write(json!({"id":3, "method":"textDocument/hover", "params":position(&uri, &text, "<HelloCard")})).await;
        }
    }
    assert!(first_request.is_some() && hover_returned && answered > 0);
    println!("nested tsserver/response with null unblocked completion; repeated _vue:projectInfo after null: {repeat}");
    assert!(!repeat);
    server.shutdown().await;

    // The pinned executable can also initialize from its installed TypeScript.
    let mut without_sdk = Server::spawn(&fixture, "vue-language-server", None);
    assert_eq!(without_sdk.initialize(&fixture, json!({})).await["serverInfo"]["name"], "@vue/language-server");
    println!("initialize without typescript.tsdk or --tsdk also succeeded");
    without_sdk.shutdown().await;
    });
}

#[test]
#[ignore = "requires the prepared pinned TypeScript install"]
fn typescript_server_serves_a_vue_document_with_the_plugin() {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
    let fixture = Fixture::vue();
    let app = fixture.root.join("src/App.vue");
    let baseline = fs::read_to_string(&app).unwrap();
    let text = baseline.replace("</script>", "const probe: string = 42\nconst check = title.toU\n</script>");
    fs::write(&app, &text).unwrap();
    let uri = fixture.uri("src/App.vue");
    let mut server = Server::spawn(&fixture, "typescript-language-server", None);
    let ready = server.initialize(&fixture, json!({
        "tsserver":{"path":fixture.modules.join("typescript/lib/tsserver.js")},
        "plugins":[{"name":"@vue/typescript-plugin","location":fixture.modules.join("@vue/typescript-plugin"), "languages":["vue"]}],
    })).await;
    println!("serverInfo: {}", ready["serverInfo"]);
    server.open(&uri, &text).await;
    server.write(json!({"id":2, "method":"workspace/executeCommand","params":{
        "command":"typescript.tsserverRequest","arguments":["_vue:projectInfo",{"file":app,"needFileNameList":false}]
    }})).await;
    server.write(json!({"id":3, "method":"textDocument/completion","params":position(&uri, &text, "title.toU")})).await;
    let deadline = Instant::now() + DEADLINE;
    let (mut project, mut completions, mut diagnostic) = (None, None, false);
    while let Some(frame) = server.next(deadline).await {
        if frame["id"] == 2 {
            project = Some(frame);
        } else if frame["id"] == 3 {
            completions = Some(frame);
        } else if frame["method"] == "textDocument/publishDiagnostics"
            && frame["params"]["uri"] == uri
            && let Some(diagnostics) = frame["params"]["diagnostics"].as_array()
        {
            diagnostic |= diagnostics.iter().any(|item| item["code"] == 2322);
        }
        if project.is_some() && completions.is_some() && diagnostic {
            break;
        }
    }
    let project = project.expect("no _vue:projectInfo reply");
    let completions = completions.expect("no completion reply");
    let result = &completions["result"];
    let has_completion = result.as_array().or_else(|| result["items"].as_array())
        .is_some_and(|items| items.iter().any(|item| item["label"] == "toUpperCase"));
    println!("typescript.tsserverRequest: {project}");
    println!("script toUpperCase completion: {has_completion}; Vue TS2322 diagnostic: {diagnostic}");
    assert_eq!(project["result"]["success"], true);
    assert!(has_completion, "{completions}");
    assert!(diagnostic, "TypeScript published no TS2322 diagnostic for App.vue");
    server.shutdown().await;
    });
}

#[test]
#[ignore = "requires the prepared pinned Angular and TypeScript installs"]
fn ngserver_starts_beside_a_typescript_session_and_reports_its_diagnostics() {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let fixture = Fixture::angular();
        let ts_launcher = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/frameworks-live/vue/node_modules/.bin/typescript-language-server");
        assert!(ts_launcher.is_file(), "Run fixtures/frameworks-live/prepare.sh first");
        let ts_launcher = ts_launcher.canonicalize().unwrap();
        let mut ts = Server::spawn(&fixture, ts_launcher.to_str().unwrap(), None);
        let mut ng = Server::spawn(&fixture, "ngserver", None);
        let options = json!({"tsserver":{"path":fixture.modules.join("typescript/lib/tsserver.js")}});
        let ts_ready = ts.initialize(&fixture, options).await;
        let ng_ready = ng.initialize(&fixture, json!({})).await;
        println!("TypeScript: {}; Angular: {}", ts_ready["serverInfo"], ng_ready["serverInfo"]);
        let path = "src/app/app.component.ts";
        let text = "import { Component } from '@angular/core';\nconst probe: string = 42;\n@Component({selector: 'app-root', template: `{{ missing }}`})\nexport class AppComponent {}\n";
        fs::write(fixture.root.join(path), text).unwrap();
        let uri = fixture.uri(path);
        for server in [&mut ts, &mut ng] {
            server.write(json!({"method":"textDocument/didOpen","params":{"textDocument":{
                "uri":uri, "text":text, "version":1, "languageId":"typescript"
            }}})).await;
        }
        let deadline = Instant::now() + DEADLINE;
        let mut ts_error = false;
        let mut template_error = false;
        let mut duplicate = false;
        while let Some(frame) = ts.next(deadline).await {
            if frame["method"] == "textDocument/publishDiagnostics" && frame["params"]["uri"] == uri {
                println!("TypeScript diagnostics: {}", frame["params"]["diagnostics"]);
                ts_error |= frame["params"]["diagnostics"].as_array().unwrap().iter().any(|item| item["code"] == 2322);
                if ts_error { break; }
            }
        }
        while let Some(frame) = ng.next(deadline).await {
            println!("Angular {}: {}", frame["method"], frame["params"]);
            if frame["method"] == "textDocument/publishDiagnostics" && frame["params"]["uri"] == uri {
                let diagnostics = frame["params"]["diagnostics"].as_array().unwrap();
                template_error |= diagnostics.iter().any(|item| item["message"].as_str().is_some_and(|message| message.contains("missing")));
                duplicate |= diagnostics.iter().any(|item| item["code"] == 2322 && item["range"]["start"]["line"] == 1);
                if template_error { break; }
            }
        }
        println!("TypeScript TS2322: {ts_error}; Angular missing template property: {template_error}; Angular duplicate TS2322: {duplicate}");
        assert!(ts_error && template_error);
        assert!(!duplicate, "the pinned ngserver started duplicating TypeScript diagnostics");
        ts.shutdown().await;
        ng.shutdown().await;
    });
}
