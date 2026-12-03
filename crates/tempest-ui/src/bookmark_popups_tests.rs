use std::{fs, path::Path};

use gpui::{Keystroke, Modifiers, TestAppContext};
use tempest_bookmarks::{Mnemonic, NewBookmark, Target};

use crate::{
    bookmarks_tests::Workbench,
    owned_popup::Owned,
    state::{bookmark_picker::KEYS, popup::Mode},
};

#[gpui::test]
fn bookmark_mnemonic_assigns_reassigns_and_removes_the_caret_line(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(1);
    work.keys("f3");
    work.update(|view, _, _| {
        let store = view.bookmarks.as_mut().unwrap();
        let id = store.bookmarks()[0].id;
        store.set_description(id, "Keep this description").unwrap();
    });
    work.keys("alt-f3");
    assert!(work.visual.debug_bounds("bookmark-mnemonic-Z").is_some());
    work.keys("3");
    let before = work.disk_store().bookmarks()[0].clone();
    assert_eq!(before.mnemonic.unwrap().get(), '3');
    assert_eq!(before.target, Target::Line(1));
    work.update(|view, _, _| {
        view.bookmarks
            .as_mut()
            .unwrap()
            .add(NewBookmark {
                path: Path::new("other.txt"),
                target: Target::File,
                text: None,
                mnemonic: Mnemonic::new('A'),
                description: "Displaced bookmark",
                replace: false,
            })
            .unwrap();
    });

    work.keys("alt-f3");
    work.read(|view, _| {
        let Some(Owned::BookmarkMnemonic { grid, .. }) = view.owned_popup() else {
            panic!("expected the mnemonic picker");
        };
        assert_eq!(KEYS[grid.selected], b'3');
        assert_eq!(grid.used[grid.selected].as_deref(), Some("notes.txt:2"));
        assert!(grid.used.iter().flatten().any(|label| label == "other.txt"));
    });
    work.keys("shift-a");
    let after = work.disk_store().bookmarks()[0].clone();
    assert_eq!(after.id, before.id);
    assert_eq!(after.mnemonic.unwrap().get(), 'A');
    assert_eq!(after.description, before.description);
    work.keys("alt-f3 enter");
    let store = work.disk_store();
    let [displaced] = store.bookmarks() else {
        panic!("expected only the displaced bookmark")
    };
    assert_eq!(displaced.description, "Displaced bookmark");
    assert_eq!(displaced.mnemonic, None);
}

#[gpui::test]
fn bookmark_control_digit_opens_a_closed_file_and_back_returns_to_origin(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(1);
    work.keys("alt-f3 3");
    let id = work.id();
    work.update(|view, _, cx| view.close_document(id, cx));
    let other = work.root.join("other.txt");
    fs::write(&other, "start\norigin\n").unwrap();
    work.open(&other);
    work.caret(1);

    work.keys("ctrl-3");
    assert_location(&work, &work.path, 1);
    work.keys("cmd-[");
    assert_location(&work, &other, 1);
}

#[gpui::test]
fn bookmark_review_project_file_mnemonic_creates_and_jumps(cx: &mut TestAppContext) {
    use crate::state::dock::ToolWindowId;

    let mut work = Workbench::new(cx);
    let path = work.path.clone();
    let id = work.id();
    work.update(|view, _, cx| view.close_document(id, cx));
    work.update(|view, window, cx| {
        view.show_tool_window(ToolWindowId::Project, window, cx);
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.state.select(tree.state.key_for_path(&path).unwrap());
            cx.notify();
        });
    });
    assert!(work.read(|view, _| view.documents.active().is_none()));
    work.keys("alt-f3");
    assert!(work.visual.debug_bounds("bookmark-mnemonic-7").is_some());
    work.keys("7");
    let store = work.disk_store();
    let mark = store.by_mnemonic(Mnemonic::new('7').unwrap()).unwrap();
    assert_eq!(mark.target, Target::File);
    assert_eq!(mark.path, Path::new("notes.txt"));

    let other = work.root.join("other.txt");
    fs::write(&other, "other\n").unwrap();
    work.open(&other);
    work.keys("ctrl-7");
    assert_location(&work, &path, 0);
}

#[gpui::test]
fn bookmark_list_supports_letter_jumps_and_arrow_selection(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(1);
    work.keys("alt-f3 a");
    work.update(|view, _, _| {
        view.bookmarks
            .as_mut()
            .unwrap()
            .add(NewBookmark {
                path: Path::new("other.txt"),
                target: Target::File,
                text: None,
                mnemonic: None,
                description: "File bookmark",
                replace: false,
            })
            .unwrap();
    });
    let other = work.root.join("other.txt");
    fs::write(&other, "other").unwrap();
    work.open(&other);
    work.keys("cmd-f3");
    assert!(work.visual.debug_bounds("show-bookmark-1").is_some());
    work.keys("shift-a");
    assert_location(&work, &work.path, 1);

    work.keys("cmd-f3 down enter");
    assert_location(&work, &other, 0);
}

fn assert_location(work: &Workbench, path: &Path, row: usize) {
    let expected = path.canonicalize().unwrap();
    work.read(|view, _| {
        assert!(view.popup.is_none());
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.path, expected);
        assert_eq!(
            doc.selections.selections[0].head,
            doc.buffer.as_ref().unwrap().line_to_byte(row)
        );
    });
}

#[gpui::test]
fn bookmark_popups_do_not_register_a_native_text_client(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    for (keys, selector) in [
        ("alt-f3", "bookmarks-mnemonic-picker"),
        ("cmd-f3", "bookmarks-popup"),
    ] {
        work.keys(keys);
        assert!(work.visual.debug_bounds(selector).is_some());
        work.read(|view, _| {
            assert_eq!(view.popup.as_ref().unwrap().state.mode, Mode::ListOnly);
            assert!(view.line_input.is_none());
        });
        assert!(!dispatch_composed_character(&mut work));
        work.keys("escape");
    }
    assert!(dispatch_composed_character(&mut work));
}

fn dispatch_composed_character(work: &mut Workbench) -> bool {
    work.visual.update(|window, app| {
        window.dispatch_keystroke(
            Keystroke {
                key: "ế".into(),
                key_char: Some("ế".into()),
                modifiers: Modifiers::default(),
            },
            app,
        )
    })
}

#[gpui::test]
fn bookmark_jumps_to_a_missing_file_report_a_status_without_opening_it(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let origin = work.root.join("other.txt");
    fs::write(&origin, "other").unwrap();
    work.keys("alt-f3 3");
    let id = work.id();
    work.update(|view, _, cx| view.close_document(id, cx));
    let missing = work.path.canonicalize().unwrap();
    fs::remove_file(&work.path).unwrap();
    work.open(&origin);

    for shortcut in ["ctrl-3", "cmd-f3 3", "cmd-f3 enter"] {
        work.keys(shortcut);
        assert_location(&work, &origin, 0);
        assert!(work.visual.debug_bounds("bookmark-status").is_some());
        work.read(|view, _| {
            assert_eq!(
                view.bookmark_status(),
                Some("Bookmark file not found: notes.txt")
            );
            assert_eq!(view.bookmarks.as_ref().unwrap().bookmarks().len(), 1);
            assert!(view.documents.tabs.iter().all(|doc| doc.path != missing));
        });
    }
}
