use std::{fs, os::unix::process::ExitStatusExt, panic::AssertUnwindSafe, process::Stdio};
use std::{path::Path, time::Duration};

use futures_util::FutureExt;
use serde_json::{Value, json};
use tempest_lsp::rpc::Router;
use tempest_plugins::{Manifest, Source, Version};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

use crate::support::{children::Children, fake::install, run};

const READY: Duration = Duration::from_secs(30);

fn spawn(path: &Path, args: &[String]) -> Child {
    #[cfg(target_os = "macos")]
    let _spawn = crate::support::SPAWN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Command::new(path)
        .args(args)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

#[test]
fn fake_plugin_completes_a_scripted_handshake() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let root = install(
            dir.path(),
            "acme.fake",
            json!({}),
            json!({
                "on_execute": "hang_once",
                "call_after_initialized": { "method": "host/showNotification", "params": {"message": "hello"} }
            }),
        );
        let manifest =
            Manifest::load(&root, Source::User, &Version::parse("0.1.0").unwrap()).unwrap();
        let main = manifest.main.unwrap();
        let mut children = Children::new(1, 0);
        children.record_pid_file(root.join("pids"));
        let mut plugin = spawn(&main.command, &main.args);
        children.record_leader(plugin.id().unwrap());
        let (router, _events) = Router::start(
            plugin.stdout.take().unwrap(),
            plugin.stdin.take().unwrap(),
            None,
        );
        router.register_request_handler("host/showNotification", |params| {
            assert_eq!(params, json!({"message": "hello"}));
            Ok(Value::Null)
        });

        let params = json!({"protocolVersions": [1], "pluginId": manifest.id.as_str()});
        let reply = timeout(READY, router.request("initialize", params.clone()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reply, json!({"protocolVersion": 1}));
        let recorded: Value =
            serde_json::from_slice(&fs::read(root.join("initialize.json")).unwrap()).unwrap();
        assert_eq!(recorded, params);
        router.notify("initialized", Value::Null).await.unwrap();

        let command = json!({"command": manifest.contributes.commands[0].id, "args": []});
        assert!(
            timeout(
                Duration::from_secs(3),
                router.request("command/execute", command.clone()),
            )
            .await
            .is_err(),
            "hang_once must leave the first request unanswered"
        );
        let reply = timeout(READY, router.request("command/execute", command))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reply, json!({"call": {"result": null}}));
        let notifications: Vec<Value> = fs::read_to_string(root.join("notifications"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            notifications,
            [
                json!({"method": "initialized", "params": null}),
                json!({"method": "$/cancelRequest", "params": {"id": 2}}),
            ]
        );

        assert_eq!(
            timeout(READY, router.request("shutdown", Value::Null))
                .await
                .unwrap()
                .unwrap(),
            Value::Null
        );
        router.notify("exit", Value::Null).await.unwrap();
        assert!(
            timeout(READY, plugin.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        children.assert_gone().await;
    });
}

#[test]
fn fake_plugin_exits_when_stdin_closes() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let root = install(
            dir.path(),
            "acme.fake",
            json!({}),
            json!({"ignore_shutdown": true}),
        );
        let mut children = Children::new(1, 0);
        children.record_pid_file(root.join("pids"));
        let mut plugin = spawn(&root.join("bin/plugin"), &[]);
        children.record_leader(plugin.id().unwrap());
        let (router, _events) = Router::start(
            plugin.stdout.take().unwrap(),
            plugin.stdin.take().unwrap(),
            None,
        );
        let reply = timeout(READY, router.request("command/execute", Value::Null))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reply, json!({"call": "pending"}));
        router.close();
        assert!(
            timeout(READY, plugin.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        children.assert_gone().await;
    });
}

#[test]
#[should_panic(expected = "fixture processes survived")]
fn children_guard_detects_a_surviving_process() {
    run(async {
        let mut process = {
            #[cfg(target_os = "macos")]
            let _spawn = crate::support::SPAWN_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Command::new("/bin/sleep")
                .arg("600")
                .process_group(0)
                .kill_on_drop(true)
                .spawn()
                .unwrap()
        };
        let failure = AssertUnwindSafe(async {
            let mut children = Children::new(1, 0);
            children.record_leader(process.id().unwrap());
            children.assert_gone().await;
        })
        .catch_unwind()
        .await
        .expect_err("guard must reject a surviving process");
        let status = timeout(READY, process.wait()).await.unwrap().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        std::panic::resume_unwind(failure);
    });
}
