use crate::{foundation::Foundation, state::theme::Appearance, theme_adapter::ThemeAdapter};
use gpui::{Entity, TestAppContext, VisualTestContext};
use tempest_text::{Change, EditKind, SelectionSet, Transaction};
fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let temp = tempfile::Builder::new()
        .prefix("Dự án thử ")
        .tempdir()
        .unwrap();
    for name in ["a.ts", "b.ts"] {
        std::fs::write(temp.path().join(name), name).unwrap();
    }
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
        app.bind_keys(crate::actions::key_bindings(app));
    });
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        for name in ["a.ts", "b.ts"] {
            view.open_document(temp.path().join(name), cx);
        }
        view.focus_editor(window, cx);
        view
    });
    let owner = window.root(cx).unwrap();
    let mut v = VisualTestContext::from_window(window.into(), cx);
    v.run_until_parked();
    owner.update(&mut v, |view, _| {
        for doc in &mut view.documents.tabs {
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
#[gpui::test]
fn quit_with_dirty_documents_requires_a_decision(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx);
    v.simulate_keystrokes("cmd-q");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let d = view.dialog.as_ref().expect("quit dialog");
        assert_eq!(d.title, "You have 2 unsaved files");
        assert_eq!(
            d.buttons.iter().map(|b| b.title).collect::<Vec<_>>(),
            ["Don't Save", "Cancel", "Save All"]
        );
        assert!(!view.lsp_shutdown_started);
    });
}
#[gpui::test]
fn cancel_aborts_quit(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx);
    v.simulate_keystrokes("cmd-q");
    v.run_until_parked();
    assert!(owner.read_with(&v, |view, _| view.dialog.is_some()));
    v.simulate_keystrokes("escape");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.dialog.is_none());
        assert!(!view.lsp_shutdown_started);
        assert!(view.documents.tabs.iter().all(|d| d.dirty));
    });
    assert_eq!(
        std::fs::read_to_string(temp.path().join("a.ts")).unwrap(),
        "a.ts"
    );
}
#[gpui::test]
fn save_all_writes_every_dirty_document(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx);
    v.simulate_keystrokes("cmd-alt-s");
    v.run_until_parked();
    for name in ["a.ts", "b.ts"] {
        assert_eq!(
            std::fs::read_to_string(temp.path().join(name)).unwrap(),
            format!("x{name}")
        );
    }
    owner.read_with(&v, |view, _| {
        assert!(view.documents.tabs.iter().all(|d| !d.dirty));
        assert!(!view.lsp_shutdown_started);
        assert!(view.dialog.is_none());
    });
}
#[gpui::test]
fn close_window_uses_the_same_quit_guard(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx);
    v.simulate_keystrokes("cmd-shift-w");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "You have 2 unsaved files"
        )
    });
    v.simulate_keystrokes("escape");
    v.run_until_parked();
    assert!(!v.simulate_close());
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "You have 2 unsaved files"
        )
    });
}
fn change_disk(path: &std::path::Path) {
    std::fs::write(path, "external").unwrap();
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
}
#[gpui::test]
fn quit_dialog_return_escape_and_cmd_d(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx);
    v.simulate_keystrokes("cmd-q");
    v.run_until_parked();
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.lsp_shutdown_started);
        assert!(view.documents.tabs.iter().all(|d| !d.dirty));
        assert!(view.save_batch.is_none());
    });
    for name in ["a.ts", "b.ts"] {
        assert_eq!(
            std::fs::read_to_string(temp.path().join(name)).unwrap(),
            format!("x{name}")
        );
    }
}
#[gpui::test]
fn quit_dont_save_preserves_disk_and_starts_shutdown(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx);
    v.simulate_keystrokes("cmd-q");
    v.run_until_parked();
    v.simulate_keystrokes("cmd-d");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.lsp_shutdown_started);
        assert!(view.documents.tabs.iter().all(|d| d.dirty));
        assert!(view.dialog.is_none());
    });
    for name in ["a.ts", "b.ts"] {
        assert_eq!(
            std::fs::read_to_string(temp.path().join(name)).unwrap(),
            name
        );
    }
}
#[gpui::test]
fn quit_save_runs_the_conflict_check_per_document(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx);
    change_disk(&temp.path().join("b.ts"));
    v.simulate_keystrokes("cmd-q");
    v.run_until_parked();
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.dialog.as_ref().unwrap().is_conflict());
        assert!(view.save_batch.is_some());
        assert!(!view.lsp_shutdown_started);
        assert!(!view.documents.tabs[0].dirty);
        assert!(view.documents.tabs[1].dirty);
    });
    assert_eq!(
        std::fs::read_to_string(temp.path().join("a.ts")).unwrap(),
        "xa.ts"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("b.ts")).unwrap(),
        "external"
    );
    // Resolving the conflict resumes the pending quit.
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| assert!(view.lsp_shutdown_started));
}
#[gpui::test]
fn save_all_runs_the_conflict_check_per_document_and_stops_at_the_first_failure(
    cx: &mut TestAppContext,
) {
    let (temp, owner, mut v) = setup(cx);
    change_disk(&temp.path().join("a.ts"));
    v.simulate_keystrokes("cmd-alt-s");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.dialog.as_ref().unwrap().is_conflict());
        assert!(view.documents.tabs.iter().all(|d| d.dirty));
        assert!(view.save_batch.is_none());
    });
    assert_eq!(
        std::fs::read_to_string(temp.path().join("a.ts")).unwrap(),
        "external"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("b.ts")).unwrap(),
        "b.ts"
    );
}
#[gpui::test]
fn save_all_stops_at_an_io_error_without_saving_later_documents(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let (temp, owner, mut v) = setup(cx);
    let path = temp.path().join("a.ts");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
    v.simulate_keystrokes("cmd-alt-s");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dialog.as_ref().unwrap().title, "Could not save file");
        assert!(view.dialog.as_ref().unwrap().body.contains("a.ts"));
        assert!(view.documents.tabs.iter().all(|d| d.dirty));
        assert!(view.save_batch.is_none());
        assert!(!view.lsp_shutdown_started);
    });
    assert_eq!(
        std::fs::read_to_string(temp.path().join("b.ts")).unwrap(),
        "b.ts"
    );
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
}

#[gpui::test]
fn quit_conflict_reload_continues_remaining_saves(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx);
    change_disk(&temp.path().join("a.ts"));
    v.simulate_keystrokes("cmd-q");
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.update(&mut v, |view, cx| {
        view.respond_dialog(crate::state::dialog::Choice::Reload, cx)
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.lsp_shutdown_started);
        assert!(view.documents.tabs.iter().all(|d| !d.dirty));
    });
    assert_eq!(
        std::fs::read_to_string(temp.path().join("a.ts")).unwrap(),
        "external"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("b.ts")).unwrap(),
        "xb.ts"
    );
}
#[gpui::test]
fn cancelling_quit_conflict_abandons_pending_quit(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx);
    change_disk(&temp.path().join("a.ts"));
    v.simulate_keystrokes("cmd-q");
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    v.simulate_keystrokes("escape");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.save_batch.is_none());
        assert!(!view.lsp_shutdown_started);
    });
}
