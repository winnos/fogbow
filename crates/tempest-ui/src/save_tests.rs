use crate::{foundation::Foundation, state::theme::Appearance, theme_adapter::ThemeAdapter};
use gpui::{Entity, TestAppContext, VisualTestContext};
use tempest_text::{Change, EditKind, SelectionSet, Transaction};

fn setup(
    cx: &mut TestAppContext,
    path: std::path::PathBuf,
) -> (Entity<Foundation>, VisualTestContext) {
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
        app.bind_keys(crate::actions::key_bindings(app));
    });
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.open_document(path, cx);
        view.focus_editor(window, cx);
        view
    });
    let owner = window.root(cx).unwrap();
    let mut v = VisualTestContext::from_window(window.into(), cx);
    v.run_until_parked();
    owner.update(&mut v, |view, _| {
        let doc = view
            .documents
            .active
            .and_then(|id| view.documents.get_mut(id))
            .unwrap();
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
    });
    v.run_until_parked();
    (owner, v)
}
fn external(path: &std::path::Path) {
    std::fs::write(path, "const disk = 'tiếng';\n").unwrap();
    // Deterministic mtime mismatch, independent of the filesystem clock granularity.
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(42))
        .unwrap();
}
#[gpui::test]
fn command_save_writes_and_keeps_crlf(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.ts");
    std::fs::write(&path, "const n = 1;\r\n").unwrap();
    let (owner, mut v) = setup(cx, path.clone());
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), b"xconst n = 1;\r\n");
    owner.read_with(&v, |view, _| {
        assert!(!view.documents.active().unwrap().dirty)
    });
}
#[gpui::test]
fn save_with_conflict_asks_overwrite_or_reload(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.ts");
    std::fs::write(&path, "const old = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, path.clone());
    external(&path);
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let dialog = view.dialog.as_ref().expect("conflict dialog");
        assert_eq!(dialog.title, "\"a.ts\" changed on disk");
        assert_eq!(dialog.glyph, "icons/shield-exclamation-point.svg");
        assert_eq!(
            dialog.buttons.iter().map(|b| b.title).collect::<Vec<_>>(),
            ["Reload", "Overwrite"]
        );
        assert_eq!(dialog.focused, 1);
    });
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "xconst old = 1;\n");
    owner.read_with(&v, |view, _| {
        assert!(view.dialog.is_none());
        assert!(!view.documents.active().unwrap().dirty);
    });
}
#[gpui::test]
fn close_tab_save_goes_through_the_conflict_check(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.ts");
    std::fs::write(&path, "old").unwrap();
    let (owner, mut v) = setup(cx, path.clone());
    external(&path);
    v.simulate_keystrokes("cmd-w enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.dialog.as_ref().unwrap().buttons[0].title, "Reload")
    });
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "xold");
    owner.read_with(&v, |view, _| assert!(view.documents.tabs.is_empty()));
}
#[gpui::test]
fn conflict_dialog_escape_keeps_document_dirty(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.ts");
    std::fs::write(&path, "old").unwrap();
    let (owner, mut v) = setup(cx, path.clone());
    external(&path);
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    assert!(owner.read_with(&v, |view, _| view.dialog.is_some()));
    v.simulate_keystrokes("escape");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.dialog.is_none());
        assert!(view.documents.active().unwrap().dirty);
    });
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "const disk = 'tiếng';\n"
    );
}
#[gpui::test]
fn reload_replaces_text_as_one_transaction_and_clears_dirty(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.ts");
    std::fs::write(&path, "const old = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, path.clone());
    external(&path);
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    owner.read_with(&v, |view, _| assert!(view.dialog.is_some()));
    v.simulate_keystrokes("tab space");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(
            doc.buffer.as_ref().unwrap().to_string(),
            "const disk = 'tiếng';\n"
        );
        assert!(!doc.dirty);
        assert_eq!(doc.version, 2);
        assert_eq!(doc.selections, SelectionSet::caret(0));
        assert!(doc.syntax.ready(doc.version, &doc.syntax.desired()));
        assert!(
            doc.syntax
                .spans
                .iter()
                .any(|s| s.token == tempest_syntax::Token::Keyword)
        );
        assert!(view.dialog.is_none());
    });
    v.simulate_keystrokes("cmd-z");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(
            doc.buffer.as_ref().unwrap().to_string(),
            "xconst old = 1;\n"
        );
        assert!(doc.dirty);
    });
    v.simulate_keystrokes("cmd-shift-z");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(!view.documents.active().unwrap().dirty)
    });
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    owner.read_with(&v, |view, _| assert!(view.dialog.is_none()));
}
#[gpui::test]
fn reload_from_close_conflict_keeps_the_reloaded_tab_open(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.ts");
    std::fs::write(&path, "old").unwrap();
    let (owner, mut v) = setup(cx, path.clone());
    external(&path);
    v.simulate_keystrokes("cmd-w enter");
    v.run_until_parked();
    v.simulate_keystrokes("tab space");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(!doc.dirty);
        assert_eq!(
            doc.buffer.as_ref().unwrap().to_string(),
            "const disk = 'tiếng';\n"
        );
    });
}
#[gpui::test]
fn failed_reload_preserves_text_dirty_and_disk_state(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.ts");
    std::fs::write(&path, "old").unwrap();
    let (owner, mut v) = setup(cx, path.clone());
    external(&path);
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    std::fs::write(&path, [255]).unwrap();
    v.simulate_keystrokes("tab space");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.dirty);
        assert!(doc.file.is_some());
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "xold");
        assert_eq!(view.dialog.as_ref().unwrap().title, "Could not reload file");
    });
}
#[gpui::test]
fn reload_adopts_the_disk_line_ending_before_the_next_save(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.ts");
    std::fs::write(&path, "old\n").unwrap();
    let (owner, mut v) = setup(cx, path.clone());
    external(&path);
    std::fs::write(&path, "disk\r\n").unwrap();
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    v.simulate_keystrokes("tab space");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize(),
            "disk\r\n"
        )
    });
    v.simulate_keystrokes("cmd-s");
    v.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), b"disk\r\n");
}
#[gpui::test]
fn failed_overwrite_never_closes_the_dirty_tab(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.ts");
    std::fs::write(&path, "old").unwrap();
    let (owner, mut v) = setup(cx, path.clone());
    external(&path);
    v.simulate_keystrokes("cmd-w enter");
    v.run_until_parked();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.dirty);
        assert!(doc.file.is_some());
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "xold");
        assert_eq!(view.dialog.as_ref().unwrap().title, "Could not save file");
    });
}
