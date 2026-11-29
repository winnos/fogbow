use crate::input::tests::{setup, state};
use crate::{
    refactor::Origin,
    refactor_test_support::{Workbench, edit_file, uri},
    state::{
        git_view::{DiffBase, DiffTab, GitView},
        word_expansion::Direction,
    },
};
use gpui::{Keystroke, TestAppContext};
use serde_json::json;
use tempest_text::Buffer;

#[gpui::test]
fn each_press_is_its_own_undo_step_and_undo_returns_the_previous_candidate(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut v) = setup(cx, b"food fool\nfo");
    v.simulate_keystrokes("cmd-down alt-/");
    assert_eq!(state(&owner, &v).0, "food fool\nfool");
    v.simulate_keystrokes("alt-/");
    assert_eq!(state(&owner, &v).0, "food fool\nfood");
    v.simulate_keystrokes("alt-/");
    assert_eq!(state(&owner, &v).0, "food fool\nfo");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "food fool\nfood");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "food fool\nfool");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "food fool\nfo");
}

#[gpui::test]
fn option_question_mark_cycles_backward(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"food fool\nfo");
    v.simulate_keystrokes("cmd-down alt-?");
    assert_eq!(state(&owner, &v).0, "food fool\nfood");
    v.update(|window, cx| {
        let mut key = Keystroke::parse("alt-?").unwrap();
        key.key_char = Some("¿".into());
        window.dispatch_keystroke(key, cx);
    });
    v.run_until_parked();
    assert_eq!(state(&owner, &v).0, "food fool\nfool");
    v.simulate_keystrokes("alt-?");
    assert_eq!(state(&owner, &v).0, "food fool\nfo");
}

#[gpui::test]
fn typing_moving_the_caret_or_undoing_starts_a_new_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"foolish food fool\nfo");
    v.simulate_keystrokes("cmd-down alt-/ alt-/ cmd-z alt-/");
    assert_eq!(state(&owner, &v).0, "foolish food fool\nfoolish");
    v.simulate_keystrokes("left alt-/");
    assert_eq!(state(&owner, &v).0, "foolish food fool\nfoolishh");
    v.simulate_keystrokes("end x alt-/");
    assert_eq!(state(&owner, &v).0, "foolish food fool\nfoolishhx");
}

#[gpui::test]
fn a_trip_to_the_find_bar_and_back_ends_the_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"foolish food fool\nfo");
    v.simulate_keystrokes("cmd-down alt-/ cmd-f");
    owner.read_with(&v, |view, _| {
        assert!(view.find_focused());
        assert!(view.word_expansion.is_none());
    });
    v.simulate_keystrokes("escape alt-/");
    assert_eq!(state(&owner, &v).0, "foolish food fool\nfoolish");
}

#[gpui::test]
fn deactivating_the_window_ends_the_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"foolish food fool\nfo");
    v.update(|window, _| window.activate_window());
    v.run_until_parked();
    v.update(|window, _| assert!(window.is_window_active()));
    v.simulate_keystrokes("cmd-down alt-/");
    owner.read_with(&v, |view, _| assert!(view.word_expansion.is_some()));
    v.deactivate_window();
    v.update(|window, _| assert!(!window.is_window_active()));
    owner.read_with(&v, |view, _| assert!(view.word_expansion.is_none()));
    v.update(|window, _| window.activate_window());
    v.run_until_parked();
    v.simulate_keystrokes("alt-/");
    assert_eq!(state(&owner, &v).0, "foolish food fool\nfoolish");
}

#[gpui::test]
fn blurring_the_workbench_ends_the_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"food fool\nfo");
    v.update(|window, _| window.activate_window());
    v.run_until_parked();
    v.update(|window, cx| window.draw(cx).clear(cx));
    v.simulate_keystrokes("cmd-down alt-/");
    owner.read_with(&v, |view, _| assert!(view.word_expansion.is_some()));
    v.update(|window, cx| {
        assert!(window.is_window_active());
        window.blur(cx);
        window.draw(cx).clear(cx);
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| assert!(view.word_expansion.is_none()));
}

#[gpui::test]
fn other_open_documents_are_searched_most_recent_first_and_diff_tabs_are_skipped(
    cx: &mut TestAppContext,
) {
    let (temp, owner, mut v) = setup(cx, b"fo");
    let first = temp.path().join("first.txt");
    let second = temp.path().join("second.txt");
    std::fs::write(&first, "forest").unwrap();
    std::fs::write(&second, "fossil").unwrap();
    owner.update(&mut v, |view, cx| view.open_document(first.clone(), cx));
    v.run_until_parked();
    owner.update(&mut v, |view, cx| view.open_document(second, cx));
    v.run_until_parked();
    owner.update(&mut v, |view, cx| view.open_document(first, cx));
    v.run_until_parked();
    v.simulate_keystrokes("cmd-down r");
    v.update(|window, cx| {
        owner.update(cx, |view, cx| {
            let path = temp.path().join("diff.txt");
            let id = view.documents.open_view(
                path.clone(),
                GitView::Diff(DiffTab::new(path, DiffBase::HeadVsWorktree)),
            );
            view.documents.get_mut(id).unwrap().buffer = Some(Buffer::new("forbidden"));
            view.open_document(temp.path().join("a.ts"), cx);
            view.focus_editor(window, cx);
        });
    });
    v.run_until_parked();
    v.simulate_keystrokes("cmd-down alt-/");
    assert_eq!(state(&owner, &v).0, "forestr");
    v.simulate_keystrokes("alt-/");
    assert_eq!(state(&owner, &v).0, "fossil");
    v.simulate_keystrokes("alt-/");
    assert_eq!(state(&owner, &v).0, "fo");
}

#[gpui::test]
fn a_read_only_document_ignores_the_action(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"food fo");
    owner.update(&mut v, |view, cx| {
        let id = view.documents.active.unwrap();
        view.documents.get_mut(id).unwrap().read_only_reason = Some("Read-only file".into());
        cx.notify();
    });
    v.run_until_parked();
    v.simulate_keystrokes("cmd-down alt-/ alt-?");
    assert_eq!(state(&owner, &v).0, "food fo");
    owner.read_with(&v, |view, _| assert!(view.word_expansion.is_none()));
}

#[gpui::test]
fn it_expands_inside_comments_strings_and_plain_text_files(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx, b"// food fo\nconst x = 'candy ca';");
    v.simulate_keystrokes("end alt-/");
    assert_eq!(state(&owner, &v).0, "// food food\nconst x = 'candy ca';");
    v.simulate_keystrokes("cmd-down left left alt-/");
    assert_eq!(
        state(&owner, &v).0,
        "// food food\nconst x = 'candy candy';"
    );
    let path = temp.path().join("note.unknown_type");
    std::fs::write(&path, "fable fa").unwrap();
    v.update(|window, cx| {
        owner.update(cx, |view, cx| {
            view.open_document(path, cx);
            view.focus_editor(window, cx);
        });
    });
    v.run_until_parked();
    v.simulate_keystrokes("cmd-down alt-/");
    assert_eq!(state(&owner, &v).0, "fable fable");
}

#[gpui::test]
fn option_slash_with_its_typed_division_sign_runs_the_action_and_types_nothing(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut v) = setup(cx, b"food fo");
    v.simulate_keystrokes("cmd-down");
    v.update(|window, cx| {
        let mut key = Keystroke::parse("alt-/").unwrap();
        key.key_char = Some("÷".into());
        window.dispatch_keystroke(key, cx);
    });
    v.run_until_parked();
    assert_eq!(state(&owner, &v).0, "food food");
}

#[gpui::test]
fn a_press_while_a_refactor_holds_the_document_changes_nothing(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let open = work.write("open.txt", "old\nfood fool\nfo");
    let disk = work.write("disk.txt", "old");
    let id = work.open(&open);
    work.keys("cmd-down alt-/");
    assert_eq!(work.text(id), "old\nfood fool\nfool");
    let renamed = work.root.join("renamed.txt");
    // A resource rename reserves the open document without changing its text
    // or stamp before the attempted expansion.
    let plan = work.plan(json!({
        "documentChanges": [
            edit_file(&disk, 3, "new", None),
            {"kind": "rename", "oldUri": uri(&open), "newUri": uri(&renamed)}
        ]
    }));
    work.update(|view, _, cx| {
        view.start_refactor(plan, Origin::new("Rename"), cx);
        assert!(view.refactor_document_busy(id));
        let doc = view.documents.active().unwrap();
        let version = doc.version;
        let history = doc.history.version();
        let selections = doc.selections.clone();
        let pending = |view: &crate::foundation::Foundation| {
            view.word_expansion
                .as_ref()
                .unwrap()
                .next(&selections, Direction::Forward)
                .unwrap()
                .0
        };
        let intended = pending(view);
        assert_eq!(intended.changes[0].text(), "od");
        view.expand_word(Direction::Forward, cx);
        let doc = view.documents.active().unwrap();
        assert_eq!(
            doc.buffer.as_ref().unwrap().to_string(),
            "old\nfood fool\nfool"
        );
        assert_eq!((doc.version, doc.history.version()), (version, history));
        assert_eq!(doc.selections, selections);
        assert_eq!(pending(view), intended);
    });
    work.until("refactor did not finish", |work| {
        !work.read(|view, _| view.refactor_document_busy(id))
    });
    assert_eq!(work.text(id), "old\nfood fool\nfool");
    assert!(renamed.is_file());
    assert_eq!(std::fs::read_to_string(disk).unwrap(), "new");
}
