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
