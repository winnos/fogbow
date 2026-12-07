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
    event::{
        AgentEvent, Decision, PermissionMode, PromptPart, ProposedEdit, ToolKind, ToolStatus,
        TurnEnd,
    },
    session::{self, Config, Session},
};
use tempest_project::TrustStore;
use tokio::{runtime::Builder, sync::mpsc, time::timeout};

#[path = "fixtures/python.rs"]
mod python;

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
        Self::scenario(json!(steps))
    }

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
        fs::write(&script, serde_json::to_vec(&steps).unwrap()).unwrap();
        let stub = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-claude.py");
        let escape = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\"'\"'"));
        let wrapper = bin.join("claude");
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nexec {} {} --script {} --log {} \"$@\"\n",
                escape(python::python_executable()),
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
        let fake = Fake::scenario(json!({"start": handshake(), "resume": [{"exit":3}]}));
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
        let initialize = handshake().remove(0);
        let fake = Fake::new(vec![initialize.clone(), json!({"hold":true})]);
        let mut config = fake.config();
        config.initialize_timeout = Duration::from_secs(1);

        // Record the PID before exec so reaping can be verified without the wire log.
        let wrapper = fs::read_to_string(&config.executable).unwrap();
        fs::write(
            &config.executable,
            wrapper.replacen("exec ", "printf '%s\\n' \"$$\" > fake-pid\nexec ", 1),
        )
        .unwrap();
        let args = tempest_agent::claude::launch_args(config.permission_mode, None)
            .into_iter()
            .map(|arg| arg.into_string().unwrap())
            .collect::<Vec<_>>();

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
        let pid: libc::pid_t = fs::read_to_string(fake.canonical.join("fake-pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );

        let transcript = match fs::read_to_string(&fake.log) {
            Ok(transcript) => transcript,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => panic!("read wire log: {error}"),
        };
        let log: Vec<Value> = transcript
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(log.iter().all(|line| line["received"]["type"] != "user"));
        let expected = [
            json!({"argv": args, "cwd": fake.canonical, "pid": pid}),
            json!({"received": initialize["expect"]}),
        ];
        assert!(expected.starts_with(&log), "unexpected wire log: {log:?}");
        assert!(session.shutdown().await.is_some());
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

fn turn_start() -> Vec<Value> {
    let mut steps = handshake();
    steps.extend([expect_prompt("one", "default"), ready()]);
    steps
}

fn permission_case(steps: &str) -> Fake {
    let mut scenario = turn_start();
    scenario.extend(serde_json::from_str::<Vec<Value>>(steps).unwrap());
    scenario.extend([result(), json!({"hold": true})]);
    Fake::new(scenario)
}

#[test]
fn ask_mode_round_trips_the_edit_input_when_the_user_allows_it() {
    run(async {
        let fake = permission_case(include_str!("fixtures/claude/scenario-ask-allow.json"));
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        let AgentEvent::PermissionRequest {
            request_id,
            detail,
            tool,
            ..
        } = next(&mut events).await
        else {
            panic!("expected a permission card")
        };
        assert_eq!(request_id, "perm-fixture-01");
        assert_eq!(tool, ToolKind::Edit);
        assert_eq!(detail.as_deref(), Some("new.txt"));
        assert!(session.decide(&request_id, Decision::Allow));
        assert_eq!(
            next(&mut events).await,
            AgentEvent::EditDecision {
                request_id,
                decision: Decision::Allow,
            }
        );
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
    });
}

#[test]
fn ask_mode_sends_the_users_denial_message() {
    run(async {
        let fake = permission_case(include_str!("fixtures/claude/scenario-ask-deny.json"));
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        let AgentEvent::PermissionRequest { request_id, .. } = next(&mut events).await else {
            panic!("expected a permission card")
        };
        assert!(session.decide(
            request_id,
            Decision::Deny {
                message: "Declined in chat.".into()
            }
        ));
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
    });
}

#[test]
fn full_access_allows_the_tool_without_emitting_a_permission_card() {
    run(async {
        let fake = permission_case(include_str!("fixtures/claude/scenario-full-access.json"));
        let mut config = fake.config();
        config.permission_mode = PermissionMode::FullAccess;
        let (session, mut events) = session::start(config).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
        assert_eq!(fake.log()[0]["argv"][10], "acceptEdits");
    });
}

#[test]
fn ask_user_question_is_redirected_to_chat_in_both_modes() {
    run(async {
        for mode in [PermissionMode::Ask, PermissionMode::FullAccess] {
            let fake = permission_case(include_str!(
                "fixtures/claude/scenario-ask-user-question.json"
            ));
            let mut config = fake.config();
            config.permission_mode = mode;
            let (session, mut events) = session::start(config).unwrap();
            prompt(&session, "one");
            assert_eq!(next(&mut events).await, session_ready());
            assert_eq!(
                next(&mut events).await,
                AgentEvent::TurnEnd(TurnEnd::EndTurn)
            );
            successful_tail(session, &mut events).await;
        }
    });
}

#[test]
fn interrupt_first_denies_pending_permission_and_treats_an_error_result_as_cancelled() {
    run(async {
        let mut steps = turn_start();
        steps.extend(
            serde_json::from_str::<Vec<Value>>(include_str!(
                "fixtures/claude/scenario-interrupt.json"
            ))
            .unwrap(),
        );
        steps.push(json!({"hold":true}));
        let fake = Fake::new(steps);
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert!(matches!(
            next(&mut events).await,
            AgentEvent::PermissionRequest { .. }
        ));
        assert!(session.interrupt());
        assert_eq!(
            next(&mut events).await,
            AgentEvent::PermissionCancelled {
                request_id: "perm-fixture-01".into()
            }
        );
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::Cancelled)
        );
        successful_tail(session, &mut events).await;
    });
}

fn request(id: &str, tool: &str, input: Value) -> Value {
    json!({"send":{"type":"control_request","request_id":id,"request":{
        "subtype":"can_use_tool","tool_name":tool,"tool_use_id":format!("tool-{id}"),"input":input
    }}})
}

fn expect_decision(id: &str, response: Value) -> Value {
    json!({"expect":{"type":"control_response","response":{"request_id":id,"subtype":"success","response":response}}})
}

#[test]
fn a_cancelled_or_crashed_request_cannot_be_approved_late() {
    run(async {
        let mut steps = turn_start();
        steps.extend([
            request(
                "perm-fixture-cancelled",
                "Read",
                json!({"file_path":"{ROOT}/old.txt"}),
            ),
            json!({"send":{"type":"control_cancel_request","request_id":"perm-fixture-cancelled"}}),
            request(
                "perm-fixture-live",
                "Read",
                json!({"file_path":"{ROOT}/new.txt"}),
            ),
            expect_decision("perm-fixture-live", json!({"behavior":"allow"})),
            request(
                "perm-fixture-crash",
                "Read",
                json!({"file_path":"{ROOT}/file.txt"}),
            ),
            json!({"exit":7}),
        ]);
        let fake = Fake::new(steps);
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert!(
            matches!(next(&mut events).await, AgentEvent::PermissionRequest { request_id, .. } if request_id == "perm-fixture-cancelled")
        );
        assert_eq!(
            next(&mut events).await,
            AgentEvent::PermissionCancelled {
                request_id: "perm-fixture-cancelled".into()
            }
        );
        assert!(session.decide("perm-fixture-cancelled", Decision::Allow));
        assert!(
            matches!(next(&mut events).await, AgentEvent::PermissionRequest { request_id, .. } if request_id == "perm-fixture-live")
        );
        assert!(session.decide("perm-fixture-live", Decision::Allow));
        assert!(
            matches!(next(&mut events).await, AgentEvent::PermissionRequest { request_id, .. } if request_id == "perm-fixture-crash")
        );
        assert_eq!(
            next(&mut events).await,
            AgentEvent::PermissionCancelled {
                request_id: "perm-fixture-crash".into()
            }
        );
        assert!(matches!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::Error(_))
        ));
        assert!(
            matches!(next(&mut events).await, AgentEvent::Exited { status: Some(status), .. } if status.code() == Some(7))
        );
        assert_eq!(session.shutdown().await.unwrap().code(), Some(7));
        assert_eq!(fake.log().len(), 4);
    });
}

#[test]
fn an_ignored_interrupt_reaps_and_resumes_on_the_next_prompt() {
    run(async {
        let mut first = turn_start();
        first.extend([
            json!({"send":{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Running"}}}}),
            json!({"expect":{"type":"control_request","request":{"subtype":"interrupt"}}}),
            json!({"hold":true}),
        ]);
        let mut resumed = handshake();
        resumed.extend([
            expect_prompt("two", SESSION_ID),
            ready(),
            result(),
            json!({"hold":true}),
        ]);
        let fake = Fake::scenario(json!({"start":first,"resume":resumed}));
        let mut config = fake.config();
        config.stop_timeout = Duration::from_millis(250);
        let (session, mut events) = session::start(config).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TextDelta("Running".into())
        );
        assert!(session.interrupt());
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::StoppedRestarted)
        );
        let pid = fake.log()[0]["pid"].as_i64().unwrap() as libc::pid_t;
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
        assert_eq!(
            fake.log()
                .iter()
                .filter(|row| row.get("argv").is_some())
                .count(),
            1
        );
        prompt(&session, "two");
        assert_eq!(next(&mut events).await, session_ready());
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
        let log = fake.log();
        let launches = log
            .iter()
            .filter(|row| row.get("argv").is_some())
            .collect::<Vec<_>>();
        assert_eq!(launches.len(), 2);
        assert_eq!(
            &launches[1]["argv"].as_array().unwrap()[11..],
            &["--resume", SESSION_ID]
        );
    });
}

#[test]
fn full_access_denies_external_edits_and_allows_new_files_under_the_symlinked_root() {
    run(async {
        let mut steps = turn_start();
        for (id, tool, path) in [
            ("hosts", "Write", "/etc/hosts"),
            ("parent", "Edit", "{ROOT}/../x"),
            ("link-existing", "MultiEdit", "{ROOT}/link-out/existing.txt"),
            ("link-missing", "Write", "{ROOT}/link-out/new.txt"),
            ("dangling", "Write", "{ROOT}/dangling.txt"),
        ] {
            steps.extend([
                request(id, tool, json!({"file_path":path})),
                expect_decision(id, json!({"behavior":"deny"})),
            ]);
        }
        let path = "{ROOT}/../linked-project/new.txt";
        steps.extend([
            request(
                "inside",
                "Write",
                json!({"file_path":path,"content":"fixture"}),
            ),
            expect_decision(
                "inside",
                json!({"behavior":"allow","updatedInput":{"file_path":path,"content":"fixture"}}),
            ),
            result(),
            json!({"hold":true}),
        ]);
        let fake = Fake::new(steps);
        let outside = fake.canonical.parent().unwrap().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("existing.txt"), "outside").unwrap();
        symlink(&outside, fake.canonical.join("link-out")).unwrap();
        symlink(
            outside.join("missing.txt"),
            fake.canonical.join("dangling.txt"),
        )
        .unwrap();
        let mut config = fake.config();
        config.permission_mode = PermissionMode::FullAccess;
        let (session, mut events) = session::start(config).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
    });
}

#[test]
fn ask_mode_labels_an_external_edit_without_reading_its_target() {
    run(async {
        let mut steps = turn_start();
        steps.extend([
            request(
                "outside",
                "Write",
                json!({"file_path":"/etc/hosts","content":"fixture"}),
            ),
            expect_decision("outside", json!({"behavior":"deny"})),
            result(),
            json!({"hold":true}),
        ]);
        let fake = Fake::new(steps);
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert!(matches!(next(&mut events).await,
            AgentEvent::PermissionRequest { request_id, detail: Some(detail), edit: None, .. }
            if request_id == "outside" && detail == "/etc/hosts (outside this project)"));
        assert!(session.decide("outside", Decision::Allow));
        assert_eq!(
            next(&mut events).await,
            AgentEvent::EditDecision {
                request_id: "outside".into(),
                decision: Decision::Deny {
                    message: "The file is outside this project.".into()
                },
            }
        );
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
    });
}

#[test]
fn a_successful_edit_without_a_permission_request_emits_a_read_only_diff() {
    run(async {
        let mut steps = turn_start();
        steps.extend([
            json!({"send":{"type":"assistant","message":{"id":"msg_fixture_01","content":[
                {"type":"tool_use","id":"toolu_fixture_01","name":"Write","input":{"file_path":"{ROOT}/file.txt","content":"after"}}
            ]}}}),
            json!({"wait_for_file":"{ROOT}/observed"}),
            json!({"write":{"path":"{ROOT}/file.txt","text":"after"}}),
            json!({"send":{"type":"user","message":{"content":[
                {"type":"tool_result","tool_use_id":"toolu_fixture_01","content":"done"}
            ]}}}),
            result(),
            json!({"hold":true}),
        ]);
        let fake = Fake::new(steps);
        fs::write(fake.canonical.join("file.txt"), "before").unwrap();
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert!(matches!(next(&mut events).await,
            AgentEvent::ToolCall { id, kind: ToolKind::Edit, .. } if id == "toolu_fixture_01"));
        fs::write(fake.canonical.join("observed"), "").unwrap();
        assert!(matches!(next(&mut events).await,
            AgentEvent::ToolUpdate { id, status: ToolStatus::Completed, .. } if id == "toolu_fixture_01"));
        assert_eq!(
            next(&mut events).await,
            AgentEvent::AppliedEdit {
                id: "toolu_fixture_01".into(),
                title: "Applied without asking (allowed by the agent's own settings)".into(),
                edit: Some(ProposedEdit {
                    path: "file.txt".into(),
                    old_text: Some("before".into()),
                    new_text: "after".into()
                }),
            }
        );
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
    });
}

#[test]
fn accepting_a_changed_file_requires_the_refreshed_diff_to_be_accepted() {
    run(async {
        let mut steps = turn_start();
        let input = json!({"file_path":"{ROOT}/file.txt","content":"proposal"});
        steps.extend([
            request("changed-write", "Write", input.clone()),
            json!({"wait_for_file":"{ROOT}/check-late-decision"}),
            request(
                "unrelated-read",
                "Read",
                json!({"file_path":"{ROOT}/file.txt"}),
            ),
            expect_decision("unrelated-read", json!({"behavior":"allow"})),
            expect_decision(
                "changed-write",
                json!({"behavior":"allow","updatedInput":input}),
            ),
            result(),
            json!({"hold":true}),
        ]);
        let fake = Fake::new(steps);
        let target = fake.canonical.join("file.txt");
        fs::write(&target, "base").unwrap();
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        let AgentEvent::PermissionRequest {
            request_id,
            edit: Some(edit),
            ..
        } = next(&mut events).await
        else {
            panic!("expected the original Write diff")
        };
        assert_eq!(
            edit,
            ProposedEdit {
                path: "file.txt".into(),
                old_text: Some("base".into()),
                new_text: "proposal".into(),
            }
        );
        fs::write(&target, "disk!").unwrap();
        assert!(session.decide(&request_id, Decision::Allow));
        assert_eq!(
            next(&mut events).await,
            AgentEvent::PermissionCancelled {
                request_id: request_id.clone()
            }
        );
        let AgentEvent::PermissionRequest {
            request_id: refreshed,
            edit: Some(edit),
            ..
        } = next(&mut events).await
        else {
            panic!("expected the refreshed Write diff")
        };
        assert_ne!(refreshed, request_id);
        assert_eq!(
            edit,
            ProposedEdit {
                path: "file.txt".into(),
                old_text: Some("disk!".into()),
                new_text: "proposal".into(),
            }
        );
        assert!(session.decide(request_id, Decision::Allow));
        fs::write(fake.canonical.join("check-late-decision"), "").unwrap();
        assert!(
            matches!(next(&mut events).await, AgentEvent::PermissionRequest { request_id, .. }
            if request_id == "unrelated-read")
        );
        assert!(session.decide("unrelated-read", Decision::Allow));
        assert!(session.decide(&refreshed, Decision::Allow));
        assert_eq!(
            next(&mut events).await,
            AgentEvent::EditDecision {
                request_id: refreshed,
                decision: Decision::Allow,
            }
        );
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
        assert_eq!(fake.log().len(), 5);
    });
}

#[test]
fn an_edit_that_no_longer_matches_the_file_is_denied() {
    run(async {
        let mut steps = turn_start();
        steps.extend([
            request(
                "changed-edit",
                "Edit",
                json!({
                    "file_path":"{ROOT}/file.txt","old_string":"from","new_string":"proposal",
                }),
            ),
            expect_decision("changed-edit", json!({"behavior":"deny"})),
            result(),
            json!({"hold":true}),
        ]);
        let fake = Fake::new(steps);
        let target = fake.canonical.join("file.txt");
        fs::write(&target, "from\n").unwrap();
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert!(matches!(next(&mut events).await,
            AgentEvent::PermissionRequest { request_id, edit: Some(edit), .. }
            if request_id == "changed-edit" && edit.new_text == "proposal\n"));
        fs::write(&target, "new!\n").unwrap();
        assert!(session.decide("changed-edit", Decision::Allow));
        assert!(matches!(next(&mut events).await,
            AgentEvent::EditDecision { request_id, decision: Decision::Deny { message } }
            if request_id == "changed-edit" && message.contains("stale")));
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
    });
}

#[test]
fn agent_cancellation_clears_the_current_revision_of_a_write_request() {
    run(async {
        let mut steps = turn_start();
        steps.extend([
            request(
                "revoked-write",
                "Write",
                json!({"file_path":"{ROOT}/file.txt","content":"proposal"}),
            ),
            json!({"wait_for_file":"{ROOT}/observed"}),
            json!({"send":{"type":"control_cancel_request","request_id":"revoked-write"}}),
            result(),
            json!({"hold":true}),
        ]);
        let fake = Fake::new(steps);
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert!(matches!(next(&mut events).await,
            AgentEvent::PermissionRequest { request_id, edit: Some(edit), .. }
            if request_id == "revoked-write" && edit.old_text.is_none()));
        fs::write(fake.canonical.join("file.txt"), "").unwrap();
        assert!(session.decide("revoked-write", Decision::Allow));
        assert_eq!(
            next(&mut events).await,
            AgentEvent::PermissionCancelled {
                request_id: "revoked-write".into()
            }
        );
        let AgentEvent::PermissionRequest {
            request_id,
            edit: Some(edit),
            ..
        } = next(&mut events).await
        else {
            panic!("expected a refreshed diff")
        };
        assert_eq!(edit.old_text.as_deref(), Some(""));
        fs::write(fake.canonical.join("observed"), "").unwrap();
        assert_eq!(
            next(&mut events).await,
            AgentEvent::PermissionCancelled {
                request_id: request_id.clone()
            }
        );
        assert!(session.decide(request_id, Decision::Allow));
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
        assert_eq!(fake.log().len(), 3);
    });
}

#[test]
fn banner_blank_and_malformed_stdout_lines_are_skipped_without_ending_the_turn() {
    run(async {
        let mut steps = vec![json!({"raw": "Claude Code fixture banner v0\n\n"})];
        steps.extend(handshake());
        steps.insert(2, json!({"raw": "warning: not json {\n"}));
        steps.extend([
            expect_prompt("one", "default"),
            json!({"raw": "\u{1b}[32mprogress\u{1b}[0m\n"}),
            ready(),
            json!({"raw": "{\"type\":\"stream_event\"\n"}),
            json!({"send":{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello."}}}}),
            json!({"raw": "[1, 2, 3]\n"}),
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
        successful_tail(session, &mut events).await;
    });
}

#[test]
fn a_crash_inside_an_unterminated_line_ends_the_turn_with_an_error() {
    run(async {
        let mut steps = turn_start();
        steps.extend([
            json!({"send":{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Partial"}}}}),
            json!({"raw": "{\"type\":\"stream_event\",\"event\":{\"type\":\"content_block_delta\""}),
            json!({"exit": 9}),
        ]);
        let fake = Fake::new(steps);
        let (session, mut events) = session::start(fake.config()).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TextDelta("Partial".into())
        );
        assert!(
            matches!(next(&mut events).await, AgentEvent::TurnEnd(TurnEnd::Error(reason))
            if reason.ends_with(SIGN_IN_HINT))
        );
        let pid = fake.log()[0]["pid"].as_i64().unwrap() as libc::pid_t;
        assert!(
            matches!(next(&mut events).await, AgentEvent::Exited { status: Some(status), .. }
            if status.code() == Some(9))
        );
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(session.shutdown().await.unwrap().code(), Some(9));
    });
}

#[test]
fn full_access_denies_reads_outside_the_project() {
    run(async {
        let mut steps = turn_start();
        let outside_reads = [
            ("hosts", "Read", "file_path", "/etc/hosts"),
            (
                "parent",
                "Read",
                "file_path",
                "{ROOT}/../outside/existing.txt",
            ),
            (
                "link-dir",
                "Read",
                "file_path",
                "{ROOT}/link-out/existing.txt",
            ),
            ("link-leaf", "Read", "file_path", "{ROOT}/leaf-out.txt"),
            ("glob", "Glob", "path", "../outside"),
            ("grep", "Grep", "path", "../outside"),
            (
                "notebook",
                "NotebookRead",
                "notebook_path",
                "../outside/existing.txt",
            ),
            ("ls", "LS", "path", "../outside"),
        ];
        for (id, tool, key, path) in outside_reads {
            steps.extend([
                request(id, tool, json!({(key):path})),
                expect_decision(id, json!({"behavior":"deny"})),
            ]);
        }
        steps.extend([
            request("inside", "Read", json!({"file_path":"{ROOT}/inside.txt"})),
            expect_decision("inside", json!({"behavior":"allow"})),
            request("root", "LS", json!({"path":"{ROOT}"})),
            expect_decision("root", json!({"behavior":"allow"})),
            request("relative", "Read", json!({"file_path":"inside.txt"})),
            expect_decision("relative", json!({"behavior":"allow"})),
            result(),
            json!({"hold":true}),
        ]);
        let fake = Fake::new(steps);
        let outside = fake.canonical.parent().unwrap().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("existing.txt"), "outside").unwrap();
        fs::write(fake.canonical.join("inside.txt"), "inside").unwrap();
        symlink(&outside, fake.canonical.join("link-out")).unwrap();
        symlink(
            outside.join("existing.txt"),
            fake.canonical.join("leaf-out.txt"),
        )
        .unwrap();
        let mut config = fake.config();
        config.permission_mode = PermissionMode::FullAccess;
        let (session, mut events) = session::start(config).unwrap();
        prompt(&session, "one");
        assert_eq!(next(&mut events).await, session_ready());
        for (id, _, _, path) in outside_reads {
            let AgentEvent::PermissionRequest {
                request_id, detail, ..
            } = next(&mut events).await
            else {
                panic!("expected a permission card for {id}");
            };
            assert_eq!(request_id, id);
            let path = path.replace("{ROOT}", fake.canonical.to_str().unwrap());
            let absolute = fake.canonical.join(path);
            let detail = detail.unwrap();
            assert!(detail.starts_with(absolute.to_str().unwrap()), "{detail}");
            assert!(detail.contains("outside this project"), "{detail}");
            assert!(session.decide(
                request_id,
                Decision::Deny {
                    message: "refused".into()
                }
            ));
        }
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn),
            "the fake exits early when a decision does not match: {:#?}",
            fake.log()
        );
        successful_tail(session, &mut events).await;
    });
}
