use super::*;
use crate::{
    state::{
        lsp::tests::{Fixture, runtime},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn setup(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    cx.executor().allow_parking();
    let fixture = Fixture::new(false);
    let command = fixture
        .root
        .join("node_modules/.bin/typescript-language-server");
    let source = std::fs::read_to_string(&command).unwrap().replace(
        "import json, os, sys",
        "import json, os, sys, threading, time\nsend_lock = threading.Lock()",
    );
    // The peer continues handling sync while a definition waits on a real pipe.
    let source = source.replace("    data = json.dumps", "    with send_lock:\n        send_unlocked(value)\n\ndef send_unlocked(value):\n    data = json.dumps");
    let handler = r#"    if method == 'textDocument/definition':
        def respond(request):
            path = log + '.reply'
            while not os.path.exists(path): time.sleep(.005)
            with open(path) as source: result = json.load(source)
            os.unlink(path)
            send(dict(id=request['id'], result=result))
        threading.Thread(target=respond, args=(message,), daemon=True).start()
"#;
    std::fs::write(
        command,
        source.replace(
            "    if method == 'shutdown':",
            &(handler.to_owned() + "    if method == 'shutdown':"),
        ),
    )
    .unwrap();
    std::fs::write(fixture.root.join("a.ts"), "😀const n = 1;\n".repeat(200)).unwrap();
    std::fs::write(fixture.root.join("b.ts"), "const other = 1;\n").unwrap();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
        app.bind_keys(crate::actions::key_bindings(app));
    });
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.lsp_environment = fixture.environment.clone();
        view.open_project(fixture.root.clone(), cx);
        view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
        view.open_document(fixture.root.join("a.ts"), cx);
        view.focus_editor(window, cx);
        view
    });
    cx.run_until_parked();
    let owner = window.root(cx).unwrap();
    owner.update(cx, |view, cx| view.answer_folder_trust(true, cx));
    let mut v = VisualTestContext::from_window(window.into(), cx);
    wait(&owner, &mut v, |view| view.language_server_ready());
    (fixture, owner, v)
}
fn wait(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    ready: impl Fn(&Foundation) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        v.run_until_parked();
        if owner.read_with(v, |view, _| ready(view)) {
            return;
        }
        assert!(Instant::now() < deadline, "definition integration timeout");
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn requested(fixture: &Fixture, v: &mut VisualTestContext, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while fixture
        .messages()
        .iter()
        .filter(|m| m["method"] == "textDocument/definition")
        .count()
        < count
    {
        v.run_until_parked();
        assert!(Instant::now() < deadline, "definition never reached peer");
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn response(fixture: &Fixture, value: Value) {
    let path = fixture.log.with_extension("jsonl.reply");
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, value.to_string()).unwrap();
    std::fs::rename(temp, path).unwrap();
}
fn target(fixture: &Fixture) -> Value {
    let path = fixture.root.join("node_modules/pkg/index.d.ts");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        format!(
            "{}😀declare const target: number;\n",
            "// declaration\n".repeat(100)
        ),
    )
    .unwrap();
    json!({"uri":tempest_lsp::sync::path_to_uri(&path).unwrap(),"range":{"start":{"line":100,"character":2},"end":{"line":100,"character":9}}})
}
fn shutdown(owner: &Entity<Foundation>, v: &mut VisualTestContext) {
    if let Some(session) = owner.update(v, |view, _| view.take_language_server_for_shutdown()) {
        runtime().block_on(session.shutdown());
    }
    v.run_until_parked();
}
#[gpui::test]
fn f12_uses_the_first_real_reply_converts_positions_and_reveals_a_locked_target(
    cx: &mut TestAppContext,
) {
    let (fixture, owner, mut v) = setup(cx);
    let origin = owner.read_with(&v, |view, _| view.documents.active.unwrap());
    // Queue a didChange immediately before the request: request position must use
    // its latest snapshot and UTF-16, while the reply uses the target's buffer.
    v.simulate_keystrokes("x");
    owner.update(&mut v, |view, cx| view.select_at(5, false, false, cx));
    v.simulate_keystrokes("f12");
    requested(&fixture, &mut v, 1);
    let messages = fixture.messages();
    let definition = messages
        .iter()
        .position(|m| m["method"] == "textDocument/definition")
        .unwrap();
    assert!(
        messages[..definition]
            .iter()
            .any(|m| m["method"] == "textDocument/didChange")
    );
    assert_eq!(
        messages[definition]["params"]["position"],
        json!({"line":0,"character":3})
    );
    let first = target(&fixture);
    let other = json!({"uri":tempest_lsp::sync::path_to_uri(&fixture.root.join("b.ts")).unwrap(),"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}}});
    response(&fixture, json!([first, other]));
    wait(&owner, &mut v, |view| !view.definition_pending());
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_ne!(doc.id, origin);
        let back = view
            .history
            .target(crate::state::navigation::Direction::Back)
            .expect("definition did not record its origin");
        assert_eq!(
            back.key,
            view.documents.get(origin).unwrap().key().unwrap().clone()
        );
        assert_eq!(back.byte, 5);
        assert!(
            view.history
                .target(crate::state::navigation::Direction::Forward)
                .is_none()
        );
        assert_eq!(doc.name(), "index.d.ts");
        assert!(doc.read_only_reason.is_some());
        let buffer = doc.buffer.as_ref().unwrap();
        assert_eq!(
            doc.selections.selections[0].head,
            buffer.line_to_byte(100) + 4
        );
        let viewport = doc.viewport.borrow();
        assert!(viewport.y > 0.);
        assert!(viewport.visible.contains(&100));
        assert!(
            ActionId::GoToDefinition
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    let before = owner.read_with(&v, |view, _| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize()
    });
    v.simulate_keystrokes("x");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize(),
            before
        )
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn definition_reply_after_the_caret_moved_is_dropped(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = setup(cx);
    v.simulate_keystrokes("f12");
    requested(&fixture, &mut v, 1);
    // Moving away and back must still invalidate the old reply.
    v.simulate_keystrokes("right left");
    response(&fixture, target(&fixture));
    wait(&owner, &mut v, |view| !view.definition_pending());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.tabs.len(), 1);
        assert_eq!(view.documents.active().unwrap().name(), "a.ts");
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn definition_reply_after_an_edit_or_tab_switch_is_dropped(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = setup(cx);
    v.simulate_keystrokes("f12");
    requested(&fixture, &mut v, 1);
    let started = Instant::now();
    v.simulate_keystrokes("x");
    owner.update(&mut v, |view, cx| {
        view.scroll_editor_by_axis(400., false, cx)
    });
    owner.read_with(&v, |view, _| {
        assert!(view.documents.active().unwrap().viewport.borrow().y > 0.)
    });
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "pending request blocked input"
    );
    let sync_deadline = Instant::now() + Duration::from_secs(2);
    while !fixture
        .messages()
        .iter()
        .any(|m| m["method"] == "textDocument/didChange")
    {
        v.run_until_parked();
        assert!(
            Instant::now() < sync_deadline,
            "pending definition blocked document sync"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    response(&fixture, target(&fixture));
    wait(&owner, &mut v, |view| !view.definition_pending());
    owner.read_with(&v, |view, _| assert_eq!(view.documents.tabs.len(), 1));
    v.simulate_keystrokes("f12");
    requested(&fixture, &mut v, 2);
    owner.update(&mut v, |view, cx| {
        view.open_document(fixture.root.join("b.ts"), cx)
    });
    wait(&owner, &mut v, |view| view.documents_ready());
    // Switch back too: a snapshot equality check alone misses this case.
    v.update(|window, cx| owner.update(cx, |view, cx| view.switch_document(1, window, cx)));
    response(&fixture, target(&fixture));
    wait(&owner, &mut v, |view| !view.definition_pending());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.tabs.len(), 2);
        assert_eq!(view.documents.active, Some(1));
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn command_click_dispatches_definition_and_empty_results_leave_the_view_unchanged(
    cx: &mut TestAppContext,
) {
    let (fixture, owner, mut v) = setup(cx);
    let bounds = owner.read_with(&v, |view, _| view.input.bounds.unwrap().1);
    let (inset, line_y) = (100., 10.);
    v.simulate_mouse_down(
        bounds.origin + gpui::point(gpui::px(inset), gpui::px(line_y)),
        gpui::MouseButton::Left,
        gpui::Modifiers {
            platform: true,
            ..Default::default()
        },
    );
    v.simulate_mouse_up(
        bounds.origin + gpui::point(gpui::px(inset), gpui::px(line_y)),
        gpui::MouseButton::Left,
        gpui::Modifiers {
            platform: true,
            ..Default::default()
        },
    );
    requested(&fixture, &mut v, 1);
    let selection = owner.read_with(&v, |view, _| {
        view.documents.active().unwrap().selections.clone()
    });
    response(&fixture, Value::Null);
    wait(&owner, &mut v, |view| !view.definition_pending());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.tabs.len(), 1);
        assert_eq!(view.documents.active().unwrap().selections, selection);
    });
    shutdown(&owner, &mut v);
    owner.update(&mut v, |view, cx| {
        assert!(!crate::actions::enabled(
            ActionId::GoToDefinition,
            &view.action_context(),
            cx
        ))
    });
}

#[gpui::test]
fn definition_completes_a_loading_tree_target_without_changing_policy_or_replaying_a_late_read(
    cx: &mut TestAppContext,
) {
    let (fixture, owner, mut v) = setup(cx);
    owner.update(&mut v, |view, cx| {
        let origin = view.documents.active.unwrap();
        let path = fixture.root.join("b.ts").canonicalize().unwrap();
        let request = view.documents.request_open(path.clone(), None).unwrap();
        view.documents.switch(origin);
        let generation = view.lsp_status.connection.as_ref().unwrap().generation;
        let stamp = view
            .navigation
            .request(&view.documents, generation)
            .unwrap();
        let opened = tempest_project::open_file(&path).unwrap();
        let target = DefinitionTarget {
            key: opened.disk.key().clone(),
            position: tempest_lsp::sync::Position {
                line: 0,
                character: 6,
            },
            encoding: tempest_lsp::lifecycle::Encoding::Utf16,
        };
        view.finish_definition(&stamp, &target, Some(opened), cx);
        assert_eq!(view.documents.active, Some(request.id));
        assert!(view.documents.active().unwrap().read_only_reason.is_none());
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0].head,
            6
        );
        view.edit(
            tempest_text::EditCommand::Insert("x"),
            tempest_text::EditKind::Isolated,
            cx,
        );
        let before = view
            .documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize();
        view.documents
            .complete_open(request.id, Ok(tempest_project::open_file(path).unwrap()));
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize(),
            before
        );
        assert!(view.documents.active().unwrap().dirty);
    });
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn editor_menu_definition_uses_the_clicked_position_and_shared_action(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = setup(cx);
    owner.update(&mut v, |view, cx| {
        view.select_at(0, false, false, cx);
        view.select_at(4, true, false, cx);
    });
    v.run_until_parked();
    let point = v.update(|window, cx| {
        let view = owner.read(cx);
        view.input_range_bounds(8..8, view.input.bounds.unwrap().1, window, cx)
            .unwrap()
            .center()
    });
    v.simulate_mouse_down(point, gpui::MouseButton::Right, gpui::Modifiers::default());
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0].head,
            10
        );
        let menu = view.menu.as_ref().expect("editor menu");
        assert!(menu.state.levels[0].rows[0].enabled);
    });
    v.simulate_keystrokes("down enter");
    requested(&fixture, &mut v, 1);
    let request = fixture
        .messages()
        .into_iter()
        .find(|message| message["method"] == "textDocument/definition")
        .unwrap();
    assert_eq!(
        request["params"]["position"],
        json!({"line":0,"character":8})
    );
    response(&fixture, target(&fixture));
    wait(&owner, &mut v, |view| {
        view.documents.tabs.len() == 2 && !view.definition_pending()
    });
    owner.read_with(&v, |view, _| {
        assert!(view.documents.active().unwrap().read_only_reason.is_some());
        assert!(view.menu.is_none());
    });
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn invalidation_releases_a_never_replying_definition(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = setup(cx);
    owner.update(&mut v, |view, cx| assert!(view.go_to_definition(cx)));
    requested(&fixture, &mut v, 1);
    owner.update(&mut v, |view, cx| view.select_at(4, false, false, cx));
    wait(&owner, &mut v, |view| !view.definition_pending());
    let deadline = Instant::now() + Duration::from_secs(3);
    while !fixture
        .messages()
        .iter()
        .any(|m| m["method"] == "$/cancelRequest")
    {
        v.run_until_parked();
        assert!(
            Instant::now() < deadline,
            "RPC cancellation did not reach server"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn closing_origin_releases_a_never_replying_definition(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = setup(cx);
    owner.update(&mut v, |view, cx| assert!(view.go_to_definition(cx)));
    requested(&fixture, &mut v, 1);
    owner.update(&mut v, |view, cx| {
        view.close_document(view.documents.active.unwrap(), cx)
    });
    wait(&owner, &mut v, |view| !view.definition_pending());
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn definition_flushes_origin_command_before_request_and_activation(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = setup(cx);
    let origin = owner.read_with(&v, |view, _| view.documents.active.unwrap());
    let held = v.update(|window, app| {
        owner.update(app, |view, cx| {
            let doc = view.documents.get_mut(origin).unwrap();
            let end = doc.buffer.as_ref().unwrap().len_bytes();
            doc.apply(
                &tempest_text::Transaction::new(
                    vec![tempest_text::Change::new(0..end, "f(a);")],
                    doc.selections.clone(),
                    tempest_text::SelectionSet::caret(1),
                ),
                tempest_text::EditKind::Isolated,
                Duration::ZERO,
            )
            .unwrap();
            doc.syntax = Default::default();
            let held = doc
                .syntax
                .request(
                    tempest_syntax::language_for_path(&doc.path).unwrap(),
                    doc.buffer.as_ref().unwrap().snapshot(),
                    doc.version,
                    vec![],
                )
                .unwrap();
            view.editor_command(ActionId::MoveToMatchingBracket, window, cx);
            assert!(
                view.documents
                    .active()
                    .unwrap()
                    .syntax
                    .pending_command
                    .is_some()
            );
            view.documents
                .get(origin)
                .unwrap()
                .viewport
                .borrow_mut()
                .reveal_caret = false;
            assert!(view.go_to_definition(cx));
            assert!(
                view.documents
                    .get(origin)
                    .unwrap()
                    .viewport
                    .borrow()
                    .reveal_caret
            );
            assert_eq!(
                view.documents.get(origin).unwrap().selections,
                tempest_text::SelectionSet::caret(3),
                "definition must flush before capturing its request origin"
            );
            held
        })
    });
    requested(&fixture, &mut v, 1);
    let target = fixture.root.join("b.ts");
    response(
        &fixture,
        json!({"uri": tempest_lsp::sync::path_to_uri(&target).unwrap(),
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}}),
    );
    wait(&owner, &mut v, |view| !view.definition_pending());
    owner.read_with(&v, |view, _| {
        assert_ne!(view.documents.active, Some(origin));
        assert!(
            view.documents
                .get(origin)
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        );
    });
    drop(held);
    shutdown(&owner, &mut v);
}
