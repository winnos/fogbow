use std::{fs, path::PathBuf, time::Duration};

use serde_json::{Value, json};
use tempest_plugins::{
    Capability, Crash, Enablement, HostError, HostEvent, HostOptions, Notice, PluginHost, PluginId,
    PluginState, REQUIRED_FILE, Refusal, RestartPolicy, Source, StoreError, Timeouts, suggestions,
};
use tempest_project::TrustStore;
use tokio::{
    sync::mpsc::Receiver,
    time::{sleep, timeout},
};

use crate::support::{PluginDirs, children::Children, fake::install, run, wait_for_state};

const ID: &str = "acme.restart";
const COMMAND: &str = "acme.restart.run";
const BASE: Duration = Duration::from_millis(50);

fn policy() -> RestartPolicy {
    RestartPolicy {
        window: Duration::from_secs(120),
        base_delay: BASE,
        ..RestartPolicy::default()
    }
}

fn options(restart: RestartPolicy) -> HostOptions {
    HostOptions {
        timeouts: Timeouts {
            handshake: Duration::from_secs(30),
            ..Timeouts::default()
        },
        restart,
    }
}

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

    async fn start(&self, restart: RestartPolicy) -> (PluginHost, Receiver<HostEvent>) {
        let (host, events) = PluginHost::new(self.dirs.store(), options(restart));
        host.start(&self.id).await.unwrap();
        (host, events)
    }

    fn children(&self, launches: usize) -> Children {
        let mut children = Children::new(launches, 0);
        children.record_pid_file(self.root.join("pids"));
        children
    }

    fn launches(&self) -> usize {
        fs::read_to_string(self.root.join("launches"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    fn enablement(&self) -> Enablement {
        self.dirs
            .store()
            .discover()
            .get(&self.id)
            .unwrap()
            .enablement
    }

    async fn running(&self, events: &mut Receiver<HostEvent>, children: &mut Children) {
        starting(events, &self.id, children).await;
        wait_for_state(events, &self.id, |state| *state == PluginState::Running).await;
    }

    async fn crashed(&self, events: &mut Receiver<HostEvent>, children: &mut Children) {
        self.running(events, children).await;
        wait_for_state(events, &self.id, |state| {
            matches!(
                state,
                PluginState::Crashed {
                    reason: Crash::Exited,
                    ..
                }
            )
        })
        .await;
    }

    async fn restarting(&self, events: &mut Receiver<HostEvent>, delay: Duration) {
        wait_for_state(events, &self.id, |state| {
            *state == PluginState::Restarting { delay }
        })
        .await;
    }

    async fn crash_loop(&self, events: &mut Receiver<HostEvent>, children: &mut Children) {
        for delay in [BASE, BASE * 2] {
            self.crashed(events, children).await;
            self.restarting(events, delay).await;
        }
        self.crashed(events, children).await;
        wait_for_state(events, &self.id, |state| {
            *state == PluginState::CrashDisabled
        })
        .await;
    }

    async fn execute(&self, host: &PluginHost) {
        assert_eq!(
            host.execute_command(&self.id, COMMAND, Value::Null)
                .await
                .unwrap(),
            json!({"call": "pending"})
        );
    }
}

async fn starting(events: &mut Receiver<HostEvent>, id: &PluginId, children: &mut Children) {
    let PluginState::Starting { pid } = wait_for_state(events, id, |state| {
        matches!(state, PluginState::Starting { .. })
    })
    .await
    else {
        unreachable!();
    };
    children.record_leader(pid);
}

#[test]
fn crash_loop_ends_crash_disabled_and_persists_the_flag() {
    run(async {
        let fixture = Fixture::new(json!({"crash_first": 5}));
        let mut children = fixture.children(3);
        let (host, mut events) = fixture.start(policy()).await;
        fixture.crash_loop(&mut events, &mut children).await;
        assert_eq!(host.state(&fixture.id), Some(PluginState::CrashDisabled));
        assert_eq!(fixture.enablement(), Enablement::CrashDisabled);
        assert!(matches!(
            host.start(&fixture.id).await,
            Err(HostError::NotEnabled)
        ));
        assert_eq!(fixture.launches(), 3);
        children.assert_gone().await;
        host.shutdown().await;
    });
}

#[test]
fn crash_then_healthy_restarts_and_runs() {
    run(async {
        let fixture = Fixture::new(json!({"crash_first": 1}));
        let mut children = fixture.children(2);
        let (host, mut events) = fixture.start(policy()).await;
        fixture.crashed(&mut events, &mut children).await;
        fixture.restarting(&mut events, BASE).await;
        fixture.running(&mut events, &mut children).await;
        fixture.execute(&host).await;
        assert_eq!(fixture.launches(), 2);
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn crashes_outside_the_window_do_not_accumulate() {
    run(async {
        let fixture = Fixture::new(json!({"crash_first": 4}));
        let mut children = fixture.children(5);
        let (host, mut events) = fixture
            .start(RestartPolicy {
                window: Duration::from_millis(10),
                ..policy()
            })
            .await;
        for _ in 0..4 {
            fixture.crashed(&mut events, &mut children).await;
            fixture.restarting(&mut events, BASE).await;
        }
        fixture.running(&mut events, &mut children).await;
        fixture.execute(&host).await;
        assert_eq!(fixture.enablement(), Enablement::Enabled);
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn enable_clears_the_crash_flag_and_restarts() {
    run(async {
        let fixture = Fixture::new(json!({"crash_first": 3}));
        let mut children = fixture.children(4);
        let (host, mut events) = fixture.start(policy()).await;
        fixture.crash_loop(&mut events, &mut children).await;
        assert_eq!(fixture.enablement(), Enablement::CrashDisabled);

        host.enable(&fixture.id).await.unwrap();
        fixture.running(&mut events, &mut children).await;
        fixture.execute(&host).await;
        assert_eq!(fixture.enablement(), Enablement::Enabled);
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn disable_and_uninstall_stop_a_running_plugin() {
    run(async {
        let fixture = Fixture::new(json!({}));
        let mut first = fixture.children(1);
        // Uninstall removes the PID log, so track this instance using Starting.
        let mut last = Children::new(1, 0);
        let (host, mut events) = fixture.start(policy()).await;
        fixture.running(&mut events, &mut first).await;
        host.disable(&fixture.id).await.unwrap();
        wait_for_state(&mut events, &fixture.id, |state| {
            *state == PluginState::Stopped
        })
        .await;
        first.assert_gone().await;
        assert_eq!(fixture.enablement(), Enablement::Disabled);

        host.enable(&fixture.id).await.unwrap();
        fixture.running(&mut events, &mut last).await;
        host.uninstall(&fixture.id).await.unwrap();
        wait_for_state(&mut events, &fixture.id, |state| {
            *state == PluginState::Stopped
        })
        .await;
        last.assert_gone().await;
        assert!(!fixture.root.exists());
        assert!(fixture.dirs.store().discover().get(&fixture.id).is_none());
        host.shutdown().await;
    });
}

#[test]
fn concurrent_start_cannot_relaunch_during_disable() {
    run(async {
        let fixture = Fixture::new(json!({}));
        let mut first = fixture.children(1);
        let (host, mut events) = fixture.start(policy()).await;
        fixture.running(&mut events, &mut first).await;

        let mut disable = std::pin::pin!(host.disable(&fixture.id));
        assert!(futures_util::poll!(disable.as_mut()).is_pending());
        wait_for_state(&mut events, &fixture.id, |state| {
            *state == PluginState::Stopped
        })
        .await;
        first.assert_gone().await;

        // The supervisor has vacated its slot, but disable has not written state yet.
        let mut start = std::pin::pin!(host.start(&fixture.id));
        let mut extra = None;
        let attempted = futures_util::poll!(start.as_mut());
        if matches!(attempted, std::task::Poll::Ready(Ok(()))) {
            let mut children = Children::new(1, 0);
            fixture.running(&mut events, &mut children).await;
            extra = Some(children);
        }
        disable.await.unwrap();
        let result = match attempted {
            std::task::Poll::Ready(result) => result,
            std::task::Poll::Pending => start.await,
        };
        let state = host.state(&fixture.id);
        let launches = fixture.launches();
        assert_eq!(fixture.enablement(), Enablement::Disabled);
        host.stop(&fixture.id).await;
        if let Some(children) = extra {
            children.assert_gone().await;
        }
        assert_eq!(state, Some(PluginState::Stopped));
        assert_eq!(launches, 1);
        assert!(matches!(result, Err(HostError::NotEnabled)));
    });
}

#[test]
fn disable_yields_while_the_store_lock_is_held() {
    run(async {
        let fixture = Fixture::new(json!({}));
        let store = fixture.dirs.store();
        let lock = fs::OpenOptions::new()
            .write(true)
            .open(store.plugins_dir().join("state.lock"))
            .unwrap();
        lock.lock().unwrap();
        let (release, held) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            // Release even on regression so a blocked runtime can report the failure.
            let released = held.recv_timeout(Duration::from_secs(3));
            drop(lock);
            released
        });
        let (host, _) = PluginHost::new(store, options(policy()));
        let mut disable = std::pin::pin!(host.disable(&fixture.id));
        let first_poll = futures_util::poll!(disable.as_mut());
        tokio::task::yield_now().await;
        let _ = release.send(());
        let released = holder.join().unwrap();
        let yielded = first_poll.is_pending();
        match first_poll {
            std::task::Poll::Pending => disable.await.unwrap(),
            std::task::Poll::Ready(result) => result.unwrap(),
        }
        assert!(
            yielded,
            "disable blocked the runtime until state.lock was released"
        );
        assert!(
            released.is_ok(),
            "only the watchdog could release state.lock"
        );
        assert_eq!(fixture.enablement(), Enablement::Disabled);
    });
}

#[test]
fn refused_plugin_is_not_restarted() {
    run(async {
        let fixture = Fixture::new(json!({"handshake": "wrong_version"}));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture.start(policy()).await;
        starting(&mut events, &fixture.id, &mut children).await;
        wait_for_state(&mut events, &fixture.id, |state| {
            *state == PluginState::Refused(Refusal::IncompatibleProtocol)
        })
        .await;
        assert!(timeout(BASE * 4, events.recv()).await.is_err());
        assert_eq!(fixture.launches(), 1);
        assert_eq!(fixture.enablement(), Enablement::Enabled);
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn default_restart_policy_matches_the_documented_values() {
    assert_eq!(
        HostOptions::default().restart,
        RestartPolicy {
            max_crashes: 3,
            window: Duration::from_secs(300),
            base_delay: Duration::from_secs(1),
        }
    );
}

#[test]
fn dropping_the_host_during_restart_backoff_spawns_nothing() {
    run(async {
        let fixture = Fixture::new(json!({"crash_first": 5}));
        let delay = Duration::from_secs(2);
        let mut children = fixture.children(1);
        let (host, mut events) = fixture
            .start(RestartPolicy {
                base_delay: delay,
                ..policy()
            })
            .await;
        fixture.crashed(&mut events, &mut children).await;
        fixture.restarting(&mut events, delay).await;
        drop(host);
        sleep(delay + BASE).await;
        assert_eq!(fixture.launches(), 1);
        assert_eq!(fixture.enablement(), Enablement::Enabled);
        children.assert_gone().await;
    });
}

#[test]
fn enable_during_restarting_wins_over_the_crash_loop() {
    run(async {
        let fixture = Fixture::new(json!({"crash_first": 2}));
        let mut children = fixture.children(3);
        let (host, mut events) = fixture
            .start(RestartPolicy {
                max_crashes: 2,
                ..policy()
            })
            .await;
        fixture.crashed(&mut events, &mut children).await;
        fixture.restarting(&mut events, BASE).await;
        host.enable(&fixture.id).await.unwrap();
        wait_for_state(&mut events, &fixture.id, |state| {
            *state == PluginState::Stopped
        })
        .await;
        fixture.crashed(&mut events, &mut children).await;
        fixture.restarting(&mut events, BASE).await;
        fixture.running(&mut events, &mut children).await;
        fixture.execute(&host).await;
        assert_eq!(fixture.enablement(), Enablement::Enabled);
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn stop_interrupts_crash_disable_waiting_for_the_state_lock() {
    let fixture = Fixture::new(json!({"crash_first": 1}));
    run(async {
        let store = fixture.dirs.store();
        let lock = fs::OpenOptions::new()
            .write(true)
            .open(store.plugins_dir().join("state.lock"))
            .unwrap();
        lock.lock().unwrap();
        let mut children = fixture.children(1);
        let (host, mut events) = fixture
            .start(RestartPolicy {
                max_crashes: 1,
                ..policy()
            })
            .await;
        fixture.crashed(&mut events, &mut children).await;
        assert!(timeout(BASE * 2, events.recv()).await.is_err());
        timeout(Duration::from_secs(2), host.stop(&fixture.id))
            .await
            .unwrap();
        wait_for_state(&mut events, &fixture.id, |state| {
            *state == PluginState::Stopped
        })
        .await;
        drop(lock);
        host.shutdown().await;
        children.assert_gone().await;
    });
    // Runtime teardown has joined any persistence task.
    assert_eq!(fixture.enablement(), Enablement::Enabled);
}

#[test]
fn plugin_directory_inside_a_project_is_never_discovered_or_run() {
    run(async {
        let dirs = PluginDirs::new();
        let trusted = tempfile::tempdir().unwrap();
        let untrusted = tempfile::tempdir().unwrap();
        let trust_dir = tempfile::tempdir().unwrap();
        let mut trust = TrustStore::load(trust_dir.path());
        trust.trust(trusted.path()).unwrap();
        assert!(trust.is_trusted(trusted.path()));
        assert!(!trust.is_trusted(untrusted.path()));

        let store = dirs.store();
        let mut children = Children::new(2, 0);
        let (host, mut events) = PluginHost::new(store.clone(), options(policy()));
        for (project, name) in [
            (trusted.path(), "acme.trusted"),
            (untrusted.path(), "acme.untrusted"),
        ] {
            let id = PluginId::parse(name).unwrap();
            let root = install(
                &project.join(".tempest/plugins/installed"),
                name,
                json!({"capabilities": ["notifications"]}),
                json!({}),
            );
            children.record_pid_file(root.join("pids"));
            fs::write(
                project.join(REQUIRED_FILE),
                json!({"required": [name]}).to_string(),
            )
            .unwrap();
            let registry = host.start_enabled().await.unwrap();
            assert!(registry.get(&id).is_none());
            assert_eq!(
                suggestions(project, &registry),
                (vec![Notice::NotInstalled { id: id.clone() }], vec![])
            );
            assert!(!root.join("pids").exists());

            let installed = dirs.installed().join(name);
            fs::create_dir_all(installed.join("bin")).unwrap();
            fs::hard_link(root.join("bin/plugin"), installed.join("bin/plugin")).unwrap();
            for file in ["tempest-plugin.json", "scenario.json"] {
                fs::copy(root.join(file), installed.join(file)).unwrap();
            }
            children.record_pid_file(installed.join("pids"));
            store.enable(&id).unwrap();
            store.grant(&id, &[Capability::Notifications]).unwrap();
            let registry = host.start_enabled().await.unwrap();
            assert_eq!(suggestions(project, &registry), (vec![], vec![]));
            starting(&mut events, &id, &mut children).await;
            wait_for_state(&mut events, &id, |state| *state == PluginState::Running).await;
            assert!(installed.join("pids").is_file());
            assert!(!root.join("pids").exists());
        }
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn disable_through_the_store_during_backoff_prevents_the_relaunch() {
    run(async {
        let fixture = Fixture::new(json!({"crash_first": 5}));
        let delay = Duration::from_millis(500);
        let mut children = fixture.children(1);
        let (host, mut events) = fixture
            .start(RestartPolicy {
                base_delay: delay,
                ..policy()
            })
            .await;
        fixture.crashed(&mut events, &mut children).await;
        fixture.restarting(&mut events, delay).await;
        // Another process may change the state file, so the host is not told about this.
        fixture.dirs.store().disable(&fixture.id).unwrap();
        wait_for_state(&mut events, &fixture.id, |state| {
            *state == PluginState::Stopped
        })
        .await;
        assert_eq!(fixture.launches(), 1);
        assert_eq!(fixture.enablement(), Enablement::Disabled);
        children.assert_gone().await;
        host.shutdown().await;
    });
}

#[test]
fn version_change_during_backoff_resets_the_crash_history() {
    run(async {
        let fixture = Fixture::new(json!({"crash_first": 5}));
        let delay = Duration::from_millis(500);
        let mut children = fixture.children(3);
        let (host, mut events) = fixture
            .start(RestartPolicy {
                max_crashes: 2,
                base_delay: delay,
                ..policy()
            })
            .await;
        fixture.crashed(&mut events, &mut children).await;
        fixture.restarting(&mut events, delay).await;
        let manifest_path = fixture.root.join("tempest-plugin.json");
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        manifest["version"] = json!("1.0.1");
        fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

        // Without the reset this second crash would reach max_crashes.
        fixture.crashed(&mut events, &mut children).await;
        fixture.restarting(&mut events, delay).await;
        fixture.crashed(&mut events, &mut children).await;
        wait_for_state(&mut events, &fixture.id, |state| {
            *state == PluginState::CrashDisabled
        })
        .await;
        assert_eq!(fixture.launches(), 3);
        assert_eq!(fixture.enablement(), Enablement::CrashDisabled);
        let state: Value = serde_json::from_slice(
            &fs::read(fixture.dirs.store().plugins_dir().join("state.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(state["plugins"][ID]["crashDisabled"], "1.0.1");
        children.assert_gone().await;
        host.shutdown().await;
    });
}

#[test]
fn backoff_is_capped_at_30s_and_shutdown_interrupts_it() {
    run(async {
        let fixture = Fixture::new(json!({"crash_first": 5}));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture
            .start(RestartPolicy {
                base_delay: Duration::from_secs(3600),
                ..policy()
            })
            .await;
        fixture.crashed(&mut events, &mut children).await;
        fixture
            .restarting(&mut events, Duration::from_secs(30))
            .await;
        timeout(Duration::from_secs(5), host.shutdown())
            .await
            .expect("shutdown waited for the restart backoff");
        wait_for_state(&mut events, &fixture.id, |state| {
            *state == PluginState::Stopped
        })
        .await;
        assert_eq!(fixture.launches(), 1);
        assert_eq!(fixture.enablement(), Enablement::Enabled);
        children.assert_gone().await;
    });
}

const BUNDLED: &str = "tempest.bundled";

fn bundled_fixture() -> (PluginDirs, PluginId, PathBuf) {
    let dirs = PluginDirs::new();
    let root = install(&dirs.bundled(), BUNDLED, json!({}), json!({}));
    (dirs, PluginId::parse(BUNDLED).unwrap(), root)
}

#[test]
fn host_uninstall_of_a_bundled_plugin_is_refused_and_keeps_it() {
    run(async {
        let (dirs, id, root) = bundled_fixture();
        let mut children = Children::new(1, 0);
        children.record_pid_file(root.join("pids"));
        let (host, mut events) = PluginHost::new(dirs.store(), options(policy()));
        host.start(&id).await.unwrap();
        starting(&mut events, &id, &mut children).await;
        wait_for_state(&mut events, &id, |state| *state == PluginState::Running).await;

        assert!(matches!(
            host.uninstall(&id).await,
            Err(HostError::Store(StoreError::BundledNotUninstallable))
        ));
        assert!(root.join("tempest-plugin.json").is_file());
        assert!(root.join("bin/plugin").is_file());
        let registry = dirs.store().discover();
        let plugin = registry.get(&id).unwrap();
        assert_eq!(plugin.source, Source::Bundled);
        assert_eq!(plugin.enablement, Enablement::Enabled);
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn refused_bundled_uninstall_leaves_the_plugin_running() {
    run(async {
        let (dirs, id, root) = bundled_fixture();
        let mut children = Children::new(1, 0);
        children.record_pid_file(root.join("pids"));
        let (host, mut events) = PluginHost::new(dirs.store(), options(policy()));
        host.start(&id).await.unwrap();
        starting(&mut events, &id, &mut children).await;
        wait_for_state(&mut events, &id, |state| *state == PluginState::Running).await;

        let refused = host.uninstall(&id).await;
        let state = host.state(&id);
        host.shutdown().await;
        children.assert_gone().await;
        assert!(matches!(
            refused,
            Err(HostError::Store(StoreError::BundledNotUninstallable))
        ));
        assert_eq!(
            state,
            Some(PluginState::Running),
            "a refused uninstall stopped the plugin"
        );
    });
}
