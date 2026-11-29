use std::{fs, path::Path};

use gpui::{Entity, TestAppContext};
use tempest_text::{EditCommand, EditKind};

use crate::{
    foundation::Foundation,
    state::{
        documents::{DocumentId, Documents},
        git_view::{DiffBase, DiffMode, DiffRows, DiffTab, GitView},
        local_history::{HistoryTab, Scope},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

fn open_history(documents: &mut Documents, path: &Path) -> DocumentId {
    documents.open_view(
        path.to_owned(),
        GitView::History(HistoryTab::new(
            Scope::File(path.file_name().unwrap().into()),
            path.to_owned(),
        )),
    )
}

fn shell(cx: &mut TestAppContext) -> Entity<Foundation> {
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
    });
    cx.add_window(Foundation::new).root(cx).unwrap()
}

#[test]
fn the_file_history_tab_has_its_own_label_and_key() {
    let mut documents = Documents::default();
    let path = Path::new("src/a.ts");
    let history = open_history(&mut documents, path);
    assert_eq!(documents.active().unwrap().name(), "a.ts (History)");
    assert_eq!(
        documents.active().unwrap().tab_label("src/a.ts"),
        "src/a.ts (History)"
    );
    let source = documents.request_open(path.into(), None).unwrap().id;
    let diff = documents.open_view(
        path.into(),
        GitView::Diff(DiffTab::new(path.into(), DiffBase::HeadVsWorktree)),
    );
    assert_ne!(history, source);
    assert_ne!(history, diff);
    assert_eq!(open_history(&mut documents, path), history);
    assert_eq!(documents.active, Some(history));
    assert_eq!(documents.tabs.len(), 3);
}

#[test]
fn history_and_diff_accessors_share_the_same_diff_tab() {
    let mut documents = Documents::default();
    let id = open_history(&mut documents, Path::new("a.ts"));
    let doc = documents.get_mut(id).unwrap();
    assert!(doc.is_diff());
    assert!(doc.merge().is_none());
    assert_eq!(doc.diff().unwrap().base.label(), "Revision ↔ Current");
    assert!(doc.diff().unwrap().base.uses_worktree());
    doc.diff_mut().unwrap().mode = DiffMode::Unified;
    assert_eq!(doc.local_history().unwrap().diff.mode, DiffMode::Unified);
    doc.local_history_mut().unwrap().diff.mode = DiffMode::SideBySide;
    assert_eq!(doc.diff().unwrap().mode, DiffMode::SideBySide);
}

#[gpui::test]
fn typing_and_save_leave_a_history_tab_and_its_file_unchanged(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.ts");
    fs::write(&path, "current").unwrap();
    let owner = shell(cx);
    owner.update(cx, |view, cx| {
        let id = open_history(&mut view.documents, &path);
        let context = view.action_context();
        assert!(context.read_only);
        assert!(!context.document_writable);
        assert!(view.editor(true, cx).is_none());
        view.edit(EditCommand::Insert("edit"), EditKind::Typing, cx);
        assert!(!view.start_save(id, false, false, cx));
        let doc = view.documents.get(id).unwrap();
        assert!(doc.buffer.is_none() && doc.file.is_none());
        assert!(!doc.dirty);
        assert_eq!(doc.version, 0);
    });
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(path).unwrap(), "current");
}

#[gpui::test]
fn history_has_no_recent_file_run_lane_or_breakpoints(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.test.ts");
    fs::write(&path, "test('example', () => {});").unwrap();
    let owner = shell(cx);
    owner.update(cx, |view, cx| {
        let id = open_history(&mut view.documents, &path);
        view.documents
            .complete_open(id, Ok(tempest_project::open_file(&path).unwrap()));
        view.documents
            .complete_reload(id, 0, tempest_project::open_file(&path).unwrap())
            .unwrap();
        view.documents.switch(id);
        let doc = view.documents.active().unwrap();
        assert!(doc.buffer.is_none() && doc.key().is_none());
        assert_eq!(view.documents.recent.keys().count(), 0);
        assert_eq!(view.run_lane_width(doc, cx.global::<ThemeAdapter>()), 0.);
        assert!(!doc.supports_breakpoints());
    });
}

#[gpui::test]
fn git_sync_leaves_history_diff_content_alone(cx: &mut TestAppContext) {
    let owner = shell(cx);
    owner.update(cx, |view, cx| {
        let id = open_history(&mut view.documents, Path::new("a.ts"));
        let data = DiffRows::build(b"revision", b"current").unwrap();
        view.documents
            .get_mut(id)
            .unwrap()
            .diff_mut()
            .unwrap()
            .content = Some(Ok(data));
        view.sync_diff_tab(cx);
        let doc = view.documents.get(id).unwrap();
        let data = doc
            .diff()
            .unwrap()
            .content
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap();
        assert_eq!(data.left.line(0), "revision");
        assert_eq!(data.right.line(0), "current");
    });
}

#[gpui::test]
fn a_writable_file_is_a_revert_target_from_a_read_only_history_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("a.ts");
    fs::write(&path, "current").unwrap();
    let owner = shell(cx);
    owner.update(cx, |view, _| {
        let history = open_history(&mut view.documents, &path);
        assert!(view.action_context().read_only);
        assert!(view.documents.history_target_is_writable(history));
        let source = view.documents.request_open(path.clone(), None).unwrap().id;
        view.documents
            .complete_open(source, Ok(tempest_project::open_file(&path).unwrap()));
        view.documents.switch(history);
        assert!(view.documents.history_target_is_writable(history));
        view.documents.get_mut(source).unwrap().read_only_reason = Some("Read-only".into());
        assert!(!view.documents.history_target_is_writable(history));
    });
}

#[test]
fn a_closed_target_must_be_a_writable_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.ts");
    fs::write(&path, "current").unwrap();
    let mut documents = Documents::default();
    let history = open_history(&mut documents, &path);
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    assert!(!documents.history_target_is_writable(history));
    fs::remove_file(&path).unwrap();
    assert!(!documents.history_target_is_writable(history));
}

use crate::{
    refactor_test_support::Workbench,
    state::local_history::{Row, Select, Status},
    theme_adapter::length,
};
use gpui::ScrollStrategy;
use std::time::Duration;
use tempest_history::{Capture, EventKind};
use tempest_text::{Change, SelectionSet, Transaction};

const FILE: &str = "src/a.ts";
const OTHER: &str = "src/nested/b.ts";

fn record_files(work: &Workbench, kind: EventKind, files: &[(&str, &str)]) -> u64 {
    let history = work.read(|view, _| view.history_recorder().unwrap().history());
    let captures: Vec<_> = files
        .iter()
        .map(|(path, text)| Capture::Content {
            path: Path::new(path),
            bytes: text.as_bytes(),
        })
        .collect();
    history.record(kind, None, &captures).unwrap().unwrap()
}

fn show_folder(work: &mut Workbench, path: &str, preferred: Option<Select>) -> DocumentId {
    let id = work.update(|view, window, cx| {
        let id = view
            .open_local_history_tab(Scope::Folder(path.into()), preferred, cx)
            .unwrap();
        view.focus_editor(window, cx);
        id
    });
    work.settle();
    paint(work);
    id
}

fn select_first_file(work: &mut Workbench) {
    work.click("history-disclosure-0");
    work.click("history-row-1");
    paint(work);
}

#[gpui::test]
fn project_history_lists_every_group_and_subfolder_history_filters_them(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    record_files(&work, EventKind::Save, &[(FILE, "first")]);
    let outside = record_files(&work, EventKind::Save, &[("outside.ts", "elsewhere")]);
    let history = work.read(|view, _| view.history_recorder().unwrap().history());
    let label = history
        .record(EventKind::Label, Some("Checkpoint"), &[])
        .unwrap()
        .unwrap();
    let group_ids = |work: &Workbench| {
        work.read(|view, _| {
            view.documents
                .active()
                .unwrap()
                .local_history()
                .unwrap()
                .rows
                .iter()
                .map(|row| {
                    let Row::Group { group, .. } = row else {
                        panic!("expected a group");
                    };
                    *group
                })
                .collect::<Vec<_>>()
        })
    };
    let project = show_folder(&mut work, "", None);
    let ids = group_ids(&work);
    assert_eq!(ids.len(), 3);
    assert_eq!(ids[..2], [label, outside]);
    assert_ne!(show_folder(&mut work, "src", None), project);
    assert_eq!(group_ids(&work), [ids[2]]);
}

#[gpui::test]
fn expanding_a_group_exposes_its_files_and_selecting_one_loads_its_diff(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    fs::create_dir(work.root.join("src/nested")).unwrap();
    fs::write(work.root.join(OTHER), "another current\n").unwrap();
    record_files(
        &work,
        EventKind::Refactor,
        &[(FILE, "first revision"), (OTHER, "second revision")],
    );
    show_folder(&mut work, "src", None);
    assert!(work.bounds("history-row-1").is_none());
    select_first_file(&mut work);
    assert!(work.bounds("history-row-2").is_some());
    assert_eq!(
        comparison(&work),
        ("first revision".into(), "current".into())
    );
    work.click("history-row-2");
    assert_eq!(
        comparison(&work),
        ("second revision".into(), "another current".into())
    );
    work.click("history-disclosure-0");
    paint(&mut work);
    assert!(work.bounds("history-row-1").is_none());
}

#[gpui::test]
fn selecting_a_group_by_id_in_project_history_keeps_its_scope(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let older = record_files(&work, EventKind::Refactor, &[(FILE, "first")]);
    record_files(&work, EventKind::External, &[(FILE, "newest")]);
    show_folder(&mut work, "", Some(Select::Group(older)));
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert_eq!(tab.selected, Some(1));
    });
}

#[gpui::test]
fn folder_history_shows_project_relative_file_paths_through_a_symlink(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    record_files(&work, EventKind::Save, &[(FILE, "before")]);
    show_folder(&mut work, "src", None);
    select_first_file(&mut work);
    assert!(work.bounds("diff-path:src/a.ts").is_some());
}

#[gpui::test]
fn a_folder_without_events_shows_its_empty_state(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    record_files(&work, EventKind::Save, &[("elsewhere.ts", "outside")]);
    show_folder(&mut work, "src", None);
    assert!(work.bounds("No history for this folder yet").is_some());
}

fn watched(work: &mut Workbench, path: &str, kind: tempest_project::ChangeKind) {
    use tempest_project::{ProjectChange, ProjectEvent};
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.handle_watch_event(
                Ok(ProjectEvent::Changes(vec![ProjectChange {
                    path: path.into(),
                    kind,
                }])),
                cx,
            );
        });
    });
    work.settle();
}

fn undo_folder_operation(work: &mut Workbench) {
    work.update(|view, window, cx| {
        view.focus_region(crate::state::focus::FocusRegion::Tree, window, cx);
    });
    work.keys("cmd-z");
    assert!(work.read(|view, _| view.dialog.as_ref().unwrap().title.starts_with("Undo ")));
    work.keys("tab enter");
    work.settle();
}

fn show_deleted_file(work: &mut Workbench, cx: &mut TestAppContext) {
    record_files(
        work,
        EventKind::Save,
        &[(FILE, "restored\r\nwith mixed endings\n")],
    );
    fs::remove_file(work.root.join(FILE)).unwrap();
    watched(work, FILE, tempest_project::ChangeKind::Removed);
    work.update(|view, _, _| view.flush_local_history_for_test(cx));
    show_folder(work, "src", None);
    select_first_file(work);
}

#[gpui::test]
fn a_deleted_file_displays_its_revision_against_empty_and_offers_restore(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    show_deleted_file(&mut work, cx);
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        let diff = tab.diff.content.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(diff.left.line(0), "restored");
        let rows = &diff.layout(tab.diff.mode).rows;
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|row| row.right.is_none()));
    });
    assert!(work.bounds("history-restore-file").is_some());
}

#[gpui::test]
fn restore_keeps_crlf_line_endings(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    record_files(&work, EventKind::Save, &[(FILE, "first\r\nsecond\r\n")]);
    fs::remove_file(work.root.join(FILE)).unwrap();
    show_folder(&mut work, "src", None);
    select_first_file(&mut work);
    work.click("history-restore-file");
    assert_eq!(
        fs::read(work.root.join(FILE)).unwrap(),
        b"first\r\nsecond\r\n"
    );
}

#[gpui::test]
fn restoring_an_empty_revision_creates_the_file_and_records_the_revert(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    record_files(&work, EventKind::Save, &[(FILE, "")]);
    fs::remove_file(work.root.join(FILE)).unwrap();
    show_folder(&mut work, "src", None);
    select_first_file(&mut work);
    work.click("history-restore-file");
    assert_eq!(fs::read(work.root.join(FILE)).unwrap(), b"");
    work.update(|view, _, _| view.flush_local_history_for_test(cx));
    let events = work.read(|view, _| view.history_recorder().unwrap().history().events().unwrap());
    assert!(events.iter().any(|event| {
        event.kind == EventKind::Revert
            && event.path.as_deref() == Some(Path::new(FILE))
            && event.len == 0
    }));
}

#[gpui::test]
fn restore_recreates_the_stored_bytes_and_records_one_undoable_revert(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    show_deleted_file(&mut work, cx);
    let path = work.root.join(FILE);
    let before = work.read(|view, _| view.workspace_history.revision());
    work.click("history-restore-file");
    assert_eq!(
        fs::read(&path).unwrap(),
        b"restored\r\nwith mixed endings\n"
    );
    assert_eq!(
        work.read(|view, _| view.workspace_history.revision()),
        before + 1
    );
    watched(&mut work, FILE, tempest_project::ChangeKind::Changed);
    work.update(|view, _, _| view.flush_local_history_for_test(cx));
    let events = work.read(|view, _| view.history_recorder().unwrap().history().events().unwrap());
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::Revert)
            .count(),
        1
    );
    assert!(events.iter().all(|event| event.kind != EventKind::External));
    undo_folder_operation(&mut work);
    assert!(!path.exists());
}

#[gpui::test]
fn restore_recreates_missing_parents_after_an_external_folder_removal(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    fs::create_dir(work.root.join("src/nested")).unwrap();
    fs::write(work.root.join(OTHER), "second").unwrap();
    record_files(
        &work,
        EventKind::Save,
        &[(FILE, "first"), (OTHER, "second")],
    );
    fs::remove_dir_all(work.root.join("src")).unwrap();
    watched(&mut work, "src", tempest_project::ChangeKind::Removed);
    work.update(|view, _, _| view.flush_local_history_for_test(cx));
    show_folder(&mut work, "src", None);
    work.read(|view, _| {
        let rows = &view
            .documents
            .active()
            .unwrap()
            .local_history()
            .unwrap()
            .rows;
        let Row::Group { files, .. } = &rows[0] else {
            panic!("expected the directory deletion group");
        };
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|file| file.deleted));
    });
    work.click("history-disclosure-0");
    work.click("history-row-2");
    paint(&mut work);
    let path = work.root.join(OTHER);
    work.click("history-restore-file");
    assert_eq!(fs::read(&path).unwrap(), b"second");
    undo_folder_operation(&mut work);
    assert!(!path.exists());
    assert!(path.parent().unwrap().is_dir());
}

#[gpui::test]
fn restore_refuses_a_path_recreated_since_the_diff(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    show_deleted_file(&mut work, cx);
    let path = work.root.join(FILE);
    fs::write(&path, "").unwrap();
    work.click("history-restore-file");
    assert_eq!(fs::read(&path).unwrap(), b"");
    assert!(work.read(|view, _| {
        view.dialog
            .as_ref()
            .unwrap()
            .title
            .starts_with("Could not restore")
    }));
}

#[gpui::test]
fn restore_refuses_a_symlink_ancestor_without_creating_directories_outside(
    cx: &mut TestAppContext,
) {
    let (temp, mut work) = fixture(cx);
    record_files(&work, EventKind::Save, &[(OTHER, "stored")]);
    show_folder(&mut work, "src", None);
    select_first_file(&mut work);
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::remove_dir_all(work.root.join("src")).unwrap();
    std::os::unix::fs::symlink(&outside, work.root.join("src")).unwrap();
    work.click("history-restore-file");
    assert!(!outside.join("nested").exists());
    assert!(work.read(|view, _| {
        view.dialog
            .as_ref()
            .unwrap()
            .title
            .starts_with("Could not restore")
    }));
}

#[gpui::test]
fn a_group_reverts_all_files_as_one_workspace_undo(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let other = work.write("src/b.ts", "second current\n");
    let path = work.root.join(FILE);
    let missing = work.root.join("src/removed.ts");
    record_files(
        &work,
        EventKind::Refactor,
        &[
            (FILE, "first before\n"),
            ("src/b.ts", "second before\n"),
            ("src/removed.ts", "third before\n"),
        ],
    );
    show_folder(&mut work, "src", None);
    work.click("history-revert-group");
    assert_eq!(fs::read(&path).unwrap(), b"first before\n");
    assert_eq!(fs::read(&other).unwrap(), b"second before\n");
    assert_eq!(fs::read(&missing).unwrap(), b"third before\n");
    undo_folder_operation(&mut work);
    assert_eq!(fs::read(&path).unwrap(), b"current\n");
    assert_eq!(fs::read(&other).unwrap(), b"second current\n");
    assert!(!missing.exists());
}

#[gpui::test]
fn a_group_conflict_blocks_revert_for_every_file(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let other = work.write("src/b.ts", "second current\n");
    let mut permissions = fs::metadata(&other).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&other, permissions).unwrap();
    record_files(
        &work,
        EventKind::Refactor,
        &[(FILE, "first before\n"), ("src/b.ts", "second before\n")],
    );
    show_folder(&mut work, "src", None);
    work.click("history-revert-group");
    assert_eq!(fs::read(work.root.join(FILE)).unwrap(), b"current\n");
    assert_eq!(fs::read(other).unwrap(), b"second current\n");
    assert!(work.read(|view, _| {
        view.dialog
            .as_ref()
            .unwrap()
            .title
            .starts_with("Could not revert")
    }));
}

fn fixture(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench) {
    cx.executor().allow_parking();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(FILE), "current\n").unwrap();
    let link = temp.path().join("linked");
    std::os::unix::fs::symlink(temp.path(), &link).unwrap();
    let mut work = Workbench::new(&link.join("project"), cx);
    work.update(|view, _, cx| view.begin_folder_trust(temp.path().join("support"), cx));
    work.settle();
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    work.settle();
    assert!(work.read(|view, _| view.history_recorder().is_some()));
    (temp, work)
}

fn seed(work: &Workbench, kind: EventKind, text: &str, label: Option<&str>) -> u64 {
    let history = work.read(|view, _| view.history_recorder().unwrap().history());
    history
        .record(
            kind,
            label,
            &[Capture::Content {
                path: Path::new(FILE),
                bytes: text.as_bytes(),
            }],
        )
        .unwrap();
    history.revisions(Path::new(FILE)).unwrap()[0].revision.id
}

fn show(work: &mut Workbench, select: Option<Select>) -> DocumentId {
    let id = work.update(|view, window, cx| {
        let id = view
            .open_local_history_tab(Scope::File(FILE.into()), select, cx)
            .unwrap();
        view.focus_editor(window, cx);
        id
    });
    work.settle();
    id
}

fn comparison(work: &Workbench) -> (String, String) {
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        let diff = tab.diff.content.as_ref().unwrap().as_ref().unwrap();
        (diff.left.line(0).into(), diff.right.line(0).into())
    })
}

fn paint(work: &mut Workbench) {
    work.visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

fn revert_fixture(
    cx: &mut TestAppContext,
    previous: &str,
    current: &str,
    open: bool,
) -> (tempfile::TempDir, Workbench, Option<DocumentId>, DocumentId) {
    let (temp, mut work) = fixture(cx);
    let path = work.root.join(FILE);
    fs::write(&path, current).unwrap();
    seed(&work, EventKind::Baseline, previous, None);
    let file = open.then(|| work.open(&path));
    let history = show(&mut work, None);
    paint(&mut work);
    (temp, work, file, history)
}

fn revert_enabled(work: &Workbench) -> bool {
    work.read(|view, _| {
        ActionId::RevertToRevision
            .spec()
            .enabled(&view.action_context(), true)
    })
}

fn edit_revert_target(view: &mut Foundation, id: DocumentId, text: &str) {
    let doc = view.documents.get_mut(id).unwrap();
    let len = doc.buffer.as_ref().unwrap().len_bytes();
    let tx = Transaction::new(
        vec![Change::new(0..len, text)],
        doc.selections.clone(),
        SelectionSet::default(),
    );
    doc.apply(&tx, EditKind::Isolated, Duration::ZERO).unwrap();
}

#[gpui::test]
fn the_header_reverts_a_clean_open_buffer_and_one_undo_restores_it(cx: &mut TestAppContext) {
    let (_temp, mut work, file, _) = revert_fixture(cx, "before\n", "current\n", true);
    let file = file.unwrap();
    assert!(revert_enabled(&work));
    assert!(work.read(|view, _| view.action_context().read_only));
    work.click("history-revert-revision");
    assert_eq!(work.text(file), "before\n");
    assert!(work.read(|view, _| view.documents.get(file).unwrap().dirty));
    assert_eq!(fs::read(work.root.join(FILE)).unwrap(), b"current\n");
    work.open(&work.root.join(FILE));
    work.keys("cmd-z");
    assert_eq!(work.text(file), "current\n");
    assert!(!work.read(|view, _| view.documents.get(file).unwrap().dirty));
}

#[gpui::test]
fn one_undo_preserves_the_edits_that_were_dirty_before_reverting(cx: &mut TestAppContext) {
    let (_temp, mut work, file, _) = revert_fixture(cx, "before\n", "current\n", true);
    let file = file.unwrap();
    work.update(|view, _, cx| {
        edit_revert_target(view, file, "unsaved\n");
        cx.notify();
    });
    work.settle();
    assert_eq!(comparison(&work).1, "unsaved");
    work.visual.dispatch_action(actions::RevertToRevision);
    work.settle();
    assert_eq!(work.text(file), "before\n");
    work.open(&work.root.join(FILE));
    work.keys("cmd-z");
    assert_eq!(work.text(file), "unsaved\n");
    assert!(work.read(|view, _| view.documents.get(file).unwrap().dirty));
    work.keys("cmd-z");
    assert_eq!(work.text(file), "current\n");
}

#[gpui::test]
fn a_closed_file_is_reverted_on_disk_and_restored_by_workspace_undo(cx: &mut TestAppContext) {
    let (_temp, mut work, _, _) = revert_fixture(cx, "before\n", "current\n", false);
    assert!(revert_enabled(&work));
    work.click("history-revert-revision");
    let path = work.root.join(FILE);
    assert_eq!(fs::read(&path).unwrap(), b"before\n");
    work.update(|view, window, cx| {
        view.focus_region(crate::state::focus::FocusRegion::Tree, window, cx);
    });
    work.keys("cmd-z");
    assert!(work.read(|view, _| {
        view.dialog
            .as_ref()
            .unwrap()
            .title
            .starts_with("Undo Revert to ")
    }));
    work.keys("tab enter");
    assert_eq!(fs::read(&path).unwrap(), b"current\n");
}

#[gpui::test]
fn a_revert_group_records_the_unsaved_preimage_and_revision_time(cx: &mut TestAppContext) {
    let (_temp, mut work, file, _) = revert_fixture(cx, "before\n", "current\n", true);
    work.update(|view, _, cx| {
        edit_revert_target(view, file.unwrap(), "unsaved\n");
        cx.notify();
    });
    work.settle();
    let history = work.read(|view, _| view.history_recorder().unwrap().history());
    let revision = history.revisions(Path::new(FILE)).unwrap().remove(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let time = crate::state::local_history::time_label(revision.revision.saved_at_ms, now);
    work.click("history-revert-revision");
    work.update(|view, _, _| view.flush_local_history_for_test(cx));
    work.settle();
    let events = history.events().unwrap();
    let reverts: Vec<_> = events
        .iter()
        .filter(|event| event.kind == EventKind::Revert)
        .collect();
    assert_eq!(reverts.len(), 1);
    let event = reverts[0];
    assert_eq!(event.label, Some(format!("Revert to {time}")));
    assert_eq!(event.path.as_deref(), Some(Path::new(FILE)));
    assert_eq!(
        history
            .content(event.object.as_deref().unwrap(), event.len)
            .unwrap(),
        b"unsaved\n"
    );
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert!(
            tab.rows
                .iter()
                .any(|row| matches!(row, Row::Revision { revision }
            if revision.kind == Some(EventKind::Revert)))
        );
    });
}

#[gpui::test]
fn a_chevron_reverts_only_its_run_inside_a_hunk(cx: &mut TestAppContext) {
    let (_temp, mut work, _, _) =
        revert_fixture(cx, "old1\nsame\nold2\n", "new1\nsame\nnew2\n", false);
    work.click("history-revert-change-1");
    assert_eq!(
        fs::read(work.root.join(FILE)).unwrap(),
        b"new1\nsame\nold2\n"
    );
}

#[gpui::test]
fn reverting_a_change_keeps_the_current_files_crlf_line_endings(cx: &mut TestAppContext) {
    let (_temp, mut work, _, _) =
        revert_fixture(cx, "old\nsame\nold2\n", "new\r\nsame\r\nnew2\r\n", false);
    work.click("diff-layout");
    paint(&mut work);
    work.click("history-revert-change-0");
    assert_eq!(
        fs::read(work.root.join(FILE)).unwrap(),
        b"old\r\nsame\r\nnew2\r\n"
    );
}

#[gpui::test]
fn reverting_the_last_change_reinstates_a_last_line_without_a_newline(cx: &mut TestAppContext) {
    let (_temp, mut work, _, _) = revert_fixture(cx, "same\nlast", "same\nreplacement\n", false);
    work.click("history-revert-change-0");
    assert_eq!(fs::read(work.root.join(FILE)).unwrap(), b"same\nlast");
}

#[gpui::test]
fn a_buffer_changed_since_the_diff_refuses_revert_and_rebuilds_the_diff(cx: &mut TestAppContext) {
    let (_temp, mut work, file, history) = revert_fixture(cx, "before\n", "current\n", true);
    let file = file.unwrap();
    work.update(|view, _, cx| {
        let stamp = view.diff_ui(history).unwrap().history.stamp;
        edit_revert_target(view, file, "newer\n");
        view.revert_history_revision(history, stamp, Some(0), cx);
        assert!(view.dialog.as_ref().unwrap().body.contains("stale"));
    });
    work.settle();
    assert_eq!(comparison(&work).1, "newer");
    assert_eq!(work.text(file), "newer\n");
}

#[gpui::test]
fn disk_bytes_changed_since_the_diff_refuse_revert_of_a_closed_file(cx: &mut TestAppContext) {
    let (_temp, mut work, _, _) = revert_fixture(cx, "before\n", "current\n", false);
    let path = work.root.join(FILE);
    fs::write(&path, "external\n").unwrap();
    work.click("history-revert-revision");
    assert_eq!(fs::read(&path).unwrap(), b"external\n");
    assert!(work.read(|view, _| {
        view.dialog
            .as_ref()
            .unwrap()
            .body
            .contains("changed on disk")
    }));
    assert_eq!(comparison(&work).1, "external");
}

#[gpui::test]
fn an_open_revert_plan_keeps_its_disk_conflict_stamp(cx: &mut TestAppContext) {
    use crate::local_history_view::{ComparedText, RevertTarget};

    let (_temp, mut work, file, _) = revert_fixture(cx, "before\n", "current\n", true);
    let file = file.unwrap();
    let path = work.root.join(FILE);
    work.update(|view, _, cx| {
        let version = view.documents.get(file).unwrap().version;
        let plan = view
            .revert_plan(&[RevertTarget {
                path: path.clone(),
                source: Some((file, version)),
                text: ComparedText {
                    missing: false,
                    after: None,
                    revision: "before\n".into(),
                    current: "current\n".into(),
                },
                block: None,
            }])
            .unwrap();
        fs::write(&path, "changed on disk\n").unwrap();
        view.apply_revert(plan, "Revert to earlier revision".into(), cx);
        assert!(view.dialog.is_some());
    });
    work.settle();
    assert_eq!(work.text(file), "current\n");
    assert_eq!(fs::read(&path).unwrap(), b"changed on disk\n");
}

#[gpui::test]
fn identical_revision_and_current_text_disable_revert(cx: &mut TestAppContext) {
    let (_temp, mut work, _, _) = revert_fixture(cx, "same\n", "same\n", false);
    assert!(!revert_enabled(&work));
    assert!(work.bounds("history-revert-change-0").is_none());
    work.click("history-revert-revision");
    assert_eq!(fs::read(work.root.join(FILE)).unwrap(), b"same\n");
}

#[gpui::test]
fn history_revert_restores_line_endings_in_open_and_closed_files(cx: &mut TestAppContext) {
    for open in [false, true] {
        let (_temp, mut work, file, _) = revert_fixture(cx, "same\n", "same\r\n", open);
        let path = work.root.join(FILE);
        assert!(
            revert_enabled(&work),
            "whole-file revert must be enabled for different serialized bytes"
        );
        work.click("history-revert-revision");
        if let Some(file) = file {
            assert_eq!(work.text(file), "same\n");
            work.open(&path);
            work.keys("cmd-z");
            assert_eq!(work.text(file), "same\r\n");
        } else {
            assert_eq!(fs::read(&path).unwrap(), b"same\n");
            undo_folder_operation(&mut work);
            assert_eq!(fs::read(&path).unwrap(), b"same\r\n");
        }
    }
}

#[gpui::test]
fn history_rejected_restore_leaves_missing_parent_directories_untouched(cx: &mut TestAppContext) {
    use crate::local_history_view::{ComparedText, RevertTarget};

    let (_temp, mut work) = fixture(cx);
    let parent = work.root.join("a");
    let path = parent.join("b/c.ts");
    work.update(|view, _, cx| {
        let before = view.workspace_history.revision();
        let plan = view
            .revert_plan(&[RevertTarget {
                path: path.clone(),
                source: None,
                text: ComparedText {
                    missing: true,
                    after: None,
                    revision: "before\n".into(),
                    current: "".into(),
                },
                block: None,
            }])
            .unwrap();
        view.file_operation = true;
        view.apply_revert(plan, "Restore deleted file".into(), cx);
        assert_eq!(view.workspace_history.revision(), before);
    });
    assert!(
        !parent.exists(),
        "the rejected restore created its missing parents"
    );
    assert!(!path.exists());
}

#[gpui::test]
fn history_revert_prepares_a_single_file_plan_before_starting_apply(cx: &mut TestAppContext) {
    let (_temp, mut work, _, id) = revert_fixture(cx, "before\n", "current\n", false);
    work.update(|view, _, cx| {
        let stamp = view.diff_ui(id).unwrap().history.stamp;
        view.revert_history_revision(id, stamp, None, cx);
        assert!(
            !view.file_operation,
            "single-file plan was built during the action callback"
        );
    });
    work.settle();
    assert_eq!(fs::read(work.root.join(FILE)).unwrap(), b"before\n");
}

#[gpui::test]
fn a_read_only_target_disables_revert_even_when_text_differs(cx: &mut TestAppContext) {
    let (_temp, mut work, file, _) = revert_fixture(cx, "before\n", "current\n", true);
    work.update(|view, _, cx| {
        view.documents
            .get_mut(file.unwrap())
            .unwrap()
            .read_only_reason = Some("Read only".into());
        cx.notify();
    });
    paint(&mut work);
    assert!(!revert_enabled(&work));
    assert!(work.bounds("history-revert-change-0").is_none());
    work.click("history-revert-revision");
    assert_eq!(work.text(file.unwrap()), "current\n");
}

#[gpui::test]
fn change_start_controls_have_tooltips_and_do_not_scroll_the_diff(cx: &mut TestAppContext) {
    let previous: String = (0..120).map(|line| format!("line {line}\n")).collect();
    let current = previous
        .replace("line 20\n", "first\n")
        .replace("line 24\n", "second\n");
    let (_temp, mut work, _, id) = revert_fixture(cx, &previous, &current, false);
    work.update(|view, _, _| view.tooltips = crate::tooltip::TooltipHost::new(0.));
    work.keys("f7");
    paint(&mut work);
    let control = work.bounds("history-revert-change-0").unwrap();
    assert!(work.bounds("history-revert-change-1").is_some());
    assert!(work.bounds("history-revert-change-2").is_none());
    work.visual
        .simulate_mouse_move(control.center(), None, gpui::Modifiers::default());
    work.settle();
    assert!(work.bounds("tooltip-panel").is_some());
    work.read(|view, _| {
        for selector in ["history-revert-change-0", "history-revert-change-1"] {
            assert_eq!(
                view.tooltips.content_for(selector),
                Some(crate::state::tooltip::Content::Text(
                    "Revert this change".into()
                ))
            );
        }
    });
    let offset = |work: &Workbench| {
        work.read(|view, _| {
            view.diff_ui(id)
                .unwrap()
                .scroll
                .0
                .borrow()
                .base_handle
                .offset()
                .y
        })
    };
    let top = offset(&work);
    assert!(top < length(0.));
    work.click("history-revert-change-0");
    paint(&mut work);
    assert_eq!(offset(&work), top);
    assert_eq!(
        fs::read_to_string(work.root.join(FILE)).unwrap(),
        current.replace("first\n", "line 20\n")
    );
}

#[gpui::test]
fn recorded_revisions_select_the_newest_and_compare_with_disk(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    seed(&work, EventKind::Baseline, "first", None);
    let newest = seed(&work, EventKind::Refactor, "second", Some("Rename"));
    show(&mut work, None);
    assert_eq!(comparison(&work), ("second".into(), "current".into()));
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert_eq!(tab.rows.len(), 2);
        assert_eq!(tab.selected, Some(0));
        assert!(matches!(&tab.rows[0], Row::Revision { revision }
            if revision.revision.id == newest && revision.label.as_deref() == Some("Rename")));
    });
}

#[gpui::test]
fn history_uses_the_dirty_buffer_and_refreshes_after_an_edit(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    seed(&work, EventKind::Baseline, "revision", None);
    let path = work.root.join(FILE);
    let source = work.open(&path);
    let edit = |view: &mut Foundation, text| {
        let doc = view.documents.get_mut(source).unwrap();
        let len = doc.buffer.as_ref().unwrap().len_bytes();
        doc.apply(
            &Transaction::new(
                vec![Change::new(0..len, text)],
                SelectionSet::caret(0),
                SelectionSet::caret(0),
            ),
            EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
    };
    work.update(|view, _, _| edit(view, "first edit"));
    show(&mut work, None);
    assert_eq!(comparison(&work), ("revision".into(), "first edit".into()));
    work.update(|view, _, cx| {
        edit(view, "next edit");
        cx.notify();
    });
    work.settle();
    assert_eq!(comparison(&work), ("revision".into(), "next edit".into()));
    assert_eq!(fs::read_to_string(path).unwrap(), "current\n");
}

#[gpui::test]
fn selecting_another_row_rebuilds_the_diff_and_rejects_a_late_result(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    seed(&work, EventKind::Baseline, "older", None);
    seed(&work, EventKind::Save, "newer", None);
    let id = show(&mut work, None);
    let stamp = work.read(|view, _| view.diff_ui(id).unwrap().history.stamp);
    paint(&mut work);
    work.click("history-row-1");
    assert_eq!(comparison(&work), ("older".into(), "current".into()));
    work.update(|view, _, cx| {
        let result = DiffRows::build(b"newer", b"current").map(|rows| {
            (
                rows,
                crate::local_history_view::ComparedText {
                    missing: false,
                    after: None,
                    revision: "newer".into(),
                    current: "current".into(),
                },
            )
        });
        view.finish_local_history_diff(id, stamp, result, cx);
    });
    assert_eq!(comparison(&work), ("older".into(), "current".into()));
}

#[gpui::test]
fn a_file_without_revisions_shows_the_empty_state(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let history = work.read(|view, _| view.history_recorder().unwrap().history());
    history
        .record(EventKind::Label, Some("Milestone"), &[])
        .unwrap();
    show(&mut work, None);
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert_eq!(tab.status, Status::Empty);
        assert!(tab.selected.is_none());
    });
    paint(&mut work);
    assert!(work.bounds("No history for this file yet").is_some());
}

#[gpui::test]
fn the_header_path_is_project_relative_through_a_symlink(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    work.open(&work.root.join(FILE));
    show(&mut work, None);
    paint(&mut work);
    assert!(work.bounds("diff-path:src/a.ts").is_some());
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert_ne!(view.project_root.as_deref(), Some(work.root.as_path()));
        assert_eq!(tab.scope, Scope::File(FILE.into()));
        assert_eq!(tab.diff.path, work.root.join(FILE));
    });
}

#[gpui::test]
fn the_diff_shortcuts_and_layout_button_work_in_history(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let before: String = (0..160).map(|line| format!("line {line}\n")).collect();
    let after = before
        .replace("line 15\n", "first\n")
        .replace("line 60\n", "second\n");
    seed(&work, EventKind::Baseline, &before, None);
    fs::write(work.root.join(FILE), after).unwrap();
    let id = show(&mut work, None);
    paint(&mut work);
    for (key, line) in [("f7", 15), ("f7", 60), ("shift-f7", 15)] {
        work.keys(key);
        paint(&mut work);
        work.read(|view, _| {
            let scroll = &view.diff_ui(id).unwrap().scroll;
            let top = scroll.0.borrow().base_handle.offset().y;
            assert_eq!(-top, length(line as f32 * 20.));
        });
    }
    work.click("diff-layout");
    work.read(|view, _| {
        assert_eq!(
            view.documents.active().unwrap().diff().unwrap().mode,
            DiffMode::Unified
        );
    });
}

#[gpui::test]
fn five_thousand_history_rows_shape_only_the_viewport(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let id = show(&mut work, None);
    let (scroll, shaped) = work.update(|view, _, cx| {
        let tab = view
            .documents
            .get_mut(id)
            .unwrap()
            .local_history_mut()
            .unwrap();
        tab.status = Status::Ready;
        tab.rows = (0..5_000)
            .map(|group| Row::Label {
                at_ms: group,
                group,
                text: format!("Label {group}"),
            })
            .collect();
        let ui = &view.diff_ui(id).unwrap().history;
        cx.notify();
        (ui.scroll.clone(), ui.shaped.clone())
    });
    for (first, selector) in [(0, "history-row-0"), (1_500, "history-row-1500")] {
        shaped.borrow_mut().clear();
        scroll.scroll_to_item_strict(first, ScrollStrategy::Top);
        paint(&mut work);
        let height = work.bounds("history-list").unwrap().size.height;
        let row_height = work.visual.debug_bounds(selector).unwrap().size.height;
        let visible = (f32::from(height) / f32::from(row_height)).ceil() as usize;
        assert!(shaped.borrow().contains(&first));
        // UniformList may also measure the first item to resolve its row height.
        assert!(
            shaped
                .borrow()
                .iter()
                .all(|&i| i == 0 || (first..first + visible).contains(&i))
        );
    }
}

#[gpui::test]
fn grouped_saves_can_be_expanded_and_an_older_save_selected(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let older = seed(&work, EventKind::Save, "first save", None);
    seed(&work, EventKind::Save, "second save", None);
    show(&mut work, None);
    assert_eq!(comparison(&work).0, "second save");
    paint(&mut work);
    work.click("history-disclosure-0");
    paint(&mut work);
    work.click("history-row-2");
    assert_eq!(comparison(&work).0, "first save");
    work.click("history-disclosure-0");
    assert_eq!(comparison(&work).0, "first save");
    work.click("history-row-0");
    assert_eq!(comparison(&work).0, "second save");
    show(&mut work, Some(Select::Revision(older)));
    assert_eq!(comparison(&work).0, "first save");
}

use crate::{
    actions,
    state::{actions::ActionId, tooltip::Rect},
    tree::ContextMenuRequest,
};
use gpui::point;

#[gpui::test]
fn show_history_action_opens_one_tab_and_focuses_it_again(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let source = work.open(&work.root.join(FILE));
    work.visual.dispatch_action(actions::ShowHistory);
    work.settle();
    let id = work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.name(), "a.ts (History)");
        doc.id
    });
    work.update(|view, _, cx| {
        view.documents.switch(source);
        cx.notify();
    });
    work.settle();
    work.keys("shift-cmd-p");
    work.visual.simulate_input("Show History");
    work.settle();
    work.read(|view, _| {
        let popup = view.popup.as_ref().expect("command palette");
        let index = popup.state.filtered[popup.state.selected.unwrap()].index;
        assert_eq!(popup.actions[index], ActionId::ShowHistory);
    });
    work.keys("enter");
    work.visual.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
    });
    work.settle();
    work.read(|view, _| {
        assert_eq!(view.documents.active, Some(id));
        assert_eq!(view.documents.tabs.len(), 2);
    });
}

#[gpui::test]
fn the_editor_menu_opens_history_through_the_local_history_submenu(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    work.open(&work.root.join(FILE));
    let effect = work.update(|view, _, cx| {
        view.request_editor_menu(0, point(length(100.), length(100.)), cx);
        let state = &mut view.menu.as_mut().unwrap().state;
        let index = state.levels[0]
            .rows
            .iter()
            .position(|row| row.title() == "Local History")
            .unwrap();
        state.activate(0, index);
        let row = &state.levels[1].rows[0];
        assert_eq!(row.action, Some(ActionId::ShowHistory));
        assert!(row.enabled);
        state.activate(1, 0)
    });
    work.settle();
    work.update(|view, window, cx| view.menu_effect(effect, window, cx));
    work.settle();
    assert!(work.read(|view, _| view.documents.active().unwrap().local_history().is_some()));
}

#[gpui::test]
fn the_tree_menu_opens_both_files_and_folders(cx: &mut TestAppContext) {
    let (temp, mut work) = fixture(cx);
    let other = work.root.join("other.ts");
    fs::write(&other, "other").unwrap();
    work.open(&other);
    let path = temp.path().join("linked").join("project").join(FILE);
    let folder = path.parent().unwrap();
    for (target, expected) in [
        (folder.parent().unwrap(), Scope::Folder("".into())),
        (folder, Scope::Folder("src".into())),
        (&path, Scope::File(FILE.into())),
    ] {
        let folder = matches!(expected, Scope::Folder(_));
        let effect = work.update(|view, _, cx| {
            view.open_tree_menu(
                ContextMenuRequest {
                    key: vec![],
                    path: target.into(),
                    folder,
                    expanded: false,
                    pointer: Rect::default(),
                    label: Rect::default(),
                },
                cx,
            );
            let state = &mut view.menu.as_mut().unwrap().state;
            let index = state.levels[0]
                .rows
                .iter()
                .position(|row| row.action == Some(ActionId::ShowHistory))
                .unwrap();
            assert!(state.levels[0].rows[index].enabled);
            assert!(view.action_context().history_target);
            view.menu.as_mut().unwrap().state.activate(0, index)
        });
        work.settle();
        work.update(|view, window, cx| view.menu_effect(effect, window, cx));
        work.settle();
        work.read(|view, _| {
            assert!(view.menu_target.is_none());
            assert_eq!(
                view.documents
                    .active()
                    .unwrap()
                    .local_history()
                    .unwrap()
                    .scope,
                expected
            );
        });
    }
}

#[gpui::test]
fn show_history_requires_a_project_recorder_and_file_target(cx: &mut TestAppContext) {
    let (temp, mut work) = fixture(cx);
    let owner = shell(cx);
    owner.read_with(cx, |view, _| assert!(!view.action_context().history_target));
    work.open(&work.root.join(FILE));
    assert!(work.read(|view, _| view.action_context().history_target));
    let mut no_recorder = Workbench::new(&temp.path().join("project"), cx);
    no_recorder.open(&work.root.join(FILE));
    assert!(!no_recorder.read(|view, _| view.action_context().history_target));
    no_recorder.update(|view, _, cx| {
        view.request_editor_menu(0, point(length(100.), length(100.)), cx);
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(rows.iter().all(|row| row.title() != "Local History"));
    });
    work.update(|view, _, cx| {
        view.documents
            .request_open("Untitled".into(), None)
            .unwrap();
        cx.notify();
    });
    assert!(!work.read(|view, _| view.action_context().history_target));
}

#[gpui::test]
fn down_selects_the_next_revision_and_scrolls_it_into_view(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    for revision in 0..40 {
        seed(
            &work,
            EventKind::Baseline,
            &format!("revision {revision}"),
            None,
        );
    }
    let id = show(&mut work, None);
    paint(&mut work);
    let scroll_offset = |work: &Workbench| {
        work.read(|view, _| {
            view.diff_ui(id)
                .unwrap()
                .history
                .scroll
                .0
                .borrow()
                .base_handle
                .offset()
                .y
        })
    };
    assert_eq!(scroll_offset(&work), length(0.));
    work.keys("down");
    assert_eq!(comparison(&work).0, "revision 38");
    work.keys("down ".repeat(38).trim_end());
    paint(&mut work);
    assert_eq!(comparison(&work).0, "revision 0");
    assert!(scroll_offset(&work) < length(0.));
    let viewport = work.bounds("history-list").unwrap();
    let row = work.bounds("history-row-39").unwrap();
    assert!(viewport.contains(&row.center()));
}

#[gpui::test]
fn up_stays_on_the_first_revision(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    seed(&work, EventKind::Baseline, "older", None);
    seed(&work, EventKind::Save, "newer", None);
    let id = show(&mut work, None);
    paint(&mut work);
    let stamp = work.read(|view, _| view.diff_ui(id).unwrap().history.stamp);
    work.keys("up");
    assert_eq!(comparison(&work).0, "newer");
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert_eq!(tab.selected, Some(0));
        assert_eq!(view.diff_ui(id).unwrap().history.stamp, stamp);
    });
}

#[gpui::test]
fn the_revision_arrows_leave_git_diff_keystrokes_unhandled(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    seed(&work, EventKind::Baseline, "older", None);
    seed(&work, EventKind::Save, "newer", None);
    let history = show(&mut work, None);
    let path = work.root.join(FILE);
    let diff = work.update(|view, window, cx| {
        let id = view.documents.open_view(
            path.clone(),
            GitView::Diff(DiffTab::new(path, DiffBase::HeadVsWorktree)),
        );
        view.focus_editor(window, cx);
        id
    });
    paint(&mut work);
    work.visual.update(|window, cx| {
        for key in ["up", "down"] {
            assert!(!window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx));
        }
    });
    work.read(|view, _| {
        assert_eq!(view.documents.active, Some(diff));
        let tab = view
            .documents
            .get(history)
            .unwrap()
            .local_history()
            .unwrap();
        assert_eq!(tab.selected, Some(0));
    });
}

#[gpui::test]
fn revision_arrows_keep_working_after_a_click_in_the_list(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    seed(&work, EventKind::Baseline, "oldest", None);
    seed(&work, EventKind::Refactor, "middle", Some("Rename"));
    seed(&work, EventKind::Save, "newest", None);
    show(&mut work, None);
    paint(&mut work);
    work.click("history-row-1");
    assert_eq!(comparison(&work).0, "middle");
    work.keys("down");
    assert_eq!(comparison(&work).0, "oldest");
    work.keys("up");
    assert_eq!(comparison(&work).0, "middle");
}

#[gpui::test]
fn move_up_requires_unobstructed_history_list_focus(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    seed(&work, EventKind::Baseline, "older", None);
    seed(&work, EventKind::Save, "newer", None);
    show(&mut work, None);
    let move_up_available = |work: &mut Workbench| {
        paint(work);
        work.visual
            .update(|window, cx| window.is_action_available(&crate::actions::MoveUp, cx))
    };

    assert!(move_up_available(&mut work));
    work.update(|view, _, cx| view.request_about(cx));
    assert!(work.read(|view, _| view.dialog.is_some()));
    assert!(!move_up_available(&mut work), "About should block MoveUp");
    work.keys("escape");
    assert!(move_up_available(&mut work));

    work.update(|view, window, cx| {
        view.focus_region(crate::state::focus::FocusRegion::Tree, window, cx);
    });
    assert!(
        !move_up_available(&mut work),
        "Tree focus should block MoveUp"
    );
}

fn select_bytes(view: &mut Foundation, file: DocumentId, start: usize, end: usize) {
    let doc = view.documents.get_mut(file).unwrap();
    doc.selections.selections = vec![tempest_text::Selection {
        anchor: end,
        head: start,
    }];
}

fn selection_fixture(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench, DocumentId, u64) {
    let (temp, mut work) = fixture(cx);
    let path = work.root.join(FILE);
    fs::write(&path, "outside-new\ncurrent\ntail\n").unwrap();
    seed(
        &work,
        EventKind::Baseline,
        "outside-old\nfirst\ntail\n",
        None,
    );
    let changed = seed(&work, EventKind::Save, "outside-old\nstored\ntail\n", None);
    seed(&work, EventKind::Save, "outside-new\nstored\ntail\n", None);
    let file = work.open(&path);
    work.update(|view, _, cx| {
        select_bytes(
            view,
            file,
            "outside-new\n".len(),
            "outside-new\ncurrent\n".len(),
        );
        cx.notify();
    });
    work.settle();
    (temp, work, file, changed)
}

fn show_selection(work: &mut Workbench) -> DocumentId {
    work.visual
        .dispatch_action(actions::ShowHistoryForSelection);
    work.settle();
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(
            doc.local_history().unwrap().scope,
            Scope::Selection {
                path: FILE.into(),
                lines: 1..2
            }
        );
        doc.id
    })
}

#[gpui::test]
fn selection_history_lists_the_changed_revision_and_omits_an_unrelated_edit(
    cx: &mut TestAppContext,
) {
    let (_temp, mut work, _, changed) = selection_fixture(cx);
    show_selection(&mut work);
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        let [Row::Revision { revision }] = tab.rows.as_slice() else {
            panic!("expected only the edit to the selected line");
        };
        assert_eq!(revision.revision.id, changed);
    });
}

#[gpui::test]
fn selection_history_compares_only_the_tracked_lines(cx: &mut TestAppContext) {
    let (_temp, mut work, _, _) = selection_fixture(cx);
    show_selection(&mut work);
    assert_eq!(comparison(&work), ("stored".into(), "current".into()));
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert_eq!(
            tab.diff
                .content
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .line_count(),
            1
        );
    });
}

#[gpui::test]
fn selection_hunk_revert_offsets_both_sides_without_editing_surrounding_lines(
    cx: &mut TestAppContext,
) {
    let (_temp, mut work) = fixture(cx);
    let path = work.root.join(FILE);
    fs::write(&path, "inserted\nheader\ncurrent\ntail\n").unwrap();
    seed(&work, EventKind::Baseline, "header\nfirst\ntail\n", None);
    seed(&work, EventKind::Save, "header\nstored\ntail\n", None);
    let file = work.open(&path);
    work.update(|view, _, cx| {
        select_bytes(
            view,
            file,
            "inserted\nheader\n".len(),
            "inserted\nheader\ncurrent\n".len(),
        );
        cx.notify();
    });
    work.settle();
    work.visual
        .dispatch_action(actions::ShowHistoryForSelection);
    work.settle();
    paint(&mut work);
    work.click("history-revert-change-0");
    assert_eq!(work.text(file), "inserted\nheader\nstored\ntail\n");
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "inserted\nheader\ncurrent\ntail\n"
    );
    undo_folder_operation(&mut work);
    assert_eq!(work.text(file), "inserted\nheader\ncurrent\ntail\n");
}

#[gpui::test]
fn selection_header_revert_is_also_limited_to_the_tracked_lines(cx: &mut TestAppContext) {
    let (_temp, mut work, file, _) = selection_fixture(cx);
    show_selection(&mut work);
    paint(&mut work);
    work.click("history-revert-revision");
    assert_eq!(work.text(file), "outside-new\nstored\ntail\n");
}

#[gpui::test]
fn selection_revert_preserves_crlf_and_keeps_the_next_line_separate(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.root.join(FILE);
    fs::write(&path, "header\r\ncurrent\r\ntail\r\n").unwrap();
    seed(&work, EventKind::Baseline, "header\nbefore", None);
    seed(&work, EventKind::Save, "header\nstored", None);
    let file = work.open(&path);
    work.update(|view, _, cx| {
        edit_revert_target(view, file, "header\nunsaved\ntail\n");
        select_bytes(view, file, "header\n".len(), "header\nunsaved\n".len());
        cx.notify();
    });
    work.settle();
    show_selection(&mut work);
    assert_eq!(comparison(&work), ("stored".into(), "unsaved".into()));
    paint(&mut work);
    work.click("history-revert-revision");
    assert_eq!(work.text(file), "header\r\nstored\r\ntail\r\n");
}

#[gpui::test]
fn selection_history_action_is_disabled_for_an_empty_selection(cx: &mut TestAppContext) {
    let (_temp, mut work, file, _) = selection_fixture(cx);
    work.update(|view, _, _| select_bytes(view, file, 0, 0));
    assert!(work.read(|view, _| {
        !ActionId::ShowHistoryForSelection
            .spec()
            .enabled(&view.action_context(), true)
    }));
}

#[gpui::test]
fn selection_history_action_is_disabled_for_multiple_selections(cx: &mut TestAppContext) {
    let (_temp, mut work, file, _) = selection_fixture(cx);
    work.update(|view, _, _| {
        view.documents
            .get_mut(file)
            .unwrap()
            .selections
            .selections
            .push(tempest_text::Selection::caret(0));
    });
    assert!(work.read(|view, _| {
        !ActionId::ShowHistoryForSelection
            .spec()
            .enabled(&view.action_context(), true)
    }));
}

#[gpui::test]
fn opening_another_selection_cancels_pending_background_tracking(cx: &mut TestAppContext) {
    let (_temp, mut work, _, _) = selection_fixture(cx);
    let (first, second, cancelled) = work.update(|view, _, cx| {
        let first = view
            .open_local_history_tab(
                Scope::Selection {
                    path: FILE.into(),
                    lines: 0..1,
                },
                None,
                cx,
            )
            .unwrap();
        let cancelled = view
            .diff_ui(first)
            .unwrap()
            .history
            .selection_cancel_flag()
            .unwrap();
        let second = view
            .open_local_history_tab(
                Scope::Selection {
                    path: FILE.into(),
                    lines: 1..2,
                },
                None,
                cx,
            )
            .unwrap();
        let first_doc = view.documents.get(first).unwrap().local_history().unwrap();
        let second_doc = view.documents.get(second).unwrap().local_history().unwrap();
        assert_eq!(first_doc.status, Status::Loading);
        assert_eq!(second_doc.status, Status::Loading);
        assert!(second_doc.rows.is_empty());
        (first, second, cancelled)
    });
    assert!(cancelled.load(std::sync::atomic::Ordering::Relaxed));
    work.settle();
    work.read(|view, _| {
        assert!(
            view.documents
                .get(first)
                .unwrap()
                .local_history()
                .unwrap()
                .rows
                .is_empty()
        );
        assert_eq!(
            view.documents
                .get(second)
                .unwrap()
                .local_history()
                .unwrap()
                .status,
            Status::Ready
        );
    });
}

#[gpui::test]
fn selection_history_is_reachable_from_the_editor_submenu(cx: &mut TestAppContext) {
    let (_temp, mut work, _, _) = selection_fixture(cx);
    let effect = work.update(|view, _, cx| {
        view.request_editor_menu("outside-new\n".len(), point(length(100.), length(100.)), cx);
        let state = &mut view.menu.as_mut().unwrap().state;
        let index = state.levels[0]
            .rows
            .iter()
            .position(|row| row.title() == "Local History")
            .unwrap();
        state.activate(0, index);
        let row = &state.levels[1].rows[1];
        assert_eq!(row.action, Some(ActionId::ShowHistoryForSelection));
        assert!(row.enabled);
        state.activate(1, 1)
    });
    work.settle();
    work.update(|view, window, cx| view.menu_effect(effect, window, cx));
    work.settle();
    assert_eq!(comparison(&work), ("stored".into(), "current".into()));
}

const FILTER_FIELD: &str = "history-filter-input";
const FILTER_MARK: &str = "tiếng";

fn filter_fixture(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench, DocumentId) {
    let (temp, mut work) = fixture(cx);
    seed(&work, EventKind::Baseline, "Old TIẾNG line", None);
    seed(&work, EventKind::Refactor, "Unrelated line", Some("tiếng"));
    seed(&work, EventKind::Baseline, "New tiếng line", None);
    let id = show(&mut work, None);
    paint(&mut work);
    (temp, work, id)
}

fn filter_text(work: &mut Workbench, text: &str) {
    work.visual.simulate_input(text);
    work.settle();
}

fn filter_count(work: &Workbench) -> usize {
    work.read(|view, _| {
        view.documents
            .active()
            .unwrap()
            .local_history()
            .unwrap()
            .rows
            .len()
    })
}

fn filter_is_focused(work: &Workbench, id: DocumentId) -> bool {
    work.read(|view, _| {
        view.owned_popup() == Some(&crate::owned_popup::Owned::HistoryFilter(id))
            && view.focus.owns(crate::state::focus::FocusRegion::Query)
    })
}

#[gpui::test]
fn filter_click_focuses_the_inline_query_without_an_overlay(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    filter_text(&mut work, FILTER_MARK);
    paint(&mut work);
    assert!(filter_is_focused(&work, id));
    assert!(work.bounds("picker-panel").is_none());
    assert_eq!(
        crate::popup::QUERY_PAINT.with(|paint| paint.borrow().clone()),
        (FILTER_MARK.into(), false, false)
    );
}

#[gpui::test]
fn filter_action_focuses_the_revision_query(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.visual.update(|window, cx| {
        use crate::{actions, state::actions::ActionId};
        window.dispatch_action(actions::action(ActionId::FilterHistory), cx);
    });
    work.settle();
    assert!(filter_is_focused(&work, id));
}

#[gpui::test]
fn filter_matches_content_case_insensitively_and_preserves_order(cx: &mut TestAppContext) {
    let (_temp, mut work, _) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    filter_text(&mut work, "TIẾNG");
    assert_eq!(filter_count(&work), 2);
    assert_eq!(comparison(&work).0, "New tiếng line");
    work.keys("down");
    assert_eq!(comparison(&work).0, "Old TIẾNG line");
    work.keys("escape");
    assert_eq!(filter_count(&work), 3);
}

#[gpui::test]
fn filter_cancels_on_new_query_and_rejects_late_results(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    work.update(|view, window, cx| {
        use gpui::EntityInputHandler as _;
        view.replace_text_in_range(None, "Old", window, cx);
        view.sync_owned_popup(cx);
        let (old_stamp, cancelled) = view.history_filter_request_for_test(id).unwrap();
        view.replace_text_in_range(None, " ", window, cx);
        view.sync_owned_popup(cx);
        assert!(cancelled.load(std::sync::atomic::Ordering::Relaxed));
        assert_ne!(
            view.history_filter_request_for_test(id).unwrap().0,
            old_stamp
        );
        view.finish_history_filter(id, old_stamp, Vec::new(), cx);
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .local_history()
                .unwrap()
                .rows
                .len(),
            3
        );
    });
    work.settle();
    assert_eq!(filter_count(&work), 1);
    assert_eq!(comparison(&work).0, "Old TIẾNG line");
}

#[gpui::test]
fn filter_uses_marked_text_before_commit(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    work.mark(FILTER_MARK);
    paint(&mut work);
    assert!(filter_is_focused(&work, id));
    assert_eq!(filter_count(&work), 2);
    work.read(|view, _| {
        assert_eq!(view.input_composition().unwrap().text, FILTER_MARK);
        assert!(
            view.documents
                .active()
                .unwrap()
                .local_history()
                .unwrap()
                .filter
                .is_empty()
        );
    });
    assert_eq!(
        crate::popup::QUERY_PAINT.with(|paint| paint.borrow().clone()),
        (FILTER_MARK.into(), false, false)
    );
}

#[gpui::test]
fn filter_enter_during_composition_only_commits_the_mark(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    work.mark(FILTER_MARK);
    work.keys("enter");
    assert!(filter_is_focused(&work, id));
    work.read(|view, _| {
        assert!(view.input_composition().is_none());
        assert_eq!(view.line_input.as_ref().unwrap().text(), FILTER_MARK);
    });
    assert_eq!(filter_count(&work), 2);
}

#[gpui::test]
fn filter_escape_during_composition_only_clears_the_mark(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    filter_text(&mut work, "Old");
    work.mark(" unmatched");
    assert_eq!(filter_count(&work), 0);
    work.keys("escape");
    assert!(filter_is_focused(&work, id));
    work.read(|view, _| {
        assert!(view.input_composition().is_none());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "Old");
    });
    assert_eq!(filter_count(&work), 1);
}

#[gpui::test]
fn filter_tab_during_composition_keeps_the_mark_and_focus(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    work.mark(FILTER_MARK);
    work.keys("tab");
    assert!(filter_is_focused(&work, id));
    work.read(|view, _| assert_eq!(view.input_composition().unwrap().text, FILTER_MARK));
    assert_eq!(filter_count(&work), 2);
}

#[gpui::test]
fn filter_enter_keeps_the_query_and_returns_focus_to_the_revisions(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    filter_text(&mut work, FILTER_MARK);
    work.keys("enter");
    assert!(!filter_is_focused(&work, id));
    assert!(work.read(|view, _| view.action_context().history_list_focused));
    assert_eq!(filter_count(&work), 2);
    work.keys("down");
    assert_eq!(comparison(&work).0, "Old TIẾNG line");
    work.click(FILTER_FIELD);
    work.read(|view, _| assert_eq!(view.line_input.as_ref().unwrap().text(), FILTER_MARK));
}

#[gpui::test]
fn filter_escape_clears_then_closes_an_empty_query(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    filter_text(&mut work, FILTER_MARK);
    work.keys("escape");
    assert!(filter_is_focused(&work, id));
    assert_eq!(filter_count(&work), 3);
    work.keys("escape");
    assert!(!filter_is_focused(&work, id));
    assert!(work.read(|view, _| view.action_context().history_list_focused));
}

#[gpui::test]
fn filter_arrows_move_the_revision_even_while_the_query_has_focus(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    filter_text(&mut work, FILTER_MARK);
    work.keys("down");
    assert_eq!(comparison(&work).0, "Old TIẾNG line");
    work.keys("up");
    assert_eq!(comparison(&work).0, "New tiếng line");
    assert!(filter_is_focused(&work, id));
}

#[gpui::test]
fn filter_tree_click_keeps_committed_text_and_tree_focus(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    filter_text(&mut work, "Old");
    work.mark(" unmatched");
    work.click("tree-row-0");
    work.read(|view, _| {
        assert!(view.focus.owns(crate::state::focus::FocusRegion::Tree));
        assert!(view.popup.is_none() && view.line_input.is_none());
        assert_eq!(
            view.documents
                .get(id)
                .unwrap()
                .local_history()
                .unwrap()
                .filter,
            "Old"
        );
    });
    assert_eq!(filter_count(&work), 1);
}

#[gpui::test]
fn filter_tab_switch_keeps_committed_text_when_returning(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    let file = work.open(&work.root.join(FILE));
    show(&mut work, None);
    work.click(FILTER_FIELD);
    filter_text(&mut work, "Old");
    work.mark(" unmatched");
    work.update(|view, window, cx| view.switch_document(file, window, cx));
    work.settle();
    work.read(|view, _| {
        assert!(!view.focus.owns(crate::state::focus::FocusRegion::Query));
        assert!(view.popup.is_none() && view.line_input.is_none());
        assert_eq!(
            view.documents
                .get(id)
                .unwrap()
                .local_history()
                .unwrap()
                .filter,
            "Old"
        );
    });
    show(&mut work, None);
    assert_eq!(filter_count(&work), 1);
    assert_eq!(comparison(&work).0, "Old TIẾNG line");
}

#[gpui::test]
fn filter_replacement_popup_keeps_committed_text(cx: &mut TestAppContext) {
    let (_temp, mut work, id) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    filter_text(&mut work, "Old");
    work.mark(" unmatched");
    work.update(|view, window, cx| view.open_put_label(window, cx));
    work.settle();
    assert!(!filter_is_focused(&work, id));
    work.read(|view, _| {
        assert_eq!(
            view.owned_popup(),
            Some(&crate::owned_popup::Owned::PutLabel)
        );
        assert!(view.line_input.as_ref().unwrap().text().is_empty());
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .local_history()
                .unwrap()
                .filter,
            "Old"
        );
    });
    assert_eq!(filter_count(&work), 1);
}

#[gpui::test]
fn filter_without_a_match_shows_the_empty_state_and_clears_the_diff(cx: &mut TestAppContext) {
    let (_temp, mut work, _) = filter_fixture(cx);
    work.click(FILTER_FIELD);
    filter_text(&mut work, "unmatched");
    paint(&mut work);
    assert!(work.bounds("No revision contains this text").is_some());
    assert_eq!(filter_count(&work), 0);
    work.read(|view, _| {
        let tab = view.documents.active().unwrap().local_history().unwrap();
        assert!(tab.selected.is_none() && tab.diff.content.is_none());
    });
}

#[gpui::test]
fn filter_selection_only_searches_revisions_that_touched_the_range(cx: &mut TestAppContext) {
    let (_temp, mut work, _, changed) = selection_fixture(cx);
    show_selection(&mut work);
    work.click(FILTER_FIELD);
    let text = comparison(&work).0;
    filter_text(&mut work, &text);
    work.read(|view, _| {
        let rows = &view
            .documents
            .active()
            .unwrap()
            .local_history()
            .unwrap()
            .rows;
        assert!(
            matches!(&rows[..], [Row::Revision { revision }] if revision.revision.id == changed)
        );
    });
    work.keys("escape");
    filter_text(&mut work, "unmatched");
    assert_eq!(filter_count(&work), 0);
}

#[gpui::test]
fn filter_folder_keeps_a_group_when_one_of_its_files_matches(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let expected = record_files(
        &work,
        EventKind::Refactor,
        &[(FILE, "unrelated"), (OTHER, "match")],
    );
    record_files(&work, EventKind::Vcs, &[(FILE, "different")]);
    show_folder(&mut work, "src", None);
    work.click(FILTER_FIELD);
    filter_text(&mut work, "MATCH");
    work.read(|view, _| {
        let rows = &view
            .documents
            .active()
            .unwrap()
            .local_history()
            .unwrap()
            .rows;
        assert!(matches!(&rows[..], [Row::Group { group, files, .. }]
            if *group == expected && files.len() == 2));
    });
}

#[gpui::test]
fn filter_does_not_expose_unmatched_saves_in_a_collapsed_group(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let expected = seed(&work, EventKind::Save, "only match", None);
    seed(&work, EventKind::Save, "different", None);
    show(&mut work, None);
    work.click(FILTER_FIELD);
    filter_text(&mut work, "match");
    work.read(|view, _| {
        let rows = &view
            .documents
            .active()
            .unwrap()
            .local_history()
            .unwrap()
            .rows;
        assert!(
            matches!(&rows[..], [Row::Revision { revision }] if revision.revision.id == expected)
        );
    });
    assert_eq!(comparison(&work).0, "only match");
    work.keys("escape");
    work.read(|view, _| {
        let rows = &view
            .documents
            .active()
            .unwrap()
            .local_history()
            .unwrap()
            .rows;
        assert!(matches!(&rows[..], [Row::Saves { count: 2, .. }]));
    });
}

#[gpui::test]
fn filter_focus_blocks_global_chords_and_has_the_install_popup_exclusion(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;

    let (_temp, mut work, id) = filter_fixture(cx);
    let file = work.open(&work.root.join(FILE));
    show(&mut work, None);
    assert!(work.read(|view, _| {
        ActionId::RecentChanges
            .spec()
            .enabled(&view.action_context(), true)
    }));
    work.click(FILTER_FIELD);
    work.read(|view, _| {
        let context = view.action_context();
        assert!(context.popup_open);
        assert!(!ActionId::RecentChanges.spec().enabled(&context, true));
    });
    work.keys("alt-shift-c");
    assert!(filter_is_focused(&work, id));
    let before = work.read(|view, _| view.line_input.as_ref().unwrap().text());
    work.keys("ctrl-shift-r");
    assert!(filter_is_focused(&work, id));
    work.read(|view, _| {
        assert_eq!(view.line_input.as_ref().unwrap().text(), before);
        assert_eq!(
            view.documents
                .get(file)
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize(),
            "current\n"
        );
    });
}
