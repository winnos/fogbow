use std::{
    fs, io,
    path::PathBuf,
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use serde_json::{Value, json};
use tempest_plugins::{
    Capability, Crash, Enablement, HostError, HostEvent, HostOptions, PluginHost, PluginId,
    PluginState, Refusal, RestartPolicy, Timeouts,
};
use tokio::{
    sync::mpsc::UnboundedReceiver,
    time::{sleep, timeout},
};

use crate::support::{PluginDirs, children::Children, fake::install, run, runtime, wait_for_state};

const ID: &str = "acme.plugin";
const READY: Duration = Duration::from_secs(30);

struct Fixture {
    dirs: PluginDirs,
    id: PluginId,
    root: PathBuf,
}

impl Fixture {
    fn new(scenario: Value) -> Self {
        let dirs = PluginDirs::new();
        let root = install(&dirs.installed(), ID, json!({}), scenario);
        let id = PluginId::parse(ID).unwrap();
        dirs.store().enable(&id).unwrap();
        Self { dirs, id, root }
    }

    fn children(&self, descendants: usize) -> Children {
        let mut children = Children::new(1, descendants);
        children.record_pid_file(self.root.join("pids"));
        children
    }

    fn host(&self, options: HostOptions) -> (PluginHost, UnboundedReceiver<HostEvent>) {
        PluginHost::new(self.dirs.store(), options)
    }

    async fn start_running(
        &self,
        host: &PluginHost,
        events: &mut UnboundedReceiver<HostEvent>,
        children: &mut Children,
    ) -> u32 {
        host.start(&self.id).unwrap();
        let pid = record_start(events, &self.id, children).await;
        wait_for_state(events, &self.id, |s| *s == PluginState::Running).await;
        pid
    }

    async fn start_handshake(
        &self,
        host: &PluginHost,
        events: &mut UnboundedReceiver<HostEvent>,
        children: &mut Children,
    ) {
        host.start(&self.id).unwrap();
        record_start(events, &self.id, children).await;
        // The marker is written after the fake reads initialize and before it hangs.
        timeout(READY, async {
            while !self.root.join("initialize.json").is_file() {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("fake plugin did not receive initialize");
    }
}

fn options() -> HostOptions {
    HostOptions {
        timeouts: Timeouts {
            handshake: READY,
            ..Timeouts::default()
        },
        ..HostOptions::default()
    }
}

async fn record_start(
    events: &mut UnboundedReceiver<HostEvent>,
    id: &PluginId,
    children: &mut Children,
) -> u32 {
    let PluginState::Starting { pid } =
        wait_for_state(events, id, |s| matches!(s, PluginState::Starting { .. })).await
    else {
        unreachable!();
    };
    children.record_leader(pid);
    pid
}

#[test]
fn shutdown_after_success_leaves_no_child() {
    run(async {
        let fixture = Fixture::new(json!({"spawn_descendant": true}));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture.host(options());
        fixture
            .start_running(&host, &mut events, &mut children)
            .await;
        assert_eq!(host.state(&fixture.id), Some(PluginState::Running));
        let initialize: Value =
            serde_json::from_slice(&fs::read(fixture.root.join("initialize.json")).unwrap())
                .unwrap();
        assert_eq!(
            initialize,
            json!({
                "protocolVersions": [1],
                "hostVersion": fixture.dirs.store().engine().as_str(),
                "pluginId": ID,
                "grantedCapabilities": []
            })
        );

        host.shutdown().await;
        wait_for_state(&mut events, &fixture.id, |s| *s == PluginState::Stopped).await;
        let notifications = fs::read_to_string(fixture.root.join("notifications")).unwrap();
        assert!(
            notifications
                .lines()
                .any(|line| { serde_json::from_str::<Value>(line).unwrap()["method"] == "exit" })
        );
        children.assert_gone().await;
    });
}

#[test]
fn incompatible_protocol_is_refused_and_the_child_is_gone() {
    run(assert_refused("wrong_version"));
}

#[test]
fn malformed_handshake_reply_is_refused_and_the_child_is_gone() {
    run(assert_refused("malformed"));
}

async fn assert_refused(handshake: &str) {
    let fixture = Fixture::new(json!({"handshake": handshake}));
    let mut children = fixture.children(0);
    let (host, mut events) = fixture.host(options());
    host.start(&fixture.id).unwrap();
    record_start(&mut events, &fixture.id, &mut children).await;
    let refused = PluginState::Refused(Refusal::IncompatibleProtocol);
    wait_for_state(&mut events, &fixture.id, |s| *s == refused).await;
    assert_eq!(host.state(&fixture.id), Some(refused));
    assert!(!fixture.root.join("notifications").exists());
    host.shutdown().await;
    children.assert_gone().await;
}

#[test]
fn plugin_ignoring_shutdown_and_sigterm_is_killed() {
    run(async {
        let fixture = Fixture::new(json!({"ignore_shutdown": true, "spawn_descendant": true}));
        let mut children = fixture.children(1);
        let mut options = options();
        options.timeouts.shutdown = Duration::from_millis(200);
        options.timeouts.exit = Duration::from_millis(200);
        let (host, mut events) = fixture.host(options);
        fixture
            .start_running(&host, &mut events, &mut children)
            .await;
        host.stop(&fixture.id).await;
        assert_eq!(host.state(&fixture.id), Some(PluginState::Stopped));
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn dropping_the_host_without_shutdown_kills_the_children() {
    run(async {
        let fixture = Fixture::new(json!({"spawn_descendant": true}));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture.host(options());
        fixture
            .start_running(&host, &mut events, &mut children)
            .await;
        drop(host);
        children.assert_gone().await;
    });
}

#[test]
fn panic_in_the_task_owning_the_host_kills_the_children() {
    run(async {
        let fixture = Fixture::new(json!({"spawn_descendant": true}));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture.host(options());
        fixture
            .start_running(&host, &mut events, &mut children)
            .await;
        let panic = tokio::spawn(async move {
            let _host = host;
            panic!("plugin host owner panicked");
        })
        .await
        .unwrap_err();
        assert!(panic.is_panic());
        children.assert_gone().await;
    });
}

#[test]
fn disabled_and_declarative_plugins_are_never_spawned() {
    run(async {
        let dirs = PluginDirs::new();
        let disabled_root = install(
            &dirs.installed(),
            ID,
            json!({"capabilities": ["notifications"]}),
            json!({}),
        );
        let declarative_root = install(
            &dirs.installed(),
            "acme.declarative",
            json!({"main": null}),
            json!({}),
        );
        let disabled = PluginId::parse(ID).unwrap();
        let declarative = PluginId::parse("acme.declarative").unwrap();
        let store = dirs.store();
        store.enable(&declarative).unwrap();
        let mut children = Children::new(1, 0);
        children.record_pid_file(disabled_root.join("pids"));
        children.record_pid_file(declarative_root.join("pids"));
        let (host, mut events) = PluginHost::new(store.clone(), options());
        assert!(matches!(host.start(&disabled), Err(HostError::NotEnabled)));
        assert!(matches!(host.start(&declarative), Err(HostError::NoMain)));
        let registry = host.start_enabled();
        assert_eq!(
            registry.get(&disabled).unwrap().enablement,
            Enablement::Disabled
        );
        assert_eq!(
            registry.get(&declarative).unwrap().enablement,
            Enablement::Enabled
        );
        assert!(
            timeout(Duration::from_secs(1), events.recv())
                .await
                .is_err(),
            "start_enabled emitted an event for a disabled or declarative plugin",
        );
        assert!(!disabled_root.join("pids").exists());
        assert!(!declarative_root.join("pids").exists());

        // The exact same executable must spawn once enabled and granted.
        store.enable(&disabled).unwrap();
        store
            .grant(&disabled, &[Capability::Notifications])
            .unwrap();
        host.start_enabled();
        record_start(&mut events, &disabled, &mut children).await;
        wait_for_state(&mut events, &disabled, |s| *s == PluginState::Running).await;
        assert!(disabled_root.join("pids").is_file());
        assert!(!declarative_root.join("pids").exists());
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn default_timeouts_match_the_documented_values() {
    run(async {
        assert_eq!(
            HostOptions::default().timeouts,
            Timeouts {
                handshake: Duration::from_secs(10),
                request: Duration::from_secs(10),
                shutdown: Duration::from_secs(2),
                exit: Duration::from_secs(2),
            }
        );
        Children::new(0, 0).assert_gone().await;
    });
}

#[test]
fn shutdown_during_handshake_leaves_no_child_promptly() {
    run(async {
        let fixture = Fixture::new(json!({"handshake": "never"}));
        let mut children = fixture.children(0);
        let (host, mut events) = fixture.host(options());
        fixture
            .start_handshake(&host, &mut events, &mut children)
            .await;

        timeout(Duration::from_secs(5), host.shutdown())
            .await
            .expect("shutdown waited for the handshake");
        wait_for_state(&mut events, &fixture.id, |s| *s == PluginState::Stopped).await;
        children.assert_gone().await;
    });
}

#[test]
fn dropping_the_host_during_the_handshake_kills_the_child() {
    run(async {
        let fixture = Fixture::new(json!({"handshake": "never", "spawn_descendant": true}));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture.host(options());
        fixture
            .start_handshake(&host, &mut events, &mut children)
            .await;
        drop(host);
        children.assert_gone().await;
    });
}

#[test]
fn drop_kills_groups_without_polling_the_runtime() {
    let fixture = Fixture::new(json!({"spawn_descendant": true}));
    let mut children = fixture.children(1);
    let runtime = runtime();
    let host = runtime.block_on(async {
        let (host, mut events) = fixture.host(options());
        fixture
            .start_running(&host, &mut events, &mut children)
            .await;
        host
    });
    let markers = fs::read_to_string(fixture.root.join("pids")).unwrap();
    let descendants: Vec<libc::pid_t> = markers
        .lines()
        .filter_map(|line| line.strip_prefix("child "))
        .map(|pid| pid.parse().unwrap())
        .collect();
    let [descendant] = descendants[..] else {
        panic!("expected one fake plugin descendant: {markers}");
    };
    assert!(descendant > 1);
    assert_eq!(unsafe { libc::kill(descendant, 0) }, 0);
    drop(host);

    // No Tokio polling until the descendant has disappeared. An aborted task's
    // guard cannot help here, so commenting out the host's kill sweep must fail.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if unsafe { libc::kill(descendant, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "descendant survived synchronous host drop"
        );
        thread::sleep(Duration::from_millis(20));
    }
    runtime.block_on(children.assert_gone());
}

#[test]
fn second_start_is_already_running() {
    run(async {
        let fixture = Fixture::new(json!({}));
        let mut children = fixture.children(0);
        let (host, mut events) = fixture.host(options());
        let barrier = Barrier::new(2);
        let start = || {
            barrier.wait();
            host.start(&fixture.id)
        };
        let (first, second) = thread::scope(|scope| {
            let first = scope.spawn(start);
            let second = start();
            (first.join().unwrap(), second)
        });
        assert!(matches!(
            (first, second),
            (Ok(()), Err(HostError::AlreadyRunning)) | (Err(HostError::AlreadyRunning), Ok(()))
        ));
        record_start(&mut events, &fixture.id, &mut children).await;
        wait_for_state(&mut events, &fixture.id, |s| *s == PluginState::Running).await;
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
#[cfg(target_os = "macos")]
fn plugin_child_does_not_inherit_a_stray_descriptor() {
    let fixture = Fixture::new(json!({}));
    let mut children = fixture.children(0);
    let runtime = runtime();
    let (host, pid) = {
        let _spawn = crate::support::SPAWN_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut pipe = [-1; 2];
        let [read, write] = unsafe {
            assert_eq!(libc::pipe(pipe.as_mut_ptr()), 0);
            pipe.map(|fd| OwnedFd::from_raw_fd(fd))
        };
        for fd in [&read, &write] {
            assert_eq!(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) }, 0);
        }
        let (host, pid) = runtime.block_on(async {
            let (host, mut events) = fixture.host(options());
            let pid = fixture
                .start_running(&host, &mut events, &mut children)
                .await;
            (host, pid)
        });
        drop(write);
        assert!(
            reads_eof(&read, Duration::from_secs(5)),
            "the plugin holds a copy of a stray pipe"
        );
        (host, pid)
    };
    assert_eq!(unsafe { libc::kill(pid as libc::pid_t, 0) }, 0);
    runtime.block_on(async {
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[cfg(target_os = "macos")]
fn reads_eof(fd: &OwnedFd, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let mut poll_fd = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        match unsafe { libc::poll(&mut poll_fd, 1, remaining.as_millis() as libc::c_int) } {
            0 => return false,
            -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
            -1 => panic!("poll stray pipe: {}", io::Error::last_os_error()),
            _ => {
                let mut byte = 0u8;
                return unsafe { libc::read(fd.as_raw_fd(), (&raw mut byte).cast(), 1) } == 0;
            }
        }
    }
}

fn crash_once_options(handshake: Duration) -> HostOptions {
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

// Each check runs before shutdown or drop, so it fails if only those paths killed the group.
#[test]
fn refusal_kills_a_same_group_descendant_before_shutdown() {
    run(async {
        let fixture = Fixture::new(json!({"handshake": "wrong_version", "spawn_descendant": true}));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture.host(options());
        host.start(&fixture.id).unwrap();
        record_start(&mut events, &fixture.id, &mut children).await;
        let refused = PluginState::Refused(Refusal::IncompatibleProtocol);
        wait_for_state(&mut events, &fixture.id, |s| *s == refused).await;
        children.assert_gone().await;
        host.shutdown().await;
    });
}

#[test]
fn exit_during_handshake_kills_a_same_group_descendant_before_shutdown() {
    run(async {
        let fixture = Fixture::new(json!({"handshake": "exit", "spawn_descendant": true}));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture.host(crash_once_options(READY));
        host.start(&fixture.id).unwrap();
        record_start(&mut events, &fixture.id, &mut children).await;
        wait_for_state(&mut events, &fixture.id, |s| {
            matches!(
                s,
                PluginState::Crashed {
                    reason: Crash::Exited,
                    ..
                }
            )
        })
        .await;
        wait_for_state(&mut events, &fixture.id, |s| {
            *s == PluginState::CrashDisabled
        })
        .await;
        children.assert_gone().await;
        host.shutdown().await;
    });
}

#[test]
fn handshake_timeout_kills_a_same_group_descendant_before_shutdown() {
    run(async {
        let fixture = Fixture::new(json!({"handshake": "never", "spawn_descendant": true}));
        let mut children = fixture.children(1);
        // Long enough for a cold fake to write its markers before the timeout fires.
        let (host, mut events) = fixture.host(crash_once_options(Duration::from_secs(10)));
        fixture
            .start_handshake(&host, &mut events, &mut children)
            .await;
        wait_for_state(&mut events, &fixture.id, |s| {
            matches!(
                s,
                PluginState::Crashed {
                    reason: Crash::HandshakeTimeout,
                    ..
                }
            )
        })
        .await;
        wait_for_state(&mut events, &fixture.id, |s| {
            *s == PluginState::CrashDisabled
        })
        .await;
        children.assert_gone().await;
        host.shutdown().await;
    });
}

#[test]
fn crash_with_a_descendant_holding_the_pipes_is_reported_and_leaves_no_child() {
    run(async {
        let fixture = Fixture::new(json!({
            "crash_first": 1,
            "spawn_descendant": true,
            "descendant_inherits_stdio": true,
        }));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture.host(crash_once_options(READY));
        fixture
            .start_running(&host, &mut events, &mut children)
            .await;
        let crashed = timeout(
            Duration::from_secs(10),
            wait_for_state(&mut events, &fixture.id, |s| {
                matches!(s, PluginState::Crashed { .. })
            }),
        )
        .await
        .expect("an open pipe held by a descendant delayed the crash report");
        let PluginState::Crashed { reason, stderr } = crashed else {
            unreachable!();
        };
        assert_eq!(reason, Crash::Exited);
        assert!(
            stderr.contains("crash after initialized on launch 1"),
            "{stderr:?}"
        );
        wait_for_state(&mut events, &fixture.id, |s| {
            *s == PluginState::CrashDisabled
        })
        .await;
        children.assert_gone().await;
        host.shutdown().await;
    });
}

#[test]
fn stop_with_a_descendant_holding_the_pipes_leaves_no_child() {
    run(async {
        let fixture = Fixture::new(json!({
            "spawn_descendant": true,
            "descendant_inherits_stdio": true,
        }));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture.host(options());
        fixture
            .start_running(&host, &mut events, &mut children)
            .await;
        timeout(Duration::from_secs(10), host.stop(&fixture.id))
            .await
            .expect("stop waited on a pipe held by a descendant");
        assert_eq!(host.state(&fixture.id), Some(PluginState::Stopped));
        children.assert_gone().await;
        host.shutdown().await;
    });
}
