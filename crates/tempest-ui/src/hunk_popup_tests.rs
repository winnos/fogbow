use std::{fs, path::Path, time::Duration};

use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext, point};
use tempest_diff::LineKind;
use tempest_git::Revision;
use tempest_text::{Change, EditKind, SelectionSet, Transaction};

use crate::{
    foundation::Foundation,
    git_gutter_tests::{SOURCE, click, marker_center, outlined_rows, setup},
    git_test_support::Fixture,
    hunk_popup::{Preview, hunk_rows},
    state::dialog::Choice,
    theme_adapter::length,
};

const HEAD: &str = "before\nold\nafter\n";
const WORK: &str = "before\nnew\nafter\n";

fn open(owner: &Entity<Foundation>, visual: &mut VisualTestContext, row: usize) {
    let at = marker_center(visual, row);
    click(visual, at);
    owner.read_with(visual, |view, _| {
        assert!(
            view.hunk_popup
                .as_ref()
                .is_some_and(|popup| !popup.previews.is_empty()),
            "{:?}",
            view.dialog
        );
    });
}

fn preview<T>(
    owner: &Entity<Foundation>,
    visual: &VisualTestContext,
    f: impl FnOnce(&Preview) -> T,
) -> T {
    owner.read_with(visual, |view, _| {
        let popup = view.hunk_popup.as_ref().unwrap();
        f(&popup.previews[popup.selected])
    })
}

fn drain(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.run_until_parked();
    owner.read_with(visual, |view, _| view.git.session.as_ref().unwrap().drain());
    visual.run_until_parked();
}

fn refresh(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    owner.read_with(visual, |view, _| view.request_git_status());
    drain(owner, visual);
}

fn replace(owner: &Entity<Foundation>, visual: &mut VisualTestContext, text: &str) {
    owner.update(visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        let length = doc.buffer.as_ref().unwrap().len_bytes();
        view.apply_editor_transaction(
            Transaction::new(
                vec![Change::new(0..length, text)],
                doc.selections.clone(),
                SelectionSet::caret(0),
            ),
            EditKind::Typing,
            cx,
        );
    });
    visual.run_until_parked();
    visual.executor().advance_clock(Duration::from_millis(120));
    visual.run_until_parked();
}

fn index(fixture: &Fixture) -> Vec<u8> {
    fixture
        .open()
        .read_blob(Revision::Index, Path::new("a.ts"))
        .unwrap()
        .unwrap()
}

fn rollback(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.simulate_keystrokes("tab enter");
    owner.read_with(visual, |view, _| {
        assert_eq!(view.dialog.as_ref().unwrap().title, "Rollback this hunk?");
    });
    owner.update(visual, |view, cx| view.respond_dialog(Choice::Rollback, cx));
    drain(owner, visual);
}

#[gpui::test]
fn a_click_on_a_marker_opens_the_popup_with_the_old_lines(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    open(&owner, &mut visual, 1);
    preview(&owner, &visual, |preview| {
        let edits: Vec<_> = preview
            .hunk
            .lines
            .iter()
            .filter(|line| line.kind != LineKind::Context)
            .map(|line| (line.kind, line.content.as_slice()))
            .collect();
        assert_eq!(
            edits,
            [
                (LineKind::Removed, &b"old\n"[..]),
                (LineKind::Added, &b"new\n"[..])
            ]
        );
        assert!(preview.stage && preview.rollback);
    });
    owner.read_with(&visual, |view, _| {
        assert!(view.hunk_popup.as_ref().unwrap().bounds.get().width > 0.)
    });
}

#[gpui::test]
fn stage_hunk_updates_the_index_and_hollows_the_marker(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    open(&owner, &mut visual, 1);
    let stage = visual.debug_bounds("hunk-stage").unwrap().center();
    click(&mut visual, stage);
    drain(&owner, &mut visual);
    assert_eq!(index(&fixture), WORK.as_bytes());
    owner.read_with(&visual, |view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .changes
                .at_row(1)
                .unwrap()
                .staged
        );
        assert!(view.dialog.is_none());
    });
}

#[gpui::test]
fn rollback_hunk_asks_then_restores_the_file_and_the_buffer(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    open(&owner, &mut visual, 1);
    visual.simulate_keystrokes("tab enter");
    owner.read_with(&visual, |view, _| {
        let dialog = view.dialog.as_ref().unwrap();
        assert_eq!(dialog.buttons[dialog.focused].choice, Choice::Cancel);
    });
    assert_eq!(
        fs::read(fixture.root.join("a.ts")).unwrap(),
        WORK.as_bytes()
    );
    owner.update(&mut visual, |view, cx| {
        view.respond_dialog(Choice::Rollback, cx)
    });
    drain(&owner, &mut visual);
    assert_eq!(
        fs::read(fixture.root.join("a.ts")).unwrap(),
        HEAD.as_bytes()
    );
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), HEAD);
        assert!(!doc.dirty);
    });
}

#[gpui::test]
fn rollback_records_a_local_history_revision(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    let history = owner.read_with(&visual, |view, _| {
        view.git.session.as_ref().unwrap().history.clone()
    });
    let path = fixture.root.join("a.ts");
    assert!(history.revisions(&path).unwrap().is_empty());
    open(&owner, &mut visual, 1);
    rollback(&owner, &mut visual);
    let versions = history.revisions(&path).unwrap();
    assert_eq!(versions.len(), 1);
    history.restore(&path, versions[0].id.clone()).unwrap();
    assert_eq!(fs::read(path).unwrap(), WORK.as_bytes());
}

#[gpui::test]
fn a_dirty_buffer_is_saved_before_the_action(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, HEAD);
    replace(&owner, &mut visual, WORK);
    assert_eq!(
        fs::read(fixture.root.join("a.ts")).unwrap(),
        HEAD.as_bytes()
    );
    open(&owner, &mut visual, 1);
    visual.simulate_keystrokes("enter");
    drain(&owner, &mut visual);
    assert_eq!(
        fs::read(fixture.root.join("a.ts")).unwrap(),
        WORK.as_bytes()
    );
    assert_eq!(index(&fixture), WORK.as_bytes());
}

#[gpui::test]
fn a_failed_save_aborts_the_action(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, HEAD);
    replace(&owner, &mut visual, WORK);
    open(&owner, &mut visual, 1);
    fs::write(fixture.root.join("a.ts"), "externally modified\n").unwrap();
    visual.simulate_keystrokes("enter");
    drain(&owner, &mut visual);
    assert_eq!(index(&fixture), HEAD.as_bytes());
    owner.read_with(&visual, |view, _| {
        assert!(view.save_conflict_visible());
        assert!(view.documents.active().unwrap().dirty);
    });
}

#[gpui::test]
fn a_hunk_that_moved_on_disk_is_refused(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    open(&owner, &mut visual, 1);
    fs::write(fixture.root.join("a.ts"), "before\nunshown\nafter\n").unwrap();
    visual.simulate_keystrokes("enter");
    drain(&owner, &mut visual);
    assert_eq!(index(&fixture), HEAD.as_bytes());
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.dialog.as_ref().unwrap().body, "Changes moved — reopen")
    });
}

#[gpui::test]
fn a_file_with_staged_and_unstaged_changes_disables_rollback_with_the_reason(
    cx: &mut TestAppContext,
) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    fixture.git(&["add", "a.ts"]);
    fs::write(fixture.root.join("a.ts"), "before\nnewer\nafter\n").unwrap();
    owner.update(&mut visual, |view, cx| {
        view.reload_document(view.documents.active.unwrap(), cx);
    });
    refresh(&owner, &mut visual);
    visual.executor().advance_clock(Duration::from_millis(120));
    visual.run_until_parked();
    open(&owner, &mut visual, 1);
    preview(&owner, &visual, |preview| {
        assert!(preview.stage && !preview.rollback);
        assert!(
            preview
                .reason
                .unwrap()
                .contains("staged and unstaged changes differ")
        );
    });
}

#[gpui::test]
fn a_staged_run_disables_stage(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    fixture.git(&["add", "a.ts"]);
    refresh(&owner, &mut visual);
    open(&owner, &mut visual, 1);
    preview(&owner, &visual, |preview| {
        assert!(!preview.stage && preview.rollback)
    });
}

#[gpui::test]
fn escape_and_an_outside_click_close_the_popup(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    open(&owner, &mut visual, 1);
    visual.simulate_keystrokes("escape");
    assert!(owner.read_with(&visual, |view, _| view.hunk_popup.is_none()));
    open(&owner, &mut visual, 1);
    let area = owner.read_with(&visual, |view, _| view.input.bounds.unwrap().1);
    click(&mut visual, area.origin + point(length(30.), length(5.)));
    assert!(owner.read_with(&visual, |view, _| view.hunk_popup.is_none()));
}

#[gpui::test]
fn tab_and_enter_drive_the_popup_from_the_keyboard(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    open(&owner, &mut visual, 1);
    visual.simulate_keystrokes("tab enter");
    assert!(owner.read_with(&visual, |view, _| view.dialog.is_some()));
    visual.simulate_keystrokes("escape");
    assert_eq!(index(&fixture), HEAD.as_bytes());
    open(&owner, &mut visual, 1);
    visual.simulate_keystrokes("tab shift-tab enter");
    drain(&owner, &mut visual);
    assert_eq!(index(&fixture), WORK.as_bytes());
}

#[gpui::test]
fn a_folded_header_marker_lists_the_hidden_changes(cx: &mut TestAppContext) {
    let padding: String = (0..12).map(|i| format!("  item{i}();\n")).collect();
    let head = format!("function f() {{\n  first();\n{padding}  last();\n}}\n");
    let work = head
        .replace("first()", "early()")
        .replace("last()", "late()");
    let (_fixture, owner, mut visual) = setup(cx, &head, &work);
    visual.simulate_keystrokes("alt-cmd-[");
    visual.run_until_parked();
    open(&owner, &mut visual, 0);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.hunk_popup.as_ref().unwrap().previews.len(), 2)
    });
    visual.simulate_keystrokes("tab enter");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.hunk_popup.as_ref().unwrap().selected, 1)
    });
    preview(&owner, &visual, |preview| {
        assert!(
            preview
                .hunk
                .lines
                .iter()
                .any(|line| line.content == b"  late();\n")
        );
    });
    visual.simulate_keystrokes("escape");
    visual.update(|window, app| {
        window.dispatch_action(Box::new(crate::actions::ShowChangeAtCaret), app);
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.hunk_popup.as_ref().unwrap().previews.len(), 2)
    });
}

#[gpui::test]
fn two_nearby_changes_are_shown_and_rolled_back_together(cx: &mut TestAppContext) {
    let head = "old-first\nbetween\nold-last\n";
    let work = "new-first\nbetween\nnew-last\n";
    let (fixture, owner, mut visual) = setup(cx, head, work);
    open(&owner, &mut visual, 0);
    preview(&owner, &visual, |preview| {
        assert_eq!(hunk_rows(&preview.hunk), 0..3);
        let added: Vec<_> = preview
            .hunk
            .lines
            .iter()
            .filter(|line| line.kind == LineKind::Added)
            .map(|line| line.content.as_slice())
            .collect();
        assert_eq!(added, [&b"new-first\n"[..], &b"new-last\n"[..]]);
    });
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.git.marker_selection.as_ref().unwrap().1, 0..3)
    });
    assert_eq!(outlined_rows(&mut visual), [0, 2]);
    rollback(&owner, &mut visual);
    assert_eq!(
        fs::read(fixture.root.join("a.ts")).unwrap(),
        head.as_bytes()
    );
}

#[gpui::test]
fn stage_hunk_with_format_on_save_acts_on_the_shown_lines(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, HEAD);
    owner.update(&mut visual, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.editorconfig
            .get_or_insert_default()
            .trim_trailing_whitespace = Some(true);
    });
    let work = "before\nnew  \nafter\n";
    replace(&owner, &mut visual, work);
    open(&owner, &mut visual, 1);
    visual.simulate_keystrokes("enter");
    drain(&owner, &mut visual);
    assert_eq!(index(&fixture), work.as_bytes());
    owner.update(&mut visual, |view, cx| {
        view.save_document(view.documents.active.unwrap(), cx)
    });
    drain(&owner, &mut visual);
    assert_eq!(
        fs::read(fixture.root.join("a.ts")).unwrap(),
        WORK.as_bytes()
    );
}

#[gpui::test]
fn an_emptied_file_can_be_rolled_back(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, "");
    open(&owner, &mut visual, 0);
    preview(&owner, &visual, |preview| {
        assert_eq!(hunk_rows(&preview.hunk), 0..0)
    });
    rollback(&owner, &mut visual);
    assert_eq!(
        fs::read(fixture.root.join("a.ts")).unwrap(),
        HEAD.as_bytes()
    );
}

#[gpui::test]
fn clicking_a_marker_commits_telex_before_showing_the_hunk(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, &SOURCE.replace("body", "old"), SOURCE);
    let head = SOURCE.find("body").unwrap();
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.documents
                .get_mut(view.documents.active.unwrap())
                .unwrap()
                .selections = SelectionSet::caret(head);
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        })
    });
    assert!(owner.read_with(&visual, |view, _| view.composition().is_some()));
    open(&owner, &mut visual, 1);
    owner.read_with(&visual, |view, _| assert!(view.composition().is_none()));
    preview(&owner, &visual, |preview| {
        assert!(
            preview
                .hunk
                .lines
                .iter()
                .any(|line| line.content == "  tiếngbody();\n".as_bytes())
        )
    });
    assert_eq!(index(&fixture), SOURCE.replace("body", "old").as_bytes());
}

#[gpui::test]
fn enter_while_composing_commits_the_mark_without_staging(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    open(&owner, &mut visual, 1);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        })
    });
    assert!(owner.read_with(&visual, |view, _| view.composition().is_some()));
    visual.simulate_keystrokes("enter");
    drain(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.composition().is_none());
        assert!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string()
                .starts_with("tiếng")
        );
    });
    assert_eq!(index(&fixture), HEAD.as_bytes());
}

#[gpui::test]
fn escape_while_composing_discards_the_mark_before_closing_the_popup(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    open(&owner, &mut visual, 1);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        })
    });
    visual.simulate_keystrokes("escape");
    owner.read_with(&visual, |view, _| {
        assert!(view.composition().is_none());
        assert!(view.hunk_popup.is_some());
    });
    visual.simulate_keystrokes("escape");
    assert!(owner.read_with(&visual, |view, _| view.hunk_popup.is_none()));
}

#[gpui::test]
fn tab_while_composing_commits_the_mark_without_staging_or_rolling_back(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    open(&owner, &mut visual, 1);
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        })
    });
    assert!(owner.read_with(&visual, |view, _| view.composition().is_some()));
    visual.simulate_keystrokes("tab");
    drain(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.composition().is_none());
        assert!(view.dialog.is_none());
        let text = view
            .documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .to_string();
        assert!(text.starts_with("tiếng") && !text.contains('\t'));
    });
    visual.simulate_keystrokes("enter");
    drain(&owner, &mut visual);
    assert!(owner.read_with(&visual, |view, _| view.dialog.is_none()));
    assert_eq!(index(&fixture), HEAD.as_bytes());
    assert_eq!(
        fs::read(fixture.root.join("a.ts")).unwrap(),
        WORK.as_bytes()
    );
}

#[gpui::test]
fn stage_hunk_with_a_held_index_lock_leaves_the_index_and_says_why(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    open(&owner, &mut visual, 1);
    let lock = fixture.root.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    let stage = visual.debug_bounds("hunk-stage").unwrap().center();
    click(&mut visual, stage);
    drain(&owner, &mut visual);
    fs::remove_file(&lock).unwrap();
    assert_eq!(index(&fixture), HEAD.as_bytes());
    assert_eq!(
        fs::read(fixture.root.join("a.ts")).unwrap(),
        WORK.as_bytes()
    );
    owner.read_with(&visual, |view, _| {
        let dialog = view.dialog.as_ref().expect("a notice names the failure");
        assert!(
            dialog
                .body
                .contains("Another Git command is using the repository"),
            "{dialog:?}"
        );
        assert!(
            !view
                .documents
                .active()
                .unwrap()
                .changes
                .at_row(1)
                .unwrap()
                .staged
        );
    });
}

#[gpui::test]
fn rollback_with_a_held_index_lock_restores_only_the_worktree(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORK);
    open(&owner, &mut visual, 1);
    let lock = fixture.root.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    rollback(&owner, &mut visual);
    assert!(lock.is_file());
    fs::remove_file(&lock).unwrap();
    assert_eq!(index(&fixture), HEAD.as_bytes());
    assert_eq!(
        fs::read(fixture.root.join("a.ts")).unwrap(),
        HEAD.as_bytes()
    );
}
