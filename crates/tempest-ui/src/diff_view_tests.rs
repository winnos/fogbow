use std::{fs, path::Path};

use gpui::{
    Entity, ScrollDelta, ScrollEvent, ScrollStrategy, TestAppContext, VisualTestContext, point,
};
use tempest_text::{Change, EditKind, SelectionSet, Transaction};

use crate::{
    actions,
    foundation::Foundation,
    git_gutter_tests::{click, marker_center, setup},
    state::{
        diff_view::RowKind,
        documents::DocumentId,
        git::Repo,
        git_view::{DiffBase, DiffMode, DiffRows, DiffTab},
    },
    theme_adapter::length,
};

const HEAD: &str = "before\nold\nafter\n";
const WORKTREE: &str = "before\nnew\nafter\n";

fn paint(visual: &mut VisualTestContext) {
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

fn active<T>(
    owner: &Entity<Foundation>,
    visual: &VisualTestContext,
    read: impl FnOnce(DocumentId, &DiffTab) -> T,
) -> T {
    owner.read_with(visual, |view, _| {
        let doc = view.documents.active().expect("active diff document");
        read(doc.id, doc.diff().expect("active Git diff"))
    })
}

fn data(tab: &DiffTab) -> &DiffRows {
    tab.content
        .as_ref()
        .expect("diff loaded")
        .as_ref()
        .expect("text diff")
}

fn show(owner: &Entity<Foundation>, visual: &mut VisualTestContext) -> DocumentId {
    visual.update(|window, cx| window.dispatch_action(Box::new(actions::ShowDiff), cx));
    visual.run_until_parked();
    active(owner, visual, |id, _| id)
}

fn open(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    path: &str,
    base: DiffBase,
) -> DocumentId {
    let id = owner.update(visual, |view, cx| {
        view.open_git_diff(Path::new(path).into(), base, cx)
            .unwrap()
    });
    visual.run_until_parked();
    id
}

#[gpui::test]
fn show_diff_opens_a_tab_against_head(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    let id = show(&owner, &mut visual);
    active(&owner, &visual, |active, tab| {
        assert_eq!(id, active);
        assert_eq!(tab.base, DiffBase::HeadVsWorktree);
        assert_eq!(tab.base.label(), "HEAD ↔ Working Tree");
        assert_eq!(data(tab).left.line(1), "old");
        assert_eq!(data(tab).right.line(1), "new");
    });
    paint(&mut visual);
    assert!(visual.debug_bounds("git-diff").is_some());
}

#[gpui::test]
fn the_popup_button_opens_the_same_tab(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    let file = owner.read_with(&visual, |view, _| view.documents.active.unwrap());
    let id = show(&owner, &mut visual);
    owner.update(&mut visual, |view, cx| {
        view.documents.switch(file);
        cx.notify();
    });
    visual.run_until_parked();
    let marker = marker_center(&mut visual, 1);
    click(&mut visual, marker);
    paint(&mut visual);
    let button = visual.debug_bounds("hunk-show-diff").unwrap().center();
    click(&mut visual, button);
    assert_eq!(active(&owner, &visual, |active, _| active), id);
    owner.read_with(&visual, |view, _| assert!(view.hunk_popup.is_none()));
}

fn edit_source(owner: &Entity<Foundation>, visual: &mut VisualTestContext, text: &str) {
    owner.update(visual, |view, cx| {
        let end = view
            .documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .len_bytes();
        view.apply_editor_transaction(
            Transaction::new(
                vec![Change::new(0..end, text)],
                SelectionSet::caret(0),
                SelectionSet::caret(0),
            ),
            EditKind::Typing,
            cx,
        );
    });
}

#[gpui::test]
fn the_right_side_follows_unsaved_edits(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    let file = owner.read_with(&visual, |view, _| view.documents.active.unwrap());
    let diff = show(&owner, &mut visual);
    owner.update(&mut visual, |view, cx| {
        view.documents.switch(file);
        cx.notify();
    });
    edit_source(&owner, &mut visual, "before\nunsaved\nafter\n");
    assert_eq!(show(&owner, &mut visual), diff);
    active(&owner, &visual, |_, tab| {
        assert_eq!(data(tab).right.line(1), "unsaved")
    });
    assert_eq!(
        fs::read_to_string(fixture.root.join("a.ts")).unwrap(),
        WORKTREE
    );
}

fn changed_text(count: usize, changes: &[usize]) -> (String, String) {
    let old = (0..count).map(|i| format!("old {i}\n")).collect();
    let new = (0..count)
        .map(|i| {
            if changes.contains(&i) {
                format!("new {i}\n")
            } else {
                format!("old {i}\n")
            }
        })
        .collect();
    (old, new)
}

fn scroll_to(owner: &Entity<Foundation>, visual: &mut VisualTestContext, row: usize) {
    owner.update(visual, |view, cx| {
        view.diff_ui(view.documents.active.unwrap())
            .unwrap()
            .scroll
            .scroll_to_item_strict(row, ScrollStrategy::Top);
        cx.notify();
    });
    paint(visual);
}

fn top(owner: &Entity<Foundation>, visual: &VisualTestContext) -> usize {
    owner.read_with(visual, |view, _| {
        let ui = view.diff_ui(view.documents.active.unwrap()).unwrap();
        let state = ui.scroll.0.borrow();
        let item_size = state.last_item_size.unwrap();
        let doc = view.documents.active().unwrap();
        let tab = doc.diff().unwrap();
        let row_count = data(tab).layout(tab.mode).rows.len();
        let height = item_size.contents.height / row_count as f32;
        (f32::from(-state.base_handle.offset().y) / f32::from(height)) as usize
    })
}

#[gpui::test]
fn the_toggle_switches_modes_and_keeps_the_top_line(cx: &mut TestAppContext) {
    let (before, after) = changed_text(250, &[3, 65, 100]);
    let (_fixture, owner, mut visual) = setup(cx, &before, &after);
    show(&owner, &mut visual);
    scroll_to(&owner, &mut visual, 91);
    assert_eq!(top(&owner, &visual), 91);
    let toggle = visual.debug_bounds("diff-layout").unwrap().center();
    click(&mut visual, toggle);
    paint(&mut visual);
    let top_row = top(&owner, &visual);
    active(&owner, &visual, |_, tab| {
        assert_eq!(tab.mode, DiffMode::Unified);
        assert_eq!(data(tab).layout(tab.mode).rows[top_row].left, Some(91));
    });
}

#[gpui::test]
fn next_and_previous_scroll_to_each_change_and_stop_at_the_ends(cx: &mut TestAppContext) {
    let (before, after) = changed_text(240, &[12, 65, 100]);
    let (_fixture, owner, mut visual) = setup(cx, &before, &after);
    show(&owner, &mut visual);
    paint(&mut visual);
    for (stroke, expected) in [
        ("shift-f7", 0),
        ("f7", 12),
        ("f7", 65),
        ("f7", 100),
        ("f7", 100),
        ("shift-f7", 65),
        ("shift-f7", 12),
        ("shift-f7", 12),
    ] {
        visual.simulate_keystrokes(stroke);
        paint(&mut visual);
        assert_eq!(top(&owner, &visual), expected, "{stroke}");
    }
}

#[gpui::test]
fn a_commit_made_outside_refreshes_the_tab(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    show(&owner, &mut visual);
    let head = fixture.commit_file("a.ts", WORKTREE);
    owner.read_with(&visual, |view, _| {
        view.request_git_status();
        view.git.session.as_ref().unwrap().drain();
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert!(matches!(&view.git.state.repo, Repo::Ready(ready) if ready.head.oid.as_ref() == Some(&head)));
    });
    active(&owner, &visual, |_, tab| {
        assert!(data(tab).layout(tab.mode).changes.is_empty())
    });
}

#[gpui::test]
fn a_binary_file_shows_a_notice(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, "old\0", "new\0");
    open(&owner, &mut visual, "a.ts", DiffBase::HeadVsWorktree);
    active(&owner, &visual, |_, tab| {
        let result = tab.content.as_ref().unwrap();
        assert!(matches!(result, Err(text) if text.contains("Binary files")));
    });
}

#[gpui::test]
fn a_new_file_shows_only_added_rows(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    fs::write(fixture.root.join("new.txt"), "one\ntwo\n").unwrap();
    open(&owner, &mut visual, "new.txt", DiffBase::HeadVsWorktree);
    active(&owner, &visual, |_, tab| {
        let rows = &data(tab).layout(tab.mode).rows;
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row.left.is_none() && row.kind == RowKind::Added)
        );
    });
}

#[gpui::test]
fn the_staged_diff_compares_only_index_against_head(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    fixture.git(&["add", "--", "a.ts"]);
    fs::write(fixture.root.join("a.ts"), "before\nunstaged\nafter\n").unwrap();
    open(&owner, &mut visual, "a.ts", DiffBase::IndexVsHead);
    active(&owner, &visual, |_, tab| {
        assert_eq!(tab.base.label(), "HEAD ↔ Index");
        assert_eq!(data(tab).left.line(1), "old");
        assert_eq!(data(tab).right.line(1), "new");
    });
    open(&owner, &mut visual, "a.ts", DiffBase::WorktreeVsIndex);
    active(&owner, &visual, |_, tab| {
        assert_eq!(tab.base.label(), "Index ↔ Working Tree");
        assert_eq!(data(tab).left.line(1), "new");
        assert_eq!(data(tab).right.line(1), "unstaged");
    });
}

#[gpui::test]
fn a_deleted_file_opens_by_path(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    fixture.commit_file("deleted.txt", "deleted\n");
    fs::remove_file(fixture.root.join("deleted.txt")).unwrap();
    open(
        &owner,
        &mut visual,
        "deleted.txt",
        DiffBase::WorktreeVsIndex,
    );
    active(&owner, &visual, |_, tab| {
        let rows = &data(tab).layout(tab.mode).rows;
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].kind, rows[0].right), (RowKind::Removed, None));
    });
}

#[gpui::test]
fn a_crlf_file_with_one_edit_has_one_change(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) =
        setup(cx, "before\r\nold\r\nafter", "before\r\nold\r\nafter");
    edit_source(&owner, &mut visual, "before\nnew\nafter");
    show(&owner, &mut visual);
    active(&owner, &visual, |_, tab| {
        let rows = &data(tab).layout(tab.mode).rows;
        assert_eq!(
            rows.iter().map(|row| row.kind).collect::<Vec<_>>(),
            [RowKind::Context, RowKind::Modified, RowKind::Context]
        );
    });
}

#[gpui::test]
fn a_filtered_file_shows_a_notice(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    fs::write(
        fixture.root.join(".gitattributes"),
        "filtered.txt filter=tempest\n",
    )
    .unwrap();
    fs::write(fixture.root.join("filtered.txt"), "working content\n").unwrap();
    open(
        &owner,
        &mut visual,
        "filtered.txt",
        DiffBase::HeadVsWorktree,
    );
    active(&owner, &visual, |_, tab| {
        assert!(
            matches!(&tab.content, Some(Err(text)) if text == "Changes unavailable for filtered files")
        );
    });
}

#[gpui::test]
fn only_visible_rows_are_shaped_on_a_large_file(cx: &mut TestAppContext) {
    let changes = (25..50_000).step_by(50).collect::<Vec<_>>();
    let (before, after) = changed_text(50_000, &changes);
    let (_fixture, owner, mut visual) = setup(cx, &before, &after);
    let id = show(&owner, &mut visual);
    let shaped = owner.read_with(&visual, |view, _| view.diff_ui(id).unwrap().shaped.clone());
    for mode in [DiffMode::SideBySide, DiffMode::Unified] {
        if mode == DiffMode::Unified {
            owner.update(&mut visual, |view, cx| view.toggle_diff_layout(cx));
        }
        shaped.borrow_mut().clear();
        scroll_to(&owner, &mut visual, 0);
        let viewport = visual.debug_bounds("diff-viewport").unwrap();
        let first = visual.debug_bounds("diff-row-0").unwrap();
        let second = visual.debug_bounds("diff-row-1").unwrap();
        let row_height = first.size.height;
        eprintln!(
            "{mode:?} measured diff row height: {} px",
            f32::from(row_height)
        );
        assert_eq!(row_height, length(20.));
        assert_eq!(second.origin.y - first.origin.y, row_height);
        let visible = (f32::from(viewport.size.height) / f32::from(row_height)).ceil() as usize;
        let assert_shaped = |first| {
            assert_eq!(
                shaped.borrow().iter().copied().collect::<Vec<_>>(),
                (first..first + visible).collect::<Vec<_>>()
            );
        };
        assert_shaped(0);
        shaped.borrow_mut().clear();
        scroll_to(&owner, &mut visual, 10_000);
        assert_shaped(10_000);
        active(&owner, &visual, |_, tab| {
            assert_eq!(tab.mode, mode);
            assert_eq!(data(tab).hunks, 1000);
            assert!(data(tab).layout(mode).rows.len() >= 50_000);
        });
    }
}

#[gpui::test]
fn a_long_line_scrolls_both_columns_together(cx: &mut TestAppContext) {
    let long = "x".repeat(500);
    let (_fixture, owner, mut visual) = setup(cx, &format!("old{long}"), &format!("new{long}"));
    show(&owner, &mut visual);
    paint(&mut visual);
    let positions = |visual: &mut VisualTestContext| {
        (
            visual
                .debug_bounds("diff-left-text-offset")
                .unwrap()
                .origin
                .x,
            visual
                .debug_bounds("diff-right-text-offset")
                .unwrap()
                .origin
                .x,
        )
    };
    let (left, right) = positions(&mut visual);
    let position = visual.debug_bounds("diff-viewport").unwrap().center();
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(length(-80.), length(0.))),
        ..Default::default()
    });
    paint(&mut visual);
    let (scrolled_left, scrolled_right) = positions(&mut visual);
    assert_eq!(scrolled_left - left, length(-80.));
    assert_eq!(scrolled_right - right, length(-80.));
}

#[gpui::test]
fn closing_the_tab_cancels_the_pending_read(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    let id = owner.update(&mut visual, |view, cx| {
        let id = view
            .open_git_diff("a.ts".into(), DiffBase::HeadVsWorktree, cx)
            .unwrap();
        assert!(
            view.documents
                .get(id)
                .unwrap()
                .diff()
                .unwrap()
                .content
                .is_none()
        );
        view.close_document(id, cx);
        id
    });
    paint(&mut visual);
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert!(view.documents.get(id).is_none());
        assert!(view.diff_ui(id).is_none());
    });
}

fn revision_change(
    fixture: &crate::git_test_support::Fixture,
    oid: &str,
) -> tempest_git::ChangedFile {
    fixture
        .open()
        .commit_details(oid, &tempest_git::Cancel::new())
        .unwrap()
        .files
        .into_iter()
        .find(|file| file.path == Path::new("a.ts"))
        .unwrap()
}

#[gpui::test]
fn a_revision_diff_of_an_added_file_has_an_empty_left_side(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    let oid = fixture.git(&["rev-parse", "HEAD"]);
    let file = revision_change(&fixture, &oid);
    owner.update(&mut visual, |view, cx| {
        view.open_revision_diff(&file, cx).unwrap()
    });
    visual.run_until_parked();
    active(&owner, &visual, |_, tab| {
        let data = data(tab);
        assert_eq!(data.layout(tab.mode).rows[0].kind, RowKind::Added);
        assert_eq!(data.right.line(1), "old");
    });
}

#[gpui::test]
fn a_revision_diff_of_a_deleted_file_has_an_empty_right_side(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    fixture.git(&["rm", "-f", "a.ts"]);
    fixture.git(&["commit", "-m", "Delete file"]);
    let file = revision_change(&fixture, &fixture.git(&["rev-parse", "HEAD"]));
    owner.update(&mut visual, |view, cx| {
        view.open_revision_diff(&file, cx).unwrap()
    });
    visual.run_until_parked();
    active(&owner, &visual, |_, tab| {
        let data = data(tab);
        assert_eq!(data.layout(tab.mode).rows[0].kind, RowKind::Removed);
        assert_eq!(data.left.line(1), "old");
    });
}

#[gpui::test]
fn opening_the_same_revision_pair_reuses_its_tab(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual) = setup(cx, HEAD, WORKTREE);
    let first = revision_change(&fixture, &fixture.git(&["rev-parse", "HEAD"]));
    let second_oid = fixture.commit_file("a.ts", "second\n");
    let second = revision_change(&fixture, &second_oid);
    owner.update(&mut visual, |view, cx| {
        let a = view.open_revision_diff(&first, cx).unwrap();
        let b = view.open_revision_diff(&second, cx).unwrap();
        assert_ne!(a, b);
        assert_eq!(view.open_revision_diff(&first, cx), Some(a));
    });
    visual.run_until_parked();
    active(&owner, &visual, |_, tab| {
        assert_eq!(data(tab).right.line(1), "old")
    });
}
