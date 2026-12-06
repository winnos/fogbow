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
    claude::wire::SIGN_IN_HINT,
    event::{AgentEvent, PromptPart, TurnEnd},
    session::{self, Config, Session},
};
use tempest_project::TrustStore;
use tokio::{runtime::Builder, sync::mpsc, time::timeout};

const DEADLINE: Duration = Duration::from_secs(10);
const SESSION_ID: &str = "sess-fixture-0001";
const INIT: &str = "tempest-initialize";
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
    fn new(steps: Vec<Value>) -> Self {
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
        fs::write(&script, serde_json::to_vec(&steps).unwrap()).unwrap();
        let stub = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-claude.py");
        let escape = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\"'\"'"));
        let wrapper = bin.join("claude");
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
        Config::new(
            self.root.clone(),
            self.trust.clone(),
            self.bin.join("claude"),
            self.bin.clone().into_os_string(),
        )
    }

    fn log(&self) -> Vec<Value> {
        fs::read_to_string(&self.log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

fn run(test: impl Future<Output = ()>) {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            timeout(DEADLINE, test).await.expect("agent test timed out");
        });
}

fn handshake() -> Vec<Value> {
    vec![
        json!({"expect": {"type":"control_request","request_id":INIT,"request":{"subtype":"initialize","hooks":null}}}),
        json!({"send": {"type":"control_response","response":{"request_id":INIT,"subtype":"success","response":{}}}}),
    ]
}

fn ready() -> Value {
    json!({"send":{"type":"system","subtype":"init","session_id":SESSION_ID}})
}

fn result() -> Value {
    json!({"send":{"type":"result","subtype":"success","is_error":false,"session_id":SESSION_ID}})
}

fn expect_prompt(text: &str, session_id: &str) -> Value {
    json!({"expect":{"type":"user","session_id":session_id,"parent_tool_use_id":null,"message":{"role":"user","content":text}}})
}

fn prompt(session: &Session, text: &str) {
    assert!(session.prompt(vec![PromptPart::Text(text.into())]));
}

async fn next(events: &mut Events) -> AgentEvent {
    events.recv().await.expect("agent events closed")
}

fn session_ready() -> AgentEvent {
    AgentEvent::SessionReady {
        session_id: SESSION_ID.into(),
        can_load: true,
    }
}

async fn successful_tail(session: Session, events: &mut Events) {
    assert!(session.shutdown().await.unwrap().success());
    assert!(
        matches!(next(events).await, AgentEvent::Exited { status: Some(status), .. } if status.success())
    );
    assert!(events.recv().await.is_none());
}

#[test]
fn initializes_before_a_queued_prompt_and_reuses_the_process_for_a_second_turn() {
    run(async {
        let mut steps = handshake();
        steps.extend([
            expect_prompt("one", "default"),
            ready(),
            json!({"send":{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello."}}}}),
            result(),
            expect_prompt("two", SESSION_ID),
            result(),
            json!({"hold":true}),
        ]);
        let fake = Fake::new(steps);
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TextDelta("Hello.".into())
        );
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        prompt(&session, "two");
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
        let log = fake.log();
        assert_eq!(
            log[0]["argv"],
            json!([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages",
                "--permission-prompt-tool",
                "stdio",
                "--permission-mode",
                "default"
            ])
        );
        assert_eq!(log[0]["cwd"], json!(fake.canonical));
        assert_eq!(log[1]["received"]["request"]["subtype"], "initialize");
        assert_eq!(log[2]["received"]["message"]["content"], "one");
        assert_eq!(log[3]["received"]["message"]["content"], "two");
        assert_eq!(log.len(), 4);
    });
}

#[test]
fn resume_passes_the_session_id_and_uses_the_canonical_root() {
    run(async {
        let mut steps = handshake();
        steps.extend([
            expect_prompt("resume", SESSION_ID),
            ready(),
            result(),
            json!({"hold":true}),
        ]);
        let fake = Fake::new(steps);
        let mut config = fake.config();
        config.resume = Some(SESSION_ID.into());
        let (session, mut events) = session::start(config).unwrap();
        prompt(&session, "resume");
        assert_eq!(next(&mut events).await, session_ready());
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
        let log = fake.log();
        assert_eq!(
            &log[0]["argv"].as_array().unwrap()[11..],
            &["--resume", SESSION_ID]
        );
        assert_eq!(log[0]["cwd"], json!(fake.canonical));
    });
}

#[test]
fn a_rejected_resume_signals_the_saved_session_should_be_read_only() {
    run(async {
        let fake = Fake::new(vec![json!({"exit": 3})]);
        let mut config = fake.config();
        config.resume = Some(SESSION_ID.into());
        let (session, mut events) = session::start(config).unwrap();
        prompt(&session, "resume");
        assert!(
            matches!(next(&mut events).await, AgentEvent::ResumeFailed(reason)
            if reason.ends_with(SIGN_IN_HINT))
        );
        assert!(matches!(
            next(&mut events).await,
            AgentEvent::ProtocolError(_)
        ));
        assert!(matches!(next(&mut events).await, AgentEvent::Exited { .. }));
        assert!(!session.shutdown().await.unwrap().success());
        assert_eq!(
            &fake.log()[0]["argv"].as_array().unwrap()[11..],
            &["--resume", SESSION_ID]
        );
    });
}

#[test]
fn initialization_timeout_reaps_the_process_without_sending_the_prompt() {
    run(async {
        let fake = Fake::new(vec![handshake().remove(0), json!({"hold":true})]);
        let mut config = fake.config();
        config.initialize_timeout = Duration::from_millis(250);
        let (session, mut events) = session::start(config).unwrap();
        prompt(&session, "do not send yet");
        assert!(
            matches!(next(&mut events).await, AgentEvent::ProtocolError(reason)
            if reason.contains("did not finish initialization") && reason.ends_with(SIGN_IN_HINT))
        );
        assert!(matches!(
            next(&mut events).await,
            AgentEvent::Exited {
                status: Some(_),
                ..
            }
        ));
        assert_eq!(fake.log().len(), 2);
        let _ = session.shutdown().await;
    });
}

#[test]
fn mid_turn_exit_finishes_the_turn_with_an_error_then_reports_status() {
    run(async {
        let mut steps = handshake();
        steps.extend([expect_prompt("one", "default"), ready(), json!({"exit": 7})]);
        let fake = Fake::new(steps);
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert!(
            matches!(next(&mut events).await, AgentEvent::TurnEnd(TurnEnd::Error(reason))
            if reason.ends_with(SIGN_IN_HINT))
        );
        assert!(
            matches!(next(&mut events).await, AgentEvent::Exited { status: Some(status), .. }
            if status.code() == Some(7))
        );
        assert_eq!(session.shutdown().await.unwrap().code(), Some(7));
    });
}
