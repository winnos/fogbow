use crate::{
    actions,
    foundation::Foundation,
    input::tests::setup_document,
    state::{dock::ToolWindowId, trust::FolderTrust},
};
use gpui::{Entity, TestAppContext, VisualTestContext};

#[path = "../../tempest-agent/tests/fixtures/python.rs"]
mod python;

fn workbench(
    cx: &mut TestAppContext,
    trusted: Option<bool>,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    cx.executor().allow_parking();
    let (project, owner, mut visual) = setup_document(cx, "example.txt", b"");
    let bin = project.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    owner.update(&mut visual, |view, cx| {
        let root = project.path().to_owned();
        let support = root.join("support");
        view.open_project(root.clone(), cx);
        view.config_directory = Some(support.clone());
        view.run_environment = Some(bin.into_os_string());
        let mut trust = FolderTrust::load(root, support);
        view.folder_trust = Some(match trusted {
            Some(true) => {
                let (trust, result) = trust.persist();
                result.unwrap();
                trust
            }
            Some(false) => {
                trust.dont_trust();
                trust
            }
            None => trust,
        });
    });
    visual.run_until_parked();
    (project, owner, visual)
}

#[gpui::test]
fn the_action_toggles_agent_chat_on_the_right(cx: &mut TestAppContext) {
    let (project, owner, mut visual) = workbench(cx, Some(true));
    executable(
        &project.path().join("bin/claude"),
        "#!/usr/bin/python3\nfrom pathlib import Path\nPath('agent-ran').touch()\n",
    );
    visual.dispatch_action(actions::AgentChat);
    assert!(visual.debug_bounds("dock-right").is_some());
    crate::run_tests::wait(cx, |_| {
        visual.debug_bounds("agent-chat-agent-name").is_some()
    });
    assert!(visual.debug_bounds("agent-chat-empty").is_some());
    assert!(visual.debug_bounds("agent-chat-untrusted").is_none());
    assert!(!project.path().join("agent-ran").exists());
    owner.read_with(&visual, |view, _| {
        assert!(view.tool_window_focused(ToolWindowId::AgentChat));
    });
    visual.dispatch_action(actions::AgentChat);
    owner.read_with(&visual, |view, _| {
        assert!(!view.dock.showing(ToolWindowId::AgentChat));
    });
}

#[gpui::test]
fn an_untrusted_or_undecided_project_shows_the_disabled_panel(cx: &mut TestAppContext) {
    let (_project, owner, mut visual) = workbench(cx, None);
    visual.dispatch_action(actions::AgentChat);
    assert!(visual.debug_bounds("agent-chat-untrusted").is_some());
    assert!(visual.debug_bounds("agent-chat-empty").is_none());
    owner.update(&mut visual, |view, cx| {
        view.folder_trust.as_mut().unwrap().dont_trust();
        cx.notify();
    });
    assert!(visual.debug_bounds("agent-chat-untrusted").is_some());
    assert!(visual.debug_bounds("agent-chat-empty").is_none());
}

const INSTALL_COMMAND: &str = "curl -fsSL https://claude.ai/install.sh | bash";

fn executable(path: &std::path::Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    use gpui::{Modifiers, MouseButton};
    let point = visual.debug_bounds(selector).unwrap().center();
    visual.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
}

#[gpui::test]
fn missing_agent_shows_an_install_hint_and_copies_the_command(cx: &mut TestAppContext) {
    let (_project, owner, mut visual) = workbench(cx, Some(true));
    visual.dispatch_action(actions::AgentChat);
    crate::run_tests::wait(cx, |_| {
        visual.debug_bounds("agent-chat-not-installed").is_some()
    });
    assert!(visual.debug_bounds("agent-chat-install-command").is_some());
    assert!(visual.debug_bounds("agent-chat-agent-name").is_none());
    assert_eq!(
        owner.read_with(&visual, |view, _| view.agent_install_command()),
        Some(INSTALL_COMMAND)
    );

    click(&mut visual, "agent-chat-copy-install");
    assert_eq!(
        visual.read(|cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        INSTALL_COMMAND
    );
}

#[gpui::test]
fn reopening_agent_chat_discovers_an_agent_installed_since_the_last_visit(cx: &mut TestAppContext) {
    let (project, _owner, mut visual) = workbench(cx, Some(true));
    visual.dispatch_action(actions::AgentChat);
    wait_for_agent_control(cx, &mut visual, "agent-chat-not-installed");
    visual.dispatch_action(actions::AgentChat);
    executable(&project.path().join("bin/claude"), "#!/usr/bin/python3\n");
    visual.dispatch_action(actions::AgentChat);
    wait_for_agent_control(cx, &mut visual, "agent-chat-composer");
}

#[gpui::test]
fn an_untrusted_project_does_not_check_its_relative_path(cx: &mut TestAppContext) {
    let (project, owner, mut visual) = workbench(cx, Some(false));
    executable(
        &project.path().join("gemini"),
        "#!/usr/bin/python3\nfrom pathlib import Path\nPath('agent-ran').touch()\n",
    );
    owner.update(&mut visual, |view, cx| {
        view.run_environment = Some(".".into());
        let settings = crate::state::settings::load(
            &view.settings,
            Some(r#"{"agents.default":"gemini","agents.gemini.path":"./gemini"}"#),
        );
        view.apply_settings(settings, cx);
    });
    visual.dispatch_action(actions::AgentChat);
    assert!(visual.debug_bounds("agent-chat-untrusted").is_some());
    owner.read_with(&visual, |view, _| {
        assert!(!view.agent_discovery_requested());
        assert!(view.runs.path_probe.is_none());
    });
    assert!(!project.path().join("agent-ran").exists());
}

#[gpui::test]
fn agent_events_reach_the_transcript_while_the_window_is_hidden(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::{Content, Status};
    use serde_json::json;
    use std::{fs, path::Path};

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let bin = project.path().join("bin");
    let fake = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tempest-agent/tests/fixtures/fake-claude.py");
    let script = project.path().join("scenario.json");
    let log = project.path().join("wire-log");
    let executable_path = bin.join("claude");
    let quote = |path: &Path| {
        shlex::try_quote(path.to_str().unwrap())
            .unwrap()
            .into_owned()
    };
    executable(
        &executable_path,
        &format!(
            "#!/bin/sh\nexec {} {} --script {} --log {} \"$@\"\n",
            quote(python::python_executable()),
            quote(&fake),
            quote(&script),
            quote(&log)
        ),
    );
    let sentinel = "SENTINEL-NOT-PERSISTED";
    fs::write(project.path().join("example.txt"), "before\n").unwrap();
    let scenario = json!([
        {"expect":{"type":"control_request","request_id":"tempest-initialize","request":{"subtype":"initialize"}}},
        {"send":{"type":"control_response","response":{"request_id":"tempest-initialize","subtype":"success","response":{}}}},
        {"send":{"type":"system","subtype":"init","session_id":"sess-fixture-0001"}},
        {"expect":{"type":"user","message":{"role":"user","content":"hello\n\n@example.txt"}}},
        {"send":{"type":"assistant","message":{"id":"msg_fixture_01","content":[{"type":"text","text":"Hello."}]}}},
        {"wait_for_file":"{ROOT}/finish-turn"},
        {"send":{"type":"assistant","message":{"id":"msg_fixture_02","content":[{"type":"tool_use","id":"toolu_fixture_01","name":"Write","input":{"file_path":"{ROOT}/example.txt","content":sentinel}}]}}},
        {"wait_for_file":"{ROOT}/snapshot-ready"},
        {"write":{"path":"{ROOT}/example.txt","text":sentinel}},
        {"send":{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_fixture_01","content":sentinel}]}}},
        {"send":{"type":"result","subtype":"success","session_id":"sess-fixture-0001"}},
        {"hold":true}
    ]);
    fs::write(&script, serde_json::to_vec(&scenario).unwrap()).unwrap();
    visual.dispatch_action(actions::AgentChat);
    crate::run_tests::wait(cx, |_| {
        visual.debug_bounds("agent-chat-agent-name").is_some()
    });

    click(&mut visual, "agent-chat-composer");
    visual.simulate_input("hello");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.active.conversation.session;
            assert_eq!(model.status, Status::Working);
            model.items().back().is_some_and(
                |item| matches!(&item.content, Content::Markdown { text, .. } if text == "Hello."),
            )
        })
    });
    let id = owner.read_with(&visual, |view, _| view.agent_chat.active.id.clone());
    paint(&mut visual);
    click(&mut visual, "agent-chat-session-picker");
    assert!(visual.debug_bounds("menu-row-0-0").is_some());
    owner.read_with(&visual, |view, _| {
        let row = &view.menu.as_ref().unwrap().state.levels[0].rows[0];
        assert!(row.title().starts_with("Working · "));
    });
    visual.simulate_keystrokes("escape");
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(300));
    paint(&mut visual);

    visual.dispatch_action(actions::AgentChat);
    assert!(visual.debug_bounds("dock-tab-agent-chat").is_none());
    visual.simulate_visibility_change(gpui::WindowVisibility::Hidden);
    fs::write(project.path().join("finish-turn"), "").unwrap();
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.agent_chat
                .active
                .conversation
                .session
                .items()
                .iter()
                .any(
                    |item| matches!(&item.content, Content::Card { title, .. } if title == "Write"),
                )
        })
    });
    fs::write(project.path().join("snapshot-ready"), "").unwrap();
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.active.conversation.session;
            model.status == Status::Idle && model.open_tail().is_none()
        })
    });
    let store = open_store(project.path());
    crate::run_tests::wait(cx, |_| {
        store.load(&id).unwrap().is_some_and(|saved| {
            saved.items.iter().any(|item| {
                matches!(item, Content::Markdown { text, .. } if text == "Hello.")
            }) && saved.items.iter().any(|item| {
                matches!(item, Content::Card { diff: Some(diff), .. }
                    if diff.path == Path::new("example.txt") && diff.added == 1 && diff.removed == 1)
            })
        })
    });
    let parent = project.path().join("support/agent-chat/v1");
    let saved = fs::read_dir(parent)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let bytes = fs::read(saved.join(format!("{id}.json"))).unwrap();
    assert!(
        !bytes
            .windows(sentinel.len())
            .any(|window| window == sentinel.as_bytes())
    );
    reap_composer_agent(&owner, &mut visual);
}

fn paint(visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        window.simulate_next_frame(app);
        window.refresh();
        window.draw(app).clear(app);
    });
}

fn staged_claude(project: &std::path::Path, scenario: &serde_json::Value) -> std::path::PathBuf {
    use std::{fs, path::Path};

    let fake = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tempest-agent/tests/fixtures/fake-claude.py");
    let script = project.join("scenario.json");
    let log = project.join("wire-log");
    let quote = |path: &Path| {
        shlex::try_quote(path.to_str().unwrap())
            .unwrap()
            .into_owned()
    };
    fs::write(&script, serde_json::to_vec(scenario).unwrap()).unwrap();
    let program = project.join("bin/claude");
    executable(
        &program,
        &format!(
            "#!/bin/sh\nexec {} {} --script {} --log {} \"$@\"\n",
            quote(python::python_executable()),
            quote(&fake),
            quote(&script),
            quote(&log)
        ),
    );
    program
}

fn composer_start(prompt: &str) -> Vec<serde_json::Value> {
    claude_prompt_start(&format!("{prompt}\n\n@example.txt"))
}

fn claude_prompt_start(content: &str) -> Vec<serde_json::Value> {
    use serde_json::json;
    vec![
        json!({"expect":{"type":"control_request","request_id":"tempest-initialize","request":{"subtype":"initialize"}}}),
        json!({"send":{"type":"control_response","response":{"request_id":"tempest-initialize","subtype":"success","response":{}}}}),
        json!({"send":{"type":"system","subtype":"init","session_id":"sess-fixture-0001"}}),
        json!({"expect":{"type":"user","message":{"role":"user","content":content}}}),
    ]
}

fn claude_permission(id: &str, tool: &str, input: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"send":{"type":"control_request","request_id":id,"request":{
        "subtype":"can_use_tool","tool_name":tool,"input":input
    }}})
}

fn claude_answer(id: &str, response: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"expect":{"type":"control_response","response":{
        "request_id":id,"subtype":"success","response":response
    }}})
}

#[gpui::test]
fn tool_requests_allow_and_reject_independently(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut scenario = composer_start("tools");
    scenario.extend([
        claude_permission("first", "Bash", json!({"command":"pwd"})),
        claude_permission("second", "FixtureTool", json!({"operation":"inspect"})),
        claude_answer(
            "second",
            json!({"behavior":"deny","message":"User rejected this request."}),
        ),
        claude_answer(
            "first",
            json!({"behavior":"allow","updatedInput":{"command":"pwd"}}),
        ),
        json!({"send":{"type":"result","subtype":"success"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    open_composer(cx, &mut visual);
    visual.simulate_input("tools");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |_| {
        paint(&mut visual);
        visual.debug_bounds("agent-chat-reject-2").is_some()
    });
    owner.read_with(&visual, |view, _| {
        let items = view.agent_chat.active.conversation.session.items();
        assert_eq!(items[1].detail.as_deref(), Some("pwd"));
        assert_eq!(
            items[2].detail.as_deref(),
            Some(r#"{"operation":"inspect"}"#)
        );
    });
    click(&mut visual, "agent-chat-reject-2");
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-reject-2").is_none());
    assert!(visual.debug_bounds("agent-chat-card-rejected-2").is_some());
    click(&mut visual, "agent-chat-allow-1");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.agent_chat.active.conversation.session.status
                == crate::state::agent_chat::transcript::Status::Idle
        })
    });
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-card-allowed-1").is_some());
    assert!(visual.debug_bounds("agent-chat-allow-1").is_none());
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn cancelled_tool_requests_ignore_late_decisions_and_stop_denies_pending(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut scenario = composer_start("tools");
    scenario.extend([
        claude_permission("first", "Bash", json!({"command":"pwd"})),
        claude_permission("second", "Bash", json!({"command":"ls"})),
        json!({"wait_for_file":"{ROOT}/cancel-first"}),
        json!({"send":{"type":"control_cancel_request","request_id":"first"}}),
        claude_answer("second", json!({"behavior":"deny","interrupt":true})),
        json!({"expect":{"type":"control_request","request":{"subtype":"interrupt"}}}),
        json!({"send":{"type":"result","subtype":"success","is_error":true}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    open_composer(cx, &mut visual);
    visual.simulate_input("tools");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |_| {
        paint(&mut visual);
        visual.debug_bounds("agent-chat-allow-1").is_some()
    });
    std::fs::write(project.path().join("cancel-first"), "").unwrap();
    crate::run_tests::wait(cx, |_| {
        paint(&mut visual);
        visual.debug_bounds("agent-chat-card-cancelled-1").is_some()
    });
    assert!(visual.debug_bounds("agent-chat-allow-1").is_none());
    owner.update(&mut visual, |view, cx| {
        let id = view.agent_chat.active.id.clone();
        view.decide_agent_chat_request(&id, 1, tempest_agent::event::Decision::Allow, cx);
    });
    visual.simulate_keystrokes("escape");
    crate::run_tests::wait(cx, |cx| {
        use crate::state::agent_chat::transcript::{Content, Footer};
        owner.read_with(cx, |view, _| {
            view.agent_chat
                .active
                .conversation
                .session
                .items()
                .back()
                .is_some_and(|item| {
                    matches!(
                        item.content,
                        Content::Footer {
                            kind: Footer::Stopped
                        }
                    )
                })
        })
    });
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-card-cancelled-2").is_some());
    assert!(visual.debug_bounds("agent-chat-allow-2").is_none());
    reap_composer_agent(&owner, &mut visual);
}

fn open_composer(cx: &mut TestAppContext, visual: &mut VisualTestContext) {
    visual.dispatch_action(actions::AgentChat);
    crate::run_tests::wait(cx, |_| visual.debug_bounds("agent-chat-composer").is_some());
    click(visual, "agent-chat-composer");
    paint(visual);
}

fn mark_composer(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            gpui::EntityInputHandler::replace_and_mark_text_in_range(
                view, None, "tiếng", None, window, cx,
            );
        });
    });
    paint(visual);
}

fn reap_composer_agent(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    let (session, root) = owner.update(visual, |view, _| {
        (
            view.agent_chat.active.session.take().unwrap(),
            view.project_root.clone().unwrap(),
        )
    });
    let pids = agent_pids(&root);
    assert!(!pids.is_empty());
    wait_for_agent_exits(vec![session.shutdown(false)]);
    assert!(pids.into_iter().all(|pid| !agent_alive(pid)));
}

fn apply_agent_settings(owner: &Entity<Foundation>, visual: &mut VisualTestContext, source: &str) {
    owner.update(visual, |view, cx| {
        let settings = crate::state::settings::load(&view.settings, Some(source));
        assert!(settings.is_ok(), "{settings:?}");
        view.apply_settings(settings, cx);
    });
}

#[gpui::test]
fn the_configured_path_wins_and_full_access_applies_to_the_new_process(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::{Content, Status};
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut scenario = composer_start("hello");
    scenario.extend([
        json!({"send":{"type":"result","subtype":"success","session_id":"sess-fixture-0001"}}),
        json!({"expect":{"type":"user","message":{"role":"user","content":"again\n\n@example.txt"}}}),
        json!({"send":{"type":"result","subtype":"success","session_id":"sess-fixture-0001"}}),
        json!({"hold":true}),
    ]);
    let program = staged_claude(project.path(), &json!(scenario));
    std::fs::rename(&program, project.path().join("bin/configured-claude")).unwrap();
    executable(
        &program,
        "#!/usr/bin/python3\nfrom pathlib import Path\nPath('path-agent-ran').touch()\n",
    );
    apply_agent_settings(
        &owner,
        &mut visual,
        r#"{
        "agents.claude.path": "bin/configured-claude",
        "agents.claude.permissionMode": "fullAccess"
    }"#,
    );
    open_composer(cx, &mut visual);
    visual.simulate_input("hello");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.active.conversation.session;
            model.status == Status::Idle && model.agent_session_id.is_some()
        })
    });
    apply_agent_settings(
        &owner,
        &mut visual,
        r#"{
        "agents.claude.path": "bin/configured-claude",
        "agents.claude.permissionMode": "ask"
    }"#,
    );
    visual.simulate_input("again");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.active.conversation.session;
            model.status == Status::Idle
                && model.items().back().is_some_and(
                    |item| matches!(&item.content, Content::User { text, .. } if text == "again"),
                )
        })
    });
    let log = std::fs::read_to_string(project.path().join("wire-log")).unwrap();
    assert_eq!(log.matches("\"argv\"").count(), 1);
    assert!(log.contains("\"--permission-mode\", \"acceptEdits\""));
    assert!(!project.path().join("path-agent-ran").exists());
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn selecting_gemini_names_it_and_resolves_its_acp_flag_in_a_trusted_project(
    cx: &mut TestAppContext,
) {
    use tempest_agent::preset::{AgentId, Protocol};

    let (project, owner, mut visual) = workbench(cx, Some(true));
    executable(
        &project.path().join("bin/gemini"),
        "#!/usr/bin/python3\nimport sys\nassert sys.argv[1:] == ['--help']\nprint('Enable client mode: --acp')\n",
    );
    apply_agent_settings(&owner, &mut visual, r#"{"agents.default":"gemini"}"#);
    open_composer(cx, &mut visual);
    assert!(visual.debug_bounds("agent-chat-agent-name").is_some());
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.settings.agents_default.preset().name, "Gemini CLI");
        let (id, config) = view.agent_launch_config().unwrap();
        assert_eq!(id, AgentId::Gemini);
        assert_eq!(config.protocol, Protocol::Acp);
        assert_eq!(config.acp_args, ["--acp"]);
    });
}

#[gpui::test]
fn a_custom_agent_with_no_command_shows_its_settings_hint(cx: &mut TestAppContext) {
    let (_project, owner, mut visual) = workbench(cx, Some(true));
    apply_agent_settings(&owner, &mut visual, r#"{"agents.default":"custom"}"#);
    visual.dispatch_action(actions::AgentChat);
    assert!(
        visual
            .debug_bounds("agent-chat-custom-command-needed")
            .is_some()
    );
    assert!(visual.debug_bounds("agent-chat-composer").is_none());
    assert!(visual.debug_bounds("agent-chat-install-command").is_none());
}

#[gpui::test]
fn a_multiline_prompt_streams_and_escape_stops_even_when_the_result_is_an_error(
    cx: &mut TestAppContext,
) {
    use crate::state::agent_chat::transcript::{Content, Footer, Status};
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut scenario = composer_start("first\nsecond");
    scenario.extend([
        json!({"send":{"type":"assistant","message":{"id":"msg_fixture_01","content":[{"type":"text","text":"A streamed reply."}]}}}),
        json!({"expect":{"type":"control_request","request":{"subtype":"interrupt"}}}),
        json!({"send":{"type":"result","is_error":true,"result":"Interrupted","session_id":"sess-fixture-0001"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    open_composer(cx, &mut visual);
    visual.simulate_keystrokes("enter");
    owner.read_with(&visual, |view, _| {
        assert!(
            view.agent_chat
                .active
                .conversation
                .session
                .items()
                .is_empty()
        )
    });
    assert!(!project.path().join("wire-log").exists());
    visual.simulate_input("first");
    visual.simulate_keystrokes("shift-enter");
    visual.simulate_input("second");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_chat.active.conversation.session.items().back().is_some_and(
            |item| matches!(&item.content, Content::Markdown { text, .. } if text == "A streamed reply."),
        ))
    });
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-working").is_some());
    assert!(visual.debug_bounds("agent-chat-stop").is_some());
    owner.read_with(&visual, |view, _| {
        assert!(matches!(
            &view.agent_chat.active.conversation.session.items()[0].content,
            Content::User { text, .. } if text == "first\nsecond"
        ));
    });
    visual.simulate_input("next ");
    mark_composer(&owner, &mut visual);
    visual.simulate_keystrokes("escape");
    visual.simulate_keystrokes("enter");
    owner.read_with(&visual, |view, _| {
        let input = view.text_target().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.text(), "next ");
        assert_eq!(
            view.agent_chat.active.conversation.session.status,
            Status::Working
        );
        assert_eq!(view.agent_chat.active.conversation.session.items().len(), 2);
        assert!(!view.agent_chat.active.stopping);
    });
    visual.simulate_keystrokes("escape");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.active.conversation.session;
            model.status == Status::Idle
                && matches!(
                    model.items().back().unwrap().content,
                    Content::Footer {
                        kind: Footer::Stopped
                    }
                )
        })
    });
    let log = std::fs::read_to_string(project.path().join("wire-log")).unwrap();
    assert_eq!(log.matches("\"subtype\": \"interrupt\"").count(), 1);
    assert_eq!(log.matches("\"type\": \"user\"").count(), 1);
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn an_ignored_stop_restarts_the_agent_and_resumes_on_the_next_prompt(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::{Content, Footer, Status};
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut start = composer_start("one");
    start.extend([
        json!({"send":{"type":"assistant","message":{"id":"msg_fixture_01","content":[{"type":"text","text":"Working."}]}}}),
        json!({"expect":{"type":"control_request","request":{"subtype":"interrupt"}}}),
        json!({"hold":true}),
    ]);
    let mut resume = composer_start("two");
    resume.extend([
        json!({"send":{"type":"assistant","message":{"id":"msg_fixture_02","content":[{"type":"text","text":"Resumed."}]}}}),
        json!({"send":{"type":"result","subtype":"success","session_id":"sess-fixture-0001"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!({"start":start, "resume":resume}));
    open_composer(cx, &mut visual);
    visual.simulate_input("one");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.agent_chat.active.conversation.session.items().len() == 2
        })
    });
    paint(&mut visual);
    click(&mut visual, "agent-chat-stop");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.active.conversation.session;
            model.status == Status::Idle
                && matches!(
                    model.items().back().unwrap().content,
                    Content::Footer {
                        kind: Footer::StoppedRestarted
                    }
                )
        })
    });
    // Refocus the field after clicking Stop.
    paint(&mut visual);
    click(&mut visual, "agent-chat-composer");
    visual.simulate_input("two");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.active.conversation.session;
            model.status == Status::Idle && matches!(&model.items().back().unwrap().content, Content::Markdown { text, .. } if text == "Resumed.")
        })
    });
    let log = std::fs::read_to_string(project.path().join("wire-log")).unwrap();
    assert!(log.contains("\"--resume\", \"sess-fixture-0001\""));
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn an_error_result_keeps_the_live_diagnostic_and_sign_in_hint(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::{Content, Footer};
    use serde_json::json;
    use tempest_agent::claude::wire::SIGN_IN_HINT;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut scenario = composer_start("hello");
    scenario.extend([
        json!({"send":{"type":"result","is_error":true,"result":"Sign-in required","errors":["Could not authenticate"],"session_id":"sess-fixture-0001"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    open_composer(cx, &mut visual);
    visual.simulate_input("hello");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.agent_chat
                .active
                .conversation
                .session
                .items()
                .back()
                .is_some_and(|item| {
                    matches!(
                        item.content,
                        Content::Footer {
                            kind: Footer::Error
                        }
                    ) && item.detail.as_deref()
                        == Some(
                            format!("Sign-in required\nCould not authenticate\n{SIGN_IN_HINT}")
                                .as_str(),
                        )
                })
        })
    });
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-footer-1").is_some());
    reap_composer_agent(&owner, &mut visual);
}

fn assert_agent_mark_commits_only(cx: &mut TestAppContext, key: &str) {
    let (project, owner, mut visual) = workbench(cx, Some(true));
    staged_claude(project.path(), &serde_json::json!([]));
    open_composer(cx, &mut visual);
    mark_composer(&owner, &mut visual);
    visual.simulate_keystrokes(key);
    owner.read_with(&visual, |view, _| {
        let input = view.text_target().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.serialize(), "tiếng");
        assert!(
            view.agent_chat
                .active
                .conversation
                .session
                .items()
                .is_empty()
        );
    });
    assert!(!project.path().join("wire-log").exists());
}

#[gpui::test]
fn agent_enter_commits_the_mark_without_sending(cx: &mut TestAppContext) {
    assert_agent_mark_commits_only(cx, "enter");
}

#[gpui::test]
fn agent_shift_enter_commits_the_mark_without_inserting_a_newline(cx: &mut TestAppContext) {
    assert_agent_mark_commits_only(cx, "shift-enter");
}

#[gpui::test]
fn agent_tab_commits_the_mark_without_moving_focus(cx: &mut TestAppContext) {
    assert_agent_mark_commits_only(cx, "tab");
}

#[gpui::test]
fn blurring_the_agent_composer_commits_its_mark(cx: &mut TestAppContext) {
    let (project, owner, mut visual) = workbench(cx, Some(true));
    staged_claude(project.path(), &serde_json::json!([]));
    open_composer(cx, &mut visual);
    mark_composer(&owner, &mut visual);
    visual.update(|window, app| {
        owner.update(app, |view, cx| view.focus_editor(window, cx));
    });
    owner.read_with(&visual, |view, _| {
        let input = &view.agent_chat.composer.input;
        assert!(!view.agent_chat_composer_focused());
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.serialize(), "tiếng");
    });
}

fn apply_events(
    visual: &mut VisualTestContext,
    owner: &Entity<Foundation>,
    events: impl IntoIterator<Item = tempest_agent::event::AgentEvent>,
) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.apply_agent_chat_events(events, window, cx)
        })
    });
}

fn cards(count: usize) -> impl Iterator<Item = tempest_agent::event::AgentEvent> {
    use tempest_agent::event::{AgentEvent, ToolKind};
    (0..count).map(|row| AgentEvent::ToolCall {
        id: format!("card-{row}"),
        kind: ToolKind::Read,
        title: format!("Read src/file-{row}.rs"),
        subject: None,
        detail: None,
        edit: None,
    })
}

#[gpui::test]
fn only_the_visible_transcript_rows_build_elements(cx: &mut TestAppContext) {
    let (_project, owner, mut visual) = workbench(cx, Some(true));
    visual.dispatch_action(actions::AgentChat);
    apply_events(&mut visual, &owner, cards(2_000));
    crate::agent_chat_list::ROW_BUILDS.set(0);
    paint(&mut visual);
    let built = crate::agent_chat_list::ROW_BUILDS.get();
    assert!((1..150).contains(&built), "built {built} of 2000 rows");
    assert!(visual.debug_bounds("agent-chat-row-1999").is_some());
    assert!(visual.debug_bounds("agent-chat-row-0").is_none());
}

#[gpui::test]
fn streaming_grows_the_tail_without_moving_a_scrolled_up_view(cx: &mut TestAppContext) {
    use gpui::{Pixels, ScrollDelta, ScrollEvent, point};
    use tempest_agent::event::AgentEvent::{TextBreak, TextDelta};

    let (_project, owner, mut visual) = workbench(cx, Some(true));
    visual.dispatch_action(actions::AgentChat);
    apply_events(&mut visual, &owner, cards(80));
    apply_events(&mut visual, &owner, [TextDelta("Streamed text".into())]);
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_chat.active.conversation.settled())
    });
    paint(&mut visual);
    let rows = owner.read_with(&visual, |view, _| {
        view.agent_chat.active.conversation.rows.clone()
    });
    assert!(rows.is_following_tail());
    let before = visual.debug_bounds("agent-chat-row-80").unwrap();
    apply_events(&mut visual, &owner, [TextDelta("  \ncontinued".repeat(25))]);
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_chat.active.conversation.settled())
    });
    paint(&mut visual);
    assert!(rows.is_following_tail());
    let grown = visual.debug_bounds("agent-chat-row-80").unwrap();
    let bounds = visual.debug_bounds("agent-chat-list").unwrap();
    assert!(grown.size.height > before.size.height);
    assert_eq!(before.bottom(), bounds.bottom());
    assert_eq!(grown.bottom(), bounds.bottom());
    visual.simulate_event(ScrollEvent {
        position: bounds.center(),
        delta: ScrollDelta::Pixels(point(Pixels::ZERO, bounds.size.height * 2.)),
        ..Default::default()
    });
    paint(&mut visual);
    assert!(!rows.is_following_tail());
    let scrolled = rows.logical_scroll_top();
    assert!(scrolled.item_ix < 80);
    apply_events(
        &mut visual,
        &owner,
        [
            TextDelta("\nnew delta".into()),
            TextBreak,
            TextDelta("Next block".into()),
        ],
    );
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_chat.active.conversation.settled())
    });
    paint(&mut visual);
    assert!(!rows.is_following_tail());
    assert_eq!(rows.logical_scroll_top(), scrolled);
}

#[gpui::test]
fn rust_fence_is_colored_off_the_render_thread_and_copies_only_the_code(cx: &mut TestAppContext) {
    use crate::{
        hover::DOCUMENT_RUNS,
        state::markdown::AGENT_PARSE_CALLS,
        theme_adapter::{ThemeAdapter, color},
    };
    use tempest_agent::event::AgentEvent::TextDelta;
    use tempest_syntax::Token;

    let (_project, owner, mut visual) = workbench(cx, Some(true));
    visual.dispatch_action(actions::AgentChat);
    AGENT_PARSE_CALLS.set(0);
    let code = "fn example() {\n    let word = \"Chào\";\n}";
    apply_events(
        &mut visual,
        &owner,
        [TextDelta(format!("```rust\n{code}\n```"))],
    );
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_chat.active.conversation.settled())
    });
    DOCUMENT_RUNS.with(|runs| runs.borrow_mut().clear());
    paint(&mut visual);
    let keyword = visual.read(|app| {
        color(
            app.global::<ThemeAdapter>()
                .theme
                .syntax
                .color_for(Token::Keyword.capture()),
        )
    });
    DOCUMENT_RUNS.with(|runs| assert!(runs.borrow().iter().any(|run| run.color == keyword)));
    assert_eq!(AGENT_PARSE_CALLS.get(), 0);
    click(&mut visual, "agent-chat-copy-code-0-0");
    assert_eq!(
        visual.read(|cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        code
    );
}

#[gpui::test]
fn a_hundred_deltas_advance_the_hidden_model_with_one_frame_notification(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc};
    use tempest_agent::event::AgentEvent::TextDelta;

    let (_project, owner, mut visual) = workbench(cx, Some(true));
    visual.simulate_visibility_change(gpui::WindowVisibility::Hidden);
    let (send, receive) = tokio::sync::mpsc::unbounded_channel();
    let notifications = Rc::new(Cell::new(0));
    let _observer = visual.update(|window, app| {
        owner.update(app, |view, cx| {
            let chat = &mut view.agent_chat.active;
            chat.events = Some(crate::agent_chat_bridge::consume(
                chat.id.clone(),
                receive,
                window,
                cx,
            ));
            let notifications = notifications.clone();
            cx.observe(&owner, move |_, _, _| {
                notifications.set(notifications.get() + 1)
            })
        })
    });
    for _ in 0..2 {
        for _ in 0..50 {
            send.send(TextDelta("x".into())).unwrap();
        }
        visual.run_until_parked();
    }
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_chat.active.conversation.settled())
    });
    owner.read_with(&visual, |view, _| {
        use crate::state::agent_chat::transcript::Content;
        let conversation = &view.agent_chat.active.conversation;
        assert_eq!(conversation.rows.item_count(), 1);
        let Content::Markdown { text, .. } = &conversation.session.items()[0].content else {
            panic!("expected streamed Markdown");
        };
        assert_eq!(text, &"x".repeat(100));
    });
    assert_eq!(notifications.get(), 0);
    visual.simulate_visibility_change(gpui::WindowVisibility::Visible);
    paint(&mut visual);
    assert_eq!(notifications.get(), 1);
    paint(&mut visual);
    assert_eq!(notifications.get(), 1);
}

fn open_store(project: &std::path::Path) -> crate::state::agent_chat::store::Store {
    crate::state::agent_chat::store::Store::open(&project.join("support"), project).unwrap()
}

fn seed_saved_chat(
    project: &std::path::Path,
    id: &str,
    title: &str,
    agent: tempest_agent::preset::AgentId,
    can_load: bool,
) {
    use crate::state::agent_chat::transcript::Session;
    use tempest_agent::event::{AgentEvent, TurnEnd};

    let mut session = Session::new(agent);
    session.begin_turn(title.into(), Vec::new()).unwrap();
    session.apply(AgentEvent::SessionReady {
        session_id: "sess-fixture-0001".into(),
        can_load,
    });
    session.apply(AgentEvent::TurnEnd(TurnEnd::EndTurn));
    open_store(project).save(id, &session, 1, 1).unwrap();
}

fn open_chat_dropdown(
    cx: &mut TestAppContext,
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    id: &str,
) -> usize {
    crate::run_tests::wait(cx, |_| {
        visual.debug_bounds("agent-chat-session-picker").is_some()
            && owner.read_with(visual, |view, _| view.agent_chat_session_list_contains(id))
    });
    paint(visual);
    click(visual, "agent-chat-session-picker");
    owner.read_with(visual, |view, _| {
        let ids = view.agent_chat.sessions.menu_ids.as_ref().unwrap();
        ids.iter().position(|entry| entry == id).unwrap()
    })
}

fn choose_saved_chat(
    cx: &mut TestAppContext,
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    id: &str,
) {
    let index = open_chat_dropdown(cx, owner, visual, id);
    click(visual, format!("menu-row-0-{index}").leak());
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_chat.active.id == id)
    });
    paint(visual);
}

#[gpui::test]
fn session_dropdown_shows_saved_and_read_only_chats_and_gates_continue(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::Status;
    use tempest_agent::preset::AgentId;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    seed_saved_chat(project.path(), "saved", "Saved work", AgentId::Claude, true);
    seed_saved_chat(
        project.path(),
        "archived",
        "Archived work",
        AgentId::Custom,
        false,
    );
    visual.dispatch_action(actions::AgentChat);
    assert!(visual.debug_bounds("agent-chat-continue").is_none());
    assert!(visual.debug_bounds("menu-panel-0").is_none());

    choose_saved_chat(cx, &owner, &mut visual, "archived");
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.agent_chat.active.conversation.session.status,
            Status::ReadOnly
        );
    });
    assert!(visual.debug_bounds("agent-chat-continue").is_none());
    let index = open_chat_dropdown(cx, &owner, &mut visual, "saved");
    assert!(visual.debug_bounds("menu-row-0-0").is_some());
    assert!(visual.debug_bounds("menu-row-0-1").is_some());
    owner.read_with(&visual, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(rows[index].title(), "Saved work · Claude Code");
        let archived = &rows[1 - index];
        assert_eq!(
            archived.title(),
            "Read-only · Archived work · Custom ACP agent"
        );
        assert!(archived.checked);
    });
    click(&mut visual, format!("menu-row-0-{index}").leak());
    wait_for_agent_control(cx, &mut visual, "agent-chat-continue");
    assert!(visual.debug_bounds("menu-panel-0").is_none());
    assert!(visual.debug_bounds("agent-chat-composer").is_none());
}

#[gpui::test]
fn the_session_picker_preserves_marked_text_and_handles_menu_keys(cx: &mut TestAppContext) {
    use tempest_agent::preset::AgentId;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    seed_saved_chat(project.path(), "saved", "Saved work", AgentId::Claude, true);
    staged_claude(project.path(), &serde_json::json!([]));
    open_composer(cx, &mut visual);
    mark_composer(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.agent_chat.composer.input.composition().is_some());
    });
    open_chat_dropdown(cx, &owner, &mut visual, "saved");
    owner.read_with(&visual, |view, _| {
        assert!(view.agent_chat_session_menu_open());
        let input = &view.agent_chat.composer.input;
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.serialize(), "tiếng");
        assert!(
            view.agent_chat
                .active
                .conversation
                .session
                .items()
                .is_empty()
        );
    });

    visual.simulate_keystrokes("down");
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.menu.as_ref().unwrap().state.levels[0].highlighted,
            Some(0)
        );
    });
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_chat.active.id == "saved")
    });
    assert!(!project.path().join("wire-log").exists());
}

#[gpui::test]
fn saved_sessions_load_separately_and_claude_continues_with_the_canonical_cwd(
    cx: &mut TestAppContext,
) {
    use crate::state::agent_chat::transcript::{Content, Status};
    use serde_json::json;
    use tempest_agent::preset::AgentId;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    seed_saved_chat(project.path(), "first", "First", AgentId::Claude, true);
    seed_saved_chat(project.path(), "second", "Second", AgentId::Custom, false);
    let alias = tempfile::tempdir().unwrap();
    let linked = alias.path().join("project");
    std::os::unix::fs::symlink(project.path(), &linked).unwrap();
    owner.update(&mut visual, |view, _| {
        view.folder_trust = Some(FolderTrust::load(
            linked.clone(),
            project.path().join("support"),
        ));
        view.project_root = Some(linked);
    });
    let mut resumed = composer_start("continue first");
    resumed.extend([
        json!({"send":{"type":"result","subtype":"success","session_id":"sess-fixture-0001"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!({"resume":resumed}));
    // Changing the default does not change the agent for a saved conversation.
    apply_agent_settings(&owner, &mut visual, r#"{"agents.default":"custom"}"#);
    visual.dispatch_action(actions::AgentChat);
    choose_saved_chat(cx, &owner, &mut visual, "first");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_launch_config().is_some())
    });
    paint(&mut visual);
    click(&mut visual, "agent-chat-continue");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_chat.active.session.is_some())
    });
    paint(&mut visual);
    click(&mut visual, "agent-chat-composer");
    visual.simulate_input("continue first");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.active.conversation.session;
            model.status == Status::Idle && model.items().len() == 2
        })
    });
    let log = std::fs::read_to_string(project.path().join("wire-log")).unwrap();
    let launch: serde_json::Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert!(
        launch["argv"]
            .as_array()
            .unwrap()
            .windows(2)
            .any(|args| { args == [json!("--resume"), json!("sess-fixture-0001")] })
    );
    assert_eq!(launch["cwd"], json!(project.path().canonicalize().unwrap()));
    choose_saved_chat(cx, &owner, &mut visual, "second");
    assert!(visual.debug_bounds("agent-chat-composer").is_none());
    assert!(visual.debug_bounds("agent-chat-continue").is_none());
    owner.read_with(&visual, |view, _| {
        let model = &view.agent_chat.active.conversation.session;
        assert_eq!(model.status, Status::ReadOnly);
        assert!(
            matches!(&model.items()[0].content, Content::User { text, .. } if text == "Second")
        );
    });
    click(&mut visual, "agent-chat-new-session");
    owner.read_with(&visual, |view, _| {
        assert!(
            view.agent_chat
                .active
                .conversation
                .session
                .items()
                .is_empty()
        );
    });
    choose_saved_chat(cx, &owner, &mut visual, "first");
    owner.read_with(&visual, |view, _| {
        let model = &view.agent_chat.active.conversation.session;
        assert!(matches!(&model.items()[0].content, Content::User { text, .. } if text == "First"));
        assert!(matches!(&model.items()[1].content, Content::User { text, .. } if text == "continue first"));
    });
    reap_composer_agent(&owner, &mut visual);
    let store = open_store(project.path());
    crate::run_tests::wait(cx, |_| {
        store.load("first").unwrap().unwrap().items.len() >= 2
    });

    let (_scratch, rebuilt, mut reopened) = setup_document(cx, "reopened.txt", b"");
    rebuilt.update(&mut reopened, |view, cx| {
        let root = project.path().to_owned();
        let support = root.join("support");
        view.open_project(root.clone(), cx);
        view.config_directory = Some(support.clone());
        view.run_environment = Some(root.join("bin").into_os_string());
        view.folder_trust = Some(FolderTrust::load(root, support));
    });
    reopened.dispatch_action(actions::AgentChat);
    choose_saved_chat(cx, &rebuilt, &mut reopened, "first");
    rebuilt.read_with(&reopened, |view, _| {
        assert!(view.agent_chat.active.conversation.session.items().len() >= 2);
    });
    choose_saved_chat(cx, &rebuilt, &mut reopened, "second");
    rebuilt.read_with(&reopened, |view, _| {
        assert_eq!(
            view.agent_chat.active.conversation.session.title.as_deref(),
            Some("Second")
        );
    });
}

#[gpui::test]
fn a_rejected_claude_resume_keeps_the_transcript_read_only(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::{Content, Footer, Status};
    use serde_json::json;
    use tempest_agent::preset::AgentId;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    seed_saved_chat(project.path(), "old", "Old", AgentId::Claude, true);
    staged_claude(project.path(), &json!({"resume":[{"exit":1}]}));
    visual.dispatch_action(actions::AgentChat);
    choose_saved_chat(cx, &owner, &mut visual, "old");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_launch_config().is_some())
    });
    paint(&mut visual);
    click(&mut visual, "agent-chat-continue");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.active.conversation.session;
            model.status == Status::ReadOnly
                && model.items().iter().any(|item| {
                    matches!(
                        item.content,
                        Content::Footer {
                            kind: Footer::ResumeFailed
                        }
                    )
                })
        })
    });
    let store = open_store(project.path());
    crate::run_tests::wait(cx, |_| !store.load("old").unwrap().unwrap().can_load);
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-new-session").is_some());
    assert!(visual.debug_bounds("agent-chat-composer").is_none());
}

#[gpui::test]
fn a_saved_acp_session_loads_without_replaying_the_transcript(cx: &mut TestAppContext) {
    use std::{fs, path::Path};
    use tempest_agent::preset::AgentId;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    seed_saved_chat(project.path(), "acp", "Saved ACP", AgentId::Custom, true);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tempest-agent/tests/fixtures");
    let scenario = project.path().join("scenario.json");
    let log = project.path().join("wire-log");
    fs::write(
        &scenario,
        include_str!("../../tempest-agent/tests/fixtures/acp/scenario-load.json")
            .replace("{VERSION}", env!("CARGO_PKG_VERSION")),
    )
    .unwrap();
    let quote = |path: &Path| {
        shlex::try_quote(path.to_str().unwrap())
            .unwrap()
            .into_owned()
    };
    executable(
        &project.path().join("bin/custom"),
        &format!(
            "#!/bin/sh\nexec {} {} --script {} --log {} \"$@\"\n",
            quote(python::python_executable()),
            quote(&fixtures.join("fake-acp-agent.py")),
            quote(&scenario),
            quote(&log),
        ),
    );
    apply_agent_settings(
        &owner,
        &mut visual,
        r#"{"agents.custom.command":"bin/custom"}"#,
    );
    visual.dispatch_action(actions::AgentChat);
    choose_saved_chat(cx, &owner, &mut visual, "acp");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_launch_config().is_some())
    });
    paint(&mut visual);
    click(&mut visual, "agent-chat-continue");
    crate::run_tests::wait(cx, |_| {
        fs::read_to_string(&log).is_ok_and(|log| log.contains("\"method\": \"session/load\""))
    });
    reap_composer_agent(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.agent_chat.active.conversation.session.items().len(), 1);
    });
}

fn agent_pids(project: &std::path::Path) -> Vec<libc::pid_t> {
    std::fs::read_to_string(project.join("wire-log"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|event| event["pid"].as_i64().map(|pid| pid as libc::pid_t))
        .collect()
}

fn agent_alive(pid: libc::pid_t) -> bool {
    (unsafe { libc::kill(pid, 0) }) == 0
}

fn wait_for_agent_exits(exits: Vec<futures::future::BoxFuture<'static, ()>>) {
    use futures::future::{Either, join_all, select};
    let deadline = crate::project_switch::deadline(std::time::Duration::from_secs(10));
    assert!(
        matches!(
            futures::executor::block_on(select(join_all(exits), deadline)),
            Either::Left(_)
        ),
        "agent exit futures missed the deadline"
    );
}

#[gpui::test]
fn shutdown_reaps_both_the_active_and_parked_agent_processes(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut scenario = composer_start("work");
    scenario.push(json!({"hold":true}));
    staged_claude(project.path(), &json!(scenario));
    open_composer(cx, &mut visual);
    visual.simulate_input("work");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |_| agent_pids(project.path()).len() == 1);
    paint(&mut visual);
    click(&mut visual, "agent-chat-new-session");
    crate::run_tests::wait(cx, |_| visual.debug_bounds("agent-chat-composer").is_some());
    click(&mut visual, "agent-chat-composer");
    visual.simulate_input("work");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |_| agent_pids(project.path()).len() == 2);
    let pids = agent_pids(project.path());
    assert!(pids.iter().copied().all(agent_alive));
    let exits = owner.update(&mut visual, |view, cx| view.kill_child_processes(cx));
    wait_for_agent_exits(exits);
    assert!(pids.into_iter().all(|pid| !agent_alive(pid)));
}

fn stage_stalled_gemini_probe(bin: &std::path::Path) {
    executable(
        &bin.join("gemini"),
        r#"#!/usr/bin/python3
import json
import os
import time
from pathlib import Path
Path("wire-log").write_text(json.dumps({"pid": os.getpid()}) + "\n")
time.sleep(30)
"#,
    );
}

#[gpui::test]
fn shutdown_waits_for_gemini_discovery_to_reap_the_probe(cx: &mut TestAppContext) {
    let (project, owner, mut visual) = workbench(cx, Some(true));
    stage_stalled_gemini_probe(&project.path().join("bin"));
    let discovery = owner.read_with(&visual, |view, _| view.agent_chat.gemini_probe());
    let root = project.path();
    // GPUI's test executor runs blocking background operations on the test thread.
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let _ = discovery.probe(
                &root.join("bin/gemini"),
                root,
                root.join("bin").as_os_str(),
                &root.join("support"),
            );
        });
        crate::run_tests::wait(cx, |_| !agent_pids(root).is_empty());
        let pid = agent_pids(root)[0];
        assert!(agent_alive(pid));
        let exits = owner.update(&mut visual, |view, cx| view.kill_child_processes(cx));
        wait_for_agent_exits(exits);
        assert!(!agent_alive(pid), "Gemini help process survived shutdown");
    });
}

#[gpui::test]
fn project_switch_reaps_the_gemini_probe_before_replacing_the_root(cx: &mut TestAppContext) {
    let fixture = crate::run_tests::Fixture::new(cx, true);
    let root = &fixture.project;
    let parent = root.parent().unwrap();
    let bin = parent.join("bin");
    stage_stalled_gemini_probe(&bin);
    let discovery = fixture
        .view(cx)
        .read_with(cx, |view, _| view.agent_chat.gemini_probe());
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _ = discovery.probe(
                &bin.join("gemini"),
                root,
                bin.as_os_str(),
                &parent.join("support"),
            );
        });
        crate::run_tests::wait(cx, |_| !agent_pids(root).is_empty());
        let pid = agent_pids(root)[0];
        assert!(agent_alive(pid));
        cx.update(|app| {
            app.dispatch_action(&crate::project_switch::OpenRecentProject {
                path: fixture.next.clone(),
            })
        });
        crate::run_tests::wait(cx, |cx| {
            let view = fixture.view(cx);
            view.read_with(cx, |view, _| {
                view.project_root.as_ref() == Some(&fixture.next)
            })
        });
        assert!(
            !agent_alive(pid),
            "Gemini help process survived the root replacement"
        );
    });
}

fn stage_reap_agent(bin: &std::path::Path) {
    executable(
        &bin.join("claude"),
        r#"#!/usr/bin/python3
import json
import os
import signal
import sys
from pathlib import Path

stubborn = Path("ignore-term").exists()

def term(_, __):
    Path("term-received").touch()
    if not stubborn:
        sys.exit(0)

signal.signal(signal.SIGTERM, term)
with Path("wire-log").open("a", buffering=1) as log:
    request = json.loads(sys.stdin.readline())
    request_id = request["request_id"]
    print(json.dumps({"type": "control_response", "response": {"request_id": request_id, "subtype": "success", "response": {}}}), flush=True)
    print(json.dumps({"pid": os.getpid()}), file=log)
    if stubborn:
        while True:
            signal.pause()
    else:
        for line in sys.stdin:
            pass
        Path("stdin-closed").touch()
"#,
    );
}

#[gpui::test]
fn closing_the_session_allows_eof_before_signalling(cx: &mut TestAppContext) {
    let (project, _owner, mut visual) = workbench(cx, Some(true));
    stage_reap_agent(&project.path().join("bin"));
    open_composer(cx, &mut visual);
    visual.simulate_input("work");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |_| !agent_pids(project.path()).is_empty());
    let pid = agent_pids(project.path())[0];
    paint(&mut visual);
    click(&mut visual, "agent-chat-close-session");
    crate::run_tests::wait(cx, |_| !agent_alive(pid));
    assert!(project.path().join("stdin-closed").exists());
    assert!(!project.path().join("term-received").exists());
}

#[gpui::test]
fn project_switch_reaps_a_term_ignoring_agent_before_replacing_the_root(cx: &mut TestAppContext) {
    let fixture = crate::run_tests::Fixture::new(cx, true);
    stage_reap_agent(&fixture.project.parent().unwrap().join("bin"));
    std::fs::write(fixture.project.join("ignore-term"), "").unwrap();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open_composer(cx, &mut visual);
    visual.simulate_input("work");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |_| !agent_pids(&fixture.project).is_empty());
    let pid = agent_pids(&fixture.project)[0];

    cx.update(|app| {
        app.dispatch_action(&crate::project_switch::OpenRecentProject {
            path: fixture.next.clone(),
        })
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut observed_term = false;
    loop {
        cx.run_until_parked();
        if fixture.project.join("term-received").exists() {
            observed_term = true;
        }
        if fixture.view(cx).read_with(cx, |view, _| {
            view.project_root.as_ref() == Some(&fixture.next)
        }) {
            assert!(observed_term, "SIGTERM must reach the fake before exit");
            assert!(
                !agent_alive(pid),
                "the former agent survived the root replacement"
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "project switch did not settle"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[gpui::test]
fn releasing_the_workbench_starts_shutdown_without_polling_its_exit_future(
    cx: &mut TestAppContext,
) {
    let (project, owner, mut visual) = workbench(cx, Some(true));
    stage_reap_agent(&project.path().join("bin"));
    open_composer(cx, &mut visual);
    visual.simulate_input("work");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |_| !agent_pids(project.path()).is_empty());
    let pid = agent_pids(project.path())[0];
    drop(owner);
    visual.update(|window, _| window.remove_window());
    crate::run_tests::wait(cx, |_| !agent_alive(pid));
}

#[gpui::test]
fn tool_cards_show_relative_paths_commands_status_and_read_only_edits(cx: &mut TestAppContext) {
    use crate::agent_chat_cards::heading;
    use crate::state::agent_chat::transcript::{CardStatus, Content, Status};
    use serde_json::json;
    use std::fs;
    use tempest_agent::event::ToolStatus;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let alias = tempfile::tempdir().unwrap();
    let linked = alias.path().join("project");
    std::os::unix::fs::symlink(project.path(), &linked).unwrap();
    owner.update(&mut visual, |view, _| {
        view.folder_trust = Some(FolderTrust::load(
            linked.clone(),
            project.path().join("support"),
        ));
        view.project_root = Some(linked.clone());
    });
    fs::create_dir(project.path().join("src")).unwrap();
    fs::write(project.path().join("src/lib.rs"), "before\n").unwrap();
    let mut scenario = composer_start("tools");
    scenario.extend([
        json!({"send":{"type":"assistant","message":{"id":"msg_fixture_01","content":[
            {"type":"tool_use","id":"read-fixture","name":"Read","input":{"file_path":linked.join("src/lib.rs")}},
            {"type":"tool_use","id":"run-fixture","name":"Bash","input":{"command":"pwd"}},
            {"type":"tool_use","id":"edit-fixture","name":"Write","input":{"file_path":"{ROOT}/src/lib.rs","content":"after\n"}}
        ]}}}),
        json!({"wait_for_file":"{ROOT}/finish-tools"}),
        json!({"write":{"path":"{ROOT}/src/lib.rs","text":"after\n"}}),
        json!({"send":{"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"run-fixture","is_error":true,"content":"Fixture command failed"},
            {"type":"tool_result","tool_use_id":"edit-fixture","content":"Written"}
        ]}}}),
        json!({"send":{"type":"result","subtype":"success","session_id":"sess-fixture-0001"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    open_composer(cx, &mut visual);
    visual.simulate_input("tools");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.agent_chat.active.conversation.session.items().len() == 4
        })
    });
    owner.read_with(&visual, |view, _| {
        let items = view.agent_chat.active.conversation.session.items();
        assert_eq!(heading(&items[1]), "src/lib.rs");
        assert_eq!(heading(&items[2]), "pwd");
    });
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-card-pending-2").is_some());
    assert!(visual.debug_bounds("agent-chat-card-detail-2").is_none());
    click(&mut visual, "agent-chat-card-2");
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-card-detail-2").is_some());
    click(&mut visual, "agent-chat-card-2");
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-card-detail-2").is_none());

    fs::write(project.path().join("finish-tools"), "").unwrap();
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.active.conversation.session;
            model.status == Status::Idle && model.items().len() == 5
        })
    });
    owner.read_with(&visual, |view, _| {
        let items = view.agent_chat.active.conversation.session.items();
        assert!(matches!(
            items[2].content,
            Content::Card {
                status: CardStatus::Tool(ToolStatus::Failed),
                ..
            }
        ));
        assert!(
            matches!(&items[4].content, Content::Card { status: CardStatus::Applied, title, .. }
            if title == "Applied without asking (allowed by the agent's own settings)")
        );
    });
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-card-failed-2").is_some());
    click(&mut visual, "agent-chat-card-4");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            matches!(view.agent_chat.active.conversation.previews.get(&4).and_then(|preview| preview.result(0)),
                Some(Ok(diff)) if diff.left.line(0) == "before" && diff.right.line(0) == "after")
        })
    });
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-card-diff-4").is_some());
    reap_composer_agent(&owner, &mut visual);
    assert_saved_native_edit(cx, &owner, project.path(), 4, "src/lib.rs");
}

#[gpui::test]
fn claude_edits_wait_for_accept_and_reload_a_clean_tab(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let path = project.path().join("example.txt");
    std::fs::write(&path, "before\n").unwrap();
    let input = json!({"file_path":"{ROOT}/example.txt","content":"after\n"});
    let mut permission = claude_permission("edit", "Write", input.clone());
    permission["send"]["request"]["tool_use_id"] = json!("edit-tool");
    let mut scenario = composer_start("edit");
    scenario.extend([
        permission,
        claude_answer("edit", json!({"behavior":"allow","updatedInput":input})),
        json!({"write":{"path":"{ROOT}/example.txt","text":"after\n"}}),
        json!({"send":{"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"edit-tool","content":"Written"}
        ]}}}),
        json!({"send":{"type":"result","subtype":"success"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    prompt_edit(cx, &mut visual);
    wait_for_agent_control(cx, &mut visual, "agent-chat-accept-1");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\n");
    assert!(visual.debug_bounds("agent-chat-card-diff-1").is_some());
    click(&mut visual, "agent-chat-accept-1");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let doc = view.documents.active().unwrap();
            !doc.dirty && doc.buffer.as_ref().unwrap().serialize() == "after\n"
        })
    });
    assert_eq!(std::fs::read_to_string(path).unwrap(), "after\n");
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn claude_write_accept_rechecks_disk_and_requires_a_fresh_decision(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let path = project.path().join("new.txt");
    let mut scenario = composer_start("edit");
    scenario.extend([
        claude_permission(
            "edit",
            "Write",
            json!({"file_path":"{ROOT}/new.txt","content":"proposal\n"}),
        ),
        claude_answer(
            "edit",
            json!({"behavior":"deny","message":"User rejected this edit."}),
        ),
        json!({"send":{"type":"result","subtype":"success"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    prompt_edit(cx, &mut visual);
    wait_for_agent_control(cx, &mut visual, "agent-chat-accept-1");
    owner.read_with(&visual, |view, _| {
        let item = &view.agent_chat.active.conversation.session.items()[1];
        let edit = item.edit.as_ref().unwrap();
        assert!(edit.old_text.is_none());
        assert_eq!(edit.new_text, "proposal\n");
    });
    assert!(!path.exists());
    std::fs::write(&path, "newer\n").unwrap();
    click(&mut visual, "agent-chat-accept-1");
    wait_for_agent_control(cx, &mut visual, "agent-chat-accept-2");
    assert!(visual.debug_bounds("agent-chat-card-cancelled-1").is_some());
    owner.read_with(&visual, |view, _| {
        let item = &view.agent_chat.active.conversation.session.items()[2];
        assert_eq!(
            item.edit.as_ref().unwrap().old_text.as_deref(),
            Some("newer\n")
        );
    });
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "newer\n");
    click(&mut visual, "agent-chat-reject-2");
    wait_for_agent_idle(cx, &owner);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "newer\n");
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn claude_dirty_edit_has_a_disk_diff_but_cannot_be_accepted(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    owner.update(&mut visual, |view, cx| {
        view.edit(
            tempest_text::EditCommand::Insert("unsaved"),
            tempest_text::EditKind::Isolated,
            cx,
        );
    });
    let mut scenario = claude_prompt_start("edit\n\nexample.txt\nunsaved");
    scenario.extend([
        claude_permission(
            "edit",
            "Write",
            json!({"file_path":"{ROOT}/example.txt","content":"proposal\n"}),
        ),
        claude_answer(
            "edit",
            json!({"behavior":"deny","message":"User rejected this edit."}),
        ),
        json!({"send":{"type":"result","subtype":"success"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    prompt_edit(cx, &mut visual);
    wait_for_agent_control(cx, &mut visual, "agent-chat-dirty-1");
    assert!(visual.debug_bounds("agent-chat-accept-1").is_none());
    owner.update(&mut visual, |view, cx| {
        let chat = &view.agent_chat.active;
        assert_eq!(
            chat.conversation.session.items()[1]
                .edit
                .as_ref()
                .unwrap()
                .old_text
                .as_deref(),
            Some("")
        );
        let id = chat.id.clone();
        view.decide_agent_chat_request(&id, 1, tempest_agent::event::Decision::Allow, cx);
    });
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            matches!(
                view.agent_chat
                    .active
                    .conversation
                    .previews
                    .get(&1)
                    .and_then(|preview| preview.result(0)),
                Some(Ok(_))
            )
        })
    });
    paint(&mut visual);
    click(&mut visual, "agent-chat-reject-1");
    wait_for_agent_idle(cx, &owner);
    assert_eq!(crate::input::tests::state(&owner, &visual).0, "unsaved");
    assert_eq!(
        std::fs::read_to_string(project.path().join("example.txt")).unwrap(),
        ""
    );
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn claude_stale_and_external_edits_are_rejected_before_any_click(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut scenario = composer_start("edit");
    scenario.extend([
        claude_permission("stale", "Edit", json!({"file_path":"{ROOT}/example.txt","old_string":"missing","new_string":"proposal"})),
        claude_answer("stale", json!({"behavior":"deny","message":"Edit preview is stale or unavailable. Read the file again before proposing an edit."})),
        claude_permission("outside", "Write", json!({"file_path":"/etc/hosts","content":"proposal\n"})),
        claude_answer("outside", json!({"behavior":"deny","message":"The file is outside this project."})),
        json!({"send":{"type":"result","subtype":"success"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    prompt_edit(cx, &mut visual);
    wait_for_agent_idle(cx, &owner);
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-card-rejected-1").is_some());
    assert!(visual.debug_bounds("agent-chat-card-rejected-2").is_some());
    assert!(visual.debug_bounds("agent-chat-accept-1").is_none());
    assert!(visual.debug_bounds("agent-chat-accept-2").is_none());
    owner.read_with(&visual, |view, _| {
        let items = view.agent_chat.active.conversation.session.items();
        assert!(items[1].detail.as_ref().unwrap().contains("stale"));
        assert!(
            items[2]
                .detail
                .as_ref()
                .unwrap()
                .starts_with("/etc/hosts (outside this project)")
        );
        assert!(items[2].edit.is_none());
    });
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn claude_full_access_shows_the_applied_diff_without_decision_buttons(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    apply_agent_settings(
        &owner,
        &mut visual,
        r#"{"agents.claude.permissionMode":"fullAccess"}"#,
    );
    let path = project.path().join("example.txt");
    std::fs::write(&path, "before\n").unwrap();
    let input = json!({"file_path":"{ROOT}/example.txt","content":"after\n"});
    let mut scenario = composer_start("edit");
    scenario.extend([
        json!({"send":{"type":"assistant","message":{"id":"msg_fixture_01","content":[
            {"type":"tool_use","id":"edit-tool","name":"Write","input":input}
        ]}}}),
        claude_permission("edit", "Write", input.clone()),
        claude_answer("edit", json!({"behavior":"allow","updatedInput":input})),
        json!({"write":{"path":"{ROOT}/example.txt","text":"after\n"}}),
        json!({"send":{"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"edit-tool","content":"Written"}
        ]}}}),
        json!({"send":{"type":"result","subtype":"success"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    prompt_edit(cx, &mut visual);
    wait_for_agent_idle(cx, &owner);
    owner.read_with(&visual, |view, _| {
        use crate::state::agent_chat::transcript::{CardStatus, Content};
        let item = &view.agent_chat.active.conversation.session.items()[2];
        assert!(matches!(
            &item.content,
            Content::Card { status: CardStatus::Applied, title, .. } if title == "Applied edit"
        ));
        let edit = item.edit.as_ref().unwrap();
        assert_eq!(edit.old_text.as_deref(), Some("before\n"));
        assert_eq!(edit.new_text, "after\n");
    });
    paint(&mut visual);
    click(&mut visual, "agent-chat-card-2");
    wait_for_agent_control(cx, &mut visual, "agent-chat-card-diff-2");
    assert!(visual.debug_bounds("agent-chat-accept-2").is_none());
    assert!(visual.debug_bounds("agent-chat-reject-2").is_none());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "after\n");
    reap_composer_agent(&owner, &mut visual);
}

fn prompt_edit(cx: &mut TestAppContext, visual: &mut VisualTestContext) {
    open_composer(cx, visual);
    visual.simulate_input("edit");
    visual.simulate_keystrokes("enter");
}

fn wait_for_agent_control(
    cx: &mut TestAppContext,
    visual: &mut VisualTestContext,
    selector: &'static str,
) {
    crate::run_tests::wait(cx, |_| {
        paint(visual);
        visual.debug_bounds(selector).is_some()
    });
}

fn wait_for_agent_idle(cx: &mut TestAppContext, owner: &Entity<Foundation>) {
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.active.conversation.session;
            !model.items().is_empty()
                && model.status == crate::state::agent_chat::transcript::Status::Idle
        })
    });
}

fn open_edit_diff(
    cx: &mut TestAppContext,
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
) -> crate::state::documents::DocumentId {
    wait_for_agent_control(cx, visual, "agent-chat-open-diff-1");
    click(visual, "agent-chat-open-diff-1");
    wait_for_agent_control(cx, visual, "agent-chat-diff-accept-1");
    assert!(
        visual
            .debug_bounds("agent-chat-diff-accept-label:Accept")
            .is_some()
    );
    owner.read_with(visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.name(), "src/note.txt (Diff)");
        assert!(matches!(
            doc.diff().unwrap().base,
            crate::state::git_view::DiffBase::AgentProposal { .. }
        ));
        assert_eq!(
            doc.diff().unwrap().mode,
            crate::state::git_view::DiffMode::SideBySide
        );
        doc.id
    })
}

fn diff_scenario(after_permission: Vec<serde_json::Value>) -> serde_json::Value {
    use serde_json::json;
    let mut scenario = composer_start("edit");
    scenario.push(claude_permission(
        "edit",
        "Write",
        json!({
            "file_path":"{ROOT}/src/note.txt","content":"proposal\n"
        }),
    ));
    scenario.extend(after_permission);
    json!(scenario)
}

#[gpui::test]
fn inline_edit_scrolls_to_the_end_and_buttons_keep_their_decisions(cx: &mut TestAppContext) {
    use crate::theme_adapter::length;
    use gpui::{Pixels, ScrollDelta, ScrollEvent, point};
    use serde_json::json;

    for accept in [true, false] {
        let (project, owner, mut visual) = workbench(cx, Some(true));
        let proposed = format!("{} END\n", "long line ".repeat(70));
        let input = json!({"file_path":"{ROOT}/example.txt","content":proposed});
        let reply = if accept {
            json!({"behavior":"allow","updatedInput":input})
        } else {
            json!({"behavior":"deny","message":"User rejected this edit."})
        };
        let mut scenario = composer_start("edit");
        scenario.extend([
            claude_permission("edit", "Write", input),
            claude_answer("edit", reply),
        ]);
        if accept {
            scenario.push(json!({"write":{"path":"{ROOT}/example.txt","text":proposed}}));
        }
        scenario.extend([
            json!({"send":{"type":"result","subtype":"success"}}),
            json!({"hold":true}),
        ]);
        staged_claude(project.path(), &json!(scenario));
        prompt_edit(cx, &mut visual);
        wait_for_agent_control(cx, &mut visual, "agent-chat-accept-1");
        let preview = visual.debug_bounds("agent-chat-card-diff-1").unwrap();
        let text = visual.debug_bounds("commit-preview-text-0").unwrap();
        assert!(text.right() > preview.right());
        visual.simulate_event(ScrollEvent {
            position: preview.center(),
            delta: ScrollDelta::Pixels(point(-text.size.width, Pixels::ZERO)),
            ..Default::default()
        });
        paint(&mut visual);
        let scrolled = visual.debug_bounds("commit-preview-text-0").unwrap();
        assert!(scrolled.left() < preview.left());
        assert!((scrolled.right() - preview.right()).abs() <= length(1.));
        click(&mut visual, "agent-chat-open-diff-1");
        wait_for_agent_control(cx, &mut visual, "agent-chat-diff-accept-1");
        let (button, outcome) = if accept {
            ("agent-chat-accept-1", "agent-chat-diff-outcome-Accepted")
        } else {
            ("agent-chat-reject-1", "agent-chat-diff-outcome-Rejected")
        };
        click(&mut visual, button);
        wait_for_agent_control(cx, &mut visual, outcome);
        wait_for_agent_idle(cx, &owner);
        let saved = std::fs::read_to_string(project.path().join("example.txt")).unwrap();
        assert_eq!(saved, if accept { proposed.as_str() } else { "" });
        reap_composer_agent(&owner, &mut visual);
    }
}

#[gpui::test]
fn an_edit_diff_opens_once_and_accept_in_the_tab_settles_the_card(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    std::fs::create_dir(project.path().join("src")).unwrap();
    staged_claude(
        project.path(),
        &diff_scenario(vec![
            claude_answer("edit", json!({"behavior":"allow"})),
            json!({"write":{"path":"{ROOT}/src/note.txt","text":"proposal\n"}}),
            json!({"send":{"type":"result","subtype":"success"}}),
            json!({"hold":true}),
        ]),
    );
    prompt_edit(cx, &mut visual);
    let id = open_edit_diff(cx, &owner, &mut visual);
    assert_eq!(open_edit_diff(cx, &owner, &mut visual), id);
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.documents
                .tabs
                .iter()
                .filter(|doc| doc.is_diff())
                .count(),
            1
        );
    });
    click(&mut visual, "agent-chat-diff-accept-1");
    wait_for_agent_control(cx, &mut visual, "agent-chat-diff-outcome-Accepted");
    assert!(visual.debug_bounds("agent-chat-card-allowed-1").is_some());
    assert!(visual.debug_bounds("agent-chat-accept-1").is_none());
    wait_for_agent_idle(cx, &owner);
    assert_eq!(
        std::fs::read_to_string(project.path().join("src/note.txt")).unwrap(),
        "proposal\n"
    );
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn reject_in_the_card_leaves_the_edit_diff_tab_read_only(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    std::fs::create_dir(project.path().join("src")).unwrap();
    staged_claude(
        project.path(),
        &diff_scenario(vec![
            claude_answer(
                "edit",
                json!({"behavior":"deny","message":"User rejected this edit."}),
            ),
            json!({"send":{"type":"result","subtype":"success"}}),
            json!({"hold":true}),
        ]),
    );
    prompt_edit(cx, &mut visual);
    open_edit_diff(cx, &owner, &mut visual);
    click(&mut visual, "agent-chat-reject-1");
    wait_for_agent_control(cx, &mut visual, "agent-chat-diff-outcome-Rejected");
    assert!(visual.debug_bounds("agent-chat-diff-accept-1").is_none());
    wait_for_agent_idle(cx, &owner);
    assert!(!project.path().join("src/note.txt").exists());
    reap_composer_agent(&owner, &mut visual);
}

fn cancelled_edit_diff(cx: &mut TestAppContext, exits: bool) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    std::fs::create_dir(project.path().join("src")).unwrap();
    let mut tail = vec![json!({"wait_for_file":"{ROOT}/cancel-edit"})];
    if exits {
        tail.push(json!({"exit":7}));
    } else {
        tail.extend([
            json!({"send":{"type":"control_cancel_request","request_id":"edit"}}),
            json!({"send":{"type":"result","subtype":"success"}}),
            json!({"hold":true}),
        ]);
    }
    staged_claude(project.path(), &diff_scenario(tail));
    prompt_edit(cx, &mut visual);
    open_edit_diff(cx, &owner, &mut visual);
    std::fs::write(project.path().join("cancel-edit"), "").unwrap();
    wait_for_agent_control(cx, &mut visual, "agent-chat-diff-outcome-Cancelled");
    assert!(visual.debug_bounds("agent-chat-card-cancelled-1").is_some());
    assert!(visual.debug_bounds("agent-chat-diff-accept-1").is_none());
    assert!(visual.debug_bounds("agent-chat-diff-reject-1").is_none());
    assert!(!project.path().join("src/note.txt").exists());
    if exits {
        crate::run_tests::wait(cx, |_| {
            let pids = agent_pids(project.path());
            !pids.is_empty() && pids.into_iter().all(|pid| !agent_alive(pid))
        });
    } else {
        reap_composer_agent(&owner, &mut visual);
    }
}

#[gpui::test]
fn a_tool_cancellation_settles_the_open_diff(cx: &mut TestAppContext) {
    cancelled_edit_diff(cx, false);
}

#[gpui::test]
fn an_agent_exit_settles_the_open_diff(cx: &mut TestAppContext) {
    cancelled_edit_diff(cx, true);
}

fn staged_acp(project: &std::path::Path, scenario: &serde_json::Value) {
    use std::{fs, path::Path};

    let fake = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tempest-agent/tests/fixtures/fake-acp-agent.py");
    let script = project.join("scenario.json");
    let log = project.join("wire-log");
    let quote = |path: &Path| {
        shlex::try_quote(path.to_str().unwrap())
            .unwrap()
            .into_owned()
    };
    fs::write(
        &script,
        scenario
            .to_string()
            .replace("{VERSION}", env!("CARGO_PKG_VERSION"))
            .replace("{ALIAS}", "{ROOT}"),
    )
    .unwrap();
    executable(
        &project.join("bin/custom"),
        &format!(
            "#!/bin/sh\nexec {} {} --script {} --log {} \"$@\"\n",
            quote(python::python_executable()),
            quote(&fake),
            quote(&script),
            quote(&log)
        ),
    );
}

fn acp_prompt(what: &str) -> Vec<serde_json::Value> {
    use serde_json::json;
    let mut steps: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../../tempest-agent/tests/fixtures/acp/scenario-text-turn.json"
    ))
    .unwrap();
    steps.truncate(5);
    steps[4]["expect"]["params"]["prompt"] = json!([{"type":"text","text":what}]);
    steps
}

fn acp_write(id: &str, path: &str, content: &str) -> serde_json::Value {
    serde_json::json!({"send":{"id":id,"method":"fs/write_text_file","params":{
        "sessionId":"sess-fixture-0001","path":path,"content":content
    }}})
}

fn open_acp(
    cx: &mut TestAppContext,
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    mode: &str,
    prompt: &str,
) {
    apply_agent_settings(
        owner,
        visual,
        &format!(
            r#"{{"agents.default":"custom","agents.custom.command":"bin/custom","agents.custom.permissionMode":"{mode}"}}"#
        ),
    );
    open_composer(cx, visual);
    click(visual, "agent-chat-remove-current-file");
    visual.simulate_input(prompt);
    visual.simulate_keystrokes("enter");
}

#[gpui::test]
fn acp_reads_the_unsaved_buffer_and_refuses_dirty_and_external_writes(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), project.path().join("link-out")).unwrap();
    std::fs::write(project.path().join("closed.txt"), "on disk\n").unwrap();
    owner.update(&mut visual, |view, cx| {
        view.edit(
            tempest_text::EditCommand::Insert("unsaved"),
            tempest_text::EditKind::Isolated,
            cx,
        );
    });
    let mut steps = acp_prompt("apply");
    steps.extend([
        json!({"send":{"id":"read","method":"fs/read_text_file","params":{"sessionId":"sess-fixture-0001","path":"{ROOT}/example.txt"}}}),
        json!({"expect":{"id":"read","result":{"content":"unsaved"}}}),
        json!({"send":{"id":"read-disk","method":"fs/read_text_file","params":{"sessionId":"sess-fixture-0001","path":"{ROOT}/closed.txt"}}}),
        json!({"expect":{"id":"read-disk","result":{"content":"on disk\n"}}}),
        json!({"send":{"id":"read-out","method":"fs/read_text_file","params":{"sessionId":"sess-fixture-0001","path":"/etc/hosts"}}}),
        json!({"expect":{"id":"read-out","error":{"code":-32002,"message":"The file is outside this project or could not be resolved."}}}),
        acp_write("dirty", "{ROOT}/example.txt", "refuse"),
        json!({"expect":{"id":"dirty","error":{"code":-32603,"message":"The file has unsaved changes in the editor."}}}),
        acp_write("inside", "{ROOT}/new.txt", "applied\n"),
        json!({"expect":{"id":"inside","result":{}}}),
        acp_write("outside", "{ROOT}/link-out/new.txt", "refuse"),
        json!({"expect":{"id":"outside","error":{"code":-32002,"message":"The file is outside this project or could not be resolved."}}}),
        json!({"send":{"method":"session/update","params":{"sessionId":"sess-fixture-0001",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Applied inside the project."}}
        }}}),
        json!({"send":{"id":3,"result":{"stopReason":"end_turn"}}}),
        json!({"hold":true}),
    ]);
    staged_acp(project.path(), &json!(steps));
    open_acp(cx, &owner, &mut visual, "fullAccess", "apply");
    wait_for_agent_idle(cx, &owner);
    assert_eq!(crate::input::tests::state(&owner, &visual).0, "unsaved");
    assert_eq!(
        std::fs::read_to_string(project.path().join("example.txt")).unwrap(),
        ""
    );
    assert_eq!(
        std::fs::read_to_string(project.path().join("new.txt")).unwrap(),
        "applied\n"
    );
    assert!(!outside.path().join("new.txt").exists());
    owner.read_with(&visual, |view, _| {
        use crate::state::agent_chat::transcript::{CardStatus, Content};
        let items = view.agent_chat.active.conversation.session.items();
        assert_eq!(items.len(), 3);
        assert!(matches!(&items[1].content, Content::Card { status: CardStatus::Applied, .. }));
        assert!(matches!(&items[2].content, Content::Markdown { text, .. } if text == "Applied inside the project."));
    });
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn acp_held_writes_require_a_decision_and_keep_newer_disk_content(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut steps = acp_prompt("apply");
    steps.extend([
        acp_write("update", "{ROOT}/example.txt", "updated\n"),
        json!({"expect":{"id":"update","result":{}}}),
        acp_write("reject", "{ROOT}/example.txt", "reject me\n"),
        json!({"expect":{"id":"reject","error":{"code":-32603,"message":"The user rejected this write."}}}),
        acp_write("stale", "{ROOT}/example.txt", "older proposal\n"),
        json!({"expect":{"id":"stale","error":{"code":-32603,"message":"The file changed on disk. Ask the agent to propose the edit again."}}}),
        json!({"send":{"id":3,"result":{"stopReason":"end_turn"}}}),
        json!({"hold":true}),
    ]);
    staged_acp(project.path(), &json!(steps));
    open_acp(cx, &owner, &mut visual, "ask", "apply");
    let path = project.path().join("example.txt");
    wait_for_agent_control(cx, &mut visual, "agent-chat-accept-1");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    click(&mut visual, "agent-chat-accept-1");
    wait_for_agent_control(cx, &mut visual, "agent-chat-reject-2");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "updated\n");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let doc = view.documents.active().unwrap();
            !doc.dirty && doc.buffer.as_ref().unwrap().serialize() == "updated\n"
        })
    });
    paint(&mut visual);
    click(&mut visual, "agent-chat-reject-2");
    wait_for_agent_control(cx, &mut visual, "agent-chat-accept-3");
    std::fs::write(&path, "newer\n").unwrap();
    click(&mut visual, "agent-chat-accept-3");
    wait_for_agent_idle(cx, &owner);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "newer\n");
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn an_acp_edit_without_diff_explains_the_unavailable_preview(cx: &mut TestAppContext) {
    use serde_json::Value;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut steps: Value = serde_json::from_str(include_str!(
        "../../tempest-agent/tests/fixtures/acp/scenario-permission-diff.json"
    ))
    .unwrap();
    steps[5]["send"]["params"]["toolCall"] = serde_json::json!({
        "toolCallId":"fixture-edit", "kind":"edit", "title":"Edit example",
        "locations":[{"path":"{ROOT}/example.txt"}]
    });
    steps[6]["expect"]["result"]["outcome"]["optionId"] = serde_json::json!("no");
    staged_acp(project.path(), &steps);
    open_acp(cx, &owner, &mut visual, "ask", "Approve edit");
    wait_for_agent_control(cx, &mut visual, "agent-chat-reject-1");
    assert!(visual.debug_bounds("agent-chat-accept-1").is_none());
    assert!(
        visual.debug_bounds("agent-chat-no-diff-1").is_some(),
        "the card gives no reason"
    );
    click(&mut visual, "agent-chat-reject-1");
    wait_for_agent_idle(cx, &owner);
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn published_acp_edits_succeed_and_refresh_even_when_directory_sync_fails(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::{
        CardStatus, Content, Footer, RequestStatus, Status,
    };
    use serde_json::json;
    use std::{fs, os::unix::fs::PermissionsExt, path::Path};

    struct RestorePermission<'a>(&'a Path, fs::Permissions);
    impl Drop for RestorePermission<'_> {
        fn drop(&mut self) {
            fs::set_permissions(self.0, self.1.clone()).unwrap();
        }
    }

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut steps = acp_prompt("apply");
    steps.extend([
        acp_write("update", "{ROOT}/example.txt", "published\n"),
        json!({"expect":{"id":"update","result":{}}}),
        json!({"send":{"id":3,"result":{"stopReason":"end_turn"}}}),
        json!({"hold":true}),
    ]);
    staged_acp(project.path(), &json!(steps));
    open_acp(cx, &owner, &mut visual, "ask", "apply");
    wait_for_agent_control(cx, &mut visual, "agent-chat-accept-1");
    let restore = RestorePermission(
        project.path(),
        fs::metadata(project.path()).unwrap().permissions(),
    );
    fs::set_permissions(project.path(), fs::Permissions::from_mode(0o300)).unwrap();
    // Privileged test runners can still open a directory lacking read permission.
    if fs::File::open(project.path()).is_ok() {
        return;
    }
    assert_eq!(
        fs::File::open(project.path()).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    click(&mut visual, "agent-chat-accept-1");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.agent_chat.active.conversation.session.status != Status::Working
        })
    });
    assert_eq!(
        fs::read_to_string(project.path().join("example.txt")).unwrap(),
        "published\n"
    );
    drop(restore);
    owner.read_with(&visual, |view, _| {
        let session = &view.agent_chat.active.conversation.session;
        let item = &session.items()[1];
        assert!(
            matches!(
                item.content,
                Content::Card {
                    status: CardStatus::Request(RequestStatus::Accepted),
                    ..
                }
            ),
            "{item:?}"
        );
        assert!(session.items().iter().any(|item| {
            matches!(
                item.content,
                Content::Footer {
                    kind: Footer::WriteWarning
                }
            ) && item.detail.as_deref() == Some("example.txt")
        }));
        assert_eq!(session.status, Status::Idle);
    });
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize()
                == "published\n"
        })
    });
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn acp_an_accepted_diff_authorizes_one_matching_write(cx: &mut TestAppContext) {
    let (project, owner, mut visual) = workbench(cx, Some(true));
    let path = project.path().join("note.txt");
    std::fs::write(&path, "original\n").unwrap();
    let steps = serde_json::from_str(include_str!(
        "../../tempest-agent/tests/fixtures/acp/scenario-fs-write-accepted.json"
    ))
    .unwrap();
    staged_acp(project.path(), &steps);
    open_acp(cx, &owner, &mut visual, "ask", "Write approved content");
    wait_for_agent_control(cx, &mut visual, "agent-chat-accept-1");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
    click(&mut visual, "agent-chat-accept-1");
    wait_for_agent_control(cx, &mut visual, "agent-chat-reject-2");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "A\n");
    click(&mut visual, "agent-chat-reject-2");
    wait_for_agent_idle(cx, &owner);
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn an_acp_multi_edit_permission_shows_each_file_and_diff(cx: &mut TestAppContext) {
    use serde_json::{Value, json};
    let (project, owner, mut visual) = workbench(cx, Some(true));
    std::fs::write(project.path().join("note.txt"), "original\n").unwrap();
    std::fs::write(project.path().join("other.txt"), "before\n").unwrap();
    let mut steps: Value = serde_json::from_str(include_str!(
        "../../tempest-agent/tests/fixtures/acp/scenario-permission-diff.json"
    ))
    .unwrap();
    steps[5]["send"]["params"]["toolCall"]["content"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "type":"diff", "path":"{ROOT}/other.txt", "oldText":"before\n", "newText":"after\n"
        }));
    steps[6]["expect"]["result"]["outcome"]["optionId"] = json!("no");
    staged_acp(project.path(), &steps);
    open_acp(cx, &owner, &mut visual, "ask", "Approve edit");
    wait_for_agent_control(cx, &mut visual, "agent-chat-open-diff-1-1");
    assert!(visual.debug_bounds("agent-chat-edit-path-1-0").is_some());
    assert!(visual.debug_bounds("agent-chat-edit-path-1-1").is_some());
    assert!(visual.debug_bounds("agent-chat-card-diff-1").is_some());
    assert!(visual.debug_bounds("agent-chat-card-diff-1-1").is_some());
    click(&mut visual, "agent-chat-open-diff-1-0");
    wait_for_agent_control(cx, &mut visual, "agent-chat-diff-reject-1");
    assert!(
        visual
            .debug_bounds("agent-chat-diff-accept-label:Accept All (2 Files)")
            .is_some(),
        "the accept control must show the scope of the request"
    );
    assert!(
        visual
            .debug_bounds("agent-chat-diff-other-file:other.txt")
            .is_some(),
        "the first file's diff must name the other file"
    );
    owner.read_with(&visual, |view, _| {
        let diff = view.documents.active().unwrap().diff().unwrap();
        assert_eq!(diff.path, std::path::Path::new("note.txt"));
        let diff = diff.content.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(diff.left.line(0), "original");
        assert_eq!(diff.right.line(0), "A");
    });
    click(&mut visual, "agent-chat-open-diff-1-1");
    wait_for_agent_control(cx, &mut visual, "agent-chat-diff-reject-1");
    owner.read_with(&visual, |view, _| {
        let diff = view.documents.active().unwrap().diff().unwrap();
        assert_eq!(diff.path, std::path::Path::new("other.txt"));
        let diff = diff.content.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(diff.left.line(0), "before");
        assert_eq!(diff.right.line(0), "after");
    });
    click(&mut visual, "agent-chat-diff-reject-1");
    wait_for_agent_idle(cx, &owner);
    assert_eq!(
        std::fs::read_to_string(project.path().join("note.txt")).unwrap(),
        "original\n"
    );
    assert_eq!(
        std::fs::read_to_string(project.path().join("other.txt")).unwrap(),
        "before\n"
    );
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn acp_authentication_failure_shows_sign_in_guidance(cx: &mut TestAppContext) {
    let (project, owner, mut visual) = workbench(cx, Some(true));
    let steps = serde_json::from_str(include_str!(
        "../../tempest-agent/tests/fixtures/acp/scenario-auth-required.json"
    ))
    .unwrap();
    staged_acp(project.path(), &steps);
    open_acp(cx, &owner, &mut visual, "ask", "prompt");
    wait_for_agent_control(cx, &mut visual, "agent-chat-footer-1");
    owner.read_with(&visual, |view, _| {
        use crate::state::agent_chat::transcript::{Content, Footer};
        let items = view.agent_chat.active.conversation.session.items();
        assert!(matches!(
            items[1].content,
            Content::Footer {
                kind: Footer::AuthRequired
            }
        ));
    });
}

#[gpui::test]
fn acp_edits_applied_by_the_agent_have_a_read_only_before_after_diff(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::{CardStatus, Content};

    let (project, owner, mut visual) = workbench(cx, Some(true));
    std::fs::write(project.path().join("note.txt"), "before\n").unwrap();
    let steps = serde_json::from_str(include_str!(
        "../../tempest-agent/tests/fixtures/acp/scenario-tool-turn.json"
    ))
    .unwrap();
    staged_acp(project.path(), &steps);
    open_acp(cx, &owner, &mut visual, "ask", "Edit");
    wait_for_agent_control(cx, &mut visual, "agent-chat-card-2");
    std::fs::write(project.path().join("snapshot-ready"), "").unwrap();
    wait_for_agent_idle(cx, &owner);
    owner.read_with(&visual, |view, _| {
        let items = view.agent_chat.active.conversation.session.items();
        assert!(
            matches!(&items[3].content, Content::Card { status: CardStatus::Applied, title, .. }
            if title == "Applied without asking (allowed by the agent's own settings)")
        );
    });
    paint(&mut visual);
    click(&mut visual, "agent-chat-card-3");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
        matches!(view.agent_chat.active.conversation.previews.get(&3).and_then(|preview| preview.result(0)),
            Some(Ok(diff)) if diff.left.line(0) == "before" && diff.right.line(0) == "after")
    })
    });
    paint(&mut visual);
    assert!(visual.debug_bounds("agent-chat-card-diff-3").is_some());
    assert!(visual.debug_bounds("agent-chat-accept-3").is_none());
    assert!(visual.debug_bounds("agent-chat-reject-3").is_none());
    reap_composer_agent(&owner, &mut visual);
    assert_saved_native_edit(cx, &owner, project.path(), 3, "note.txt");
}

fn assert_saved_native_edit(
    cx: &TestAppContext,
    owner: &Entity<Foundation>,
    root: &std::path::Path,
    row: usize,
    path: &str,
) {
    use crate::state::agent_chat::transcript::{CardStatus, Content};

    let store = open_store(root);
    owner.read_with(cx, |view, _| {
        store
            .save(
                "round-trip",
                &view.agent_chat.active.conversation.session,
                1,
                1,
            )
            .unwrap();
    });
    let saved = store.load("round-trip").unwrap().unwrap().into_session();
    let Content::Card {
        status: CardStatus::Applied,
        title,
        diff: Some(diff),
        ..
    } = &saved.items()[row].content
    else {
        panic!("expected a restored applied edit with a diff summary");
    };
    assert_eq!(diff.path, std::path::Path::new(path));
    assert_eq!(
        title,
        "Applied without asking (allowed by the agent's own settings)"
    );
}

#[gpui::test]
fn acp_disables_accept_if_a_held_write_target_becomes_dirty(cx: &mut TestAppContext) {
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut steps = acp_prompt("apply");
    steps.extend([
        acp_write("held", "{ROOT}/example.txt", "proposal\n"),
        json!({"expect":{"id":"held","error":{"code":-32603,"message":"The user rejected this write."}}}),
        json!({"send":{"id":3,"result":{"stopReason":"end_turn"}}}),
        json!({"hold":true}),
    ]);
    staged_acp(project.path(), &json!(steps));
    open_acp(cx, &owner, &mut visual, "ask", "apply");
    wait_for_agent_control(cx, &mut visual, "agent-chat-accept-1");
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.focus_editor(window, cx);
            view.edit(
                tempest_text::EditCommand::Insert("unsaved"),
                tempest_text::EditKind::Isolated,
                cx,
            );
        })
    });
    wait_for_agent_control(cx, &mut visual, "agent-chat-dirty-1");
    assert!(visual.debug_bounds("agent-chat-accept-1").is_none());
    click(&mut visual, "agent-chat-reject-1");
    wait_for_agent_idle(cx, &owner);
    assert_eq!(crate::input::tests::state(&owner, &visual).0, "unsaved");
    assert_eq!(
        std::fs::read_to_string(project.path().join("example.txt")).unwrap(),
        ""
    );
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn current_file_is_attached_at_send_and_can_be_omitted_for_one_turn(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::Content;
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let alias = tempfile::tempdir().unwrap();
    let linked = alias.path().join("alias");
    std::os::unix::fs::symlink(project.path(), &linked).unwrap();
    owner.update(&mut visual, |view, _| {
        view.folder_trust = Some(FolderTrust::load(
            linked.clone(),
            project.path().join("support"),
        ));
        view.project_root = Some(linked);
    });
    let mut scenario = composer_start("clean");
    scenario.extend([
        json!({"send":{"type":"result","subtype":"success"}}),
        json!({"expect":{"type":"user","message":{"content":"omitted"}}}),
        json!({"send":{"type":"result","subtype":"success"}}),
        json!({"expect":{"type":"user","message":{"content":"dirty\n\nexample.txt\nunsaved"}}}),
        json!({"send":{"type":"result","subtype":"success"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    open_composer(cx, &mut visual);
    assert!(visual.debug_bounds("agent-chat-current-file").is_some());

    for (index, prompt) in ["clean", "omitted", "dirty"].into_iter().enumerate() {
        if index == 1 {
            click(&mut visual, "agent-chat-remove-current-file");
            assert!(visual.debug_bounds("agent-chat-current-file").is_none());
        }
        if index == 2 {
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    view.focus_editor(window, cx);
                    view.edit(
                        tempest_text::EditCommand::Insert("unsaved"),
                        tempest_text::EditKind::Isolated,
                        cx,
                    );
                });
            });
            click(&mut visual, "agent-chat-composer");
        }
        visual.simulate_input(prompt);
        visual.simulate_keystrokes("enter");
        crate::run_tests::wait(cx, |cx| {
            owner.read_with(cx, |view, _| {
                let model = &view.agent_chat.active.conversation.session;
                model.items().len() == index + 1
                    && model.status == crate::state::agent_chat::transcript::Status::Idle
            })
        });
        owner.read_with(&visual, |view, _| {
            let item = &view.agent_chat.active.conversation.session.items()[index];
            let Content::User { text, chips } = &item.content else {
                panic!("expected user turn");
            };
            assert_eq!(text, prompt);
            assert_eq!(
                chips.as_slice(),
                if index == 1 {
                    &[][..]
                } else {
                    &["example.txt"][..]
                }
            );
        });
        paint(&mut visual);
        assert!(visual.debug_bounds("agent-chat-current-file").is_some());
    }
    wait_for_agent_control(cx, &mut visual, "agent-chat-chip-0-0");
    assert!(visual.debug_bounds("agent-chat-chip-1-0").is_none());
    assert!(
        !std::fs::read_to_string(project.path().join("example.txt"))
            .unwrap()
            .contains("unsaved")
    );
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn no_editor_tab_means_no_current_file_chip(cx: &mut TestAppContext) {
    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut scenario = claude_prompt_start("hello");
    scenario.extend([
        serde_json::json!({"send":{"type":"result","subtype":"success"}}),
        serde_json::json!({"hold":true}),
    ]);
    staged_claude(project.path(), &serde_json::json!(scenario));
    owner.update(&mut visual, |view, cx| {
        view.close_document(view.documents.active.unwrap(), cx);
    });
    open_composer(cx, &mut visual);
    assert!(visual.debug_bounds("agent-chat-current-file").is_none());
    visual.simulate_input("hello");
    visual.simulate_keystrokes("enter");
    wait_for_agent_idle(cx, &owner);
    assert!(visual.debug_bounds("agent-chat-chip-0-0").is_none());
    reap_composer_agent(&owner, &mut visual);
}

fn mention_fixture(root: &std::path::Path) {
    std::fs::create_dir(root.join("src")).unwrap();
    for file in ["src/lib.rs", "src/tiếng.txt", "README.md"] {
        std::fs::write(root.join(file), "").unwrap();
    }
}

#[gpui::test]
fn mentioning_a_project_file_filters_and_attaches_it_with_enter_or_tab(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::Content;
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    mention_fixture(project.path());
    let mut scenario = claude_prompt_start("Review \n\n@example.txt\n\n@src/lib.rs");
    scenario.extend([
        json!({"send":{"type":"result","subtype":"success"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    open_composer(cx, &mut visual);
    visual.simulate_input("mail@example");
    assert!(visual.debug_bounds("agent-chat-mentions").is_none());
    visual.simulate_keystrokes("home shift-end backspace");
    visual.simulate_input("Review @");
    wait_for_agent_control(cx, &mut visual, "agent-chat-mention-README.md");
    visual.simulate_input("lib");
    wait_for_agent_control(cx, &mut visual, "agent-chat-mention-src/lib.rs");
    assert!(
        visual
            .debug_bounds("agent-chat-mention-README.md")
            .is_none()
    );
    visual.simulate_keystrokes("enter");
    assert!(visual.debug_bounds("agent-chat-mentions").is_none());
    assert!(
        visual
            .debug_bounds("agent-chat-mentioned-file-src/lib.rs")
            .is_some()
    );
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.agent_chat.composer.input.text(), "Review ")
    });

    visual.simulate_input("@lib");
    wait_for_agent_control(cx, &mut visual, "agent-chat-mention-src/lib.rs");
    visual.simulate_keystrokes("tab");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.agent_chat.composer.input.text(), "Review ");
        assert_eq!(view.agent_chat.composer.mentioned_files.len(), 1);
    });
    visual.simulate_keystrokes("enter");
    wait_for_agent_idle(cx, &owner);
    owner.read_with(&visual, |view, _| {
        assert!(matches!(
            &view.agent_chat.active.conversation.session.items()[0].content,
            Content::User { chips, .. } if chips == &["example.txt", "src/lib.rs"]
        ));
    });
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn mention_keys_give_the_ime_priority_and_escape_leaves_the_turn_running(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::Status;
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    mention_fixture(project.path());
    let mut scenario = composer_start("hello");
    scenario.extend([
        json!({"send":{"type":"assistant","message":{"id":"msg_fixture_01","content":[{"type":"text","text":"Working."}]}}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    open_composer(cx, &mut visual);
    visual.simulate_input("hello");
    visual.simulate_keystrokes("enter");
    wait_for_agent_control(cx, &mut visual, "agent-chat-row-1");

    for key in ["escape", "enter", "tab"] {
        visual.simulate_keystrokes("home shift-end backspace");
        visual.simulate_input("@");
        wait_for_agent_control(cx, &mut visual, "agent-chat-mention-README.md");
        mark_composer(&owner, &mut visual);
        assert!(
            visual
                .debug_bounds("agent-chat-mention-README.md")
                .is_some()
        );
        visual.simulate_keystrokes(key);
        owner.read_with(&visual, |view, _| {
            let composer = &view.agent_chat.composer;
            assert!(composer.input.composition().is_none());
            assert_eq!(
                composer.input.text(),
                if key == "escape" { "@" } else { "@tiếng" }
            );
            assert!(composer.mentioned_files.is_empty());
            assert_eq!(
                view.agent_chat.active.conversation.session.status,
                Status::Working
            );
        });
        if key == "escape" {
            assert!(
                visual
                    .debug_bounds("agent-chat-mention-README.md")
                    .is_some()
            );
        } else {
            wait_for_agent_control(cx, &mut visual, "agent-chat-mention-src/tiếng.txt");
            assert!(
                visual
                    .debug_bounds("agent-chat-mention-README.md")
                    .is_none()
            );
        }
    }
    visual.simulate_keystrokes("escape");
    assert!(visual.debug_bounds("agent-chat-mentions").is_none());
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.agent_chat.active.conversation.session.status,
            Status::Working
        );
        assert!(!view.agent_chat.active.stopping);
    });
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn ask_about_selection_requires_a_trusted_project_and_selected_text(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;
    let (_project, owner, mut visual) = workbench(cx, Some(true));
    let action = ActionId::AskAgentAboutSelection.spec();
    owner.read_with(&visual, |view, _| {
        assert!(!action.enabled(&view.action_context(), true))
    });
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.focus_editor(window, cx);
            view.edit(
                tempest_text::EditCommand::Insert("text"),
                tempest_text::EditKind::Isolated,
                cx,
            );
            view.select_at(0, false, false, cx);
            view.select_at(4, true, false, cx);
            assert!(action.enabled(&view.action_context(), true));
            view.folder_trust.as_mut().unwrap().dont_trust();
            assert!(!action.enabled(&view.action_context(), true));
            cx.notify();
        })
    });
    visual.simulate_keystrokes("ctrl-cmd-a");
    assert!(visual.debug_bounds("dock-tab-agent-chat").is_none());
}

#[gpui::test]
fn ask_about_selection_opens_the_composer_and_sends_a_relative_range(cx: &mut TestAppContext) {
    use crate::state::{actions::ActionId, agent_chat::transcript::Content};
    use serde_json::json;

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let path = project.path().join("src/lib.rs");
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    let lines = (1..=32)
        .map(|line| format!("line {line}\n"))
        .collect::<Vec<_>>();
    std::fs::write(&path, lines.concat()).unwrap();
    let path = path.canonicalize().unwrap();
    let selected = lines[11..30].concat();
    let mut scenario = claude_prompt_start(&format!(
        "Explain\n\nsrc/lib.rs\nsrc/lib.rs:L12–L30\n{selected}"
    ));
    scenario.extend([
        json!({"send":{"type":"result","subtype":"success"}}),
        json!({"hold":true}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    owner.update(&mut visual, |view, cx| view.open_document(path.clone(), cx));
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.matches_file_path(&path) && doc.buffer.is_some())
        })
    });
    owner.update(&mut visual, |view, cx| {
        let buffer = view.documents.active().unwrap().buffer.as_ref().unwrap();
        let start = buffer.line_to_byte(11);
        let end = buffer.line_to_byte(30);
        view.select_at(start, false, false, cx);
        view.select_at(end, true, false, cx);
    });
    paint(&mut visual);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.arrange_editor_menu(window, cx);
            let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
            assert!(
                rows.iter()
                    .any(|row| row.action == Some(ActionId::AskAgentAboutSelection) && row.enabled)
            );
            view.clear_menu(cx);
        })
    });
    visual.simulate_keystrokes("cmd-shift-p");
    visual.simulate_input("Ask Agent About Selection");
    owner.read_with(&visual, |view, _| {
        let popup = view.popup.as_ref().unwrap();
        let selected = popup.state.filtered[popup.state.selected.unwrap()].index;
        assert_eq!(popup.actions[selected], ActionId::AskAgentAboutSelection);
        assert!(popup.state.items[selected].enabled);
    });
    visual.simulate_keystrokes("escape");
    visual.simulate_keystrokes("ctrl-cmd-a");
    wait_for_agent_control(cx, &mut visual, "agent-chat-selection-chip");
    owner.read_with(&visual, |view, _| {
        assert!(view.agent_chat_composer_focused());
        let selection = view.agent_chat.composer.selection.as_ref().unwrap();
        assert_eq!(selection.lines, 12..=30);
        assert_eq!(selection.text, selected);
    });
    visual.simulate_input("Explain");
    visual.simulate_keystrokes("enter");
    wait_for_agent_idle(cx, &owner);
    owner.read_with(&visual, |view, _| {
        let items = view.agent_chat.active.conversation.session.items();
        assert_eq!(items.len(), 1);
        assert!(matches!(&items[0].content, Content::User { chips, .. } if chips == &["src/lib.rs:L12–L30"]));
    });
    assert!(visual.debug_bounds("agent-chat-selection-chip").is_none());
    reap_composer_agent(&owner, &mut visual);
}

#[gpui::test]
fn a_crashed_turn_saves_no_tool_input_output_error_text_or_stderr(cx: &mut TestAppContext) {
    use crate::state::agent_chat::transcript::Status;
    use serde_json::json;

    const SENTINEL: &str = "SENTINEL-NOT-PERSISTED";
    fn saved_files(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                saved_files(&path, out);
            } else {
                out.push((path.clone(), std::fs::read(&path).unwrap_or_default()));
            }
        }
    }
    let contains = |bytes: &[u8], needle: &str| {
        bytes
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
    };

    let (project, owner, mut visual) = workbench(cx, Some(true));
    let mut scenario = composer_start("work");
    scenario.extend([
        json!({"send":{"type":"assistant","message":{"id":"msg_fixture_01","content":[
            {"type":"tool_use","id":"run-fixture","name":"Bash","input":{"command":format!("echo {SENTINEL}")}}
        ]}}}),
        json!({"send":{"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"run-fixture","content":format!("token={SENTINEL}")}
        ]}}}),
        json!({"stderr": format!("Authorization: Bearer {SENTINEL}\n")}),
        json!({"send":{"type":"result","is_error":true,"result":format!("{SENTINEL} failed"),"session_id":"sess-fixture-0001"}}),
        json!({"exit": 9}),
    ]);
    staged_claude(project.path(), &json!(scenario));
    open_composer(cx, &mut visual);
    visual.simulate_input("work");
    visual.simulate_keystrokes("enter");
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let chat = &view.agent_chat.active;
            chat.conversation.session.status == Status::Exited && !chat.dirty
        })
    });
    let store = project.path().join("support/agent-chat");
    crate::run_tests::wait(cx, |_| {
        let mut files = Vec::new();
        saved_files(&store, &mut files);
        files.iter().any(|(path, bytes)| {
            path.file_name().is_some_and(|name| name != "index.json")
                && contains(bytes, "\"exited\"")
        })
    });
    owner.read_with(&visual, |view, _| {
        let live = format!("{:?}", view.agent_chat.active.conversation.session.items());
        assert!(live.contains(SENTINEL), "the live view keeps the details");
    });
    let mut files = Vec::new();
    saved_files(&store, &mut files);
    assert!(files.iter().any(|(_, bytes)| contains(bytes, "work")));
    for (path, bytes) in files {
        assert!(
            !contains(&bytes, SENTINEL),
            "{} persisted a secret",
            path.display()
        );
    }
}
