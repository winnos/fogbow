use crate::foundation::Foundation;
use crate::{
    state::{
        dialog::Choice,
        lsp::tests::{Fixture, runtime},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::time::{Duration, Instant};

fn setup(cx: &mut TestAppContext, fixture: &Fixture) -> (Entity<Foundation>, VisualTestContext) {
    cx.executor().allow_parking(); // Integration with a real subprocess and its runtime thread.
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
        view.focus_editor(window, cx);
        view
    });
    let owner = window.root(cx).unwrap();
    cx.run_until_parked();
    (owner, VisualTestContext::from_window(window.into(), cx))
}
fn wait(v: &mut VisualTestContext, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !ready() {
        v.run_until_parked();
        assert!(
            Instant::now() < deadline,
            "session did not reach expected state"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn shutdown(owner: &Entity<Foundation>, v: &mut VisualTestContext) {
    let session = owner.update(v, |view, _| view.take_language_server_for_shutdown());
    if let Some(session) = session {
        runtime().block_on(session.shutdown());
    }
    v.run_until_parked();
    owner.read_with(v, |view, _| {
        assert!(
            view.lsp_session.is_none(),
            "a redraw restarted the shutting-down session"
        );
    });
}
#[gpui::test]
fn invalid_utf8_document_is_never_attached_to_a_server(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let bad = fixture.root.join("invalid.ts");
    let good = fixture.root.join("a.ts");
    std::fs::write(&bad, [255]).unwrap();
    std::fs::write(&good, "const n = 1;").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(bad, cx);
        view.respond_dialog(Choice::Trust, cx);
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.server_trust(), Some(true));
        assert!(view.lsp_session.is_none());
        assert!(view.lsp_attached.is_empty());
    });
    owner.update(&mut v, |view, cx| view.open_document(good, cx));
    v.run_until_parked();
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .any(|m| m["method"] == "textDocument/didOpen")
    });
    shutdown(&owner, &mut v);
    let opens: Vec<_> = fixture
        .messages()
        .into_iter()
        .filter(|m| m["method"] == "textDocument/didOpen")
        .collect();
    assert_eq!(opens.len(), 1);
    assert!(
        opens[0]["params"]["textDocument"]["uri"]
            .as_str()
            .unwrap()
            .ends_with("/a.ts")
    );
}
#[gpui::test]
fn large_file_document_is_never_attached_to_a_server(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let large = fixture.root.join("large.ts");
    std::fs::File::create(&large)
        .unwrap()
        .set_len(20_000_001)
        .unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(large, cx);
        view.respond_dialog(Choice::Trust, cx);
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.server_trust(), Some(true));
        assert!(view.lsp_session.is_none());
        assert!(view.lsp_attached.is_empty());
    });
    let good = fixture.root.join("a.ts");
    std::fs::write(&good, "const n = 1;").unwrap();
    owner.update(&mut v, |view, cx| view.open_document(good, cx));
    v.run_until_parked();
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .any(|m| m["method"] == "textDocument/didOpen")
    });
    shutdown(&owner, &mut v);
    let opens: Vec<_> = fixture
        .messages()
        .into_iter()
        .filter(|m| m["method"] == "textDocument/didOpen")
        .collect();
    assert_eq!(opens.len(), 1);
    assert!(
        opens[0]["params"]["textDocument"]["uri"]
            .as_str()
            .unwrap()
            .ends_with("/a.ts")
    );
}
#[gpui::test]
fn ui_events_are_handled_while_the_server_never_replies(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let source = std::fs::read_to_string(&fixture.server)
        .unwrap()
        .replace("import json, os, sys", "import json, os, sys, time")
        .replace(
            "    if method == 'initialize':",
            "    if method == 'initialize':\n        while not os.path.exists(log + '.release'):\n            time.sleep(0.01)",
        );
    std::fs::write(&fixture.server, source).unwrap();
    let release = fixture.log.with_extension("jsonl.release");
    for name in ["a.ts", "b.ts"] {
        std::fs::write(fixture.root.join(name), "const n = 1;\n".repeat(200)).unwrap();
    }
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(fixture.root.join("a.ts"), cx);
        view.open_document(fixture.root.join("b.ts"), cx);
    });
    v.run_until_parked();
    assert!(
        fixture.messages().is_empty(),
        "trust must block even discovery/spawn"
    );
    owner.read_with(&v, |view, _| assert!(view.lsp_session.is_none()));
    owner.update(&mut v, |view, cx| view.respond_dialog(Choice::Trust, cx));
    v.run_until_parked();
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .any(|m| m["method"] == "initialize")
    });
    let ids = owner.read_with(&v, |view, _| view.open_document_ids());
    let (finished, pending) = std::sync::mpsc::channel();
    let watchdog_release = release.clone();
    let watchdog = std::thread::spawn(move || {
        // Release a blocked UI so the assertion can report the failure.
        let fired = pending.recv_timeout(Duration::from_secs(120))
            == Err(std::sync::mpsc::RecvTimeoutError::Timeout);
        if fired {
            std::fs::write(watchdog_release, "").unwrap();
        }
        fired
    });
    v.simulate_keystrokes("h e l l o");
    owner.update(&mut v, |view, cx| {
        view.scroll_editor_by_axis(400., false, cx);
        assert!(view.documents.active().unwrap().viewport.borrow().y > 0.);
        assert!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string()
                .starts_with("hello")
        );
    });
    v.update(|window, cx| owner.update(cx, |view, cx| view.switch_document(ids[0], window, cx)));
    v.simulate_keystrokes("x");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active, Some(ids[0]));
        assert!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string()
                .starts_with('x')
        );
    });
    let _ = finished.send(());
    let watchdog_fired = watchdog.join().unwrap();
    assert!(
        !watchdog_fired && !release.exists(),
        "initialize must still be pending when the UI finishes"
    );
    owner.read_with(&v, |view, _| {
        assert!(!view.language_server_ready());
        assert_eq!(
            view.lsp_status.presentation(view.server_trust()).1,
            "TypeScript starting…"
        );
    });
    let messages = fixture.messages();
    shutdown(&owner, &mut v);
    assert_eq!(
        messages.len(),
        1,
        "the fake server answered nothing and only got initialize"
    );
    assert_eq!(messages[0]["method"], "initialize");
}

#[gpui::test]
fn document_input_save_and_close_reach_the_background_session(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    // Keep this subprocess alive on save; crash/reopen is covered by the session integration test.
    std::fs::write(fixture.log.with_extension("jsonl.crashed"), "").unwrap();
    let path = fixture.root.join("a.tsx");
    std::fs::write(&path, "const n = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(path.clone(), cx);
        view.respond_dialog(Choice::Trust, cx);
    });
    v.run_until_parked();
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .any(|m| m["method"] == "textDocument/didOpen")
    });
    v.simulate_keystrokes("h i");
    v.run_until_parked();
    owner.update(&mut v, |view, cx| {
        view.close_document(view.documents.active.unwrap(), cx)
    });
    owner.update(&mut v, |view, cx| view.respond_dialog(Choice::Save, cx));
    v.run_until_parked();
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .any(|m| m["method"] == "textDocument/didClose")
    });
    shutdown(&owner, &mut v);
    let messages = fixture.messages();
    let methods: Vec<_> = messages
        .iter()
        .filter_map(|m| m["method"].as_str())
        .collect();
    let open = methods
        .iter()
        .position(|m| *m == "textDocument/didOpen")
        .unwrap();
    let change = methods
        .iter()
        .position(|m| *m == "textDocument/didChange")
        .unwrap();
    let save = methods
        .iter()
        .position(|m| *m == "textDocument/didSave")
        .unwrap();
    let close = methods
        .iter()
        .position(|m| *m == "textDocument/didClose")
        .unwrap();
    assert!(open < change && change < save && save < close);
    assert_eq!(
        messages
            .iter()
            .find(|m| m["method"] == "textDocument/didOpen")
            .unwrap()["params"]["textDocument"]["languageId"],
        "typescriptreact"
    );
    let inserts: String = messages
        .iter()
        .filter(|m| m["method"] == "textDocument/didChange")
        .flat_map(|m| m["params"]["contentChanges"].as_array().unwrap())
        .map(|c| c["text"].as_str().unwrap())
        .collect();
    assert_eq!(inserts, "hi");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "hiconst n = 1;\n");
    owner.read_with(&v, |view, _| assert!(view.documents.tabs.is_empty()));
}

#[gpui::test]
fn reload_conflict_resyncs_the_server_and_save_sends_did_save(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let path = fixture.root.join("a.ts");
    std::fs::write(&path, "const old = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(path.clone(), cx);
        view.respond_dialog(Choice::Trust, cx);
    });
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .any(|m| m["method"] == "textDocument/didOpen")
    });
    v.run_until_parked();
    v.simulate_input("x");
    v.run_until_parked();
    std::fs::write(&path, "const disk = 'tiếng';\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    assert!(owner.read_with(&v, |view, _| {
        view.dialog.as_ref().is_some_and(|d| d.is_conflict())
    }));
    v.simulate_keystrokes("tab space");
    v.run_until_parked();
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .filter(|m| m["method"] == "textDocument/didChange")
            .count()
            >= 2
    });
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .any(|m| m["method"] == "textDocument/didSave")
    });
    shutdown(&owner, &mut v);
    let messages = fixture.messages();
    let change = messages
        .iter()
        .rposition(|m| m["method"] == "textDocument/didChange")
        .unwrap();
    let save = messages
        .iter()
        .position(|m| m["method"] == "textDocument/didSave")
        .unwrap();
    assert!(change < save);
    assert_eq!(
        messages[change]["params"]["contentChanges"][0]["text"],
        "const disk = 'tiếng';\n"
    );
    let versions: Vec<_> = messages
        .iter()
        .filter(|m| m["method"] == "textDocument/didChange")
        .map(|m| m["params"]["textDocument"]["version"].as_i64().unwrap())
        .collect();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[1], versions[0] + 1);
}

#[gpui::test]
fn quit_save_all_drains_saved_notifications_before_shutdown_and_exit(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    // This peer's separate restart test uses a first-save crash; here it stays alive.
    std::fs::write(format!("{}.crashed", fixture.log.display()), "").unwrap();
    let path = fixture.root.join("a.ts");
    std::fs::write(&path, "const n = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(path.clone(), cx);
        view.respond_dialog(Choice::Trust, cx);
    });
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .any(|m| m["method"] == "textDocument/didOpen")
    });
    v.run_until_parked();
    v.simulate_input("x");
    v.run_until_parked();
    v.simulate_keystrokes("cmd-q");
    v.run_until_parked();
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    wait(&mut v, || {
        fixture.messages().iter().any(|m| m["method"] == "exit")
    });
    let messages = fixture.messages();
    let saved = messages
        .iter()
        .position(|m| m["method"] == "textDocument/didSave")
        .unwrap();
    let stopped = messages
        .iter()
        .position(|m| m["method"] == "shutdown")
        .unwrap();
    assert!(saved < stopped);
    assert_eq!(messages[stopped + 1]["method"], "exit");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "xconst n = 1;\n");
    owner.read_with(&v, |view, _| {
        assert!(view.lsp_shutdown_started);
        assert!(view.lsp_session.is_none());
        assert!(!view.documents.active().unwrap().dirty);
    });
}

#[gpui::test]
fn stopped_server_removes_its_diagnostics(cx: &mut TestAppContext) {
    use fogbow_lsp::lifecycle::State;
    let fixture = Fixture::new(false);
    let script = fixture.server.clone();
    let source = std::fs::read_to_string(&script)
        .unwrap()
        .replace("if not os.path.exists(marker):", "if True:");
    std::fs::write(script, source).unwrap();
    let path = fixture.root.join("a.ts");
    std::fs::write(&path, "const n=1;").unwrap();
    let key = fogbow_project::DocumentKey::new(&path).unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(path, cx);
        view.respond_dialog(Choice::Trust, cx);
    });
    for generation in 1..=2 {
        wait_owner(&owner, &mut v, |view| {
            view.lsp_status
                .connection
                .as_ref()
                .is_some_and(|c| c.generation == generation)
                && !view
                    .documents
                    .active()
                    .unwrap()
                    .diagnostics
                    .entries
                    .is_empty()
        });
        owner.update(&mut v, |view, _| {
            view.lsp_session
                .as_ref()
                .unwrap()
                .send(crate::state::lsp::Command::Save(key.clone()))
        });
    }
    wait_owner(&owner, &mut v, |view| {
        matches!(view.lsp_status.state, Some(State::Stopped(_)))
    });
    owner.read_with(&v, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        )
    });
    shutdown(&owner, &mut v);
}

fn wait_owner(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    ready: impl Fn(&Foundation) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        v.run_until_parked();
        if owner.read_with(v, |view, _| ready(view)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "session did not reach expected state"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn events_of_a_superseded_session_are_ignored(cx: &mut TestAppContext) {
    use crate::state::lsp::Event;
    use fogbow_lsp::lifecycle::{ServerId, State};
    let fixture = Fixture::new(false);
    let path = fixture.root.join("epoch.ts");
    std::fs::write(&path, "const x = 1;").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(path, cx);
        view.respond_dialog(Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| {
        view.language_server_ready()
            && !view
                .documents
                .active()
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
    });
    owner.update(&mut v, |view, cx| {
        let epoch = view.lsp_epoch;
        let doc = view.documents.active().unwrap();
        let key = doc.key().unwrap().clone();
        let buffer = doc.buffer.as_ref().unwrap().snapshot();
        let local = doc.version;
        let connection = view.lsp_status.connection.clone().unwrap();
        let server = view.lsp_status.server.unwrap();
        view.lsp_epoch += 1;
        view.documents.get_mut(view.documents.active.unwrap()).unwrap().diagnostics.entries = Default::default();
        view.receive_language_event(epoch, Event::State {server: ServerId(999),state: State::Stopped("old session".into()), connection: None}, cx);
        assert!(view.language_server_ready());
        assert_eq!(view.lsp_status.server,Some(server));
        let batch = fogbow_lsp::diagnostics::Batch {server, uri:fogbow_lsp::sync::key_to_uri(&key).unwrap(), version:None, diagnostics:vec![serde_json::from_value(serde_json::json!({"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"message":"old session"})).unwrap()]};
        view.receive_language_event(epoch,Event::Diagnostics {batch,key,local,buffer,encoding:connection.encoding},cx);
        assert!(view.documents.active().unwrap().diagnostics.entries.is_empty());
    });
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn capability_fields_follow_the_connection(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let path = fixture.root.join("capabilities.ts");
    std::fs::write(&path, "const x=1;").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(path, cx);
        view.respond_dialog(Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    owner.update(&mut v, |view, _| {
        for supported in [true, false] {
            let c = std::sync::Arc::make_mut(
                &mut view.lsp_status.connection.as_mut().unwrap().capabilities,
            );
            c.hover = supported;
            c.type_definition = supported;
            c.implementation = supported;
            c.document_symbol = supported;
            c.workspace_symbol = supported;
            c.signature_help = supported.then(|| fogbow_lsp::capabilities::SignatureOptions {
                trigger: vec!['('],
                retrigger: vec![','],
            });
            let context = view.action_context();
            assert_eq!(
                [
                    context.can_hover,
                    context.can_signature,
                    context.can_type_definition,
                    context.can_implementation,
                    context.can_document_symbols,
                    context.can_workspace_symbols
                ],
                [supported; 6]
            );
        }
        view.lsp_status.connection = None;
        let context = view.action_context();
        assert_eq!(
            [
                context.can_hover,
                context.can_signature,
                context.can_type_definition,
                context.can_implementation,
                context.can_document_symbols,
                context.can_workspace_symbols
            ],
            [false; 6]
        );
    });
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn selection_notification_reaches_the_focused_window_once(cx: &mut TestAppContext) {
    let fixture = Fixture::new(true);
    let (owner, mut v) = setup(cx, &fixture);
    crate::language::SELECTION_NOTIFICATIONS.with(|count| count.set(0));
    owner.update(&mut v, |view, cx| view.notify_selection_changed(cx));
    v.run_until_parked();
    crate::language::SELECTION_NOTIFICATIONS.with(|count| assert_eq!(count.get(), 1));
    shutdown(&owner, &mut v);
}

fn restart_fixture() -> Fixture {
    let fixture = Fixture::new(false);
    let command = fixture.server.clone();
    let source=std::fs::read_to_string(&command).unwrap()
        .replace("import json, os, sys", "import json, os, sys, threading, time\nsend_lock=threading.Lock()")
        .replace("silent = False", "silent = False\nfirst_peer = not os.path.exists(log + '.first-peer')\nif first_peer: open(log + '.first-peer','w').close()")
        .replace("    data = json.dumps", "    with send_lock: send_unlocked(value)\n\ndef send_unlocked(value):\n    data = json.dumps")
        .replace("    with open(log, 'a')", "    message['peer']=os.getpid()\n    with open(log, 'a')")
        .replace("        print('fake stderr'", "        while not first_peer and os.path.exists(log + '.hold-initialize') and not os.path.exists(log + '.release-initialize'): time.sleep(.005)\n        print('fake stderr'")
        .replace("    if method == 'shutdown': send(dict(id=message['id'], result=None))", r#"    if method == 'textDocument/definition':
        def respond(request):
            while not os.path.exists(log + '.definition-reply'): time.sleep(.005)
            with open(log + '.definition-reply') as source: result=json.load(source)
            send(dict(id=request['id'], result=result))
            open(log + '.definition-sent','w').close()
        threading.Thread(target=respond,args=(message,),daemon=True).start()
    if method == 'shutdown':
        while first_peer and os.path.exists(log + '.hold-shutdown') and not os.path.exists(log + '.release-shutdown'): time.sleep(.005)
        send(dict(id=message['id'],result=None))"#);
    std::fs::write(command, source).unwrap();
    fixture
}
fn restart_marker(fixture: &Fixture, suffix: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}.{}", fixture.log.display(), suffix))
}
fn restart_ready(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    let fixture = restart_fixture();
    let path = fixture.root.join("restart.ts");
    std::fs::write(&path, "const before = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(path, cx);
        view.respond_dialog(Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| {
        view.language_server_ready()
            && !view
                .documents
                .active()
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
    });
    (fixture, owner, v)
}
#[gpui::test]
fn typescript_status_follows_the_active_document(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = restart_ready(cx);
    let typescript = owner.read_with(&v, |view, _| view.documents.active.unwrap());
    let readme = fixture.root.join("README.md");
    let rust = fixture.root.join("lib.rs");
    std::fs::write(&readme, "# Readme\n").unwrap();
    std::fs::write(&rust, "fn example() {}\n").unwrap();

    owner.update(&mut v, |view, cx| {
        #[cfg(target_os = "macos")]
        view.seed_server_memory(Some(crate::state::server_memory::Readout {
            text: "410 MB".into(),
            tooltip: "TypeScript server memory".into(),
            warning: false,
        }));
        cx.notify();
    });
    v.run_until_parked();
    assert!(v.debug_bounds("language-server-status").is_some());
    #[cfg(target_os = "macos")]
    assert!(v.debug_bounds("status-typescript-memory").is_some());

    owner.update(&mut v, |view, cx| view.open_document(readme, cx));
    v.run_until_parked();
    assert!(
        v.debug_bounds("language-server-status").is_none(),
        "README is active"
    );
    #[cfg(target_os = "macos")]
    assert!(v.debug_bounds("status-typescript-memory").is_none());

    v.update(|window, cx| {
        owner.update(cx, |view, cx| view.switch_document(typescript, window, cx));
    });
    v.run_until_parked();
    assert!(v.debug_bounds("language-server-status").is_some());

    owner.update(&mut v, |view, cx| {
        view.settings.rust_analyzer_path = "missing-rust-analyzer".into();
        view.run_environment = Some(fixture.environment.path.clone());
        view.open_document(rust, cx);
    });
    v.run_until_parked();
    assert!(
        v.debug_bounds("language-server-status").is_none(),
        "Rust is active"
    );

    owner.update(&mut v, |view, cx| {
        for id in view.open_document_ids() {
            view.close_document(id, cx);
        }
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| assert!(view.documents.tabs.is_empty()));
    assert!(
        v.debug_bounds("language-server-status").is_none(),
        "no tab is active"
    );
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn typescript_status_stays_visible_for_an_invalid_utf8_typescript_tab(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = restart_ready(cx);
    let invalid = fixture.root.join("invalid.ts");
    std::fs::write(&invalid, [255]).unwrap();
    owner.update(&mut v, |view, cx| view.open_document(invalid, cx));
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let active = view.documents.active().unwrap();
        assert_eq!(active.name(), "invalid.ts");
        assert!(active.server_snapshot().is_none());
    });
    assert!(v.debug_bounds("language-server-status").is_some());
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn typescript_status_covers_every_typescript_extension_but_not_python(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let first = fixture.root.join("first.ts");
    std::fs::write(&first, "const n = 1;\n").unwrap();
    let large = fixture.root.join("large.js");
    std::fs::File::create(&large)
        .unwrap()
        .set_len(20_000_001)
        .unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(first, cx);
        view.respond_dialog(Choice::Trust, cx);
    });
    v.run_until_parked();
    let mut cases: Vec<(std::path::PathBuf, bool)> =
        ["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "py"]
            .into_iter()
            .map(|extension| {
                let path = fixture.root.join(format!("source.{extension}"));
                std::fs::write(&path, "value\n").unwrap();
                (path, extension != "py")
            })
            .collect();
    cases.push((large, true));
    for (path, visible) in cases {
        owner.update(&mut v, |view, cx| view.open_document(path.clone(), cx));
        v.run_until_parked();
        let name = path.file_name().unwrap().to_str().unwrap();
        owner.read_with(&v, |view, _| {
            assert_eq!(view.documents.active().unwrap().name(), name)
        });
        assert_eq!(
            v.debug_bounds("language-server-status").is_some(),
            visible,
            "{}",
            path.display()
        );
    }
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn a_restart_key_binding_does_nothing_off_typescript_tabs(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = restart_ready(cx);
    let typescript = owner.read_with(&v, |view, _| view.documents.active.unwrap());
    let readme = fixture.root.join("README.md");
    std::fs::write(&readme, "# Readme\n").unwrap();
    v.update(|_, cx| {
        cx.bind_keys([gpui::KeyBinding::new(
            "ctrl-alt-r",
            crate::actions::RestartLanguageServer,
            None,
        )])
    });
    let pid = owner.read_with(&v, |view, _| view.language_server_process_id().unwrap());

    owner.update(&mut v, |view, cx| view.open_document(readme, cx));
    v.run_until_parked();
    v.simulate_keystrokes("ctrl-alt-r");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(!view.lsp_restart_running);
        assert_eq!(view.language_server_process_id(), Some(pid));
    });

    v.update(|window, cx| {
        owner.update(cx, |view, cx| view.switch_document(typescript, window, cx));
    });
    v.run_until_parked();
    v.simulate_keystrokes("ctrl-alt-r");
    wait_owner(&owner, &mut v, |view| {
        view.language_server_process_id()
            .is_some_and(|new_pid| new_pid != pid)
            && !view.lsp_restart_running
    });
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn palette_restart_requires_a_typescript_served_tab(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;

    let (fixture, owner, mut v) = restart_ready(cx);
    let readme = fixture.root.join("README.md");
    let rust = fixture.root.join("lib.rs");
    std::fs::write(&readme, "# Readme\n").unwrap();
    std::fs::write(&rust, "fn example() {}\n").unwrap();
    let pid = owner.read_with(&v, |view, _| view.language_server_process_id().unwrap());
    owner.update(&mut v, |view, _| {
        view.settings.rust_analyzer_path = "missing-rust-analyzer".into();
        view.run_environment = Some(fixture.environment.path.clone());
    });

    // A Rust tab also enables the separate web restart, which matches the same query.
    for (path, expected) in [
        (readme, None),
        (rust, Some(ActionId::RestartWebLanguageServers)),
    ] {
        owner.update(&mut v, |view, cx| view.open_document(path, cx));
        v.run_until_parked();
        owner.read_with(&v, |view, _| {
            assert!(view.action_context().server_restartable)
        });

        v.simulate_keystrokes("shift-cmd-p");
        v.simulate_input("Restart Language Server");
        owner.read_with(&v, |view, _| {
            let popup = view.popup.as_ref().unwrap();
            let state = &popup.state;
            let restart = state
                .filtered
                .iter()
                .map(|row| &state.items[row.index])
                .find(|item| item.text == "Restart Language Server")
                .expect("the palette lists Restart Language Server");
            assert!(!restart.enabled, "restart must be disabled on this tab");
            let selected = state
                .selected
                .map(|row| popup.actions[state.filtered[row].index]);
            assert_eq!(selected, expected);
        });
        v.update(|window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
            owner.read_with(cx, |view, _| {
                assert_eq!(view.popup_action, expected);
                assert_eq!(view.popup.is_some(), expected.is_none());
            });
        });
        v.run_until_parked();
        v.update(|window, cx| window.simulate_next_frame(cx));
        v.run_until_parked();
        owner.read_with(&v, |view, _| {
            assert_eq!(view.language_server_process_id(), Some(pid));
        });
        if expected.is_none() {
            v.simulate_keystrokes("escape");
            v.run_until_parked();
        }
    }

    restart(&owner, &mut v);
    wait_owner(&owner, &mut v, |view| {
        view.language_server_process_id()
            .is_some_and(|new_pid| new_pid != pid)
            && !view.lsp_restart_running
    });
    shutdown(&owner, &mut v);
}

fn restart(owner: &Entity<Foundation>, v: &mut VisualTestContext) {
    owner.update(v, |view, cx| assert!(view.restart_language_server(cx)));
}
#[gpui::test]
fn restart_stops_the_old_server_and_reopens_every_attached_tab_with_its_current_text(
    cx: &mut TestAppContext,
) {
    let (fixture, owner, mut v) = restart_ready(cx);
    v.simulate_input("unsaved ");
    let other = fixture.root.join("other.ts");
    std::fs::write(&other, "const second = 2;\n").unwrap();
    owner.update(&mut v, |view, cx| view.open_document(other, cx));
    wait_owner(&owner, &mut v, |view| {
        view.lsp_attached.len() == 2
            && view
                .documents
                .active()
                .is_some_and(|doc| doc.path.ends_with("other.ts"))
    });
    v.simulate_input("also unsaved ");
    let (old_pid, texts) = owner.read_with(&v, |view, _| {
        (
            view.language_server_process_id().unwrap(),
            view.documents
                .tabs
                .iter()
                .map(|doc| {
                    (
                        fogbow_lsp::sync::key_to_uri(doc.key().unwrap()).unwrap(),
                        doc.buffer.as_ref().unwrap().to_string(),
                    )
                })
                .collect::<Vec<_>>(),
        )
    });
    // Exercise the palette's real handler, including its deferred dispatch.
    v.simulate_keystrokes("shift-cmd-p");
    v.simulate_input("Restart Language Server");
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    v.update(|window, app| window.simulate_next_frame(app));
    v.run_until_parked();
    wait_owner(&owner, &mut v, |view| {
        view.language_server_process_id()
            .is_some_and(|pid| pid != old_pid)
            && !view.lsp_restart_running
    });
    let new_pid = owner.read_with(&v, |view, _| view.language_server_process_id().unwrap());
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .filter(|m| m["peer"] == new_pid && m["method"] == "textDocument/didOpen")
            .count()
            == 2
    });
    let messages = fixture.messages();
    assert!(
        messages
            .iter()
            .any(|m| m["peer"] == old_pid && m["method"] == "shutdown")
    );
    for (uri, text) in texts {
        assert!(text.contains("unsaved"));
        let opens: Vec<_> = messages
            .iter()
            .filter(|m| {
                m["peer"] == new_pid
                    && m["method"] == "textDocument/didOpen"
                    && m["params"]["textDocument"]["uri"] == uri
            })
            .collect();
        assert_eq!(opens.len(), 1);
        assert_eq!(opens[0]["params"]["textDocument"]["text"], text);
    }
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn restart_clears_diagnostics_of_the_old_server(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = restart_ready(cx);
    std::fs::write(restart_marker(&fixture, "hold-initialize"), "").unwrap();
    restart(&owner, &mut v);
    owner.read_with(&v, |view, _| {
        assert!(
            view.documents
                .tabs
                .iter()
                .all(|doc| doc.diagnostics.entries.is_empty())
        );
        assert!(view.lsp_versions.is_empty());
    });
    std::fs::write(restart_marker(&fixture, "release-initialize"), "").unwrap();
    wait_owner(&owner, &mut v, |view| {
        view.language_server_ready() && !view.lsp_restart_running
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn status_reads_starting_right_after_restart_and_never_the_old_stopped(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = restart_ready(cx);
    std::fs::write(restart_marker(&fixture, "hold-initialize"), "").unwrap();
    let epoch = owner.read_with(&v, |view, _| view.lsp_epoch);
    restart(&owner, &mut v);
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.lsp_epoch,
            epoch.wrapping_add(2),
            "taking and starting each advances session identity"
        );
        assert_eq!(
            view.lsp_status.presentation(view.server_trust()).1,
            "TypeScript starting…"
        );
    });
    wait_owner(&owner, &mut v, |view| !view.lsp_restart_running);
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.lsp_status.presentation(view.server_trust()).1,
            "TypeScript starting…"
        )
    });
    std::fs::write(restart_marker(&fixture, "release-initialize"), "").unwrap();
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn restart_from_the_stopped_state_starts_a_new_server(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = restart_ready(cx);
    let old_pid = owner.read_with(&v, |view, _| view.language_server_process_id().unwrap());
    let command = fixture.server.clone();
    let source = std::fs::read_to_string(&command)
        .unwrap()
        .replace("if not os.path.exists(marker):", "if True:");
    std::fs::write(command, source).unwrap();
    for generation in 1..=2 {
        wait_owner(&owner, &mut v, |view| {
            view.lsp_status
                .connection
                .as_ref()
                .is_some_and(|c| c.generation == generation)
        });
        owner.update(&mut v, |view, _| {
            let key = view.documents.active().unwrap().key().unwrap().clone();
            view.lsp_session
                .as_ref()
                .unwrap()
                .send(crate::state::lsp::Command::Save(key));
        });
    }
    wait_owner(&owner, &mut v, |view| {
        matches!(
            view.lsp_status.state,
            Some(fogbow_lsp::lifecycle::State::Stopped(_))
        )
    });
    owner.update(&mut v, |view, cx| {
        assert!(view.restart_language_server(cx));
    });
    wait_owner(&owner, &mut v, |view| {
        view.language_server_process_id()
            .is_some_and(|pid| pid != old_pid)
            && !view.lsp_restart_running
    });
    owner.read_with(&v, |view, _| assert!(!view.lsp_shutdown_started));
    assert!(
        fixture
            .messages()
            .iter()
            .filter(|m| m["method"] == "initialize")
            .count()
            >= 2
    );
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn restart_is_disabled_while_the_previous_shutdown_is_running(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = restart_ready(cx);
    std::fs::write(restart_marker(&fixture, "hold-shutdown"), "").unwrap();
    restart(&owner, &mut v);
    owner.update(&mut v, |view, cx| {
        assert!(view.lsp_restart_running);
        assert!(!view.action_context().server_restartable);
        assert!(!view.restart_language_server(cx));
    });
    std::fs::write(restart_marker(&fixture, "release-shutdown"), "").unwrap();
    wait_owner(&owner, &mut v, |view| {
        view.language_server_ready() && !view.lsp_restart_running
    });
    owner.read_with(&v, |view, _| {
        assert!(view.action_context().server_restartable)
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn restart_is_disabled_before_trust_is_decided(cx: &mut TestAppContext) {
    let fixture = restart_fixture();
    let path = fixture.root.join("trust.ts");
    std::fs::write(&path, "x").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(path, cx);
        assert!(view.server_trust().is_none());
        assert!(!view.action_context().server_restartable);
        assert!(!view.restart_language_server(cx));
    });
    assert!(fixture.messages().is_empty());
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn restart_is_disabled_once_quit_has_started(cx: &mut TestAppContext) {
    let (_fixture, owner, mut v) = restart_ready(cx);
    owner.update(&mut v, |view, cx| {
        view.quit_started = true;
        assert!(!view.action_context().server_restartable);
        assert!(!view.restart_language_server(cx));
        view.quit_started = false;
        view.lsp_shutdown_started = true;
        assert!(!view.action_context().server_restartable);
        assert!(!view.restart_language_server(cx));
    });
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn a_definition_reply_of_the_old_session_is_dropped_after_restart(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = restart_ready(cx);
    let target = fixture.root.join("target.ts");
    std::fs::write(&target, "const target=1;").unwrap();
    std::fs::write(restart_marker(&fixture, "hold-shutdown"), "").unwrap();
    let old_pid = owner.read_with(&v, |view, _| view.language_server_process_id().unwrap());
    let origin = owner.read_with(&v, |view, _| {
        (
            view.documents.active,
            view.documents.active().unwrap().selections.clone(),
        )
    });
    v.simulate_keystrokes("f12");
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .any(|m| m["method"] == "textDocument/definition")
    });
    restart(&owner, &mut v);
    wait_owner(&owner, &mut v, |view| {
        view.lsp_status
            .connection
            .as_ref()
            .is_some_and(|c| c.generation == 1 && c.process_id != old_pid)
    });
    let reply = serde_json::json!({"uri":fogbow_lsp::sync::path_to_uri(&target).unwrap(),"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":12}}});
    let temporary = restart_marker(&fixture, "definition-tmp");
    std::fs::write(&temporary, reply.to_string()).unwrap();
    std::fs::rename(temporary, restart_marker(&fixture, "definition-reply")).unwrap();
    wait(&mut v, || {
        restart_marker(&fixture, "definition-sent").exists()
    });
    wait_owner(&owner, &mut v, |view| !view.definition_pending());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active, origin.0);
        assert_eq!(view.documents.active().unwrap().selections, origin.1);
        assert!(
            view.history
                .target(crate::state::navigation::Direction::Back)
                .is_none()
        );
    });
    std::fs::write(restart_marker(&fixture, "release-shutdown"), "").unwrap();
    wait_owner(&owner, &mut v, |view| !view.lsp_restart_running);
    shutdown(&owner, &mut v);
}
#[gpui::test]
fn quit_after_restart_shuts_down_the_new_session(cx: &mut TestAppContext) {
    let (fixture, owner, mut v) = restart_ready(cx);
    let old_pid = owner.read_with(&v, |view, _| view.language_server_process_id().unwrap());
    restart(&owner, &mut v);
    wait_owner(&owner, &mut v, |view| {
        view.language_server_process_id()
            .is_some_and(|pid| pid != old_pid)
            && !view.lsp_restart_running
    });
    let new_pid = owner.read_with(&v, |view, _| view.language_server_process_id().unwrap());
    v.simulate_keystrokes("cmd-q");
    wait(&mut v, || {
        fixture
            .messages()
            .iter()
            .any(|m| m["peer"] == new_pid && m["method"] == "shutdown")
    });
    owner.read_with(&v, |view, _| {
        assert!(view.quit_started && view.lsp_shutdown_started);
        assert!(view.lsp_session.is_none());
    });
    wait(&mut v, || unsafe { libc::kill(new_pid as i32, 0) } != 0);
}

#[gpui::test]
fn a_second_pane_sends_no_second_open(cx: &mut TestAppContext) {
    use crate::actions::{CloseTab, SplitRight};
    let fixture = Fixture::new(false);
    let path = fixture.root.join("a.ts");
    std::fs::write(&path, "const n = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(path, cx);
        view.respond_dialog(Choice::Trust, cx);
    });
    let count = |method: &str| {
        fixture
            .messages()
            .iter()
            .filter(|m| m["method"] == method)
            .count()
    };
    wait(&mut v, || count("textDocument/didOpen") == 1);
    v.dispatch_action(SplitRight);
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.groups.order().len(), 2);
        assert_eq!(view.lsp_attached.len(), 1);
    });
    v.dispatch_action(CloseTab);
    owner.read_with(&v, |view, _| {
        assert!(!view.documents.groups.is_split());
        assert_eq!(view.lsp_attached.len(), 1);
        assert!(view.documents.active.is_some());
    });
    assert_eq!(count("textDocument/didClose"), 0);
    v.dispatch_action(CloseTab);
    wait(&mut v, || count("textDocument/didClose") == 1);
    shutdown(&owner, &mut v);
    assert_eq!(count("textDocument/didOpen"), 1);
    assert_eq!(count("textDocument/didClose"), 1);
    owner.read_with(&v, |view, _| assert!(view.documents.tabs.is_empty()));
}

#[path = "../server_memory_tests.rs"]
mod server_memory_tests;
