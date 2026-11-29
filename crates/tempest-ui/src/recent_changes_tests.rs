use gpui::{TestAppContext, Window};
use std::{fs, path::Path};
use tempest_history::{Capture, EventKind};

use crate::{
    owned_popup::Owned,
    refactor_test_support::Workbench,
    state::{
        actions::ActionId,
        local_history::{Row, Scope},
    },
};

const PANEL: &str = "recent-changes-panel";
const MARK: &str = "tiếng";

fn project(cx: &mut TestAppContext, symlink: bool) -> (tempfile::TempDir, Workbench) {
    cx.executor().allow_parking();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    fs::create_dir(&root).unwrap();
    let path = if symlink {
        let link = temp.path().join("alias");
        std::os::unix::fs::symlink(temp.path(), &link).unwrap();
        link.join("project")
    } else {
        root
    };
    let mut work = Workbench::new(&path, cx);
    work.update(|view, _, cx| view.begin_folder_trust(temp.path().join("support"), cx));
    work.settle();
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    work.settle();
    assert!(work.read(|view, _| view.history_recorder().is_some()));
    (temp, work)
}

fn record(work: &Workbench, kind: EventKind, label: Option<&str>, paths: &[&str]) -> u64 {
    let history = work.read(|view, _| view.history_recorder().unwrap().history());
    let captures = paths
        .iter()
        .map(|path| Capture::Content {
            path: Path::new(path),
            bytes: b"before\n",
        })
        .collect::<Vec<_>>();
    history.record(kind, label, &captures).unwrap().unwrap()
}

fn draw(work: &mut Workbench) {
    work.visual.update(|window: &mut Window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

fn open(work: &mut Workbench) {
    work.keys("alt-shift-c");
    assert!(work.bounds(PANEL).is_some());
    assert!(work.read(|view, _| view.recent_changes_rows().is_some()));
}

fn labels(work: &mut Workbench) {
    record(work, EventKind::Label, Some("Before release"), &[]);
    record(work, EventKind::Label, Some("Kiểm tra tiếng Việt"), &[]);
}

fn row_count(work: &Workbench) -> usize {
    work.read(|view, _| view.popup.as_ref().unwrap().state.filtered.len())
}

#[gpui::test]
fn the_shortcut_opens_and_closes_the_popup(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    open(&mut work);
    work.keys("alt-shift-c");
    assert!(work.bounds(PANEL).is_none());
    assert!(work.read(|view, _| view.editor_focused()));
}

#[gpui::test]
fn symlinked_roots_show_project_relative_paths(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, true);
    record(&work, EventKind::Refactor, Some("Rename"), &["src/name.ts"]);
    open(&mut work);
    assert!(work.bounds("src/name.ts").is_some());
    work.read(|view, _| {
        assert_eq!(
            view.recent_changes_rows().unwrap()[0].detail.as_deref(),
            Some("src/name.ts")
        );
    });
}

#[gpui::test]
fn choosing_one_file_selects_its_exact_revision_and_shows_revert(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    let path = "note.txt";
    work.write(path, "current\n");
    let group = record(&work, EventKind::Refactor, Some("Rename"), &[path]);
    let history = work.read(|view, _| view.history_recorder().unwrap().history());
    history
        .record(
            EventKind::Save,
            None,
            &[Capture::Content {
                path: Path::new(path),
                bytes: b"newer save\n",
            }],
        )
        .unwrap();
    open(&mut work);
    work.keys("enter");
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert_eq!(tab.scope, Scope::File(path.into()));
        assert!(matches!(tab.rows[tab.selected.unwrap()], Row::Revision { ref revision } if revision.group == Some(group)));
        let diff = tab.diff.content.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(diff.left.line(0), "before");
        assert_eq!(diff.right.line(0), "current");
    });
    assert!(work.bounds("history-revert-revision").is_some());
}

#[gpui::test]
fn choosing_multiple_files_opens_the_expanded_project_group_with_revert(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    work.write("a.txt", "current A\n");
    work.write("b.txt", "current B\n");
    let group = record(
        &work,
        EventKind::Vcs,
        Some("Before Checkout"),
        &["a.txt", "b.txt"],
    );
    open(&mut work);
    work.click("recent-changes-row-0");
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert_eq!(tab.scope, Scope::Folder("".into()));
        assert!(matches!(tab.rows[tab.selected.unwrap()], Row::Group { group: selected, .. } if selected == group));
    });
    assert!(work.bounds("history-revert-group").is_some());
    assert!(work.bounds("history-row-1").is_some());
    assert!(work.bounds("history-row-2").is_some());
    work.click("history-row-1");
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        let diff = tab.diff.content.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(diff.left.line(0), "before");
        assert_eq!(diff.right.line(0), "current A");
    });
    work.click("history-row-0");
    work.click("history-revert-group");
    assert_eq!(fs::read(work.root.join("a.txt")).unwrap(), b"before\n");
    assert_eq!(fs::read(work.root.join("b.txt")).unwrap(), b"before\n");
}

#[gpui::test]
fn choosing_a_project_label_opens_its_group_at_that_time(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    let group = record(&work, EventKind::Label, Some("Checkpoint"), &[]);
    record(&work, EventKind::Label, Some("Later"), &[]);
    open(&mut work);
    work.keys("down enter");
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert_eq!(tab.scope, Scope::Folder("".into()));
        assert!(matches!(tab.rows[tab.selected.unwrap()], Row::Group { group: selected, .. } if selected == group));
    });
}

#[gpui::test]
fn choosing_an_external_edit_shows_its_preimage_and_reverts_it(cx: &mut TestAppContext) {
    use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};

    let (_temp, mut work) = project(cx, false);
    let file = "note.txt";
    work.write(file, "before\n");
    let path = work.root.join(file);
    work.open(&path);
    fs::write(&path, "after\n").unwrap();
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.handle_watch_event(
                Ok(ProjectEvent::Changes(vec![ProjectChange {
                    path: file.into(),
                    kind: ChangeKind::Changed,
                }])),
                cx,
            );
        });
    });
    work.settle();
    work.update(|view, _, _| view.flush_local_history_for_test(cx));
    open(&mut work);
    work.keys("enter");
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        let diff = tab.diff.content.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(diff.left.line(0), "before");
        assert_eq!(diff.right.line(0), "after");
        assert!(!diff.layout(tab.diff.mode).changes.is_empty());
        assert!(
            ActionId::RevertToRevision
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    work.click("history-revert-revision");
    let document = work.open(&path);
    assert_eq!(work.text(document), "before\n");
}

/// One watcher batch changes `a.txt` and removes `b.txt`; both have a stored revision.
fn mixed_external_batch(
    cx: &mut TestAppContext,
    deletion_first: bool,
) -> (tempfile::TempDir, Workbench) {
    use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};

    let (temp, mut work) = project(cx, false);
    record(&work, EventKind::Save, None, &["a.txt", "b.txt"]);
    work.write("a.txt", "after\n");
    let mut changes = vec![
        ProjectChange {
            path: "a.txt".into(),
            kind: ChangeKind::Changed,
        },
        ProjectChange {
            path: "b.txt".into(),
            kind: ChangeKind::Removed,
        },
    ];
    if deletion_first {
        changes.reverse();
    }
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.handle_watch_event(Ok(ProjectEvent::Changes(changes)), cx);
        });
    });
    work.settle();
    work.update(|view, _, _| view.flush_local_history_for_test(cx));
    open(&mut work);
    work.keys("enter");
    (temp, work)
}

fn assert_changed_file_shows_before_and_after(work: &mut Workbench) {
    work.click("history-row-1");
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        let diff = tab.diff.content.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(diff.left.line(0), "before");
        assert_eq!(diff.right.line(0), "after");
    });
}

fn assert_mixed_batch_restores_and_reverts(work: &mut Workbench) {
    work.click("history-row-2");
    work.read(|view, _| {
        let id = view.documents.active.unwrap();
        assert!(
            view.can_restore_history(id),
            "the deleted file must be restorable"
        );
    });
    work.click("history-row-0");
    work.click("history-revert-group");
    assert_eq!(fs::read(work.root.join("b.txt")).unwrap(), b"before\n");
    assert_eq!(fs::read(work.root.join("a.txt")).unwrap(), b"before\n");
}

#[gpui::test]
fn a_mixed_external_batch_restores_its_deletion_and_reverts_its_change(cx: &mut TestAppContext) {
    let (_temp, mut work) = mixed_external_batch(cx, false);
    assert_changed_file_shows_before_and_after(&mut work);
    assert_mixed_batch_restores_and_reverts(&mut work);
}

#[gpui::test]
fn a_deletion_first_external_batch_shows_its_change_as_before_and_after(cx: &mut TestAppContext) {
    let (_temp, mut work) = mixed_external_batch(cx, true);
    assert_changed_file_shows_before_and_after(&mut work);
    assert_mixed_batch_restores_and_reverts(&mut work);
}

#[gpui::test]
fn choosing_a_label_shows_revision_context_at_the_checkpoint(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    work.write("note.txt", "later\n");
    record(&work, EventKind::Save, None, &["note.txt"]);
    let label = record(&work, EventKind::Label, Some("Checkpoint"), &[]);
    let store = work.read(|view, _| view.history_recorder().unwrap().history());
    store
        .record(
            EventKind::Save,
            None,
            &[Capture::Content {
                path: Path::new("note.txt"),
                bytes: b"later\n",
            }],
        )
        .unwrap();
    open(&mut work);
    work.keys("enter");
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert!(
            matches!(&tab.rows[tab.selected.unwrap()], Row::Group { group, files, .. }
            if *group == label && files.iter().any(|file| file.path == Path::new("note.txt"))),
            "the selected label must show its checkpoint files"
        );
    });
    work.click("history-row-2");
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        let diff = tab.diff.content.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(diff.left.line(0), "before");
        assert_eq!(diff.right.line(0), "later");
    });
}

#[gpui::test]
fn marked_text_paints_in_the_query_and_filters(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    labels(&mut work);
    open(&mut work);
    assert_eq!(row_count(&work), 2);
    work.mark(MARK);
    draw(&mut work);
    assert_eq!(row_count(&work), 1);
    assert_eq!(
        crate::popup::QUERY_PAINT.with(|paint| paint.borrow().0.clone()),
        MARK
    );
    assert!(work.bounds("Kiểm tra tiếng Việt").is_some());
}

#[gpui::test]
fn enter_commits_the_mark_before_opening_the_selected_row(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    labels(&mut work);
    open(&mut work);
    work.mark(MARK);
    work.keys("enter");
    assert!(work.bounds(PANEL).is_some());
    work.read(|view, _| {
        let input = view.line_input.as_ref().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.serialize(), MARK);
    });
    work.keys("enter");
    assert!(work.bounds(PANEL).is_none());
    assert!(work.read(|view, _| view.documents.active().unwrap().local_history().is_some()));
}

#[gpui::test]
fn escape_clears_the_mark_before_dismissing_the_popup(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    labels(&mut work);
    open(&mut work);
    work.mark(MARK);
    work.keys("escape");
    assert!(work.bounds(PANEL).is_some());
    assert!(work.read(|view, _| view.input_composition().is_none()));
    assert_eq!(row_count(&work), 2);
    work.keys("escape");
    assert!(work.bounds(PANEL).is_none());
}

#[gpui::test]
fn tab_keeps_the_mark_in_the_query(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    labels(&mut work);
    open(&mut work);
    work.mark(MARK);
    work.keys("tab shift-tab");
    work.update(|view, window, _| {
        assert!(matches!(view.owned_popup(), Some(Owned::RecentChanges(_))));
        assert!(view.focus_handle.is_focused(window));
        assert_eq!(view.input_composition().unwrap().text, MARK);
        assert!(
            view.line_input
                .as_ref()
                .unwrap()
                .buffer
                .serialize()
                .is_empty()
        );
    });
}

#[gpui::test]
fn five_thousand_groups_shape_only_visible_rows(cx: &mut TestAppContext) {
    use crate::state::recent_changes;
    use tempest_history::Event;

    let (_temp, mut work) = project(cx, false);
    open(&mut work);
    let events = (0..5000)
        .map(|id| Event {
            id: 0,
            at_ms: id,
            group: id,
            kind: EventKind::Label,
            path: None,
            index: None,
            object: None,
            len: 0,
            label: Some(format!("Checkpoint {id}")),
            from: None,
        })
        .collect::<Vec<_>>();
    work.update(|view, _, cx| view.publish_recent_changes(Ok(recent_changes::rows(&events)), cx));
    assert_eq!(row_count(&work), 5000);
    let scroll = work.read(|view, _| view.popup.as_ref().unwrap().scroll.clone());
    for (first, selector) in [
        (0, "recent-changes-row-0"),
        (4_000, "recent-changes-row-4000"),
    ] {
        crate::recent_changes::SHAPED_ROWS.with(|rows| rows.borrow_mut().clear());
        scroll.scroll_to_item_strict(first, gpui::ScrollStrategy::Top);
        draw(&mut work);
        let height = work.bounds("recent-changes-list").unwrap().size.height;
        let row_height = work.bounds(selector).unwrap().size.height;
        let visible = (f32::from(height) / f32::from(row_height)).ceil() as usize;
        crate::recent_changes::SHAPED_ROWS.with(|rows| {
            let rows = rows.borrow();
            assert!(rows.contains(&first));
            assert!(
                rows.iter()
                    .all(|&row| row == 0 || (first..first + visible).contains(&row))
            );
        });
    }
}

#[gpui::test]
fn filtering_fifty_thousand_groups_leaves_the_input_turn_free(cx: &mut TestAppContext) {
    use crate::state::recent_changes;
    use tempest_history::Event;

    let (_temp, mut work) = project(cx, false);
    open(&mut work);
    let events = (1..=50_000)
        .map(|id| Event {
            id: 0,
            at_ms: id,
            group: id,
            kind: EventKind::Label,
            path: None,
            index: None,
            object: None,
            len: 0,
            label: Some(format!("Checkpoint {id}")),
            from: None,
        })
        .collect::<Vec<_>>();
    let rows = recent_changes::rows(&events);
    work.update(|view, _, cx| {
        view.publish_recent_changes(Ok(rows), cx);
        assert_eq!(view.popup.as_ref().unwrap().state.filtered.len(), 50_000);
        let input = view.line_input.as_mut().unwrap();
        input.buffer = tempest_text::Buffer::new("Checkpoint 49999");
        view.sync_owned_popup(cx);
        assert_ne!(
            view.popup.as_ref().unwrap().state.query(),
            "Checkpoint 49999",
            "input turn synchronously scanned and ranked 50,000 groups"
        );
        view.line_input.as_mut().unwrap().buffer = tempest_text::Buffer::new("Checkpoint 50000");
        view.sync_owned_popup(cx);
    });
    draw(&mut work);
    work.settle();
    assert_eq!(row_count(&work), 1);
    assert!(work.bounds("Checkpoint 50000").is_some());
}

#[gpui::test]
fn no_events_shows_a_static_empty_state(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    open(&mut work);
    assert!(work.bounds("No recent changes").is_some());
    work.keys("enter");
    assert!(work.bounds(PANEL).is_some());
}

#[gpui::test]
fn a_dialog_disables_the_action(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    work.update(|view, _, cx| {
        view.replace_dialog(Some(crate::state::dialog::Dialog::notice(
            "Notice".into(),
            "Open".into(),
        )));
        cx.notify();
    });
    work.settle();
    assert!(work.read(|view, _| {
        !ActionId::RecentChanges
            .spec()
            .enabled(&view.action_context(), true)
    }));
    work.keys("alt-shift-c");
    assert!(work.bounds(PANEL).is_none());
}

#[gpui::test]
fn editor_composition_disables_the_action(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    let path = work.write("notes.txt", "current\n");
    work.open(&path);
    work.mark(MARK);
    assert!(work.read(|view, _| {
        !ActionId::RecentChanges
            .spec()
            .enabled(&view.action_context(), true)
    }));
    work.keys("alt-shift-c");
    assert!(work.bounds(PANEL).is_none());
    assert!(work.read(|view, _| view.input_composition().is_some()));
}

#[gpui::test]
fn the_popup_does_not_toggle_during_composition(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    labels(&mut work);
    open(&mut work);
    work.mark(MARK);
    work.keys("alt-shift-c");
    assert!(work.bounds(PANEL).is_some());
    assert!(work.read(|view, _| view.input_composition().is_some()));
}

#[gpui::test]
fn no_matching_results_keeps_the_query_open(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx, false);
    labels(&mut work);
    open(&mut work);
    work.visual.simulate_input("missing path");
    work.settle();
    assert_eq!(row_count(&work), 0);
    assert!(work.bounds("No matching changes").is_some());
    work.keys("enter");
    assert!(work.bounds(PANEL).is_some());
}
