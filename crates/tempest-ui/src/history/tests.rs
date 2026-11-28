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

fn open_other(owner: &Entity<Foundation>, v: &mut VisualTestContext, temp: &tempfile::TempDir) {
    let path = temp.path().join("other.ts");
    std::fs::write(&path, "other").unwrap();
    owner.update(v, |s, cx| s.open_document(path, cx));
    v.run_until_parked();
}
#[gpui::test]
fn last_edit_location_returns_from_another_file(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = crate::input::tests::setup(cx, b"abc");
    v.simulate_input("x");
    open_other(&owner, &mut v, &temp);
    v.simulate_keystrokes("shift-cmd-backspace");
    v.run_until_parked();
    owner.read_with(&v, |s, _| {
        let d = s.documents.active().unwrap();
        assert_eq!(d.name(), "a.ts");
        assert_eq!(d.selections.selections[0].head, 1);
    });
}
#[gpui::test]
fn second_press_goes_to_the_edit_before(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = crate::input::tests::setup(cx, b"a");
    v.simulate_input("x");
    open_other(&owner, &mut v, &temp);
    v.simulate_input("y");
    v.simulate_keystrokes("end shift-cmd-backspace");
    owner.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().name(), "other.ts")
    });
    assert_eq!(crate::input::tests::state(&owner, &v).1.head, 1);
    v.simulate_keystrokes("shift-cmd-backspace");
    v.run_until_parked();
    owner.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().name(), "a.ts")
    });
    assert_eq!(crate::input::tests::state(&owner, &v).1.head, 1);
    v.simulate_keystrokes("shift-cmd-backspace");
    assert_eq!(crate::input::tests::state(&owner, &v).0, "xa");
}
#[gpui::test]
fn last_edit_location_reopens_a_closed_file(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = crate::input::tests::setup(cx, b"abc");
    v.simulate_input("x");
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    let id = owner.read_with(&v, |s, _| s.documents.active.unwrap());
    open_other(&owner, &mut v, &temp);
    owner.update(&mut v, |s, cx| s.close_document(id, cx));
    v.run_until_parked();
    v.simulate_keystrokes("shift-cmd-backspace");
    v.run_until_parked();
    owner.read_with(&v, |s, _| {
        let d = s.documents.active().unwrap();
        assert_eq!(d.name(), "a.ts");
        assert_ne!(d.id, id);
    });
    assert_eq!(
        crate::input::tests::state(&owner, &v),
        ("xabc".into(), tempest_text::Selection::caret(1))
    );
}
#[gpui::test]
fn back_returns_to_where_the_jump_started(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = crate::input::tests::setup(cx, b"abc");
    v.simulate_input("x");
    open_other(&owner, &mut v, &temp);
    v.simulate_keystrokes("end");
    v.simulate_keystrokes("shift-cmd-backspace cmd-[");
    v.run_until_parked();
    owner.read_with(&v, |s, _| {
        assert_eq!(s.documents.active().unwrap().name(), "other.ts")
    });
    assert_eq!(crate::input::tests::state(&owner, &v).1.head, 5);
}
#[gpui::test]
fn action_is_disabled_before_the_first_edit(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"abc");
    owner.read_with(&v, |s, _| {
        assert!(
            !ActionId::LastEditLocation
                .spec()
                .enabled(&s.action_context(), true)
        )
    });
    v.simulate_keystrokes("end shift-cmd-backspace");
    assert_eq!(crate::input::tests::state(&owner, &v).0, "abc");
    v.simulate_input("x");
    v.run_until_parked();
    owner.read_with(&v, |s, _| {
        assert!(
            ActionId::LastEditLocation
                .spec()
                .enabled(&s.action_context(), true)
        )
    });
}
#[gpui::test]
fn shift_cmd_backspace_jumps_and_deletes_nothing(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"abc");
    v.simulate_input("x");
    v.simulate_keystrokes("end shift-cmd-backspace");
    assert_eq!(
        crate::input::tests::state(&owner, &v),
        ("xabc".into(), tempest_text::Selection::caret(1))
    );
}
#[gpui::test]
fn last_edit_location_can_reopen_when_every_tab_is_closed(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"abc");
    v.simulate_input("x");
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    let id = owner.read_with(&v, |s, _| s.documents.active.unwrap());
    owner.update(&mut v, |s, cx| s.close_document(id, cx));
    v.run_until_parked();
    v.simulate_keystrokes("shift-cmd-backspace");
    v.run_until_parked();
    assert_eq!(crate::input::tests::state(&owner, &v).0, "xabc");
}
#[gpui::test]
fn edits_shift_older_locations_and_reset_the_edit_walk(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, "x\n".repeat(20).as_bytes());
    v.simulate_keystrokes("cmd-down");
    v.simulate_input("y");
    v.simulate_keystrokes("cmd-up");
    v.simulate_input("z");
    v.simulate_keystrokes("shift-cmd-backspace shift-cmd-backspace");
    assert_eq!(crate::input::tests::state(&owner, &v).1.head, 42);
    v.simulate_keystrokes("cmd-up");
    v.simulate_input("q");
    v.simulate_keystrokes("cmd-down shift-cmd-backspace");
    assert_eq!(crate::input::tests::state(&owner, &v).1.head, 1);
}
#[gpui::test]
fn last_edit_tracks_the_primary_of_a_multi_caret_transaction(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"\n\n");
    v.simulate_keystrokes("alt-cmd-down alt-cmd-down");
    v.simulate_input("x");
    v.simulate_keystrokes("cmd-up shift-cmd-backspace");
    assert_eq!(
        crate::input::tests::state(&owner, &v),
        ("x\nx\nx".into(), tempest_text::Selection::caret(5))
    );
}
#[gpui::test]
fn last_edit_after_the_text_around_it_was_deleted_lands_where_it_was(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, "x\n".repeat(20).as_bytes());
    v.simulate_keystrokes("cmd-down");
    v.simulate_input("y");
    // Delete lines 2..=20 (the edit location among them) from far away: the edit
    // location collapses onto the deletion, and the walk still lands inside the text.
    owner.update(&mut v, |s, cx| {
        s.select_at(2, false, false, cx);
        s.select_at(41, true, false, cx);
    });
    v.run_until_parked();
    v.simulate_keystrokes("backspace cmd-up shift-cmd-backspace");
    let (text, caret) = crate::input::tests::state(&owner, &v);
    assert_eq!(text, "x\n");
    assert_eq!(caret, tempest_text::Selection::caret(2));
}
#[gpui::test]
fn last_edit_in_a_closed_file_that_shrank_on_disk_stays_inside_the_text(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = crate::input::tests::setup(cx, "x\n".repeat(20).as_bytes());
    v.simulate_keystrokes("cmd-down");
    v.simulate_input("y");
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    let id = owner.read_with(&v, |s, _| s.documents.active.unwrap());
    owner.update(&mut v, |s, cx| s.close_document(id, cx));
    v.run_until_parked();
    std::fs::write(temp.path().join("a.ts"), "ab").unwrap();
    v.simulate_keystrokes("shift-cmd-backspace");
    v.run_until_parked();
    assert_eq!(
        crate::input::tests::state(&owner, &v),
        ("ab".into(), tempest_text::Selection::caret(2))
    );
}

#[gpui::test]
fn recent_locations_record_the_latest_caret_when_switching_tabs(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = crate::input::tests::setup(cx, b"abc");
    let first = owner.read_with(&v, |view, _| view.documents.active.unwrap());
    open_other(&owner, &mut v, &temp);
    let other = owner.read_with(&v, |view, _| view.documents.active.unwrap());
    v.update(|window, app| owner.update(app, |view, cx| view.switch_document(first, window, cx)));
    v.run_until_parked();
    v.simulate_keystrokes("end");
    v.run_until_parked();
    let left = owner.read_with(&v, |view, _| Location::active(&view.documents).unwrap());
    assert_eq!(left.byte, 3);
    v.update(|window, app| owner.update(app, |view, cx| view.switch_document(other, window, cx)));
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active, Some(other));
        let recorded = view.history.recent().last().unwrap();
        assert_eq!(recorded.location, left);
        assert!(!recorded.changed);
        assert!(view.history.target(Direction::Back).is_none());
    });
}

#[gpui::test]
fn recent_locations_record_the_previous_caret_when_opening_from_project_tree(
    cx: &mut TestAppContext,
) {
    let (temp, owner, mut v) = crate::input::tests::setup(cx, b"abc");
    std::fs::write(temp.path().join("b.ts"), "next file").unwrap();
    owner.update(&mut v, |view, cx| {
        view.open_project(temp.path().to_owned(), cx)
    });
    v.run_until_parked();
    v.simulate_keystrokes("end");
    v.run_until_parked();
    let left = owner.read_with(&v, |view, _| Location::active(&view.documents).unwrap());
    assert_eq!(left.byte, 3);
    let row = v.debug_bounds("tree-row-1").unwrap();
    v.simulate_click(row.center(), gpui::Modifiers::default());
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().name(), "b.ts");
        assert_eq!(view.history.recent().len(), 1);
        assert_eq!(view.history.recent()[0].location, left);
        assert!(!view.history.recent()[0].changed);
    });
}

#[gpui::test]
fn navigate_to_location_reopens_a_closed_file_and_records_one_jump(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = crate::input::tests::setup(cx, b"abc");
    let path = temp.path().join("node_modules/pkg/index.d.ts");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "😀target").unwrap();
    let target = Location {
        key: tempest_project::DocumentKey::new(path).unwrap(),
        byte: 4,
    };
    v.simulate_keystrokes("end");
    v.run_until_parked();
    let origin = owner.read_with(&v, |view, _| Location::active(&view.documents).unwrap());
    owner.update(&mut v, |view, cx| {
        view.navigate_to_location(target.clone(), cx)
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(Location::active(&view.documents), Some(target.clone()));
        assert!(view.documents.active().unwrap().read_only_reason.is_some());
        assert_eq!(view.documents.tabs.len(), 2);
        assert_eq!(view.history.target(Direction::Back), Some(&origin));
        assert_eq!(view.history.recent().last().unwrap().location, target);
    });
    v.simulate_keystrokes("cmd-[");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(Location::active(&view.documents), Some(origin));
        assert!(view.history.target(Direction::Back).is_none());
        assert_eq!(view.history.target(Direction::Forward), Some(&target));
    });
}

#[gpui::test]
fn navigate_to_location_leaves_the_last_edit_walk_where_it_was(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, "x\n".repeat(20).as_bytes());
    for byte in [2, 16, 30] {
        owner.update(&mut v, |view, cx| view.select_at(byte, false, false, cx));
        v.simulate_input("y");
        v.run_until_parked();
    }
    v.simulate_keystrokes("shift-cmd-backspace");
    v.run_until_parked();
    owner.update(&mut v, |view, cx| {
        let edit = view.history.edit_target().unwrap().clone();
        assert_eq!(edit.byte, 17);
        view.navigate_to_location(
            Location {
                key: edit.key.clone(),
                byte: 0,
            },
            cx,
        );
        assert_eq!(view.history.edit_target(), Some(&edit));
        assert_eq!(Location::active(&view.documents).unwrap().byte, 0);
    });
    v.simulate_keystrokes("shift-cmd-backspace");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(Location::active(&view.documents).unwrap().byte, 17);
    });
}
