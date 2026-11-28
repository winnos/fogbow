use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};

use crate::{
    actions,
    attach_picker::{items, ranked},
    debug_tests::{launch, node_fixture},
    foundation::Foundation,
    state::{
        actions::ActionId,
        debug::{DebugCommand, LaunchKind, Phase},
    },
};

#[test]
fn the_typed_row_is_pinned_first_for_every_query() {
    for query in ["", "9330", "localhost:9555", "server"] {
        assert_eq!(ranked(&[], query)[0].index, 0, "{query:?}");
    }
}

#[test]
fn an_empty_query_offers_the_default_port() {
    let items = items(&[], "");
    assert_eq!(items[0].text, "Attach to 127.0.0.1:9229");
    assert!(items[0].enabled);
}

#[test]
fn a_typed_port_or_host_port_fills_the_typed_row() {
    for (query, address) in [
        ("9330", "127.0.0.1:9330"),
        ("localhost:9330", "127.0.0.1:9330"),
        ("[::1]:9330", "[::1]:9330"),
    ] {
        let items = items(&[], query);
        assert_eq!(items[0].text, format!("Attach to {address}"));
        assert!(items[0].enabled);
    }
}

#[test]
fn an_unparsable_query_disables_the_typed_row() {
    let items = items(&[], "server");
    assert_eq!(items[0].text, "Attach to host:port — type an address");
    assert!(!items[0].enabled);
}

fn dispatch_attach(visual: &mut VisualTestContext) {
    visual.update(|window, cx| window.dispatch_action(actions::action(ActionId::DebugAttach), cx));
    visual.run_until_parked();
}

fn open(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.open_attach_picker_with(Some(Vec::new()), window, cx);
        });
    });
    visual.run_until_parked();
}

fn assert_attach(owner: &Entity<Foundation>, visual: &VisualTestContext, port: u16) {
    owner.read_with(visual, |view, _| {
        assert!(view.popup.is_none());
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!(
                "expected one attach request, got {:?}",
                view.debug_commands()
            );
        };
        assert_eq!(
            request.target,
            LaunchKind::Attach {
                host: "127.0.0.1".into(),
                port,
            }
        );
    });
}

#[gpui::test]
fn the_attach_action_opens_the_picker_with_the_default_target(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    dispatch_attach(&mut visual);
    owner.read_with(&visual, |view, _| {
        let state = &view.popup.as_ref().unwrap().state;
        assert_eq!(state.items[0].text, "Attach to 127.0.0.1:9229");
        assert_eq!(state.selected, Some(0));
    });
    assert!(visual.debug_bounds("picker-input").is_some());
}

#[gpui::test]
fn enter_on_the_typed_row_starts_an_attach_to_that_target(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    visual.simulate_keystrokes("enter");
    assert_attach(&owner, &visual, 9229);
}

#[gpui::test]
fn typing_a_port_then_enter_attaches_to_loopback_on_that_port(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    visual.simulate_input("9444");
    visual.simulate_keystrokes("enter");
    assert_attach(&owner, &visual, 9444);
}

#[gpui::test]
fn the_attach_action_is_disabled_while_a_session_is_live(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    dispatch_attach(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(
            !ActionId::DebugAttach
                .spec()
                .enabled(&view.action_context(), true)
        );
        assert!(view.popup.is_none());
        assert_eq!(view.debug_commands().len(), 1);
    });
}

#[gpui::test]
fn the_attach_action_reports_an_untrusted_folder(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, false);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    dispatch_attach(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.popup.is_none());
        assert!(view.debug_commands().is_empty());
        assert_eq!(
            view.debug.controller.failure.as_deref(),
            Some(crate::npm_scripts::TRUST_NOTICE)
        );
    });
    assert!(visual.debug_bounds("debug-status").is_some());
}

#[gpui::test]
fn the_attach_action_reports_an_ending_session(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let owner = fixture.view(cx);
    owner.update(cx, |view, cx| {
        view.debug.controller.phase = Phase::Ending;
        cx.notify();
    });
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.run_until_parked();
    dispatch_attach(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.popup.is_none());
        assert_eq!(
            view.debug.controller.failure.as_deref(),
            Some("A debug session is already active")
        );
    });
    assert!(visual.debug_bounds("debug-status").is_some());
}

#[gpui::test]
fn an_attach_refused_after_the_picker_closes_shows_its_reason(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    owner.update(&mut visual, |view, _| {
        view.debug.controller.phase = Phase::Ending
    });
    visual.simulate_keystrokes("enter");
    owner.read_with(&visual, |view, _| {
        assert!(view.popup.is_none());
        assert!(view.debug_commands().is_empty());
        assert_eq!(
            view.debug.controller.failure.as_deref(),
            Some("A debug session is already active")
        );
    });
    assert!(visual.debug_bounds("debug-status").is_some());
}

fn mark(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        });
    });
    visual.run_until_parked();
}

#[gpui::test]
fn the_attach_picker_query_shows_telex_marked_text(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    mark(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.popup.as_ref().unwrap().state.query(), "tiếng");
        assert!(view.line_input.as_ref().unwrap().composition().is_some());
        let bounds = view.input.line_bounds.unwrap();
        assert!(bounds.size.width > gpui::Pixels::default());
    });
}

fn assert_composing_key(cx: &mut TestAppContext, key: &str, expected_text: &str) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    mark(&owner, &mut visual);
    visual.simulate_keystrokes(key);
    owner.read_with(&visual, |view, _| {
        assert!(view.popup.is_some());
        let input = view.line_input.as_ref().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.text(), expected_text);
        assert_eq!(view.popup.as_ref().unwrap().state.query(), expected_text);
        assert!(view.debug_commands().is_empty());
    });
}

#[gpui::test]
fn enter_while_composing_in_the_attach_picker_commits_the_mark_and_does_not_attach(
    cx: &mut TestAppContext,
) {
    assert_composing_key(cx, "enter", "tiếng");
}

#[gpui::test]
fn tab_while_composing_in_the_attach_picker_commits_the_mark(cx: &mut TestAppContext) {
    assert_composing_key(cx, "tab", "tiếng");
}

#[gpui::test]
fn escape_while_composing_in_the_attach_picker_clears_the_mark_and_keeps_the_picker(
    cx: &mut TestAppContext,
) {
    assert_composing_key(cx, "escape", "");
}

#[gpui::test]
fn escape_without_a_mark_closes_the_attach_picker(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    visual.simulate_keystrokes("escape");
    owner.read_with(&visual, |view, _| {
        assert!(view.popup.is_none() && view.editor_focused());
        assert!(view.debug_commands().is_empty());
    });
}
