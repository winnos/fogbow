#![cfg(unix)]

use std::{
    fs,
    future::Future,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::{Value, json};
use tempest_agent::{
    event::AgentEvent,
    preset::Protocol,
    session::{self, Config, Session},
};
use tempest_project::TrustStore;
use tokio::{runtime::Builder, sync::mpsc, time::timeout};

const SESSION_ID: &str = "sess-fixture-0001";
type Events = mpsc::UnboundedReceiver<AgentEvent>;

struct Fake {
    _dir: tempfile::TempDir,
    root: PathBuf,
    canonical: PathBuf,
    trust: PathBuf,
    bin: PathBuf,
    log: PathBuf,
}

impl Fake {
    fn scenario(steps: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let canonical = dir.path().canonicalize().unwrap().join("project");
        fs::create_dir(&canonical).unwrap();
        let root = dir.path().join("linked-project");
        symlink(&canonical, &root).unwrap();
        let trust = dir.path().join("support");
        TrustStore::load(&trust).trust(&root).unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let script = dir.path().join("scenario.json");
        let log = dir.path().join("wire-log");
        let steps = serde_json::to_string(&steps).unwrap();
        fs::write(
            &script,
            steps.replace("{VERSION}", env!("CARGO_PKG_VERSION")),
        )
        .unwrap();
        let stub = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-acp-agent.py");
        let escape = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\"'\"'"));
        let wrapper = bin.join("fake-acp");
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nexec /usr/bin/python3 {} --script {} --log {} \"$@\"\n",
                escape(&stub),
                escape(&script),
                escape(&log)
            ),
        )
        .unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            _dir: dir,
            root,
            canonical,
            trust,
            bin,
            log,
        }
    }

    fn config(&self) -> Config {
        let mut config = Config::new(
            self.root.clone(),
            self.trust.clone(),
            self.bin.join("fake-acp"),
            self.bin.clone().into_os_string(),
        );
        config.protocol = Protocol::Acp;
        config.acp_args = vec!["--acp".into()];
        config
    }

    fn log(&self) -> Vec<Value> {
        fs::read_to_string(&self.log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

fn fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/acp")
        .join(format!("scenario-{name}.json"));
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn run(test: impl Future<Output = ()>) {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            timeout(Duration::from_secs(10), test)
                .await
                .expect("ACP test timed out");
        });
}

async fn next(events: &mut Events) -> AgentEvent {
    events.recv().await.expect("ACP events closed")
}

fn ready(can_load: bool) -> AgentEvent {
    AgentEvent::SessionReady {
        session_id: SESSION_ID.into(),
        can_load,
    }
}

async fn successful_tail(session: Session, events: &mut Events) {
    assert!(session.shutdown().await.unwrap().success());
    assert!(
        matches!(next(events).await, AgentEvent::Exited { status: Some(status), .. } if status.success())
    );
    assert_eq!(events.recv().await, None);
}

#[test]
fn initializes_version_one_and_opens_a_session_in_the_canonical_root() {
    run(async {
        let fake = Fake::scenario(fixture("handshake"));
        let (session, mut events) = session::start(fake.config()).unwrap();
        assert_eq!(next(&mut events).await, ready(false));
        successful_tail(session, &mut events).await;
        let log = fake.log();
        assert_eq!(log[0]["argv"], json!(["--acp"]));
        assert_eq!(log[0]["cwd"], json!(fake.canonical));
        assert_eq!(
            log[1]["received"]["params"],
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {"fs": {"readTextFile": true, "writeTextFile": true}, "terminal": false},
                "clientInfo": {"name": "tempest", "title": "Tempest", "version": env!("CARGO_PKG_VERSION")}
            })
        );
        assert_eq!(
            log[2]["received"]["params"],
            json!({"cwd": fake.canonical, "mcpServers": []})
        );
    });
}

#[test]
fn unsupported_version_closes_and_reaps_without_opening_a_session() {
    run(async {
        let fake = Fake::scenario(fixture("version-2"));
        let (session, mut events) = session::start(fake.config()).unwrap();
        assert_eq!(
            next(&mut events).await,
            AgentEvent::ProtocolError("Unsupported ACP version.".into())
        );
        assert!(
            matches!(next(&mut events).await, AgentEvent::Exited { status: Some(status), .. } if status.success())
        );
        let log = fake.log();
        assert_eq!(log.len(), 2);
        let pid = log[0]["pid"].as_i64().unwrap() as libc::pid_t;
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
        assert!(session.shutdown().await.unwrap().success());
    });
}

#[test]
fn authentication_is_reported_without_attempting_login() {
    run(async {
        let fake = Fake::scenario(fixture("auth-required"));
        let (session, mut events) = session::start(fake.config()).unwrap();
        assert_eq!(next(&mut events).await, AgentEvent::AuthRequired);
        successful_tail(session, &mut events).await;
        assert_eq!(fake.log().len(), 3);
    });
}

#[test]
fn loads_the_saved_session_and_discards_replayed_updates() {
    run(async {
        let fake = Fake::scenario(fixture("load"));
        let mut config = fake.config();
        config.resume = Some(SESSION_ID.into());
        let (session, mut events) = session::start(config).unwrap();
        assert_eq!(next(&mut events).await, ready(true));
        successful_tail(session, &mut events).await;
        assert_eq!(fake.log()[2]["received"]["method"], "session/load");
    });
}

#[test]
fn refuses_to_load_when_the_capability_is_absent() {
    run(async {
        let fake = Fake::scenario(fixture("load-unsupported"));
        let mut config = fake.config();
        config.resume = Some(SESSION_ID.into());
        let (session, mut events) = session::start(config).unwrap();
        assert_eq!(
            next(&mut events).await,
            AgentEvent::ResumeFailed("This ACP agent cannot load saved sessions.".into())
        );
        successful_tail(session, &mut events).await;
        assert_eq!(fake.log().len(), 2);
    });
}
