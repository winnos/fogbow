use super::*;
use crate::{state::theme::Appearance, theme_adapter::ThemeAdapter};
use gpui::{Entity, TestAppContext, VisualTestContext};
fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let temp = tempfile::Builder::new()
        .prefix("Dự án thử ")
        .tempdir()
        .unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
    for (file, text) in [
        ("a.ts", "😀origin\n"),
        ("node_modules/pkg/index.d.ts", "😀target\n"),
        ("b.ts", "other\n"),
    ] {
        std::fs::write(root.join(file), text).unwrap();
    }
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
        app.bind_keys(crate::actions::key_bindings(app));
    });
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.open_project(root.clone(), cx);
        view.open_document(root.join("a.ts"), cx);
        view.focus_editor(window, cx);
        view
    });
    cx.run_until_parked();
    let owner = window.root(cx).unwrap();
    let mut v = VisualTestContext::from_window(window.into(), cx);
    owner.update(&mut v, |view, cx| {
        view.select_at(4, false, false, cx);
        let opened = tempest_project::open_file(root.join("node_modules/pkg/index.d.ts")).unwrap();
        let target = crate::state::lsp::DefinitionTarget {
            key: opened.disk.key().clone(),
            position: tempest_lsp::sync::Position {
                line: 0,
                character: 2,
            },
            encoding: tempest_lsp::lifecycle::Encoding::Utf16,
        };
        // Apply a response at the same public state boundary used by the framed
        // integration test; history itself must work without a running server.
        let origin = Location::active(&view.documents).unwrap();
        let id = view
            .documents
            .activate_navigation(&target.key, Some(opened))
            .unwrap();
        let buffer = view.documents.get(id).unwrap().buffer.as_ref().unwrap();
        let byte = target.encoding.byte(buffer, target.position);
        view.history.jumped(
            origin,
            Location {
                key: target.key,
                byte,
            },
        );
        view.place_navigation(id, byte, cx);
    });
    v.run_until_parked();
    (temp, owner, v)
}
#[gpui::test]
fn shortcuts_and_titlebar_buttons_share_history_and_restore_exact_offsets(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx);
    owner.read_with(&v, |view, _| {
        assert!(ActionId::Back.spec().enabled(&view.action_context(), true));
        assert!(
            !ActionId::Forward
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    v.update(|window, app| {
        assert!(window.is_action_available(crate::actions::action(ActionId::Back).as_ref(), app));
        assert!(
            !window.is_action_available(crate::actions::action(ActionId::Forward).as_ref(), app)
        );
    });
    v.simulate_keystrokes("cmd-[");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.name(), "a.ts");
        assert_eq!(doc.selections.selections[0].head, 4);
    });
    let forward = v.debug_bounds("Forward").unwrap();
    v.simulate_mouse_down(
        forward.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    v.simulate_mouse_up(
        forward.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.name(), "index.d.ts");
        assert_eq!(doc.selections.selections[0].head, 4);
    });
    let back = v.debug_bounds("Back").unwrap();
    v.simulate_mouse_down(
        back.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    v.simulate_mouse_up(
        back.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    v.run_until_parked();
    v.simulate_keystrokes("cmd-]");
    v.run_until_parked();
    owner.update(&mut v, |view, cx| {
        assert_eq!(view.documents.active().unwrap().name(), "index.d.ts");
        assert!(!crate::actions::enabled(
            ActionId::Forward,
            &view.action_context(),
            cx
        ));
        assert_eq!(view.documents.tabs.len(), 2);
    });
}
#[gpui::test]
fn reopened_node_modules_target_is_read_only(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx);
    let id = owner.read_with(&v, |view, _| view.documents.active.unwrap());
    v.simulate_keystrokes("cmd-[");
    v.run_until_parked();
    owner.update(&mut v, |view, cx| view.close_document(id, cx));
    v.run_until_parked();
    v.simulate_keystrokes("cmd-]");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_ne!(doc.id, id);
        assert_eq!(doc.name(), "index.d.ts");
        assert_eq!(doc.selections.selections[0].head, 4);
        assert!(doc.read_only_reason.is_some());
    });
    // Closing every tab still leaves a location stack that can reopen Back.
    for id in owner.read_with(&v, |view, _| view.open_document_ids()) {
        owner.update(&mut v, |view, cx| view.close_document(id, cx));
    }
    v.run_until_parked();
    v.simulate_keystrokes("cmd-[");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().name(), "a.ts")
    });
}
#[gpui::test]
fn failed_history_read_preserves_the_stack_and_new_jumps_clear_forward(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx);
    let target = owner.read_with(&v, |view, _| Location::active(&view.documents).unwrap());
    let id = owner.read_with(&v, |view, _| view.documents.active.unwrap());
    v.simulate_keystrokes("cmd-[");
    v.run_until_parked();
    owner.update(&mut v, |view, cx| view.close_document(id, cx));
    std::fs::remove_file(target.key.path()).unwrap();
    v.run_until_parked();
    v.simulate_keystrokes("cmd-]");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().name(), "a.ts");
        assert!(view.dialog.is_some());
        assert_eq!(view.history.target(Direction::Forward), Some(&target));
        assert_eq!(view.documents.tabs.len(), 1);
    });
    owner.update(&mut v, |view, cx| {
        view.dialog = None;
        let origin = Location::active(&view.documents).unwrap();
        let opened = tempest_project::open_file(temp.path().join("b.ts")).unwrap();
        let key = opened.disk.key().clone();
        let id = view
            .documents
            .activate_navigation(&key, Some(opened))
            .unwrap();
        view.history.jumped(origin, Location { key, byte: 0 });
        view.place_navigation(id, 0, cx);
        assert!(view.history.target(Direction::Forward).is_none());
    });
}

#[gpui::test]
fn enabled_navigation_hover_has_fill_and_disabled_navigation_has_none_in_both_themes(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut v) = setup(cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        v.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
        owner.update(&mut v, |_, cx| cx.notify());
        v.run_until_parked();
        for (name, enabled) in [("Back", true), ("Forward", false)] {
            let bounds = v.debug_bounds(name).unwrap();
            v.simulate_mouse_move(bounds.center(), None, gpui::Modifiers::default());
            v.run_until_parked();
            v.update(|window, app| {
                let a = app.global::<ThemeAdapter>();
                let expected = window
                    .pixel_snap_bounds(bounds)
                    .scale(window.scale_factor());
                let filled = window.painted_quads().iter().any(|quad| {
                    quad.bounds == expected
                        && quad.background
                            == crate::theme_adapter::color(a.theme.color.fill_hover).into()
                });
                assert_eq!(filled, enabled, "{name} hover in {appearance:?}");
            });
        }
    }
}
#[gpui::test]
fn stale_history_completion_cannot_yank_the_view_or_consume_a_stack_entry(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx);
    owner.update(&mut v, |view, cx| {
        let target = view.history.target(Direction::Back).unwrap().clone();
        let current = Location::active(&view.documents);
        let request = view.navigation.checkpoint(&view.documents, 0);
        view.select_at(0, false, false, cx);
        view.finish_history(Direction::Back, request, current, target.clone(), None, cx);
        assert_eq!(view.documents.active().unwrap().name(), "index.d.ts");
        assert_eq!(view.history.target(Direction::Back), Some(&target));
    });
}

#[gpui::test]
fn forward_preserves_closed_active_target_after_close_then_back(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx);
    let target = owner.read_with(&v, |view, _| Location::active(&view.documents).unwrap());
    v.simulate_keystrokes("cmd-w");
    v.run_until_parked();
    v.simulate_keystrokes("cmd-[");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.history.target(Direction::Forward), Some(&target))
    });
    v.simulate_keystrokes("cmd-]");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(Location::active(&view.documents), Some(target));
        assert!(view.documents.active().unwrap().read_only_reason.is_some());
        assert_eq!(view.documents.tabs.len(), 2);
    });
}

#[gpui::test]
fn history_locations_follow_edits_before_the_saved_origin(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx);
    owner.update(&mut v, |view, cx| {
        let origin = view.history.target(Direction::Back).unwrap().key.clone();
        let id = view
            .documents
            .tabs
            .iter()
            .find(|doc| doc.key() == Some(&origin))
            .unwrap()
            .id;
        view.documents.switch(id);
        view.select_at(0, false, false, cx);
        view.edit(
            tempest_text::EditCommand::Insert("prefix\n"),
            tempest_text::EditKind::Isolated,
            cx,
        );
    });
    v.simulate_keystrokes("cmd-[");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0].head,
            11
        )
    });
}
