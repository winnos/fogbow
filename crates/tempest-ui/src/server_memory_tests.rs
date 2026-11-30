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
    use tempest_lsp::lifecycle::State;

    let fixture = tempfile::tempdir().unwrap();
    let mut work = crate::refactor_test_support::Workbench::new(fixture.path(), cx);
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

#[cfg(target_os = "macos")]
#[gpui::test]
fn a_memory_event_before_version_keeps_the_server_ready(cx: &mut TestAppContext) {
    use crate::state::lsp::{Event, tests::memory_events};
    use tempest_lsp::lifecycle::State;

    let fixture = tempfile::tempdir().unwrap();
    let trust = tempfile::tempdir().unwrap();
    let mut work = crate::refactor_test_support::Workbench::new(fixture.path(), cx);
    work.update(|view, _, cx| view.begin_folder_trust(trust.path().to_owned(), cx));
    work.settle();
    work.update(|view, _, cx| view.answer_folder_trust(true, cx));
    work.settle();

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
    work.update(|view, _, cx| {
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
    work.settle();
    assert!(work.bounds("status-typescript-version").is_some());
    assert!(work.bounds("status-ready-dot").is_some());
}
