#![cfg(unix)]

use std::{
    fs,
    future::Future,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use futures::future::BoxFuture;
use serde_json::{Value, json};
use tempest_agent::{
    acp::{FsHost, Refusal},
    confine,
    event::{
        AgentEvent, Decision, PermissionMode, PromptPart, ProposedEdit, ToolKind, ToolStatus,
        ToolSubject, TurnEnd,
    },
    preset::Protocol,
    session::{self, Config, Session},
};
use tempest_project::{TrustStore, atomic::WriteOutcome};
use tokio::{runtime::Builder, sync::mpsc, time::timeout};

#[path = "fixtures/python.rs"]
mod python;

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
        let steps = steps
            .replace("{VERSION}", env!("CARGO_PKG_VERSION"))
            .replace("{ALIAS}", root.to_str().unwrap());
        fs::write(&script, steps).unwrap();
        let stub = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-acp-agent.py");
        let escape = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\"'\"'"));
        let wrapper = bin.join("fake-acp");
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
        let mut config = Config::new(
            self.root.clone(),
            self.trust.clone(),
            self.bin.join("fake-acp"),
            self.bin.clone().into_os_string(),
        );
        config.protocol = Protocol::Acp;
        config.acp_args = vec!["--acp".into()];
        config.acp_fs_host = Some(Arc::new(Files {
            root: self.canonical.clone(),
            dirty: self.canonical.join("dirty.txt"),
        }));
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

struct Files {
    root: PathBuf,
    dirty: PathBuf,
}

impl FsHost for Files {
    fn read_text<'a>(&'a self, path: &'a Path) -> BoxFuture<'a, Result<Option<String>, Refusal>> {
        Box::pin(async move {
            assert!(
                path.starts_with(&self.root),
                "host received an outside path"
            );
            match fs::read_to_string(path) {
                Ok(text) => Ok(Some(text)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(Refusal::new(error.to_string())),
            }
        })
    }

    fn check_write<'a>(&'a self, path: &'a Path) -> BoxFuture<'a, Result<(), Refusal>> {
        Box::pin(async move {
            assert!(path.starts_with(&self.root));
            if path == self.dirty {
                return Err(Refusal::new("The file has unsaved changes in the editor."));
            }
            Ok(())
        })
    }

    fn write_text<'a>(
        &'a self,
        path: &'a Path,
        content: &'a str,
        before: Option<&'a str>,
    ) -> BoxFuture<'a, Result<WriteOutcome, Refusal>> {
        Box::pin(async move {
            assert!(
                path.starts_with(&self.root),
                "host received an outside path"
            );
            self.check_write(path).await?;
            if self.read_text(path).await?.as_deref() != before {
                return Err(Refusal::new("The file changed on disk."));
            }
            fs::write(path, content)
                .map(|_| WriteOutcome::Synced)
                .map_err(|error| Refusal::new(error.to_string()))
        })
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

fn assert_reaped(start: &Value) {
    let pid = start["pid"].as_i64().unwrap() as libc::pid_t;
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

async fn successful_tail(session: Session, events: &mut Events) {
    assert!(session.shutdown().await.unwrap().success());
    assert!(
        matches!(next(events).await, AgentEvent::Exited { status: Some(status), .. } if status.success())
    );
    assert_eq!(events.recv().await, None);
}

async fn finish_turn(session: Session, events: &mut Events) {
    assert_eq!(next(events).await, AgentEvent::TurnEnd(TurnEnd::EndTurn));
    successful_tail(session, events).await;
}

fn deny() -> Decision {
    Decision::Deny {
        message: "Rejected by the fixture user.".into(),
    }
}

fn link_out(fake: &Fake) -> PathBuf {
    let outside = fake.canonical.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("existing.txt"), "external fixture").unwrap();
    symlink(&outside, fake.canonical.join("link-out")).unwrap();
    outside
}

async fn diff_permission(events: &mut Events) -> String {
    let AgentEvent::PermissionRequest {
        request_id,
        tool,
        title,
        detail,
        edit,
    } = next(events).await
    else {
        panic!("expected an edit permission");
    };
    assert_eq!(tool, ToolKind::Edit);
    assert_eq!(title, "Edit note");
    assert_eq!(detail.as_deref(), Some("note.txt"));
    assert_eq!(
        edit,
        Some(ProposedEdit {
            path: "note.txt".into(),
            old_text: Some("original\n".into()),
            new_text: "A\n".into(),
        })
    );
    request_id
}

async fn held_write(events: &mut Events, old: Option<&str>, new: &str) -> String {
    let AgentEvent::WriteRequest { request_id, edit } = next(events).await else {
        panic!("expected an ACP write request");
    };
    assert_eq!(
        edit,
        ProposedEdit {
            path: "note.txt".into(),
            old_text: old.map(str::to_owned),
            new_text: new.into(),
        }
    );
    request_id
}

async fn decide_edit(
    session: &Session,
    events: &mut Events,
    request_id: String,
    decision: Decision,
) {
    assert!(session.decide(&request_id, decision.clone()));
    assert_eq!(
        next(events).await,
        AgentEvent::EditDecision {
            request_id,
            decision
        }
    );
}

#[test]
fn approval_and_rejection_choose_only_the_matching_once_option() {
    run(async {
        for (decision, option) in [(Decision::Allow, "yes"), (deny(), "no")] {
            let mut steps = fixture("permission-diff");
            steps[6]["expect"]["result"]["outcome"]["optionId"] = json!(option);
            let fake = Fake::scenario(steps);
            fs::write(fake.canonical.join("note.txt"), "original\n").unwrap();
            let (session, mut events) = session::start(fake.config()).unwrap();
            assert_eq!(next(&mut events).await, ready(false));
            prompt(&session, "Approve edit");
            let request = diff_permission(&mut events).await;
            decide_edit(&session, &mut events, request, decision).await;
            finish_turn(session, &mut events).await;
            assert_eq!(
                fake.log().last().unwrap()["received"]["result"]["outcome"]["optionId"],
                option
            );
        }
    });
}

#[test]
fn outside_edit_permissions_are_reported_and_refused_in_both_modes() {
    for mode in [PermissionMode::Ask, PermissionMode::FullAccess] {
        run(async {
            for second_path in [false, true] {
                let path = "{ROOT}/link-out/existing.txt";
                let mut steps = fixture("permission-diff");
                let content = &mut steps[5]["send"]["params"]["toolCall"]["content"];
                if second_path {
                    content.as_array_mut().unwrap().push(json!({
                        "type": "diff", "path": path, "newText": "outside"
                    }));
                } else {
                    content[0]["path"] = json!(path);
                }
                steps[6]["expect"]["result"]["outcome"]["optionId"] = json!("no");
                let fake = Fake::scenario(steps);
                let outside = link_out(&fake);
                let mut config = fake.config();
                config.permission_mode = mode;
                let (session, mut events) = session::start(config).unwrap();
                assert_eq!(next(&mut events).await, ready(false));
                prompt(&session, "Approve edit");
                let event = next(&mut events).await;
                let detail = format!(
                    "{} — outside this project — refused",
                    fake.canonical.join("link-out/existing.txt").display()
                );
                assert!(
                    matches!(event, AgentEvent::PermissionRequest { detail: Some(ref text), .. }
                        if text == &detail),
                    "expected the refused path, got {event:?}"
                );
                assert!(matches!(
                    next(&mut events).await,
                    AgentEvent::EditDecision {
                        decision: Decision::Deny { .. },
                        ..
                    }
                ));
                finish_turn(session, &mut events).await;
                assert_eq!(
                    fs::read_to_string(outside.join("existing.txt")).unwrap(),
                    "external fixture"
                );
            }
        });
    }
}

#[test]
fn a_permission_without_allow_once_is_rejected_or_cancelled_in_both_modes() {
    for mode in [PermissionMode::Ask, PermissionMode::FullAccess] {
        run(async {
            for has_reject_once in [true, false] {
                let mut steps = fixture("permission-plain");
                if !has_reject_once {
                    steps[5]["send"]["params"]["options"]
                        .as_array_mut()
                        .unwrap()
                        .pop();
                    steps[6]["expect"]["result"] = json!({"outcome": {"outcome": "cancelled"}});
                }
                let fake = Fake::scenario(steps);
                let mut config = fake.config();
                config.permission_mode = mode;
                let (session, mut events) = session::start(config).unwrap();
                assert_eq!(next(&mut events).await, ready(false));
                prompt(&session, "Run");
                let AgentEvent::PermissionRequest {
                    request_id,
                    tool: ToolKind::Run,
                    detail,
                    ..
                } = next(&mut events).await
                else {
                    panic!("expected a permission refusal notice");
                };
                assert_eq!(
                    detail.as_deref(),
                    Some("The ACP agent offered no one-time approval.")
                );
                assert_eq!(
                    next(&mut events).await,
                    AgentEvent::PermissionCancelled { request_id }
                );
                finish_turn(session, &mut events).await;
            }
        });
    }
}

#[test]
fn full_access_auto_allows_once_and_surfaces_file_host_refusals() {
    run(async {
        let fake = Fake::scenario(fixture("full-access"));
        let outside = link_out(&fake);
        let dirty = fake.canonical.join("dirty.txt");
        fs::write(&dirty, "original on disk").unwrap();
        let mut config = fake.config();
        config.permission_mode = PermissionMode::FullAccess;
        let (session, mut events) = session::start(config).unwrap();
        assert_eq!(next(&mut events).await, ready(false));
        prompt(&session, "Apply");
        assert!(matches!(next(&mut events).await,
            AgentEvent::AppliedEdit { edit: Some(edit), .. }
            if edit.path == Path::new("note.txt") && edit.new_text == "applied"));
        finish_turn(session, &mut events).await;
        assert_eq!(
            fs::read_to_string(fake.canonical.join("note.txt")).unwrap(),
            "applied"
        );
        assert_eq!(fs::read_to_string(dirty).unwrap(), "original on disk");
        assert!(!outside.join("new.txt").exists());
    });
}

#[test]
fn file_reads_are_confined_and_honor_line_and_limit_in_both_modes() {
    run(async {
        for mode in [PermissionMode::Ask, PermissionMode::FullAccess] {
            let fake = Fake::scenario(fixture("fs-read"));
            link_out(&fake);
            fs::write(
                fake.canonical.parent().unwrap().join("outside.txt"),
                "external fixture",
            )
            .unwrap();
            fs::write(
                fake.canonical.join("note.txt"),
                "one\ntwo\nthree\nfour\nfive",
            )
            .unwrap();
            let mut config = fake.config();
            config.permission_mode = mode;
            let (session, mut events) = session::start(config).unwrap();
            assert_eq!(next(&mut events).await, ready(false));
            prompt(&session, "Read files");
            finish_turn(session, &mut events).await;
        }
    });
}

#[test]
fn held_write_only_changes_the_file_on_accept_and_refuses_external_paths() {
    run(async {
        for accept in [true, false] {
            let mut steps = fixture("fs-write-held");
            if !accept {
                steps[7] = json!({"expect": {
                    "id": "held", "error": {"code": -32603, "message": "The user rejected this write."}
                }});
                steps[8]["send"]["params"]["update"]["status"] = json!("failed");
            }
            let fake = Fake::scenario(steps);
            let outside = link_out(&fake);
            let path = fake.canonical.join("note.txt");
            let (session, mut events) = session::start(fake.config()).unwrap();
            assert_eq!(next(&mut events).await, ready(false));
            prompt(&session, "Write file");
            assert!(matches!(
                next(&mut events).await,
                AgentEvent::ToolCall {
                    kind: ToolKind::Edit,
                    ..
                }
            ));
            let request = held_write(&mut events, None, "body\n").await;
            assert!(!path.exists());
            decide_edit(
                &session,
                &mut events,
                request,
                if accept { Decision::Allow } else { deny() },
            )
            .await;
            let status = if accept {
                ToolStatus::Completed
            } else {
                ToolStatus::Failed
            };
            assert!(
                matches!(next(&mut events).await, AgentEvent::ToolUpdate { status: actual, .. } if actual == status)
            );
            finish_turn(session, &mut events).await;
            if accept {
                assert_eq!(fs::read_to_string(path).unwrap(), "body\n");
            } else {
                assert!(!path.exists());
            }
            assert!(!outside.join("new.txt").exists());
        }
    });
}

#[test]
fn accepting_a_diff_does_not_apply_different_content_to_the_same_path() {
    run(async {
        let mut steps = fixture("fs-write-accepted").as_array().unwrap().clone();
        steps[7]["send"]["params"]["content"] = json!("B\n");
        steps[8] = json!({"expect": {
            "id": "first", "error": {"code": -32603, "message": "The user rejected this write."}
        }});
        steps.drain(9..11);
        let fake = Fake::scenario(json!(steps));
        let path = fake.canonical.join("note.txt");
        fs::write(&path, "original\n").unwrap();
        let (session, mut events) = session::start(fake.config()).unwrap();
        assert_eq!(next(&mut events).await, ready(false));
        prompt(&session, "Write approved content");
        let permission = diff_permission(&mut events).await;
        decide_edit(&session, &mut events, permission, Decision::Allow).await;
        let request = held_write(&mut events, Some("original\n"), "B\n").await;
        assert_eq!(fs::read_to_string(&path).unwrap(), "original\n");
        decide_edit(&session, &mut events, request, deny()).await;
        finish_turn(session, &mut events).await;
        assert_eq!(fs::read_to_string(path).unwrap(), "original\n");
    });
}

#[test]
fn a_matching_approval_applies_once_across_canonical_path_aliases() {
    run(async {
        let fake = Fake::scenario(fixture("fs-write-accepted"));
        let path = fake.canonical.join("note.txt");
        fs::write(&path, "original\n").unwrap();
        let (session, mut events) = session::start(fake.config()).unwrap();
        assert_eq!(next(&mut events).await, ready(false));
        prompt(&session, "Write approved content");
        let permission = diff_permission(&mut events).await;
        decide_edit(&session, &mut events, permission, Decision::Allow).await;
        let request = held_write(&mut events, Some("A\n"), "A\n").await;
        assert_eq!(fs::read_to_string(&path).unwrap(), "A\n");
        decide_edit(&session, &mut events, request, deny()).await;
        finish_turn(session, &mut events).await;
        assert_eq!(fs::read_to_string(path).unwrap(), "A\n");
    });
}

#[test]
fn a_held_write_rechecks_the_path_before_applying() {
    run(async {
        let mut steps = fixture("fs-write-held");
        steps[7] = json!({"expect": {
            "id": "held",
            "error": {"code": -32002, "message": "The file path changed or is outside this project."}
        }});
        steps[8]["send"]["params"]["update"]["status"] = json!("failed");
        let fake = Fake::scenario(steps);
        let outside = link_out(&fake);
        let path = fake.canonical.join("note.txt");
        let (session, mut events) = session::start(fake.config()).unwrap();
        assert_eq!(next(&mut events).await, ready(false));
        prompt(&session, "Write file");
        assert!(matches!(
            next(&mut events).await,
            AgentEvent::ToolCall { .. }
        ));
        let request = held_write(&mut events, None, "body\n").await;
        symlink(outside.join("existing.txt"), path).unwrap();
        assert!(session.decide(&request, Decision::Allow));
        assert!(matches!(next(&mut events).await,
            AgentEvent::EditDecision { request_id, decision: Decision::Deny { message } }
            if request_id == request && message == "The file path changed or is outside this project."
        ));
        assert!(matches!(
            next(&mut events).await,
            AgentEvent::ToolUpdate {
                status: ToolStatus::Failed,
                ..
            }
        ));
        finish_turn(session, &mut events).await;
        assert_eq!(
            fs::read_to_string(outside.join("existing.txt")).unwrap(),
            "external fixture"
        );
    });
}

#[test]
fn unused_approvals_expire_at_the_end_of_the_turn() {
    run(async {
        let mut steps = fixture("permission-diff").as_array().unwrap().clone();
        steps.pop();
        let mut write = fixture("fs-write-accepted");
        write[4]["expect"]["id"] = json!(4);
        write[11]["send"]["id"] = json!(4);
        write[10]["expect"]["id"] = json!("first");
        steps.extend([
            write[4].clone(),
            write[7].clone(),
            write[10].clone(),
            write[11].clone(),
            write[12].clone(),
        ]);
        let fake = Fake::scenario(json!(steps));
        let path = fake.canonical.join("note.txt");
        fs::write(&path, "original\n").unwrap();
        let (session, mut events) = session::start(fake.config()).unwrap();
        assert_eq!(next(&mut events).await, ready(false));
        prompt(&session, "Approve edit");
        let permission = diff_permission(&mut events).await;
        decide_edit(&session, &mut events, permission, Decision::Allow).await;
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        prompt(&session, "Write approved content");
        let request = held_write(&mut events, Some("original\n"), "A\n").await;
        decide_edit(&session, &mut events, request, deny()).await;
        finish_turn(session, &mut events).await;
        assert_eq!(fs::read_to_string(path).unwrap(), "original\n");
    });
}

#[test]
fn shared_confinement_resolves_missing_leaves_and_rejects_symlink_parent_escapes() {
    let fake = Fake::scenario(fixture("handshake"));
    let outside = link_out(&fake);
    symlink(outside.join("missing"), fake.canonical.join("dangling-out")).unwrap();
    symlink(&fake.canonical, fake.canonical.join("nested-alias")).unwrap();
    let expected = fake.canonical.join("new.txt");
    assert_eq!(
        confine(&fake.root, &fake.root.join("new.txt")).unwrap(),
        expected
    );
    assert_eq!(
        confine(&fake.root, &fake.root.join("uncreated/../new.txt")).unwrap(),
        expected
    );
    for path in [
        PathBuf::from("new.txt"),
        PathBuf::from("/etc/hosts"),
        fake.root.join("../outside.txt"),
        fake.root.join("link-out/existing.txt"),
        fake.root.join("link-out/new.txt"),
        fake.root.join("link-out/../new.txt"),
        fake.root.join("nested-alias/../new.txt"),
        fake.root.join("dangling-out"),
    ] {
        assert!(
            confine(&fake.root, &path).is_err(),
            "escape should be refused"
        );
    }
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
        assert_reaped(&log[0]);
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

fn prompt(session: &Session, text: &str) {
    assert!(session.prompt(vec![PromptPart::Text(text.into())]));
}

fn start_steps() -> Vec<Value> {
    let mut steps = fixture("handshake").as_array().unwrap().clone();
    steps.pop();
    steps
}

fn expect_prompt(text: &str) -> Value {
    json!({"expect": {
        "id": 3, "method": "session/prompt",
        "params": {"sessionId": SESSION_ID, "prompt": [{"type": "text", "text": text}]}
    }})
}

#[test]
fn streams_text_and_encodes_context_using_the_negotiated_capability() {
    run(async {
        for embedded in [false, true] {
            let mut steps = fixture("text-turn");
            if embedded {
                steps[1]["send"]["result"]["agentCapabilities"] =
                    json!({"promptCapabilities": {"embeddedContext": true}});
                steps[4]["expect"]["params"]["prompt"][2] = json!({"type": "resource", "resource": {
                    "uri": "file://{ROOT}/src%20file.rs", "text": "local draft"
                }});
            }
            let fake = Fake::scenario(steps);
            let (session, mut events) = session::start(fake.config()).unwrap();
            assert_eq!(next(&mut events).await, ready(false));
            let file: PathBuf = "src file.rs".into();
            assert!(session.prompt(vec![
                PromptPart::Text("Read".into()),
                PromptPart::FileRef { path: file.clone() },
                PromptPart::FileContent {
                    path: file,
                    text: "local draft".into()
                },
            ]));
            assert_eq!(
                next(&mut events).await,
                AgentEvent::ThoughtDelta("Working".into()),
                "wire prompt: {}",
                fake.log()
                    .last()
                    .unwrap()
                    .to_string()
                    .replace(fake.canonical.to_str().unwrap(), "{ROOT}")
            );
            assert_eq!(
                next(&mut events).await,
                AgentEvent::TextDelta("This is ".into())
            );
            assert_eq!(
                next(&mut events).await,
                AgentEvent::TextDelta("a reply.".into())
            );
            assert_eq!(
                next(&mut events).await,
                AgentEvent::TurnEnd(TurnEnd::EndTurn)
            );
            successful_tail(session, &mut events).await;
        }
    });
}

#[test]
fn tool_cards_replace_content_split_text_and_show_disk_edits_applied_without_asking() {
    run(async {
        let fake = Fake::scenario(fixture("tool-turn"));
        fs::write(fake.canonical.join("note.txt"), "before\n").unwrap();
        let (session, mut events) = session::start(fake.config()).unwrap();
        assert_eq!(next(&mut events).await, ready(false));
        prompt(&session, "Edit");
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TextDelta("Before.".into())
        );
        let id = "tool-fixture";
        assert_eq!(
            next(&mut events).await,
            AgentEvent::ToolCall {
                id: id.into(),
                kind: ToolKind::Edit,
                title: "Edit fixture".into(),
                subject: Some(ToolSubject::Path("note.txt".into())),
                detail: Some("note.txt".into()),
                edit: Some(ProposedEdit {
                    path: "note.txt".into(),
                    old_text: Some("before\n".into()),
                    new_text: "proposed\n".into(),
                }),
            }
        );
        fs::write(fake.canonical.join("snapshot-ready"), "").unwrap();
        assert_eq!(
            next(&mut events).await,
            AgentEvent::ToolUpdate {
                id: id.into(),
                status: ToolStatus::Completed,
                detail: Some("Applied.".into()),
                edit: Some(None),
            }
        );
        assert_eq!(
            next(&mut events).await,
            AgentEvent::AppliedEdit {
                id: id.into(),
                title: "Applied without asking (allowed by the agent's own settings)".into(),
                edit: Some(ProposedEdit {
                    path: "note.txt".into(),
                    old_text: Some("before\n".into()),
                    new_text: "after\n".into(),
                }),
            }
        );
        assert_eq!(next(&mut events).await, AgentEvent::TextBreak);
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TextDelta("After.".into())
        );
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
    });
}

#[test]
fn stop_sends_cancel_and_answers_permissions_before_finishing() {
    run(async {
        for result in [
            json!({"id": 3, "result": {"stopReason": "cancelled"}}),
            json!({"id": 3, "result": {"stopReason": "end_turn"}}),
            json!({"id": 3, "error": {"code": -32800, "message": "Request cancelled"}}),
        ] {
            let mut steps = fixture("cancel");
            steps[9]["send"] = result;
            let fake = Fake::scenario(steps);
            let (session, mut events) = session::start(fake.config()).unwrap();
            assert_eq!(next(&mut events).await, ready(false));
            prompt(&session, "Wait");
            let AgentEvent::PermissionRequest { request_id, .. } = next(&mut events).await else {
                panic!("expected a pending permission");
            };
            assert_eq!(
                next(&mut events).await,
                AgentEvent::TextDelta("Permission pending".into())
            );
            assert!(session.interrupt());
            assert_eq!(
                next(&mut events).await,
                AgentEvent::PermissionCancelled { request_id }
            );
            assert_eq!(
                next(&mut events).await,
                AgentEvent::TurnEnd(TurnEnd::Cancelled)
            );
            successful_tail(session, &mut events).await;
            assert_eq!(fake.log().len(), 6);
        }
    });
}

#[test]
fn an_ignored_cancel_reaps_then_loads_or_opens_on_the_next_prompt() {
    run(async {
        for can_load in [true, false] {
            let mut first = start_steps();
            first[1]["send"]["result"]["agentCapabilities"] = json!({"loadSession": can_load});
            let mut second = first.clone();
            let resumed = if can_load {
                SESSION_ID
            } else {
                "sess-fixture-new"
            };
            if can_load {
                second[2]["expect"]["method"] = json!("session/load");
                second[2]["expect"]["params"]["sessionId"] = json!(SESSION_ID);
                second[3]["send"]["result"] = json!(null);
            } else {
                second[3]["send"]["result"]["sessionId"] = json!(resumed);
            }
            let mut second_prompt = expect_prompt("Next");
            second_prompt["expect"]["params"]["sessionId"] = json!(resumed);
            first.extend([
                expect_prompt("Wait"),
                json!({"send": {"method": "session/update", "params": {
                    "sessionId": SESSION_ID, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Waiting"}}
                }}}),
                json!({"expect": {"method": "session/cancel", "params": {"sessionId": SESSION_ID}}}),
                json!({"hold": true}),
            ]);
            second.extend([
                second_prompt,
                json!({"send": {"id": 3, "result": {"stopReason": "end_turn"}}}),
                json!({"hold": true}),
            ]);
            let fake = Fake::scenario(json!({"start": first, "restart": second}));
            let mut config = fake.config();
            config.stop_timeout = Duration::from_millis(100);
            let (session, mut events) = session::start(config).unwrap();
            assert_eq!(next(&mut events).await, ready(can_load));
            prompt(&session, "Wait");
            assert_eq!(
                next(&mut events).await,
                AgentEvent::TextDelta("Waiting".into())
            );
            assert!(session.interrupt());
            assert_eq!(
                next(&mut events).await,
                AgentEvent::TurnEnd(TurnEnd::StoppedRestarted)
            );
            let first_log = fake.log();
            assert_eq!(first_log.len(), 5);
            assert_reaped(&first_log[0]);
            prompt(&session, "Next");
            assert_eq!(
                next(&mut events).await,
                AgentEvent::SessionReady {
                    session_id: resumed.into(),
                    can_load
                }
            );
            assert_eq!(
                next(&mut events).await,
                AgentEvent::TurnEnd(TurnEnd::EndTurn)
            );
            successful_tail(session, &mut events).await;
        }
    });
}

#[test]
fn unknown_updates_and_other_sessions_are_ignored() {
    run(async {
        let fake = Fake::scenario(fixture("unknown-update"));
        let (session, mut events) = session::start(fake.config()).unwrap();
        assert_eq!(next(&mut events).await, ready(false));
        prompt(&session, "Ignore");
        assert_eq!(next(&mut events).await, AgentEvent::TextDelta("OK".into()));
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::EndTurn)
        );
        successful_tail(session, &mut events).await;
    });
}

#[test]
fn agent_exit_mid_turn_settles_before_reporting_the_exit_status() {
    run(async {
        let mut steps = start_steps();
        steps.extend([expect_prompt("Exit"), json!({"exit": 7})]);
        let fake = Fake::scenario(json!(steps));
        let (session, mut events) = session::start(fake.config()).unwrap();
        assert_eq!(next(&mut events).await, ready(false));
        prompt(&session, "Exit");
        assert_eq!(
            next(&mut events).await,
            AgentEvent::TurnEnd(TurnEnd::Error(
                "The ACP agent exited during the turn.".into()
            ))
        );
        assert!(
            matches!(next(&mut events).await, AgentEvent::Exited { status: Some(status), .. } if status.code() == Some(7))
        );
        assert_reaped(&fake.log()[0]);
        assert_eq!(session.shutdown().await.unwrap().code(), Some(7));
    });
}

#[test]
fn a_changed_base_cannot_be_approved_or_reused_for_an_acp_write() {
    run(async {
        for changed_before_accept in [true, false] {
            let mut steps = fixture("fs-write-accepted").as_array().unwrap().clone();
            if changed_before_accept {
                steps[6]["expect"]["result"]["outcome"]["optionId"] = json!("no");
                steps.drain(7..11);
            } else {
                steps[8] = json!({"expect": {
                    "id": "first", "error": {"code": -32603, "message": "The user rejected this write."}
                }});
                steps.drain(9..11);
                steps.insert(7, json!({"wait_for_file":"{ROOT}/change-ready"}));
            }
            let fake = Fake::scenario(json!(steps));
            let path = fake.canonical.join("note.txt");
            fs::write(&path, "original\n").unwrap();
            let (session, mut events) = session::start(fake.config()).unwrap();
            assert_eq!(next(&mut events).await, ready(false));
            prompt(&session, "Write approved content");
            let permission = diff_permission(&mut events).await;
            if changed_before_accept {
                fs::write(&path, "newer\n").unwrap();
                assert!(session.decide(&permission, Decision::Allow));
                assert!(matches!(next(&mut events).await,
                    AgentEvent::EditDecision { request_id, decision: Decision::Deny { message } }
                    if request_id == permission && message.contains("changed on disk")));
            } else {
                decide_edit(&session, &mut events, permission, Decision::Allow).await;
                fs::write(&path, "newer\n").unwrap();
                fs::write(fake.canonical.join("change-ready"), "").unwrap();
                let request = held_write(&mut events, Some("newer\n"), "A\n").await;
                decide_edit(&session, &mut events, request, deny()).await;
            }
            finish_turn(session, &mut events).await;
            assert_eq!(fs::read_to_string(path).unwrap(), "newer\n");
        }
    });
}

#[test]
fn banner_blank_and_malformed_stdout_lines_are_skipped_around_a_turn() {
    run(async {
        let mut steps = start_steps();
        steps.insert(0, json!({"raw": "fake ACP agent starting\n\n"}));
        steps.insert(2, json!({"raw": "warning: not json {\n"}));
        steps.extend([
            expect_prompt("Hello"),
            json!({"raw": "\u{1b}[32mprogress\u{1b}[0m\n"}),
            json!({"send": {"method": "session/update", "params": {
                "sessionId": SESSION_ID,
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hi."}}
            }}}),
            json!({"raw": "{\"jsonrpc\":\"2.0\",\"method\"\n"}),
            json!({"send": {"id": 3, "result": {"stopReason": "end_turn"}}}),
            json!({"hold": true}),
        ]);
        let fake = Fake::scenario(json!(steps));
        let (session, mut events) = session::start(fake.config()).unwrap();
        assert_eq!(next(&mut events).await, ready(false));
        prompt(&session, "Hello");
        assert_eq!(next(&mut events).await, AgentEvent::TextDelta("Hi.".into()));
        finish_turn(session, &mut events).await;
    });
}

#[test]
fn outside_paths_are_refused_for_reads_and_writes_without_asking_in_both_modes() {
    run(async {
        for mode in [PermissionMode::Ask, PermissionMode::FullAccess] {
            let refused = |id: &str| {
                json!({"expect": {"id": id, "error": {
                    "code": -32002,
                    "message": "The file is outside this project or could not be resolved."
                }}})
            };
            let fs_call = |id: &str, method: &str, path: &str| {
                let mut params = json!({"sessionId": SESSION_ID, "path": path});
                if method == "fs/write_text_file" {
                    params["content"] = json!("overwritten by the agent");
                }
                json!({"send": {"id": id, "method": method, "params": params}})
            };
            let mut steps = start_steps();
            steps.push(expect_prompt("Escape"));
            for (id, method, path) in [
                ("read-leaf", "fs/read_text_file", "{ALIAS}/leaf-out.txt"),
                ("write-leaf", "fs/write_text_file", "{ALIAS}/leaf-out.txt"),
                (
                    "write-parent",
                    "fs/write_text_file",
                    "{ROOT}/../outside/new.txt",
                ),
                (
                    "write-link-dir",
                    "fs/write_text_file",
                    "{ALIAS}/link-out/existing.txt",
                ),
            ] {
                steps.extend([fs_call(id, method, path), refused(id)]);
            }
            steps.extend([
                json!({"send": {"id": 3, "result": {"stopReason": "end_turn"}}}),
                json!({"hold": true}),
            ]);
            let fake = Fake::scenario(json!(steps));
            let outside = link_out(&fake);
            symlink(
                outside.join("existing.txt"),
                fake.canonical.join("leaf-out.txt"),
            )
            .unwrap();
            let mut config = fake.config();
            config.permission_mode = mode;
            let (session, mut events) = session::start(config).unwrap();
            assert_eq!(next(&mut events).await, ready(false));
            prompt(&session, "Escape");
            // No permission or write card reaches the user for an outside path.
            finish_turn(session, &mut events).await;
            assert_eq!(
                fs::read_to_string(outside.join("existing.txt")).unwrap(),
                "external fixture"
            );
            assert!(!outside.join("new.txt").exists());
        }
    });
}

#[test]
fn stopping_a_stalled_initialize_reaps_the_agent_and_finishes_the_turn() {
    run(async {
        let fake = Fake::scenario(json!([
            {"ignore_term": true},
            start_steps()[0],
            {"wait_for_file": "{ROOT}/release"}
        ]));
        let mut config = fake.config();
        config.stop_timeout = Duration::from_millis(500);
        let (session, mut events) = session::start(config).unwrap();
        prompt(&session, "Stop during initialize");
        while !fs::read_to_string(&fake.log).is_ok_and(|log| log.contains("\"initialize\"")) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let first = fake.log().remove(0);
        assert!(session.interrupt());
        let event = timeout(Duration::from_millis(500), next(&mut events)).await;
        assert_eq!(
            event.expect("Stop elapsed while initialize was stalled"),
            AgentEvent::TurnEnd(TurnEnd::Cancelled)
        );
        assert_reaped(&first);
        session.shutdown().await;
    });
}

#[test]
fn a_multi_file_permission_grants_each_matching_write_once_or_rejects_all() {
    run(async {
        for decision in [Decision::Allow, deny()] {
            let allow = decision == Decision::Allow;
            let mut steps = fixture("permission-diff").as_array().unwrap().clone();
            steps[5]["send"]["params"]["toolCall"]["content"].as_array_mut().unwrap().push(json!({
                "type": "diff", "path": "{ALIAS}/other.txt", "oldText": "before", "newText": "after"
            }));
            steps[6]["expect"]["result"]["outcome"]["optionId"] =
                json!(if allow { "yes" } else { "no" });
            let tail = steps.split_off(7);
            for (index, (path, content)) in [
                ("note.txt", "A\n"),
                ("other.txt", "after"),
                ("note.txt", "A\n"),
                ("other.txt", "after"),
            ]
            .into_iter()
            .enumerate()
            {
                steps.push(json!({"send": {"id": index, "method": "fs/write_text_file",
                    "params": {"sessionId": SESSION_ID, "path": format!("{{ROOT}}/{path}"), "content": content}
                }}));
                steps.push(if allow && index < 2 {
                    json!({"expect": {"id": index, "result": {}}})
                } else {
                    json!({"expect": {"id": index, "error": {"code": -32603, "message": "The user rejected this write."}}})
                });
            }
            steps.extend(tail);
            let fake = Fake::scenario(json!(steps));
            fs::write(fake.canonical.join("note.txt"), "original\n").unwrap();
            fs::write(fake.canonical.join("other.txt"), "before").unwrap();
            let (session, mut events) = session::start(fake.config()).unwrap();
            assert_eq!(next(&mut events).await, ready(false));
            prompt(&session, "Approve edit");
            let AgentEvent::MultiEditPermission {
                request_id, edits, ..
            } = next(&mut events).await
            else {
                panic!("expected both edits in the permission card");
            };
            assert_eq!(
                edits,
                [
                    ProposedEdit {
                        path: "note.txt".into(),
                        old_text: Some("original\n".into()),
                        new_text: "A\n".into(),
                    },
                    ProposedEdit {
                        path: "other.txt".into(),
                        old_text: Some("before".into()),
                        new_text: "after".into(),
                    },
                ]
            );
            decide_edit(&session, &mut events, request_id, decision).await;
            for path in if allow {
                &["note.txt", "other.txt"][..]
            } else {
                &["note.txt", "other.txt", "note.txt", "other.txt"]
            } {
                let AgentEvent::WriteRequest { request_id, edit } = next(&mut events).await else {
                    panic!("expected an unapproved write for {path}");
                };
                let expected_note = if allow { "A\n" } else { "original\n" };
                let expected_other = if allow { "after" } else { "before" };
                assert_eq!(
                    fs::read_to_string(fake.canonical.join("note.txt")).unwrap(),
                    expected_note
                );
                assert_eq!(
                    fs::read_to_string(fake.canonical.join("other.txt")).unwrap(),
                    expected_other
                );
                assert_eq!(edit.path, Path::new(path));
                assert_eq!(
                    edit.old_text.as_deref(),
                    Some(if *path == "note.txt" {
                        expected_note
                    } else {
                        expected_other
                    })
                );
                decide_edit(&session, &mut events, request_id, deny()).await;
            }
            finish_turn(session, &mut events).await;
        }
    });
}
