use crate::python_test_support::{python_environment, write_python_tool};
use serde_json::{Value, json};
use std::{fs, process::Stdio, time::Duration};
use tempest_lsp::framing::{FrameReader, write_frame};
use tokio::{process::Command, time::timeout};

#[test]
fn the_fake_server_speaks_each_personality() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        for (name, arg, metadata_file, traffic_file) in [
            (
                "basedpyright-langserver",
                "--stdio",
                "server.json",
                "traffic.jsonl",
            ),
            ("ruff", "server", "ruff-server.json", "ruff-traffic.jsonl"),
        ] {
            timeout(Duration::from_secs(10), async {
                let root = tempfile::tempdir().unwrap();
                let bin = python_environment(root.path());
                let script = write_python_tool(&bin, name, include_bytes!("fake-python-server.py"));
                let mut child = Command::new(&script)
                    .arg(arg)
                    .current_dir(root.path())
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .kill_on_drop(true)
                    .process_group(0)
                    .spawn()
                    .unwrap();
                let pid = child.id().unwrap();
                let _group = ProcessGroup(pid as i32);
                let mut input = child.stdin.take().unwrap();
                let mut output = FrameReader::new(child.stdout.take().unwrap());
                write_frame(
                    &mut input,
                    br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
                )
                .await
                .unwrap();
                let answer: Value =
                    serde_json::from_slice(&output.read_frame().await.unwrap().unwrap()).unwrap();
                assert_eq!(answer["id"], 1);
                assert_eq!(answer["result"]["serverInfo"]["name"], name);
                let capabilities = &answer["result"]["capabilities"];
                let metadata: Value =
                    serde_json::from_slice(&fs::read(root.path().join(metadata_file)).unwrap())
                        .unwrap();
                assert_eq!(metadata["pid"], pid);
                assert_eq!(metadata["argv"][1], arg);
                assert_eq!(
                    metadata["cwd"],
                    root.path().canonicalize().unwrap().to_str().unwrap()
                );

                for key in ["child_pid", "grandchild_pid"] {
                    let descendant = metadata[key].as_i64().unwrap() as i32;
                    assert_ne!(descendant, pid as i32);
                    assert_eq!(unsafe { libc::getpgid(descendant) }, pid as i32);
                }
                if name == "basedpyright-langserver" {
                    assert_eq!(capabilities["hoverProvider"], true);
                    assert_eq!(capabilities["definitionProvider"], true);
                    assert!(capabilities["completionProvider"].is_object());
                } else {
                    assert_eq!(capabilities["codeActionProvider"]["resolveProvider"], true);
                    assert_eq!(capabilities["documentFormattingProvider"], true);
                }
                write_frame(
                    &mut input,
                    br#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#,
                )
                .await
                .unwrap();
                let shutdown: Value =
                    serde_json::from_slice(&output.read_frame().await.unwrap().unwrap()).unwrap();
                assert_eq!(shutdown, json!({"jsonrpc": "2.0", "id": 2, "result": null}));
                write_frame(&mut input, br#"{"jsonrpc":"2.0","method":"exit"}"#)
                    .await
                    .unwrap();
                assert!(child.wait().await.unwrap().success());
                let traffic = fs::read_to_string(root.path().join(traffic_file)).unwrap();
                assert_eq!(traffic.lines().count(), 3);
            })
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    });
}

struct ProcessGroup(i32);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        unsafe { libc::killpg(self.0, libc::SIGKILL) };
    }
}
