use super::{restart, setup, shutdown, wait_owner};
use crate::state::{lsp::tests::Fixture, settings};
use gpui::TestAppContext;
use serde_json::Value;

fn initialization_options(fixture: &Fixture) -> Vec<Value> {
    fixture
        .messages()
        .into_iter()
        .filter(|message| message["method"] == "initialize")
        .map(|message| message["params"]["initializationOptions"].clone())
        .collect()
}

#[gpui::test]
fn restart_applies_a_changed_limit(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let path = fixture.root.join("memory.ts");
    std::fs::write(&path, "export const value = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.server_memory.override_mb = None;
        view.open_document(path, cx);
        view.respond_dialog(crate::state::dialog::Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    let old_pid = owner.read_with(&v, |view, _| view.language_server_process_id().unwrap());
    assert_eq!(
        initialization_options(&fixture)[0]["maxTsServerMemory"],
        4096
    );

    owner.update(&mut v, |view, cx| {
        let settings = settings::load(
            &view.settings,
            Some(r#"{"typescript.tsserver.maxMemory":6144}"#),
        );
        view.apply_settings(settings, cx);
        assert_eq!(view.settings.typescript_max_memory, 6144);
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.language_server_process_id(), Some(old_pid));
    });
    assert_eq!(initialization_options(&fixture).len(), 1);

    restart(&owner, &mut v);
    wait_owner(&owner, &mut v, |view| {
        view.language_server_process_id()
            .is_some_and(|pid| pid != old_pid)
    });
    shutdown(&owner, &mut v);
    let options = initialization_options(&fixture);
    assert_eq!(options.len(), 2);
    assert_eq!(options[1]["maxTsServerMemory"], 6144);
}

#[gpui::test]
fn auto_omits_the_option_on_the_wire(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let path = fixture.root.join("memory.ts");
    std::fs::write(&path, "export const value = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.server_memory.override_mb = None;
        let settings = settings::load(
            &view.settings,
            Some(r#"{"typescript.tsserver.maxMemory":0}"#),
        );
        view.apply_settings(settings, cx);
        assert_eq!(view.settings.typescript_max_memory, 0);
        view.open_document(path, cx);
        view.respond_dialog(crate::state::dialog::Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    shutdown(&owner, &mut v);
    let options = initialization_options(&fixture);
    assert_eq!(options.len(), 1);
    assert!(
        options[0]
            .as_object()
            .unwrap()
            .get("maxTsServerMemory")
            .is_none()
    );
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn the_readout_follows_the_server_and_hides_when_it_stops(cx: &mut TestAppContext) {
    use crate::state::lsp::{Event, tests::memory_events};
    use fogbow_lsp::lifecycle::State;

    let fixture = tempfile::tempdir().unwrap();
    let mut work = crate::refactor_test_support::Workbench::new(fixture.path(), cx);
    let path = work.write("memory.ts", "export const value = 1;\n");
    work.open(&path);
    assert!(work.bounds("status-typescript-memory").is_none());
    let events = memory_events(&[352]);
    work.update(|view, _, cx| {
        view.server_memory.frozen = Some(false);
        for event in events {
            view.receive_language_event(view.lsp_epoch, event, cx);
        }
        assert_eq!(view.visible_server_memory().unwrap().text, "410 MB");
    });
    work.settle();
    assert!(work.bounds("status-typescript-memory").is_some());

    work.update(|view, _, cx| {
        let server = view.lsp_status.server.unwrap();
        view.receive_language_event(
            view.lsp_epoch,
            Event::State {
                server,
                state: State::Stopped("test".into()),
                connection: None,
            },
            cx,
        );
    });
    work.settle();
    assert!(work.bounds("status-typescript-memory").is_none());
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn an_unchanged_sample_requests_no_frame(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc};

    use crate::state::lsp::{Event, tests::memory_events};
    let fixture = tempfile::tempdir().unwrap();
    let mut work = crate::refactor_test_support::Workbench::new(fixture.path(), cx);
    let events = memory_events(&[352, 353, 371, 371]);
    let mut samples = Vec::new();
    work.update(|view, _, cx| {
        view.server_memory.frozen = Some(false);
        for event in events {
            match event {
                Event::Memory { .. } => samples.push(event),
                _ => view.receive_language_event(view.lsp_epoch, event, cx),
            }
        }
    });
    work.settle();
    let notified = Rc::new(Cell::new(0));
    let _observation = work.update(|_, _, cx| {
        let count = notified.clone();
        cx.observe(&cx.entity(), move |_, _, _| count.set(count.get() + 1))
    });
    for event in samples {
        work.update(|view, _, cx| view.receive_language_event(view.lsp_epoch, event, cx));
        work.settle();
    }
    assert_eq!(
        notified.get(),
        2,
        "only the two changed readings request frames"
    );
    assert_eq!(
        work.read(|view, _| view.visible_server_memory().unwrap().text.clone()),
        "430 MB"
    );
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn a_frozen_view_ignores_samples_and_shows_only_a_seeded_value(cx: &mut TestAppContext) {
    use crate::state::{
        lsp::{Event, tests::memory_events},
        server_memory::Readout,
    };

    let fixture = tempfile::tempdir().unwrap();
    let mut work = crate::refactor_test_support::Workbench::new(fixture.path(), cx);
    let path = work.write("memory.ts", "export const value = 1;\n");
    work.open(&path);
    let mut events = memory_events(&[352, 371]);
    let second_sample = events.remove(
        events
            .iter()
            .rposition(|event| matches!(event, Event::Memory { .. }))
            .unwrap(),
    );
    assert!(matches!(second_sample, Event::Memory { .. }));
    work.update(|view, _, cx| {
        view.freeze_server_memory_for_driver();
        for event in events {
            view.receive_language_event(view.lsp_epoch, event, cx);
        }
        assert!(view.visible_server_memory().is_none());
        view.seed_server_memory(Some(Readout {
            text: "500 MB".into(),
            tooltip: "TypeScript 440 MB · wrapper 60 MB · limit 4096 MB".into(),
            warning: false,
        }));
        view.receive_language_event(view.lsp_epoch, second_sample, cx);
        assert_eq!(view.visible_server_memory().unwrap().text, "500 MB");
        cx.notify();
    });
    work.settle();
    assert!(work.bounds("status-typescript-memory").is_some());
}

#[gpui::test]
fn the_tooltip_says_restart_to_apply_after_the_limit_changes(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let path = fixture.root.join("memory.ts");
    std::fs::write(&path, "export const value = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.server_memory.override_mb = None;
        view.open_document(path, cx);
        view.respond_dialog(crate::state::dialog::Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    let message = "Memory limit changed · restart to apply";
    owner.update(&mut v, |view, cx| {
        assert!(
            !view
                .typescript_status_tooltip()
                .is_some_and(|tip| tip.contains(message))
        );
        let settings = settings::load(
            &view.settings,
            Some(r#"{"typescript.tsserver.maxMemory":6144}"#),
        );
        view.apply_settings(settings, cx);
        assert!(
            view.typescript_status_tooltip()
                .is_some_and(|tip| tip.contains(message))
        );
    });
    restart(&owner, &mut v);
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    owner.read_with(&v, |view, _| {
        assert!(
            !view
                .typescript_status_tooltip()
                .is_some_and(|tip| tip.contains(message))
        );
    });
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn the_widget_menu_offers_restart(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;
    use gpui::{Modifiers, MouseButton};

    let fixture = Fixture::new(false);
    let path = fixture.root.join("memory.ts");
    std::fs::write(&path, "export const value = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(path, cx);
        view.respond_dialog(crate::state::dialog::Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    v.update(|window, cx| window.simulate_next_frame(cx));
    let bounds = v.debug_bounds("language-server-status").unwrap();
    let center = bounds.center();
    v.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    v.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    v.run_until_parked();
    let panel = v.debug_bounds("menu-panel-0").unwrap();
    assert_eq!(panel.left(), bounds.left());
    assert!(panel.bottom() <= bounds.top());
    owner.read_with(&v, |view, _| {
        let row = &view.menu.as_ref().expect("the anchored menu").state.levels[0].rows[0];
        assert_eq!(row.action, Some(ActionId::RestartLanguageServer));
        assert!(row.enabled);
    });
    let old_pid = owner.read_with(&v, |view, _| view.language_server_process_id().unwrap());
    v.simulate_keystrokes("down enter");
    wait_owner(&owner, &mut v, |view| {
        view.language_server_process_id()
            .is_some_and(|pid| pid != old_pid)
    });
    v.run_until_parked();
    v.dispatch_action(crate::actions::TypeScriptServerMenu);
    v.run_until_parked();
    owner.read_with(&v, |view, _| assert!(view.menu.is_some()));
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn the_widget_menu_stays_closed_off_typescript_tabs(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let typescript = fixture.root.join("memory.ts");
    let readme = fixture.root.join("README.md");
    std::fs::write(&typescript, "export const value = 1;\n").unwrap();
    std::fs::write(&readme, "# Readme\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(typescript, cx);
        view.respond_dialog(crate::state::dialog::Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    v.update(|window, cx| window.simulate_next_frame(cx));
    assert!(v.debug_bounds("language-server-status").is_some());
    let typescript = owner.read_with(&v, |view, _| view.documents.active.unwrap());

    owner.update(&mut v, |view, cx| view.open_document(readme, cx));
    v.run_until_parked();
    assert!(v.debug_bounds("language-server-status").is_none());
    v.dispatch_action(crate::actions::TypeScriptServerMenu);
    v.run_until_parked();
    owner.read_with(&v, |view, _| assert!(view.menu.is_none()));

    v.update(|window, cx| {
        owner.update(cx, |view, cx| view.switch_document(typescript, window, cx));
    });
    v.run_until_parked();
    v.dispatch_action(crate::actions::TypeScriptServerMenu);
    v.run_until_parked();
    assert!(v.debug_bounds("menu-panel-0").is_some());
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn the_open_widget_menu_closes_when_a_non_typescript_tab_becomes_active(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let typescript = fixture.root.join("memory.ts");
    let readme = fixture.root.join("README.md");
    std::fs::write(&typescript, "export const value = 1;\n").unwrap();
    std::fs::write(&readme, "# Readme\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.open_document(typescript, cx);
        view.respond_dialog(crate::state::dialog::Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    v.update(|window, cx| window.simulate_next_frame(cx));
    v.dispatch_action(crate::actions::TypeScriptServerMenu);
    v.run_until_parked();
    assert!(v.debug_bounds("menu-panel-0").is_some());
    owner.update(&mut v, |view, cx| view.open_document(readme, cx));
    v.run_until_parked();
    assert!(v.debug_bounds("language-server-status").is_none());
    v.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    v.run_until_parked();
    assert!(v.debug_bounds("menu-panel-0").is_none());
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn the_widget_tooltip_disappears_when_a_non_typescript_tab_becomes_active(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let typescript = fixture.root.join("memory.ts");
    let readme = fixture.root.join("README.md");
    std::fs::write(&typescript, "export const value = 1;\n").unwrap();
    std::fs::write(&readme, "# Readme\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.server_memory.override_mb = None;
        view.tooltips = crate::tooltip::TooltipHost::new(0.);
        view.open_document(typescript, cx);
        view.respond_dialog(crate::state::dialog::Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    owner.update(&mut v, |view, cx| {
        let settings = settings::load(
            &view.settings,
            Some(r#"{"typescript.tsserver.maxMemory":6144}"#),
        );
        view.apply_settings(settings, cx);
    });
    v.update(|window, cx| window.simulate_next_frame(cx));
    let widget = v.debug_bounds("language-server-status").unwrap();
    v.simulate_mouse_move(widget.center(), None, gpui::Modifiers::default());
    v.run_until_parked();
    assert!(v.debug_bounds("tooltip-panel").is_some());

    owner.update(&mut v, |view, cx| view.open_document(readme, cx));
    v.run_until_parked();
    assert!(v.debug_bounds("language-server-status").is_none());
    assert!(v.debug_bounds("tooltip-panel").is_none());
    shutdown(&owner, &mut v);
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn a_memory_event_before_version_keeps_the_server_ready(cx: &mut TestAppContext) {
    use crate::state::lsp::{Event, tests::memory_events};
    use fogbow_lsp::lifecycle::State;

    let (fixture, owner, mut v) = crate::input::tests::setup(cx, b"export const value = 1;\n");
    owner.update(&mut v, |view, _| {
        let mut trust = crate::state::trust::FolderTrust::load(
            fixture.path().into(),
            fixture.path().join("trust"),
        );
        trust.dont_trust();
        view.folder_trust = Some(trust);
    });

    let [ready, memory, version]: [_; 3] = memory_events(&[352])
        .try_into()
        .ok()
        .expect("Ready, memory and version events");
    assert!(matches!(
        ready,
        Event::State {
            state: State::Ready { .. },
            ..
        }
    ));
    assert!(matches!(memory, Event::Memory { .. }));
    assert!(matches!(version, Event::TypeScriptVersion { .. }));
    owner.update(&mut v, |view, cx| {
        view.server_memory.frozen = Some(false);
        let epoch = view.lsp_epoch;
        view.receive_language_event(epoch, ready, cx);
        view.receive_language_event(epoch, memory, cx);
        assert!(view.lsp_status.typescript.is_none());
        assert_eq!(view.visible_server_memory().unwrap().text, "410 MB");
        view.receive_language_event(epoch, version, cx);
        assert!(view.language_server_settled());
        assert_eq!(view.lsp_status.typescript.as_ref().unwrap().0, "5.9.3");
    });
    v.run_until_parked();
    assert!(v.debug_bounds("status-typescript-version").is_some());
    assert!(v.debug_bounds("status-ready-dot").is_some());
}

const INITIAL_SETTINGS: &str = "{\n  // Preserve this comment\n  \"editor.fontSize\": 14,\n  \"typescript.tsserver.maxMemory\": 4096,\n}\n";
const EXTERNAL_SETTINGS: &str = "{\n  // External edit\n  \"editor.fontSize\": 19,\n  \"typescript.tsdk\": \"external-sdk\",\n}\n";

fn oom_fixture() -> Fixture {
    let fixture = Fixture::new(false);
    let source = std::fs::read_to_string(&fixture.server).unwrap();
    let hook = "    if method == 'initialized':";
    assert!(source.contains(hook));
    let source = source.replace(hook, r#"    if method == 'textDocument/didSave' and os.path.exists(log + '.heap-abort'):
        os.unlink(log + '.heap-abort')
        print('FATAL ERROR: Reached heap limit Allocation failed - JavaScript heap out of memory', file=sys.stderr, flush=True)
        sys.exit(134)
    if method == 'initialized':
        if os.path.exists(log + '.spawn-child'):
            os.unlink(log + '.spawn-child')
            import subprocess
            child = subprocess.Popen(['/bin/sleep', '120'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            with open(log + '.child', 'w') as out: out.write(str(child.pid))"#);
    std::fs::write(&fixture.server, source).unwrap();
    std::fs::write(fixture.root.join("memory.ts"), "export const value = 1;").unwrap();
    std::fs::write(fixture.temp.path().join("settings.json"), INITIAL_SETTINGS).unwrap();
    fixture.report_typescript_version();
    fixture
}

fn ready_for_oom(
    cx: &mut TestAppContext,
    fixture: &Fixture,
) -> (
    gpui::Entity<crate::foundation::Foundation>,
    gpui::VisualTestContext,
) {
    let (owner, mut v) = setup(cx, fixture);
    owner.update(&mut v, |view, cx| {
        view.config_directory = Some(fixture.temp.path().to_owned());
        view.server_memory.override_mb = None;
        view.server_memory.physical_mb = Some(32768);
        view.open_document(fixture.root.join("memory.ts"), cx);
        view.respond_dialog(crate::state::dialog::Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| view.lsp_status.typescript.is_some());
    (owner, v)
}

fn abort_heap(
    fixture: &Fixture,
    owner: &gpui::Entity<crate::foundation::Foundation>,
    v: &mut gpui::VisualTestContext,
) {
    std::fs::write(super::restart_marker(fixture, "heap-abort"), "").unwrap();
    owner.update(v, |view, cx| {
        let id = view.documents.active.unwrap();
        view.language_server_saved(id, cx);
    });
    wait_owner(owner, v, |view| {
        matches!(
            view.lsp_status.state,
            Some(fogbow_lsp::lifecycle::State::Stopped(_))
        )
    });
    owner.read_with(v, |view, _| {
        assert_eq!(
            view.lsp_status.state,
            Some(fogbow_lsp::lifecycle::State::Stopped(
                "out of memory".into()
            )),
        );
    });
    v.update(|window, cx| window.simulate_next_frame(cx));
    v.run_until_parked();
}

fn click_status(v: &mut gpui::VisualTestContext, selector: &'static str) {
    let center = v.debug_bounds(selector).expect(selector).center();
    v.simulate_mouse_down(center, gpui::MouseButton::Left, gpui::Modifiers::default());
    v.simulate_mouse_up(center, gpui::MouseButton::Left, gpui::Modifiers::default());
    v.run_until_parked();
}

#[gpui::test]
fn typescript_status_hides_the_out_of_memory_notice_off_typescript_tabs(cx: &mut TestAppContext) {
    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    let typescript = owner.read_with(&v, |view, _| view.documents.active.unwrap());
    abort_heap(&fixture, &owner, &mut v);
    owner.update(&mut v, |view, cx| {
        view.open_document(fixture.temp.path().join("settings.json"), cx);
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.out_of_memory_message().is_some())
    });
    assert!(v.debug_bounds("typescript-out-of-memory").is_none());
    assert!(v.debug_bounds("restart-server-with-more-memory").is_none());

    v.update(|window, cx| {
        owner.update(cx, |view, cx| view.switch_document(typescript, window, cx));
    });
    v.run_until_parked();
    assert!(v.debug_bounds("typescript-out-of-memory").is_some());
    assert!(v.debug_bounds("restart-server-with-more-memory").is_some());
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn typescript_status_shows_a_failed_memory_write_on_return_to_typescript(cx: &mut TestAppContext) {
    use crate::{state::tooltip::Content, tooltip::TooltipHost};

    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    let typescript = owner.read_with(&v, |view, _| view.documents.active.unwrap());
    abort_heap(&fixture, &owner, &mut v);
    let pids = fixture.pids();
    assert_eq!(pids.len(), 1);
    let pid = owner.update(&mut v, |view, cx| {
        view.tooltips = TooltipHost::new(0.);
        view.open_document(fixture.temp.path().join("settings.json"), cx);
        view.language_server_process_id()
    });
    v.run_until_parked();
    v.simulate_input("// unsaved\n");
    owner.read_with(&v, |view, _| {
        let active = view.documents.active().unwrap();
        assert_eq!(active.name(), "settings.json");
        assert!(active.dirty);
    });
    v.dispatch_action(crate::actions::RestartServerWithMoreMemory);
    v.run_until_parked();
    let error = owner.read_with(&v, |view, _| {
        let error = view.out_of_memory_tooltip().expect("settings write error");
        assert!(error.contains("Save settings.json first"));
        assert_eq!(view.language_server_process_id(), pid);
        assert!(!view.lsp_restart_running);
        assert!(!view.tooltips.has_target("typescript-memory-notice"));
        error.to_owned()
    });
    assert_eq!(fixture.pids(), pids);

    v.update(|window, cx| {
        owner.update(cx, |view, cx| view.switch_document(typescript, window, cx));
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.tooltips.content_for("typescript-memory-notice"),
            Some(Content::Text(error)),
        );
    });
    let notice = v.debug_bounds("typescript-out-of-memory").unwrap();
    v.simulate_mouse_move(notice.center(), None, gpui::Modifiers::default());
    v.run_until_parked();
    assert!(v.debug_bounds("tooltip-panel").is_some());
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn an_out_of_memory_stop_shows_a_lasting_notice_with_the_limit(cx: &mut TestAppContext) {
    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    abort_heap(&fixture, &owner, &mut v);
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.out_of_memory_message().as_deref(),
            Some("TypeScript ran out of memory (4096 MB)"),
        );
        assert_eq!(view.next_server_memory_limit(), Some(6144));
    });
    assert!(v.debug_bounds("typescript-out-of-memory").is_some());
    assert!(v.debug_bounds("restart-server-with-more-memory").is_some());
    assert!(v.debug_bounds("status-typescript-version").is_none());
    assert!(v.debug_bounds("status-typescript-memory").is_none());
    assert_eq!(initialization_options(&fixture).len(), 1);
    let trace = std::fs::read_to_string(fixture.environment.log.as_ref().unwrap()).unwrap();
    assert!(trace.contains("FATAL ERROR: Reached heap limit"));
    assert!(trace.contains("out_of_memory=true"));
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn the_notice_stays_after_timers_run(cx: &mut TestAppContext) {
    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    abort_heap(&fixture, &owner, &mut v);
    v.executor()
        .advance_clock(std::time::Duration::from_secs(30));
    v.run_until_parked();
    assert!(v.debug_bounds("typescript-out-of-memory").is_some());
    assert!(v.debug_bounds("restart-server-with-more-memory").is_some());
    assert_eq!(initialization_options(&fixture).len(), 1);
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn clicking_the_button_writes_the_next_limit_and_restarts_with_it(cx: &mut TestAppContext) {
    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    abort_heap(&fixture, &owner, &mut v);
    click_status(&mut v, "restart-server-with-more-memory");
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    assert_eq!(
        initialization_options(&fixture)
            .iter()
            .map(|options| options["maxTsServerMemory"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [4096, 6144],
    );
    let updated = std::fs::read_to_string(fixture.temp.path().join("settings.json")).unwrap();
    assert_eq!(updated, INITIAL_SETTINGS.replace("4096", "6144"));
    assert!(v.debug_bounds("typescript-out-of-memory").is_none());
    owner.read_with(&v, |view, _| assert!(view.menu.is_none()));
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn pressing_enter_in_the_editor_during_the_notice_changes_nothing(cx: &mut TestAppContext) {
    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    abort_heap(&fixture, &owner, &mut v);
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let buffer = view.documents.active().unwrap().buffer.as_ref().unwrap();
        assert_eq!(
            buffer.serialize().replace('\n', ""),
            "export const value = 1;"
        );
        assert_eq!(
            buffer.serialize().matches('\n').count(),
            1,
            "Enter must reach the editor"
        );
        assert_eq!(view.settings.typescript_max_memory, 4096);
        assert!(view.out_of_memory_message().is_some());
    });
    assert_eq!(initialization_options(&fixture).len(), 1);
    assert_eq!(
        std::fs::read_to_string(fixture.temp.path().join("settings.json")).unwrap(),
        INITIAL_SETTINGS,
    );
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn an_out_of_memory_event_leaves_an_open_close_dialog_and_its_targets_intact(
    cx: &mut TestAppContext,
) {
    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    v.simulate_input("// dirty");
    v.run_until_parked();
    let (title, targets) = owner.update(&mut v, |view, cx| {
        view.request_close_targets(vec![view.documents.active.unwrap()], cx);
        (
            view.dialog.as_ref().unwrap().title.clone(),
            view.close_targets.clone().unwrap(),
        )
    });
    abort_heap(&fixture, &owner, &mut v);
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dialog.as_ref().unwrap().title, title);
        assert_eq!(view.close_targets.as_ref(), Some(&targets));
        assert!(view.out_of_memory_message().is_some());
    });
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn restart_with_the_same_limit_clears_the_notice(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;

    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    abort_heap(&fixture, &owner, &mut v);
    click_status(&mut v, "typescript-out-of-memory");
    owner.read_with(&v, |view, _| {
        let rows = &view.menu.as_ref().expect("OOM menu").state.levels[0].rows;
        assert_eq!(rows[0].action, Some(ActionId::RestartServerWithMoreMemory));
        assert_eq!(rows[1].action, Some(ActionId::RestartLanguageServer));
        assert!(rows[0].enabled && rows[1].enabled);
    });
    click_status(&mut v, "menu-row-0-1");
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    assert!(v.debug_bounds("typescript-out-of-memory").is_none());
    assert_eq!(
        initialization_options(&fixture)[1]["maxTsServerMemory"],
        4096
    );
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn at_the_largest_limit_the_button_is_replaced_by_text(cx: &mut TestAppContext) {
    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    owner.update(&mut v, |view, _| {
        view.server_memory.physical_mb = Some(8192)
    });
    abort_heap(&fixture, &owner, &mut v);
    assert!(v.debug_bounds("typescript-memory-at-cap").is_some());
    assert!(v.debug_bounds("restart-server-with-more-memory").is_none());
    owner.read_with(&v, |view, _| {
        assert!(!view.action_context().server_out_of_memory)
    });
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn an_environment_override_hides_the_button(cx: &mut TestAppContext) {
    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    owner.update(&mut v, |view, _| {
        view.server_memory.override_mb = Some(4096)
    });
    abort_heap(&fixture, &owner, &mut v);
    assert!(v.debug_bounds("typescript-memory-fixed").is_some());
    assert!(v.debug_bounds("restart-server-with-more-memory").is_none());
    owner.read_with(&v, |view, _| {
        assert!(!view.action_context().server_out_of_memory)
    });
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn a_memory_restart_leaves_no_process_of_the_old_group(cx: &mut TestAppContext) {
    use crate::state::lsp::tests::process_group_alive;

    let fixture = oom_fixture();
    std::fs::write(super::restart_marker(&fixture, "spawn-child"), "").unwrap();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    let old = fixture.pids()[0];
    let child: i32 = std::fs::read_to_string(super::restart_marker(&fixture, "child"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::getpgid(child) }, old);
    assert!(process_group_alive(old));
    abort_heap(&fixture, &owner, &mut v);
    v.dispatch_action(crate::actions::RestartServerWithMoreMemory);
    wait_owner(&owner, &mut v, |view| view.lsp_status.typescript.is_some());
    let replacement =
        owner.read_with(&v, |view, _| view.language_server_process_id().unwrap()) as libc::pid_t;
    let pids = fixture.pids();
    assert_eq!(pids.len(), 2);
    assert_ne!(old, replacement);
    assert!(pids.contains(&old) && pids.contains(&replacement));
    assert_eq!(unsafe { libc::killpg(old, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
    assert!(process_group_alive(replacement));
    assert_eq!(
        initialization_options(&fixture)[1]["maxTsServerMemory"],
        6144
    );
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn a_memory_write_reloads_an_open_settings_tab(cx: &mut TestAppContext) {
    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    abort_heap(&fixture, &owner, &mut v);
    owner.update(&mut v, |view, cx| {
        view.open_document(fixture.temp.path().join("settings.json"), cx)
    });
    v.run_until_parked();
    v.dispatch_action(crate::actions::RestartServerWithMoreMemory);
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(!doc.dirty);
        assert_eq!(
            doc.buffer.as_ref().unwrap().serialize(),
            INITIAL_SETTINGS.replace("4096", "6144")
        );
        assert_eq!(view.settings.typescript_max_memory, 6144);
    });
    shutdown(&owner, &mut v);
}

#[gpui::test]
fn a_settings_file_changed_on_disk_is_not_overwritten_and_nothing_restarts(
    cx: &mut TestAppContext,
) {
    let fixture = oom_fixture();
    let (owner, mut v) = ready_for_oom(cx, &fixture);
    abort_heap(&fixture, &owner, &mut v);
    let epoch = owner.update(&mut v, |view, _| {
        view.test_before_settings_publish =
            Some(|path| std::fs::write(path, EXTERNAL_SETTINGS).unwrap());
        view.lsp_epoch
    });
    click_status(&mut v, "restart-server-with-more-memory");
    assert_eq!(
        std::fs::read_to_string(fixture.temp.path().join("settings.json")).unwrap(),
        EXTERNAL_SETTINGS,
    );
    assert_eq!(initialization_options(&fixture).len(), 1);
    assert!(v.debug_bounds("restart-server-with-more-memory").is_some());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.lsp_epoch, epoch);
        assert!(
            view.out_of_memory_tooltip()
                .unwrap()
                .contains("settings.json changed on disk")
        );
        assert!(view.dialog.is_none());
    });
    shutdown(&owner, &mut v);
}
