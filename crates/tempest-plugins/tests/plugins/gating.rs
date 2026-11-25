use std::{fs, path::PathBuf, time::Duration};

use serde_json::{Value, json};
use tempest_plugins::{
    CAPABILITY_DENIED, Capability, HostError, HostEvent, HostOptions, Level, PluginHost, PluginId,
    PluginState, Refusal, Store, Timeouts,
};
use tokio::{sync::mpsc::Receiver, time::timeout};

use crate::support::{PluginDirs, children::Children, fake::install, run, wait_for_state};

const ID: &str = "acme.gating";
const COMMAND: &str = "acme.gating.run";
const METHOD: &str = "host/showNotification";
const READY: Duration = Duration::from_secs(30);

struct Fixture {
    _dirs: PluginDirs,
    store: Store,
    id: PluginId,
    root: PathBuf,
}

impl Fixture {
    fn new(declared: bool, granted: bool, scenario: Value) -> Self {
        Self::with_peer(declared, granted, &[], scenario)
    }

    fn with_peer(declared: bool, granted: bool, args: &[&str], scenario: Value) -> Self {
        let dirs = PluginDirs::new();
        let capabilities = if declared {
            vec!["notifications"]
        } else {
            vec![]
        };
        let root = install(
            &dirs.installed(),
            ID,
            json!({
                "capabilities": capabilities,
                "main": {"command": "bin/plugin", "args": args},
            }),
            scenario,
        );
        let store = dirs.store();
        let id = PluginId::parse(ID).unwrap();
        store.enable(&id).unwrap();
        if granted {
            store.grant(&id, &[Capability::Notifications]).unwrap();
        }
        Self {
            _dirs: dirs,
            store,
            id,
            root,
        }
    }

    fn host(&self, request: Duration) -> (PluginHost, Receiver<HostEvent>) {
        PluginHost::new(
            self.store.clone(),
            HostOptions {
                timeouts: Timeouts {
                    handshake: READY,
                    request,
                    ..Timeouts::default()
                },
                ..HostOptions::default()
            },
        )
    }

    fn children(&self, launches: usize) -> Children {
        let mut children = Children::new(launches, 0);
        children.record_pid_file(self.root.join("pids"));
        children
    }

    async fn start(
        &self,
        host: &PluginHost,
        events: &mut Receiver<HostEvent>,
        children: &mut Children,
    ) -> Vec<HostEvent> {
        host.start(&self.id).await.unwrap();
        let PluginState::Starting { pid } = wait_for_state(events, &self.id, |state| {
            matches!(state, PluginState::Starting { .. })
        })
        .await
        else {
            unreachable!();
        };
        children.record_leader(pid);
        timeout(READY, async {
            let mut early = Vec::new();
            loop {
                match events.recv().await.unwrap() {
                    event @ HostEvent::Notification { .. } => early.push(event),
                    HostEvent::State { plugin, state } => {
                        assert_eq!(plugin, self.id);
                        assert_eq!(state, PluginState::Running);
                        return early;
                    }
                }
            }
        })
        .await
        .expect("plugin did not reach Running")
    }

    async fn execute(&self, host: &PluginHost) -> Value {
        host.execute_command(&self.id, COMMAND, json!([]))
            .await
            .unwrap()
    }

    fn records(&self, name: &str) -> Vec<Value> {
        fs::read_to_string(self.root.join(name))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

fn notification_params() -> Value {
    json!({"level": "warning", "message": "hello"})
}

fn host_call(method: &str, params: Value) -> Value {
    json!({"call_after_initialized": {"method": method, "params": params}})
}

async fn run_host_call(
    declared: bool,
    granted: bool,
    method: &str,
    params: Value,
) -> (Value, Vec<HostEvent>) {
    let fixture = Fixture::new(declared, granted, host_call(method, params));
    let mut children = fixture.children(1);
    let (host, mut events) = fixture.host(READY);
    let mut received = fixture.start(&host, &mut events, &mut children).await;
    let reply = fixture.execute(&host).await;
    while let Ok(event) = events.try_recv() {
        received.push(event);
    }
    host.shutdown().await;
    children.assert_gone().await;
    (reply["call"].clone(), received)
}

#[test]
fn declared_and_granted_call_is_delivered() {
    run(async {
        let (call, events) = run_host_call(true, true, METHOD, notification_params()).await;
        assert_eq!(call, json!({"result": null}));
        assert_eq!(
            events,
            [HostEvent::Notification {
                plugin: PluginId::parse(ID).unwrap(),
                level: Level::Warning,
                message: "hello".into(),
            }]
        );
    });
}

#[test]
fn flooding_notifications_is_bounded_and_other_commands_keep_working() {
    run(async {
        const CAPACITY: usize = 64;
        const BURST: usize = 96;
        let fixture = Fixture::with_peer(true, true, &["--notifications"], json!({"burst": BURST}));
        let other = PluginId::parse("acme.other").unwrap();
        let other_root = install(
            &fixture._dirs.installed(),
            other.as_str(),
            json!({}),
            json!({}),
        );
        fixture.store.enable(&other).unwrap();
        let (host, mut events) = fixture.host(READY);
        let mut children = fixture.children(1);
        let mut other_children = Children::new(1, 0);
        other_children.record_pid_file(other_root.join("pids"));
        fixture.start(&host, &mut events, &mut children).await;
        host.start(&other).await.unwrap();
        let PluginState::Starting { pid } = wait_for_state(&mut events, &other, |state| {
            matches!(state, PluginState::Starting { .. })
        })
        .await
        else {
            unreachable!();
        };
        other_children.record_leader(pid);
        wait_for_state(&mut events, &other, |state| *state == PluginState::Running).await;

        let replies = fixture.execute(&host).await;
        let other_reply = host
            .execute_command(&other, "acme.other.run", Value::Null)
            .await;
        let mut queued = Vec::new();
        while let Ok(event) = events.try_recv() {
            queued.push(event);
        }
        host.shutdown().await;
        children.assert_gone().await;
        other_children.assert_gone().await;

        assert_eq!(
            queued.len(),
            CAPACITY,
            "notification queue exceeded its capacity"
        );
        for (index, event) in queued.into_iter().enumerate() {
            assert_eq!(
                event,
                HostEvent::Notification {
                    plugin: fixture.id.clone(),
                    level: Level::Info,
                    message: index.to_string(),
                }
            );
        }
        let replies = replies.as_array().unwrap();
        assert_eq!(replies.len(), BURST);
        assert!(replies[..CAPACITY].iter().all(Value::is_null));
        assert!(
            replies[CAPACITY..]
                .iter()
                .all(|reply| reply["code"] == -32011)
        );
        assert_eq!(other_reply.unwrap(), json!({"call": "pending"}));
    });
}

#[test]
fn refused_peer_cannot_send_a_notification_before_admission() {
    run(async {
        let fixture = Fixture::with_peer(
            true,
            true,
            &["--notifications"],
            json!({"refuse_handshake": true}),
        );
        let (host, mut events) = fixture.host(READY);
        let mut children = fixture.children(1);
        host.start(&fixture.id).await.unwrap();
        let mut notifications = Vec::new();
        timeout(READY, async {
            loop {
                match events.recv().await.unwrap() {
                    HostEvent::State {
                        state: PluginState::Starting { pid },
                        ..
                    } => {
                        children.record_leader(pid);
                    }
                    HostEvent::State {
                        state: PluginState::Refused(Refusal::IncompatibleProtocol),
                        ..
                    } => {
                        break;
                    }
                    HostEvent::State { state, .. } => panic!("unexpected plugin state: {state:?}"),
                    event @ HostEvent::Notification { .. } => notifications.push(event),
                }
            }
        })
        .await
        .expect("plugin was not refused");
        children.assert_gone().await;
        host.shutdown().await;
        assert!(
            notifications.is_empty(),
            "pre-admission events: {notifications:?}"
        );
        let reply: Value =
            serde_json::from_slice(&fs::read(fixture.root.join("early-reply.json")).unwrap())
                .unwrap();
        assert_eq!(reply["code"], -32012);
    });
}

#[test]
fn declared_but_not_granted_call_is_denied_with_32010() {
    run(async {
        let (call, events) = run_host_call(true, false, METHOD, notification_params()).await;
        assert_eq!(call["error"]["code"], -32010);
        assert!(events.is_empty());
    });
}

#[test]
fn granted_but_not_declared_call_is_denied_with_32010() {
    run(async {
        let (call, events) = run_host_call(false, true, METHOD, notification_params()).await;
        assert_eq!(call["error"]["code"], -32010);
        assert!(events.is_empty());
    });
}

#[test]
fn denial_names_the_capability_and_method() {
    run(async {
        let (call, _) = run_host_call(false, false, METHOD, notification_params()).await;
        assert_eq!(
            call["error"],
            json!({
                "code": CAPABILITY_DENIED,
                "message": "capability denied",
                "data": {"capability": "notifications", "method": "host/showNotification"},
            })
        );
    });
}

#[test]
fn unknown_host_method_gets_32601() {
    run(async {
        let (call, events) = run_host_call(true, true, "host/unknown", notification_params()).await;
        assert_eq!(call["error"]["code"], -32601);
        assert!(events.is_empty());
    });
}

#[test]
fn invalid_host_call_params_get_32602() {
    run(async {
        let (call, events) =
            run_host_call(true, true, METHOD, json!({"level": "info", "message": 42})).await;
        assert_eq!(call["error"]["code"], -32602);
        assert!(events.is_empty());
    });
}

#[test]
fn revoke_takes_effect_on_the_next_spawn() {
    run(async {
        let fixture = Fixture::new(true, true, host_call(METHOD, notification_params()));
        let mut children = fixture.children(2);
        let (host, mut events) = fixture.host(READY);
        fixture.start(&host, &mut events, &mut children).await;
        assert_eq!(
            fixture.execute(&host).await,
            json!({"call": {"result": null}})
        );
        fixture
            .store
            .revoke(&fixture.id, &[Capability::Notifications])
            .unwrap();
        host.stop(&fixture.id).await;
        wait_for_state(&mut events, &fixture.id, |state| {
            *state == PluginState::Stopped
        })
        .await;

        let early = fixture.start(&host, &mut events, &mut children).await;
        assert_eq!(
            fixture.execute(&host).await["call"]["error"]["code"],
            -32010
        );
        assert!(early.is_empty());
        assert!(events.try_recv().is_err());
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn initialize_lists_only_effective_capabilities() {
    run(async {
        for (declared, granted, expected) in [
            (true, true, json!(["notifications"])),
            (true, false, json!([])),
            (false, true, json!([])),
        ] {
            let fixture = Fixture::new(declared, granted, json!({}));
            let mut children = fixture.children(1);
            let (host, mut events) = fixture.host(READY);
            fixture.start(&host, &mut events, &mut children).await;
            let initialize: Value =
                serde_json::from_slice(&fs::read(fixture.root.join("initialize.json")).unwrap())
                    .unwrap();
            assert_eq!(initialize["grantedCapabilities"], expected);
            host.shutdown().await;
            children.assert_gone().await;
        }
    });
}

#[test]
fn undeclared_command_is_rejected_before_sending() {
    run(async {
        let fixture = Fixture::new(false, false, json!({}));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture.host(READY);
        assert!(matches!(
            host.execute_command(&fixture.id, COMMAND, Value::Null)
                .await,
            Err(HostError::NotRunning)
        ));
        fixture.start(&host, &mut events, &mut children).await;
        assert!(matches!(
            host.execute_command(&fixture.id, "acme.gating.undeclared", Value::Null)
                .await,
            Err(HostError::UndeclaredCommand)
        ));
        assert_eq!(fixture.execute(&host).await, json!({"call": "pending"}));
        let commands = fixture.records("commands");
        assert_eq!(commands.len(), 1);
        assert_eq!(
            commands[0]["params"],
            json!({"command": COMMAND, "args": []})
        );
        host.stop(&fixture.id).await;
        assert!(matches!(
            host.execute_command(&fixture.id, COMMAND, Value::Null)
                .await,
            Err(HostError::NotRunning)
        ));
        host.shutdown().await;
        children.assert_gone().await;
    });
}

#[test]
fn request_timeout_keeps_the_plugin_running_then_shutdown_leaves_no_child() {
    run(async {
        let fixture = Fixture::new(false, false, json!({"on_execute": "hang_once"}));
        let mut children = fixture.children(1);
        let (host, mut events) = fixture.host(Duration::from_secs(3));
        fixture.start(&host, &mut events, &mut children).await;
        assert!(matches!(
            host.execute_command(&fixture.id, COMMAND, json!(["hang"]))
                .await,
            Err(HostError::Timeout)
        ));
        assert_eq!(host.state(&fixture.id), Some(PluginState::Running));
        assert_eq!(fixture.execute(&host).await, json!({"call": "pending"}));

        let commands = fixture.records("commands");
        assert_eq!(commands.len(), 2);
        assert_eq!(
            commands[0]["params"],
            json!({"command": COMMAND, "args": ["hang"]})
        );
        let timed_out_id = commands[0]["id"].as_u64().unwrap();
        assert!(
            fixture.records("notifications").contains(&json!({
                "method": "$/cancelRequest", "params": {"id": timed_out_id},
            })),
            "timed-out request {timed_out_id} was not cancelled"
        );
        host.shutdown().await;
        children.assert_gone().await;
    });
}
