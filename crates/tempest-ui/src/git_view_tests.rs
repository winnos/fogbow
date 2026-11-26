use std::{path::Path, time::Duration};

use gpui::{Entity, TestAppContext, VisualTestContext};
use tempest_text::{Change, EditCommand, EditKind, SelectionSet, Transaction};

use crate::{
    foundation::Foundation,
    state::{
        documents::{DocumentId, Documents},
        git_view::{DiffBase, DiffTab, GitView},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

fn open_diff(docs: &mut Documents, path: &Path, base: DiffBase) -> DocumentId {
    docs.open_view(
        path.to_owned(),
        GitView::Diff(DiffTab::new(path.to_owned(), base)),
    )
}

fn setup(cx: &mut TestAppContext) -> (Entity<Foundation>, VisualTestContext) {
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
    });
    let window = cx.add_window(Foundation::new);
    (
        window.root(cx).unwrap(),
        VisualTestContext::from_window(window.into(), cx),
    )
}

#[test]
fn opening_the_file_does_not_focus_its_diff_tab() {
    let mut docs = Documents::default();
    let path = Path::new("file.txt");
    let diff = open_diff(&mut docs, path, DiffBase::HeadVsWorktree);
    let file = docs.request_open(path.to_owned(), None).unwrap().id;
    assert_ne!(file, diff);
    assert_eq!(docs.active, Some(file));
    assert!(!docs.active().unwrap().is_diff());
}

#[test]
fn opening_the_same_diff_twice_focuses_one_tab() {
    let mut docs = Documents::default();
    let path = Path::new("file.txt");
    let head = open_diff(&mut docs, path, DiffBase::HeadVsWorktree);
    let index = open_diff(&mut docs, path, DiffBase::IndexVsHead);
    assert_ne!(head, index);
    assert_eq!(open_diff(&mut docs, path, DiffBase::HeadVsWorktree), head);
    assert_eq!(docs.active, Some(head));
    assert_eq!(docs.tabs.len(), 2);
}

#[gpui::test]
fn a_diff_tab_closes_without_a_dirty_prompt(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    owner.update(&mut visual, |view, cx| {
        let id = open_diff(
            &mut view.documents,
            Path::new("file.txt"),
            DiffBase::HeadVsWorktree,
        );
        view.close_document(id, cx);
        assert!(view.documents.get(id).is_none());
        assert!(view.dialog.is_none());
    });
}

#[gpui::test]
fn save_all_skips_a_diff_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.txt");
    std::fs::write(&path, "original").unwrap();
    let (owner, mut visual) = setup(cx);
    let diff = owner.update(&mut visual, |view, cx| {
        let docs = &mut view.documents;
        let file = docs.request_open(path.clone(), None).unwrap().id;
        docs.complete_open(file, Ok(tempest_project::open_file(&path).unwrap()));
        docs.get_mut(file)
            .unwrap()
            .apply(
                &Transaction::new(
                    vec![Change::new(0..0, "saved ")],
                    SelectionSet::caret(0),
                    SelectionSet::caret(6),
                ),
                EditKind::Isolated,
                Duration::ZERO,
            )
            .unwrap();
        let diff = open_diff(docs, &path, DiffBase::HeadVsWorktree);
        assert!(!view.start_save(diff, false, false, cx));
        view.save_all(cx);
        diff
    });
    visual.run_until_parked();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "saved original");
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.get(diff).unwrap();
        assert!(doc.buffer.is_none() && doc.file.is_none());
        assert!(view.dialog.is_none());
    });
}

#[test]
fn a_watcher_reload_skips_a_diff_tab() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.txt");
    std::fs::write(&path, "external").unwrap();
    let mut docs = Documents::default();
    let id = open_diff(&mut docs, &path, DiffBase::HeadVsWorktree);
    docs.complete_reload(id, 0, tempest_project::open_file(&path).unwrap())
        .unwrap();
    let doc = docs.get(id).unwrap();
    assert!(doc.buffer.is_none() && doc.file.is_none());
    assert!(doc.is_diff());
}

#[test]
fn a_diff_tab_is_not_a_recent_file() {
    let mut docs = Documents::default();
    let path = Path::new("file.txt");
    let id = open_diff(&mut docs, path, DiffBase::HeadVsWorktree);
    docs.switch(id);
    assert_eq!(docs.recent.keys().count(), 0);
}

#[gpui::test]
fn the_tab_switcher_lists_a_diff_tab(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    visual.update(|window, cx| {
        owner.update(cx, |view, cx| {
            let docs = &mut view.documents;
            let path = Path::new("file.txt");
            let id = open_diff(docs, path, DiffBase::HeadVsWorktree);
            let file = docs.request_open(path.to_owned(), None).unwrap().id;
            view.open_tab_switcher(true, window, cx);
            let popup = view.popup.as_ref().unwrap();
            assert_eq!(popup.tabs.as_ref().unwrap().ids, [file, id]);
            assert_eq!(popup.state.items[1].text, "file.txt (Diff)");
        })
    });
}

#[gpui::test]
fn editor_commands_on_a_diff_tab_do_nothing(cx: &mut TestAppContext) {
    let (owner, mut visual) = setup(cx);
    owner.update(&mut visual, |view, cx| {
        let id = open_diff(
            &mut view.documents,
            Path::new("file.txt"),
            DiffBase::HeadVsWorktree,
        );
        assert!(view.editor(true, cx).is_none());
        view.edit(EditCommand::Insert("edit"), EditKind::Isolated, cx);
        let doc = view.documents.get(id).unwrap();
        assert!(doc.buffer.is_none());
        assert!(!doc.dirty);
        assert_eq!(doc.version, 0);
    });
}

#[test]
fn a_diff_tab_title_names_the_file() {
    let mut docs = Documents::default();
    let path = Path::new("src/file.txt");
    let id = open_diff(&mut docs, path, DiffBase::WorktreeVsIndex);
    assert_eq!(docs.get(id).unwrap().name(), "file.txt (Diff)");
}
