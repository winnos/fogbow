use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use tempest_lsp::framing::{FrameReader, write_frame};
use tokio::{process::Command, time::timeout};

#[test]
fn the_fake_server_speaks_each_personality() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        for name in [
            "vue-language-server",
            "ngserver",
            "svelteserver",
            "typescript-language-server",
        ] {
            timeout(Duration::from_secs(10), async {
                let root = tempfile::tempdir().unwrap();
                let script = root.path().join(name);
                fs::write(&script, include_bytes!("fake-framework-server.py")).unwrap();
                fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
                let mut child = Command::new(&script)
                    .arg("--stdio")
                    .current_dir(root.path())
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()
                    .unwrap();
                let mut input = child.stdin.take().unwrap();
                let mut output = FrameReader::new(child.stdout.take().unwrap());
                let init = json!({"probe": name, "plugins": []});
                let initialize = json!({
                    "jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": {"initializationOptions": init}
                });
                write_frame(&mut input, &serde_json::to_vec(&initialize).unwrap())
                    .await
                    .unwrap();
                let answer: Value =
                    serde_json::from_slice(&output.read_frame().await.unwrap().unwrap()).unwrap();
                assert_eq!(answer["id"], 1);
                assert_eq!(answer["result"]["serverInfo"]["name"], name);
                assert_eq!(answer["result"]["capabilities"]["hoverProvider"], true);
                assert_eq!(answer["result"]["capabilities"]["definitionProvider"], true);
                assert!(
                    answer["result"]["capabilities"]["completionProvider"]["triggerCharacters"]
                        .is_array()
                );
                let metadata: Value =
                    serde_json::from_slice(&fs::read(root.path().join("server.json")).unwrap())
                        .unwrap();
                assert_eq!(metadata["pid"], child.id().unwrap());
                assert_eq!(metadata["argv"][1], "--stdio");
                assert_eq!(metadata["initializationOptions"], init);
                assert_eq!(metadata["personality"], name);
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
                let traffic = fs::read_to_string(root.path().join("traffic.jsonl")).unwrap();
                assert_eq!(traffic.lines().count(), 3);
            })
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    });
}
