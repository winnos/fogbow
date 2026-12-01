use crate::{foundation::Foundation, input::tests::setup, state::actions::ActionId};
use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use tempest_text::{Change, EditKind, SelectionSet, Transaction};

fn tabs(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let (temp, owner, mut v) = setup(cx, b"a.ts");
    for name in ["b.ts", "c.ts"] {
        let path = temp.path().join(name);
        std::fs::write(&path, name).unwrap();
        owner.update(&mut v, |view, cx| view.open_document(path, cx));
        v.run_until_parked();
    }
    owner.update(&mut v, |view, _| {
        for id in [1, 3] {
            let doc = view.documents.get_mut(id).unwrap();
            doc.apply(
                &Transaction::new(
                    vec![Change::new(0..0, "x")],
                    SelectionSet::caret(0),
                    SelectionSet::caret(1),
                ),
                EditKind::Isolated,
                std::time::Duration::ZERO,
            )
            .unwrap();
        }
    });
    v.run_until_parked();
    (temp, owner, v)
}
fn menu(v: &mut VisualTestContext, id: u64) {
    let tab = v
        .debug_bounds(["document-tab-1", "document-tab-2", "document-tab-3"][(id - 1) as usize])
        .unwrap();
    v.simulate_mouse_down(tab.center(), MouseButton::Right, Modifiers::default());
    v.run_until_parked();
    assert!(v.debug_bounds("menu-panel-0").is_some(), "tab menu missing");
}
fn row(v: &mut VisualTestContext, index: usize) {
    let bounds = v
        .debug_bounds(
            [
                "menu-row-0-0",
                "menu-row-0-1",
                "menu-row-0-2",
                "menu-row-0-3",
                "menu-row-0-4",
            ][index],
        )
        .unwrap();
    v.simulate_click(bounds.center(), Modifiers::default());
    v.run_until_parked();
}
#[gpui::test]
fn tab_menu_acts_on_the_clicked_tab_not_the_active_one(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = tabs(cx);
    for control in [false, true] {
        let tab = v.debug_bounds("document-tab-2").unwrap();
        v.simulate_mouse_down(
            tab.center(),
            if control {
                MouseButton::Left
            } else {
                MouseButton::Right
            },
            Modifiers {
                control,
                ..Default::default()
            },
        );
        v.simulate_mouse_up(
            tab.center(),
            if control {
                MouseButton::Left
            } else {
                MouseButton::Right
            },
            Modifiers {
                control,
                ..Default::default()
            },
        );
        v.run_until_parked();
        assert!(v.debug_bounds("menu-panel-0").is_some());
        owner.read_with(&v, |view, _| {
            assert_eq!(view.documents.active, Some(3));
            let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
            assert_eq!(
                rows.iter().map(|r| r.action).collect::<Vec<_>>(),
                [
                    Some(ActionId::CloseTab),
                    Some(ActionId::CloseOthers),
                    Some(ActionId::CloseAll),
                    None,
                    Some(ActionId::CopyPath),
                    None,
                    Some(ActionId::SplitRight),
                    Some(ActionId::SplitDown),
                    Some(ActionId::SplitAndMoveRight),
                    Some(ActionId::SplitAndMoveDown),
                ]
            );
        });
        row(&mut v, 4);
        assert_eq!(
            v.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
            temp.path()
                .join("b.ts")
                .canonicalize()
                .unwrap()
                .to_string_lossy()
        );
        owner.read_with(&v, |view, _| assert_eq!(view.documents.active, Some(3)));
    }
    menu(&mut v, 2);
    row(&mut v, 0);
    owner.read_with(&v, |view, _| {
        assert!(view.documents.get(2).is_none());
        assert_eq!(view.documents.active, Some(3));
        assert!(view.dialog.is_none());
    });
}
#[gpui::test]
fn tab_menu_close_on_an_inactive_dirty_tab_uses_the_single_file_guard(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = tabs(cx);
    menu(&mut v, 1);
    row(&mut v, 0);
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dialog.as_ref().unwrap().document, Some(1));
        assert_eq!(view.documents.active, Some(3));
        assert_eq!(view.documents.tabs.len(), 3);
    });
    v.simulate_keystrokes("escape");
    owner.read_with(&v, |view, _| assert_eq!(view.documents.tabs.len(), 3));
}
#[gpui::test]
fn close_others_keeps_only_the_clicked_tab_after_one_discard_decision(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = tabs(cx);
    menu(&mut v, 2);
    row(&mut v, 1);
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "You have 2 unsaved files"
        );
        assert_eq!(view.documents.tabs.len(), 3);
        assert_eq!(view.documents.active, Some(3));
    });
    v.simulate_keystrokes("escape");
    owner.read_with(&v, |view, _| assert_eq!(view.documents.tabs.len(), 3));
    menu(&mut v, 2);
    row(&mut v, 1);
    v.simulate_keystrokes("cmd-d");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.open_document_ids(), [2]);
        assert_eq!(view.documents.active, Some(2));
        assert!(!view.quit_started);
    });
    for name in ["a.ts", "c.ts"] {
        assert_eq!(
            std::fs::read_to_string(temp.path().join(name)).unwrap(),
            name
        );
    }
    menu(&mut v, 2);
    owner.read_with(&v, |view, _| {
        assert!(!view.menu.as_ref().unwrap().state.levels[0].rows[1].enabled)
    });
}
#[gpui::test]
fn the_dialog_counts_and_saves_only_the_dirty_tabs_that_would_close(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = tabs(cx);
    menu(&mut v, 1);
    row(&mut v, 1);
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "You have 1 unsaved file"
        )
    });
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.open_document_ids(), [1]);
        assert!(view.documents.get(1).unwrap().dirty);
        assert!(view.save_batch.is_none());
        assert!(!view.quit_started);
    });
    assert_eq!(
        std::fs::read_to_string(temp.path().join("a.ts")).unwrap(),
        "a.ts"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("c.ts")).unwrap(),
        "xc.ts"
    );
}
#[gpui::test]
fn close_all_with_dirty_tabs_needs_one_decision_and_saves_before_closing(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = tabs(cx);
    menu(&mut v, 2);
    row(&mut v, 2);
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "You have 2 unsaved files"
        );
        assert_eq!(view.documents.tabs.len(), 3);
    });
    v.simulate_keystrokes("escape");
    owner.read_with(&v, |view, _| assert_eq!(view.documents.tabs.len(), 3));
    menu(&mut v, 2);
    row(&mut v, 2);
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.documents.tabs.is_empty());
        assert!(view.dialog.is_none());
        assert!(!view.quit_started);
        assert!(!view.lsp_shutdown_started);
    });
    for name in ["a.ts", "c.ts"] {
        assert_eq!(
            std::fs::read_to_string(temp.path().join(name)).unwrap(),
            format!("x{name}")
        );
    }
}
#[gpui::test]
fn a_failed_save_all_closes_nothing_and_conflict_resolution_does_not_resume_the_close(
    cx: &mut TestAppContext,
) {
    let (temp, owner, mut v) = tabs(cx);
    let path = temp.path().join("c.ts");
    std::fs::write(&path, "external change").unwrap();
    // Explicit mtime makes the conflict deterministic on coarse filesystems too.
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))
        .unwrap();
    menu(&mut v, 2);
    row(&mut v, 2);
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.open_document_ids(), [1, 2, 3]);
        assert!(view.dialog.as_ref().unwrap().is_conflict());
        assert!(view.save_batch.is_none());
        assert!(!view.documents.get(1).unwrap().dirty);
        assert!(view.documents.get(3).unwrap().dirty);
    });
    assert_eq!(
        std::fs::read_to_string(temp.path().join("a.ts")).unwrap(),
        "xa.ts"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "external change");
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.open_document_ids(), [1, 2, 3]);
        assert!(view.dialog.is_none());
        assert!(!view.quit_started);
    });
    assert_eq!(std::fs::read_to_string(path).unwrap(), "xc.ts");
}
#[gpui::test]
fn close_all_io_failure_keeps_clean_and_dirty_tabs_open(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let (temp, owner, mut v) = tabs(cx);
    let path = temp.path().join("c.ts");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
    menu(&mut v, 2);
    row(&mut v, 2);
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.open_document_ids(), [1, 2, 3]);
        assert_eq!(view.dialog.as_ref().unwrap().title, "Could not save file");
        assert!(!view.documents.get(1).unwrap().dirty);
        assert!(view.documents.get(3).unwrap().dirty);
        assert!(view.save_batch.is_none());
    });
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
}

#[gpui::test]
fn native_group_actions_use_the_active_tab_and_clean_groups_need_no_dialog(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut v) = tabs(cx);
    v.update(|window, cx| window.dispatch_action(Box::new(crate::actions::CloseOthers), cx));
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "You have 1 unsaved file"
        )
    });
    v.simulate_keystrokes("escape");
    owner.update(&mut v, |view, _| {
        for id in [1, 3] {
            view.documents
                .get_mut(id)
                .unwrap()
                .apply(
                    crate::state::documents::DocumentEdit::Undo,
                    EditKind::Isolated,
                    std::time::Duration::ZERO,
                )
                .unwrap();
        }
    });
    v.run_until_parked();
    v.update(|window, cx| window.dispatch_action(Box::new(crate::actions::CloseOthers), cx));
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.open_document_ids(), [3]);
        assert!(view.dialog.is_none());
    });
    v.update(|window, cx| {
        assert!(!window.is_action_available(&crate::actions::CloseOthers, cx));
        window.dispatch_action(Box::new(crate::actions::CloseAll), cx);
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.documents.tabs.is_empty());
        assert!(view.dialog.is_none());
        assert!(!view.quit_started);
    });
}

#[gpui::test]
fn the_tab_menu_lists_split_rows_and_hides_unsplit_for_one_group(cx: &mut TestAppContext) {
    use crate::actions;
    use ActionId::*;
    let (_temp, owner, mut v) = tabs(cx);
    menu(&mut v, 2);
    owner.read_with(&v, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(
            rows[6..]
                .iter()
                .map(|row| row.action.unwrap())
                .collect::<Vec<_>>(),
            [SplitRight, SplitDown, SplitAndMoveRight, SplitAndMoveDown]
        );
    });
    owner.update(&mut v, |view, cx| view.clear_menu(cx));
    v.dispatch_action(actions::SplitRight);
    let (left, right) = owner.read_with(&v, |view, _| {
        let order = view.documents.groups.order();
        (order[0], order[1])
    });
    menu(&mut v, 3);
    owner.read_with(&v, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(
            rows[6..]
                .iter()
                .map(|row| (row.action, row.enabled))
                .collect::<Vec<_>>(),
            [
                (Some(SplitRight), true),
                (Some(SplitDown), true),
                (Some(SplitAndMoveRight), false),
                (Some(SplitAndMoveDown), false),
                (Some(MoveTabToOtherSplit), true),
                (Some(Unsplit), true),
                (Some(UnsplitAll), true),
            ]
        );
        assert!(!rows[1].enabled);
    });
    owner.update(&mut v, |view, cx| view.clear_menu(cx));
    let background_tab = format!("group-{left}-document-tab-2").leak();
    let origin = v.debug_bounds(background_tab).unwrap().center();
    v.simulate_mouse_down(origin, MouseButton::Right, Modifiers::default());
    v.run_until_parked();
    let split = v.debug_bounds("menu-row-0-6").unwrap().center();
    v.simulate_click(split, Modifiers::default());
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let groups = &view.documents.groups;
        let new = groups.focused();
        assert_eq!(groups.order(), [left, new, right]);
        assert_eq!(groups.showing(2), [left, new]);
        assert_eq!(groups.showing(3), [left, right]);
        assert_eq!(view.documents.active, Some(2));
    });
}
