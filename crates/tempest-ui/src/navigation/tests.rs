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
    let command = fixture.server.clone();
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
        let opened =
            crate::document_view::read_document(path.clone(), Some(fixture.root.clone())).unwrap();
        let target = DefinitionTarget {
            key: opened.0.disk.key().clone(),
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

fn location_setup(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    cx.executor().allow_parking();
    let fixture = Fixture::new(false);
    let command = fixture.server.clone();
    let source = std::fs::read_to_string(&command).unwrap().replace(
        "import json, os, sys",
        "import json, os, sys, threading, time\nsend_lock = threading.Lock()",
    );
    let source = source.replace(
        "capabilities={}",
        "capabilities={\"typeDefinitionProvider\":True,\"implementationProvider\":True}",
    );
    let source = source.replace("    data = json.dumps", "    with send_lock:\n        send_unlocked(value)\n\ndef send_unlocked(value):\n    data = json.dumps");
    let handler = r#"    if method in ('textDocument/typeDefinition', 'textDocument/implementation'):
        def respond(request):
            path = log + '.reply'
            while not os.path.exists(path): time.sleep(.005)
            with open(path) as source: result = json.load(source)
            os.unlink(path)
            if isinstance(result, dict) and result.get('fail'): send(dict(id=request['id'], error=dict(code=-32603,message='navigation error')))
            else: send(dict(id=request['id'], result=result))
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

fn location_requested(fixture: &Fixture, v: &mut VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        v.run_until_parked();
        if fixture.messages().iter().any(|m| {
            matches!(
                m["method"].as_str(),
                Some("textDocument/typeDefinition" | "textDocument/implementation")
            )
        }) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "location request never reached peer"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn location_value(fixture: &Fixture, name: &str, line: usize, character: usize) -> Value {
    json!({"uri":tempest_lsp::sync::path_to_uri(&fixture.root.join(name)).unwrap(),"range":{"start":{"line":line,"character":character},"end":{"line":line,"character":character}}})
}
fn run_location(cx: &mut TestAppContext, implementation: bool) {
    let (fixture, owner, mut v) = location_setup(cx);
    let origin = owner.read_with(&v, |view, _| view.documents.active.unwrap());
    owner.update(&mut v, |view, cx| {
        assert!(if implementation {
            view.go_to_implementation(cx)
        } else {
            view.go_to_type_definition(cx)
        })
    });
    location_requested(&fixture, &mut v);
    response(&fixture, location_value(&fixture, "b.ts", 0, 6));
    wait(&owner, &mut v, |view| !view.definition_pending());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().name(), "b.ts");
        assert_eq!(
            view.documents.active().unwrap().selections,
            tempest_text::SelectionSet::caret(6)
        );
        assert!(
            view.history
                .target(crate::state::navigation::Direction::Back)
                .is_some()
        );
        assert_ne!(view.documents.active, Some(origin));
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn type_definition_jumps_to_the_type_and_records_a_back_entry(cx: &mut TestAppContext) {
    run_location(cx, false);
}
#[gpui::test]
fn implementation_with_one_target_jumps_to_it(cx: &mut TestAppContext) {
    run_location(cx, true);
}
#[gpui::test]
fn a_target_in_an_unopened_file_is_read_off_the_ui_thread_then_shown(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    owner.update(&mut v, |view, cx| assert!(view.go_to_type_definition(cx)));
    location_requested(&fixture, &mut v);
    response(&fixture, location_value(&fixture, "b.ts", 0, 0));
    wait(&owner, &mut v, |view| !view.definition_pending());
    let path = std::fs::canonicalize(fixture.root.join("b.ts")).unwrap();
    assert!(
        LOCATION_READS
            .lock()
            .unwrap()
            .iter()
            .any(|(read, thread)| read == &path && !*thread)
    );
    assert_eq!(
        owner.read_with(&v, |view, _| view.documents.active().unwrap().name()),
        "b.ts"
    );
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn a_target_under_node_modules_opens_read_only(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    let target = target(&fixture);
    owner.update(&mut v, |view, cx| assert!(view.go_to_implementation(cx)));
    location_requested(&fixture, &mut v);
    response(&fixture, target);
    wait(&owner, &mut v, |view| !view.definition_pending());
    assert!(owner.read_with(&v, |view, _| {
        view.documents.active().unwrap().read_only_reason.is_some()
    }));
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn no_target_changes_nothing(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    let before = owner.read_with(&v, |view, _| {
        (
            view.documents.active,
            view.documents.active().unwrap().selections.clone(),
        )
    });
    owner.update(&mut v, |view, cx| assert!(view.go_to_type_definition(cx)));
    location_requested(&fixture, &mut v);
    response(&fixture, Value::Null);
    wait(&owner, &mut v, |view| !view.definition_pending());
    assert_eq!(
        owner.read_with(&v, |view, _| (
            view.documents.active,
            view.documents.active().unwrap().selections.clone()
        )),
        before
    );
    assert!(!owner.read_with(&v, |view, _| view.action_context().can_go_back));
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn a_failed_request_changes_nothing_and_logs_one_line(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    let failures = LOCATION_FAILURES.with(|n| n.get());
    let before = owner.read_with(&v, |view, _| {
        (
            view.documents.active,
            view.documents.active().unwrap().selections.clone(),
        )
    });
    owner.update(&mut v, |view, cx| assert!(view.go_to_implementation(cx)));
    location_requested(&fixture, &mut v);
    response(&fixture, json!({"fail":true}));
    wait(&owner, &mut v, |view| !view.definition_pending());
    assert_eq!(LOCATION_FAILURES.with(|n| n.get()), failures + 1);
    assert_eq!(
        owner.read_with(&v, |view, _| (
            view.documents.active,
            view.documents.active().unwrap().selections.clone()
        )),
        before
    );
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn a_reply_after_the_caret_moved_is_dropped(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    LOCATION_HOLD.with(|hold| hold.set(true));
    LOCATION_ARRIVED.with(|arrived| arrived.set(false));
    owner.update(&mut v, |view, cx| assert!(view.go_to_type_definition(cx)));
    location_requested(&fixture, &mut v);
    response(&fixture, location_value(&fixture, "b.ts", 0, 0));
    wait(&owner, &mut v, |_| {
        LOCATION_ARRIVED.with(|arrived| arrived.get())
    });
    owner.update(&mut v, |view, cx| view.select_at(8, false, false, cx));
    LOCATION_HOLD.with(|hold| hold.set(false));
    v.executor().advance_clock(Duration::from_millis(1));
    wait(&owner, &mut v, |view| !view.definition_pending());
    assert_eq!(
        owner.read_with(&v, |view, _| view
            .documents
            .active()
            .unwrap()
            .selections
            .selections[0]
            .head),
        8
    );
    assert_eq!(owner.read_with(&v, |view, _| view.documents.tabs.len()), 1);
    let path = std::fs::canonicalize(fixture.root.join("b.ts")).unwrap();
    assert!(
        !LOCATION_READS
            .lock()
            .unwrap()
            .iter()
            .any(|(read, _)| read == &path)
    );
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn a_reply_after_a_restart_is_dropped(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    let before = owner.read_with(&v, |view, _| view.documents.active);
    owner.update(&mut v, |view, cx| assert!(view.go_to_implementation(cx)));
    location_requested(&fixture, &mut v);
    owner.update(&mut v, |view, cx| assert!(view.restart_language_server(cx)));
    wait(&owner, &mut v, |view| {
        !view.definition_pending() && view.language_server_ready()
    });
    assert_eq!(owner.read_with(&v, |view, _| view.documents.active), before);
    assert!(!owner.read_with(&v, |view, _| view.action_context().can_go_back));
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn the_jump_runs_a_pending_syntax_command_first(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    owner.update(&mut v, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.syntax.pending_command = Some(crate::state::syntax::PendingCommand {
            id: crate::state::syntax::SyntaxCommand::MoveToMatchingBracket,
            version: doc.version,
            deadline: Duration::from_secs(1000),
        });
        assert!(view.go_to_type_definition(cx));
        assert!(
            view.documents
                .active()
                .unwrap()
                .syntax
                .pending_command
                .is_none()
        );
    });
    location_requested(&fixture, &mut v);
    response(&fixture, Value::Null);
    wait(&owner, &mut v, |view| !view.definition_pending());
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn the_jump_hides_tooltips_and_notifies_the_platform_once(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    crate::language::SELECTION_NOTIFICATIONS.with(|count| count.set(0));
    owner.update(&mut v, |view, cx| assert!(view.go_to_type_definition(cx)));
    location_requested(&fixture, &mut v);
    owner.update(&mut v, |view, cx| {
        view.tooltips = crate::tooltip::TooltipHost::new(0.);
        cx.notify();
    });
    v.run_until_parked();
    owner.update(&mut v, |view, cx| {
        view.hover_tooltip(Some("toolbar-settings"), cx);
        view.tooltips.tick();
        cx.notify();
    });
    v.run_until_parked();
    assert!(owner.read_with(&v, |view, _| view.tooltips.visible()));
    response(&fixture, location_value(&fixture, "b.ts", 0, 0));
    wait(&owner, &mut v, |view| !view.definition_pending());
    assert!(!owner.read_with(&v, |view, _| view.tooltips.visible()));
    assert_eq!(
        crate::language::SELECTION_NOTIFICATIONS.with(|count| count.get()),
        1
    );
    assert!(!owner.read_with(&v, |view, _| view.diagnostic_hover.shown()
        || view.signature.showing.is_some()));
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn a_jump_lands_on_a_grapheme_boundary(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    std::fs::write(fixture.root.join("b.ts"), "e\u{0302}\u{0301}x").unwrap();
    owner.update(&mut v, |view, cx| assert!(view.go_to_type_definition(cx)));
    location_requested(&fixture, &mut v);
    response(&fixture, location_value(&fixture, "b.ts", 0, 1));
    wait(&owner, &mut v, |view| !view.definition_pending());
    assert_eq!(
        owner.read_with(&v, |view, _| view
            .documents
            .active()
            .unwrap()
            .selections
            .selections[0]
            .head),
        0
    );
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn both_actions_are_disabled_without_their_capability(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    owner.update(&mut v, |view, cx| {
        let connection = view.lsp_status.connection.as_mut().unwrap();
        let capabilities = std::sync::Arc::make_mut(&mut connection.capabilities);
        capabilities.type_definition = false;
        capabilities.implementation = false;
        assert!(!view.go_to_type_definition(cx));
        assert!(!view.go_to_implementation(cx));
    });
    assert!(!fixture.messages().iter().any(|m| matches!(
        m["method"].as_str(),
        Some("textDocument/typeDefinition" | "textDocument/implementation")
    )));
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn both_actions_are_disabled_in_a_large_file_and_without_a_server(cx: &mut TestAppContext) {
    let (_fixture, owner, mut v) = location_setup(cx);
    owner.update(&mut v, |view, cx| {
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .mode = crate::state::file_policy::FileMode::Large {
            size_bytes: 30_000_000,
        };
        assert!(!view.go_to_type_definition(cx));
        assert!(!view.go_to_implementation(cx));
        view.documents
            .get_mut(view.documents.active.unwrap())
            .unwrap()
            .mode = Default::default();
        view.lsp_status.connection = None;
        assert!(!view.go_to_type_definition(cx));
        assert!(!view.go_to_implementation(cx));
    });
    shutdown(&owner, &mut v);
}
#[test]
fn cmd_f12_and_shift_cmd_f12_are_bound() {
    assert_eq!(
        ActionId::GoToImplementation
            .spec()
            .shortcut
            .unwrap()
            .keystroke(),
        "cmd-f12"
    );
    assert_eq!(
        ActionId::GoToTypeDefinition
            .spec()
            .shortcut
            .unwrap()
            .keystroke(),
        "shift-cmd-f12"
    );
}

fn target_list(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    owner.update(&mut v, |view, _| {
        view.project_root = Some(std::fs::canonicalize(&fixture.root).unwrap())
    });
    owner.update(&mut v, |view, cx| assert!(view.go_to_implementation(cx)));
    location_requested(&fixture, &mut v);
    response(
        &fixture,
        json!([
            location_value(&fixture, "b.ts", 0, 6),
            location_value(&fixture, "a.ts", 1, 6)
        ]),
    );
    wait(&owner, &mut v, |view| {
        view.popup.is_some() && !view.definition_pending()
    });
    v.update(|window, app| window.simulate_next_frame(app));
    v.run_until_parked();
    (fixture, owner, v)
}
pub(crate) fn symbol_row_setup(
    cx: &mut TestAppContext,
) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    location_setup(cx)
}
#[gpui::test]
fn two_implementation_targets_open_a_list_and_enter_jumps_to_the_selected_one(
    cx: &mut TestAppContext,
) {
    let (_fixture, owner, mut v) = target_list(cx);
    assert_eq!(
        owner.read_with(&v, |view, _| view.documents.active().unwrap().name()),
        "a.ts"
    );
    v.simulate_keystrokes("enter");
    wait(&owner, &mut v, |view| !view.definition_pending());
    assert_eq!(
        owner.read_with(&v, |view, _| view.documents.active().unwrap().name()),
        "b.ts"
    );
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn typing_filters_the_targets_by_path(cx: &mut TestAppContext) {
    let (_fixture, owner, mut v) = target_list(cx);
    v.simulate_input("a.ts");
    owner.read_with(&v, |view, _| {
        let p = &view.popup.as_ref().unwrap().state;
        assert_eq!(p.filtered.len(), 1);
        assert!(p.items[p.filtered[0].index].text.starts_with("a.ts:"));
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn escape_closes_the_list_and_changes_nothing(cx: &mut TestAppContext) {
    let (_fixture, owner, mut v) = target_list(cx);
    let before = owner.read_with(&v, |view, _| {
        view.documents.active().unwrap().selections.clone()
    });
    v.simulate_keystrokes("escape");
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.documents.active().unwrap().selections, before);
        assert!(!view.action_context().can_go_back);
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn the_list_does_not_open_when_the_caret_moved_before_the_reply(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    LOCATION_HOLD.with(|hold| hold.set(true));
    LOCATION_ARRIVED.with(|arrived| arrived.set(false));
    owner.update(&mut v, |view, cx| assert!(view.go_to_implementation(cx)));
    location_requested(&fixture, &mut v);
    response(
        &fixture,
        json!([
            location_value(&fixture, "a.ts", 0, 6),
            location_value(&fixture, "b.ts", 0, 6)
        ]),
    );
    wait(&owner, &mut v, |_| {
        LOCATION_ARRIVED.with(|arrived| arrived.get())
    });
    owner.update(&mut v, |view, cx| view.select_at(8, false, false, cx));
    LOCATION_HOLD.with(|hold| hold.set(false));
    v.executor().advance_clock(Duration::from_millis(1));
    wait(&owner, &mut v, |view| !view.definition_pending());
    assert!(owner.read_with(&v, |view, _| view.popup.is_none()));
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn accepting_a_target_records_a_back_entry_and_notifies_the_platform_once(cx: &mut TestAppContext) {
    let (_fixture, owner, mut v) = target_list(cx);
    crate::language::SELECTION_NOTIFICATIONS.with(|n| n.set(0));
    v.simulate_keystrokes("enter");
    wait(&owner, &mut v, |view| !view.definition_pending());
    assert!(owner.read_with(&v, |view, _| view.action_context().can_go_back));
    assert_eq!(
        crate::language::SELECTION_NOTIFICATIONS.with(|n| n.get()),
        1
    );
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn duplicate_targets_are_one_row(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    owner.update(&mut v, |view, cx| assert!(view.go_to_implementation(cx)));
    location_requested(&fixture, &mut v);
    let a = location_value(&fixture, "a.ts", 0, 6);
    let b = location_value(&fixture, "b.ts", 0, 6);
    response(&fixture, json!([a, a, b]));
    wait(&owner, &mut v, |view| {
        !view.definition_pending() && view.popup.is_some()
    });
    assert_eq!(
        owner.read_with(&v, |view, _| view.popup.as_ref().unwrap().state.items.len()),
        2
    );
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn go_to_definition_still_uses_the_first_target(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = setup(cx);
    owner.update(&mut v, |view, cx| assert!(view.go_to_definition(cx)));
    requested(&fixture, &mut v, 1);
    response(
        &fixture,
        json!([
            location_value(&fixture, "b.ts", 0, 6),
            location_value(&fixture, "a.ts", 1, 6)
        ]),
    );
    wait(&owner, &mut v, |view| !view.definition_pending());
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.documents.active().unwrap().name(), "b.ts");
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn a_target_row_shows_the_line_text_only_for_open_documents(cx: &mut TestAppContext) {
    let (_fixture, owner, mut v) = target_list(cx);
    owner.read_with(&v, |view, _| {
        let rows = &view.popup.as_ref().unwrap().symbols.as_ref().unwrap().rows;
        assert!(rows[0].secondary.is_empty());
        assert_eq!(rows[1].secondary, "😀const n = 1;");
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn building_the_list_reads_no_file(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    let path = fixture.root.join("b.ts");
    let key = tempest_project::DocumentKey::new(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    owner.update(&mut v, |view, _| {
        let origin = view.navigation.checkpoint(&view.documents, 1);
        let target = DefinitionTarget {
            key,
            position: tempest_lsp::sync::Position {
                line: 0,
                character: 0,
            },
            encoding: tempest_lsp::lifecycle::Encoding::Utf16,
        };
        let root = target.key.path().parent().unwrap().to_owned();
        let symbols = crate::state::symbols::SymbolSession::targets(
            vec![target],
            origin,
            &view.documents,
            &root,
        );
        assert_eq!(symbols.rows[0].name, "b.ts:1");
        assert!(symbols.rows[0].secondary.is_empty());
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn a_location_jump_from_three_carets_lands_one_caret_at_the_target(cx: &mut TestAppContext) {
    for implementation in [false, true] {
        let (fixture, owner, mut v) = location_setup(cx);
        owner.update(&mut v, |view, cx| {
            let id = view.documents.active.unwrap();
            view.documents.get_mut(id).unwrap().selections = tempest_text::SelectionSet {
                selections: vec![
                    tempest_text::Selection::caret(4),
                    tempest_text::Selection::caret(20),
                    tempest_text::Selection::caret(40),
                ],
            };
            assert!(if implementation {
                view.go_to_implementation(cx)
            } else {
                view.go_to_type_definition(cx)
            })
        });
        location_requested(&fixture, &mut v);
        response(&fixture, location_value(&fixture, "a.ts", 1, 2));
        wait(&owner, &mut v, |view| !view.definition_pending());
        owner.read_with(&v, |view, _| {
            assert_eq!(view.documents.active().unwrap().name(), "a.ts");
            assert_eq!(
                view.documents.active().unwrap().selections,
                tempest_text::SelectionSet::caret(21)
            );
        });
        shutdown(&owner, &mut v);
    }
}
#[gpui::test]
fn targets_with_one_start_and_different_ends_jump_directly(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = location_setup(cx);
    owner.update(&mut v, |view, cx| assert!(view.go_to_implementation(cx)));
    location_requested(&fixture, &mut v);
    let uri = tempest_lsp::sync::path_to_uri(&fixture.root.join("b.ts")).unwrap();
    response(
        &fixture,
        json!([
            {"uri":uri,"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":7}}},
            {"uri":uri,"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":9}}}
        ]),
    );
    wait(&owner, &mut v, |view| !view.definition_pending());
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.documents.active().unwrap().name(), "b.ts");
        assert_eq!(
            view.documents.active().unwrap().selections,
            tempest_text::SelectionSet::caret(6)
        );
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn a_server_crash_closes_an_open_target_list(cx: &mut TestAppContext) {
    let (_fixture, owner, mut v) = target_list(cx);
    let (pid, generation) = owner.read_with(&v, |view, _| {
        let connection = view.lsp_status.connection.as_ref().unwrap();
        (connection.process_id, connection.generation)
    });
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGKILL) }, 0);
    wait(&owner, &mut v, |view| {
        view.lsp_status
            .connection
            .as_ref()
            .is_some_and(|c| c.generation != generation)
    });
    assert!(owner.read_with(&v, |view, _| view.popup.is_none()));
    shutdown(&owner, &mut v);
}
