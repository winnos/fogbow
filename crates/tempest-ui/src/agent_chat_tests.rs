use crate::{
    actions,
    foundation::Foundation,
    input::tests::setup_document,
    state::{dock::ToolWindowId, trust::FolderTrust},
};
use gpui::{Entity, TestAppContext, VisualTestContext};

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
fn an_untrusted_project_does_not_check_its_relative_path(cx: &mut TestAppContext) {
    let (project, owner, mut visual) = workbench(cx, Some(false));
    executable(
        &project.path().join("gemini"),
        "#!/usr/bin/python3\nfrom pathlib import Path\nPath('agent-ran').touch()\n",
    );
    owner.update(&mut visual, |view, _| {
        view.run_environment = Some(".".into())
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
    use tempest_agent::{event::PromptPart, session::Config};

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
            "#!/bin/sh\nexec /usr/bin/python3 {} --script {} --log {} \"$@\"\n",
            quote(&fake),
            quote(&script),
            quote(&log)
        ),
    );
    let scenario = json!([
        {"expect":{"type":"control_request","request_id":"tempest-initialize","request":{"subtype":"initialize"}}},
        {"send":{"type":"control_response","response":{"request_id":"tempest-initialize","subtype":"success","response":{}}}},
        {"send":{"type":"system","subtype":"init","session_id":"sess-fixture-0001"}},
        {"expect":{"type":"user","message":{"role":"user","content":"hello"}}},
        {"send":{"type":"assistant","message":{"id":"msg_fixture_01","content":[{"type":"text","text":"Hello."}]}}},
        {"wait_for_file":"{ROOT}/finish-turn"},
        {"send":{"type":"result","subtype":"success","session_id":"sess-fixture-0001"}},
        {"hold":true}
    ]);
    fs::write(&script, serde_json::to_vec(&scenario).unwrap()).unwrap();
    visual.dispatch_action(actions::AgentChat);
    crate::run_tests::wait(cx, |_| {
        visual.debug_bounds("agent-chat-agent-name").is_some()
    });

    let config = Config::new(
        project.path().to_owned(),
        project.path().join("support"),
        executable_path,
        bin.into_os_string(),
    );
    let startup = visual.update(|window, app| {
        owner.update(app, |view, cx| {
            assert!(
                view.agent_chat
                    .conversation
                    .begin_turn("hello".into(), Vec::new())
            );
            view.start_agent_chat_session(config, window, cx)
        })
    });
    let session = futures::executor::block_on(startup).unwrap();
    assert!(session.prompt(vec![PromptPart::Text("hello".into())]));
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.conversation.session;
            assert_eq!(model.status, Status::Working);
            model.items().back().is_some_and(
                |item| matches!(&item.content, Content::Markdown { text, .. } if text == "Hello."),
            )
        })
    });

    visual.dispatch_action(actions::AgentChat);
    assert!(visual.debug_bounds("dock-tab-agent-chat").is_none());
    visual.simulate_visibility_change(gpui::WindowVisibility::Hidden);
    fs::write(project.path().join("finish-turn"), "").unwrap();
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let model = &view.agent_chat.conversation.session;
            model.status == Status::Idle && model.open_tail().is_none()
        })
    });
    assert!(futures::executor::block_on(session.shutdown()).is_some());
}

fn paint(visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        window.simulate_next_frame(app);
        window.refresh();
        window.draw(app).clear(app);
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
        owner.read_with(cx, |view, _| view.agent_chat.conversation.settled())
    });
    paint(&mut visual);
    let rows = owner.read_with(&visual, |view, _| view.agent_chat.conversation.rows.clone());
    assert!(rows.is_following_tail());
    let before = visual.debug_bounds("agent-chat-row-80").unwrap();
    apply_events(&mut visual, &owner, [TextDelta("  \ncontinued".repeat(25))]);
    crate::run_tests::wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.agent_chat.conversation.settled())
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
        owner.read_with(cx, |view, _| view.agent_chat.conversation.settled())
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
        owner.read_with(cx, |view, _| view.agent_chat.conversation.settled())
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
            view.agent_chat.events = Some(crate::agent_chat_bridge::consume(receive, window, cx));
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
        owner.read_with(cx, |view, _| view.agent_chat.conversation.settled())
    });
    owner.read_with(&visual, |view, _| {
        use crate::state::agent_chat::transcript::Content;
        let conversation = &view.agent_chat.conversation;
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
