use std::{
    fs,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tempest_plugins::{
    Crash, HostError, HostEvent, HostOptions, PluginHost, PluginId, PluginState, RestartPolicy,
    Timeouts,
};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::support::{PluginDirs, children::Children, fake::install, run, wait_for_state};

const ID: &str = "acme.crash";
const READY: Duration = Duration::from_secs(30);

async fn start(
    host: &PluginHost,
    events: &mut UnboundedReceiver<HostEvent>,
    id: &PluginId,
    children: &mut Children,
) -> u32 {
    host.start(id).await.unwrap();
    let PluginState::Starting { pid } =
        wait_for_state(events, id, |s| matches!(s, PluginState::Starting { .. })).await
    else {
        unreachable!();
    };
    children.record_leader(pid);
    pid
}

async fn crashed(
    host: &PluginHost,
    events: &mut UnboundedReceiver<HostEvent>,
    id: &PluginId,
    reason: Crash,
) -> String {
    let state = wait_for_state(events, id, |s| matches!(s, PluginState::Crashed { .. })).await;
    let PluginState::Crashed {
        reason: actual,
        stderr,
    } = state
    else {
        unreachable!();
    };
    assert_eq!(actual, reason);
    wait_for_state(events, id, |s| *s == PluginState::CrashDisabled).await;
    assert_eq!(host.state(id), Some(PluginState::CrashDisabled));
    stderr
}

fn options(handshake: Duration) -> HostOptions {
    HostOptions {
        timeouts: Timeouts {
            handshake,
            ..Timeouts::default()
        },
        restart: RestartPolicy {
            max_crashes: 1,
            ..RestartPolicy::default()
        },
    }
}

#[test]
fn crash_kills_the_same_group_descendant() {
    run(async {
        let dirs = PluginDirs::new();
        let root = install(
            &dirs.installed(),
            ID,
            json!({}),
            json!({"crash_first": 1, "spawn_descendant": true}),
        );
        let id = PluginId::parse(ID).unwrap();
        let store = dirs.store();
        store.enable(&id).unwrap();
        let mut children = Children::new(1, 1);
        children.record_pid_file(root.join("pids"));
        let (host, mut events) = PluginHost::new(store, options(READY));
        start(&host, &mut events, &id, &mut children).await;
        wait_for_state(&mut events, &id, |s| *s == PluginState::Running).await;
        crashed(&host, &mut events, &id, Crash::Exited).await;
        children.assert_gone().await;
        host.shutdown().await;
        children.assert_gone().await;
    });
}

async fn assert_handshake_crash(scenario: Value, handshake: Duration, reason: Crash) {
    let dirs = PluginDirs::new();
    let root = install(&dirs.installed(), ID, json!({}), scenario);
    let id = PluginId::parse(ID).unwrap();
    let store = dirs.store();
    store.enable(&id).unwrap();
    let mut children = Children::new(1, 0);
    if reason != Crash::HandshakeTimeout {
        children.record_pid_file(root.join("pids"));
    }
    let (host, mut events) = PluginHost::new(store, options(handshake));
    start(&host, &mut events, &id, &mut children).await;
    crashed(&host, &mut events, &id, reason).await;
    host.shutdown().await;
    children.assert_gone().await;
}

#[test]
fn exit_before_handshake_is_a_crash_and_leaves_no_child() {
    run(assert_handshake_crash(
        json!({"handshake": "exit"}),
        READY,
        Crash::Exited,
    ));
}

#[test]
fn disconnect_during_handshake_is_a_transport_crash_and_leaves_no_child() {
    run(assert_handshake_crash(
        json!({"handshake": "disconnect"}),
        READY,
        Crash::Transport,
    ));
}

#[test]
fn handshake_timeout_is_a_crash_and_leaves_no_child() {
    run(assert_handshake_crash(
        json!({"handshake": "never"}),
        Duration::from_secs(1),
        Crash::HandshakeTimeout,
    ));
}

#[test]
fn crash_carries_the_stderr_tail() {
    run(async {
        let dirs = PluginDirs::new();
        let root = install(
            &dirs.installed(),
            ID,
            json!({}),
            json!({"crash_first": 1, "stderr_file": "stderr.bin"}),
        );
        let mut stderr = vec![b'x'; 64 * 1024];
        stderr.extend_from_slice(b"final bytes: \xff\n");
        fs::write(root.join("stderr.bin"), &stderr).unwrap();
        stderr.extend_from_slice(b"fake plugin: crash after initialized on launch 1\n");
        let expected = String::from_utf8_lossy(&stderr[stderr.len() - 64 * 1024..]);

        let id = PluginId::parse(ID).unwrap();
        let store = dirs.store();
        store.enable(&id).unwrap();
        let mut children = Children::new(1, 0);
        children.record_pid_file(root.join("pids"));
        let (host, mut events) = PluginHost::new(store, options(READY));
        start(&host, &mut events, &id, &mut children).await;
        wait_for_state(&mut events, &id, |s| *s == PluginState::Running).await;
        let actual = crashed(&host, &mut events, &id, Crash::Exited).await;
        assert_eq!(actual.len(), expected.len());
        assert!(actual == expected, "stderr does not match the lossy tail");
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn crash_of_one_plugin_leaves_the_other_running() {
    run(async {
        let dirs = PluginDirs::new();
        let id = PluginId::parse(ID).unwrap();
        let healthy = PluginId::parse("acme.healthy").unwrap();
        let store = dirs.store();
        let mut children = Children::new(2, 0);
        for (plugin, scenario) in [(&id, json!({"crash_first": 1})), (&healthy, json!({}))] {
            let root = install(&dirs.installed(), plugin.as_str(), json!({}), scenario);
            children.record_pid_file(root.join("pids"));
            store.enable(plugin).unwrap();
        }
        let (host, mut events) = PluginHost::new(store, options(READY));
        let pid = start(&host, &mut events, &healthy, &mut children).await;
        wait_for_state(&mut events, &healthy, |s| *s == PluginState::Running).await;
        start(&host, &mut events, &id, &mut children).await;
        wait_for_state(&mut events, &id, |s| *s == PluginState::Running).await;
        crashed(&host, &mut events, &id, Crash::Exited).await;
        assert_eq!(host.state(&healthy), Some(PluginState::Running));
        assert_eq!(unsafe { libc::kill(pid as libc::pid_t, 0) }, 0);
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn crash_during_a_request_fails_it_promptly_and_leaves_no_child() {
    run(async {
        let dirs = PluginDirs::new();
        let root = install(
            &dirs.installed(),
            ID,
            json!({}),
            json!({"on_execute": "crash", "spawn_descendant": true}),
        );
        let id = PluginId::parse(ID).unwrap();
        let store = dirs.store();
        store.enable(&id).unwrap();
        let mut children = Children::new(1, 1);
        children.record_pid_file(root.join("pids"));
        let mut options = options(READY);
        options.timeouts.request = READY;
        let (host, mut events) = PluginHost::new(store, options);
        start(&host, &mut events, &id, &mut children).await;
        wait_for_state(&mut events, &id, |s| *s == PluginState::Running).await;

        let started = Instant::now();
        let result = host.execute_command(&id, "acme.crash.run", json!([])).await;
        assert!(matches!(result, Err(HostError::Closed)), "{result:?}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the request waited {:?} for a crashed plugin",
            started.elapsed()
        );
        crashed(&host, &mut events, &id, Crash::Exited).await;
        children.assert_gone().await;
        host.shutdown().await;
    });
}
