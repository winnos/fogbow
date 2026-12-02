use std::{
    fs,
    path::{Path, PathBuf},
};

use gpui::{App, Context, Entity, EntityInputHandler, TestAppContext, VisualTestContext, Window};
use tempest_bookmarks::{BookmarkStore, Switch, Target};
use tempest_text::{EditCommand, EditKind, SelectionSet};

use crate::{
    foundation::Foundation,
    state::{actions::ActionId, dialog::Choice, documents::DocumentId, theme::Appearance},
    theme_adapter::ThemeAdapter,
};

const SOURCE: &str = "first\nmarked\nlast\n";

struct Workbench {
    _directory: tempfile::TempDir,
    root: PathBuf,
    config: PathBuf,
    path: PathBuf,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Workbench {
    fn new(cx: &mut TestAppContext) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        let config = directory.path().join("config");
        fs::create_dir(&root).unwrap();
        let path = root.join("notes.txt");
        fs::write(&path, SOURCE).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.config_directory = Some(config.clone());
            view.open_project(root.clone(), cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let visual = VisualTestContext::from_window(window.into(), cx);
        let mut work = Self {
            _directory: directory,
            root,
            config,
            path,
            owner,
            visual,
        };
        work.open(&work.path.clone());
        work
    }

    fn update(&mut self, f: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>)) {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| f(view, window, cx)));
        self.settle();
    }

    fn settle(&mut self) {
        self.visual.run_until_parked();
        self.visual.update(|window, app| {
            window.refresh();
            window.draw(app).clear(app);
        });
        self.visual.run_until_parked();
    }

    fn read<R>(&self, f: impl FnOnce(&Foundation, &App) -> R) -> R {
        self.owner.read_with(&self.visual, f)
    }

    fn open(&mut self, path: &Path) {
        self.update(|view, _, cx| view.open_document(path.to_owned(), cx));
        self.update(|view, window, cx| view.focus_editor(window, cx));
    }

    fn id(&self) -> DocumentId {
        self.read(|view, _| view.documents.active.unwrap())
    }

    fn caret(&mut self, row: usize) {
        self.update(|view, _, cx| {
            let id = view.documents.active.unwrap();
            let doc = view.documents.get_mut(id).unwrap();
            doc.selections = SelectionSet::caret(doc.buffer.as_ref().unwrap().line_to_byte(row));
            cx.notify();
        });
    }

    fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.settle();
    }

    fn rows(&self, path: &Path) -> Vec<Target> {
        self.read(|view, _| {
            view.bookmarks
                .as_ref()
                .unwrap()
                .in_file(path)
                .iter()
                .map(|bookmark| bookmark.target)
                .collect()
        })
    }

    fn disk_store(&self) -> BookmarkStore {
        BookmarkStore::open(&self.config, &self.root).unwrap()
    }
}

#[gpui::test]
fn f3_toggles_the_current_line_and_edits_move_it(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(1);
    work.keys("f3");
    assert_eq!(work.rows(&work.path), [Target::Line(1)]);
    work.caret(0);
    work.keys("enter");
    assert_eq!(work.rows(&work.path), [Target::Line(2)]);
    work.caret(2);
    work.keys("f3");
    assert!(work.rows(&work.path).is_empty());
}

#[gpui::test]
fn save_and_clean_close_keep_the_moved_bookmark_on_reopen(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(1);
    work.keys("f3");
    work.caret(0);
    work.keys("enter");
    let id = work.id();
    work.update(|view, _, cx| view.save_document(id, cx));
    assert_eq!(
        work.disk_store().in_file(&work.path)[0].target,
        Target::Line(2)
    );
    work.update(|view, _, cx| view.close_document(id, cx));
    assert!(work.read(|view, _| view.documents.get(id).is_none()));
    work.open(&work.path.clone());
    assert_eq!(work.rows(&work.path), [Target::Line(2)]);
}

#[gpui::test]
fn save_keeps_later_edits_live_without_persisting_their_positions(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(1);
    work.keys("f3");
    work.caret(0);
    work.keys("enter");
    work.caret(0);
    let id = work.id();
    work.update(|view, _, cx| {
        assert!(view.start_save(id, false, false, cx));
        view.edit(EditCommand::Insert("unsaved\n"), EditKind::Isolated, cx);
    });
    assert_eq!(work.rows(&work.path), [Target::Line(3)]);
    assert_eq!(
        work.disk_store().in_file(&work.path)[0].target,
        Target::Line(2)
    );
    assert_eq!(
        fs::read_to_string(&work.path).unwrap(),
        format!("\n{SOURCE}")
    );
}

#[gpui::test]
fn discard_close_restores_the_on_disk_line(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(1);
    work.keys("f3");
    work.caret(0);
    work.keys("enter");
    assert_eq!(work.rows(&work.path), [Target::Line(2)]);
    let id = work.id();
    work.update(|view, _, cx| view.close_document(id, cx));
    work.update(|view, _, cx| view.respond_dialog(Choice::DontSave, cx));
    assert_eq!(fs::read_to_string(&work.path).unwrap(), SOURCE);
    assert!(work.read(|view, _| view.documents.get(id).is_none()));
    assert_eq!(work.rows(&work.path), [Target::Line(1)]);
    work.open(&work.path.clone());
    assert_eq!(work.rows(&work.path), [Target::Line(1)]);
}

#[gpui::test]
fn reload_reanchors_and_keeps_tracking_edits(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(1);
    work.keys("f3");
    fs::write(&work.path, format!("outside\n{SOURCE}")).unwrap();
    let id = work.id();
    work.update(|view, _, cx| view.reload_document(id, cx));
    assert_eq!(work.rows(&work.path), [Target::Line(2)]);
    work.caret(0);
    work.keys("enter");
    assert_eq!(work.rows(&work.path), [Target::Line(3)]);
}

#[gpui::test]
fn tree_rename_keeps_live_and_persisted_bookmarks(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(1);
    work.keys("f3");
    work.caret(0);
    work.keys("enter");
    let old = work.path.clone();
    let new = work.root.join("renamed.txt");
    work.update(|view, _, cx| view.request_tree_rename(old.clone(), new.clone(), false, false, cx));
    assert!(!old.exists());
    assert!(work.rows(&old).is_empty());
    assert_eq!(work.rows(&new), [Target::Line(2)]);
    assert_eq!(work.disk_store().in_file(&new)[0].target, Target::Line(1));
}

#[gpui::test]
fn f3_is_disabled_outside_the_project(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let external = work.config.join("external.txt");
    fs::write(&external, SOURCE).unwrap();
    work.open(&external);
    assert!(!work.read(|view, _| {
        ActionId::ToggleBookmark
            .spec()
            .enabled(&view.action_context(), true)
    }));
    work.keys("f3");
    assert!(work.disk_store().bookmarks().is_empty());
}

#[gpui::test]
fn f3_commits_a_telex_mark_before_toggling(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(1);
    work.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx)
    });
    assert!(work.read(|view, _| view.composition().is_some()));
    work.keys("f3");
    assert!(work.read(|view, _| view.composition().is_none()));
    assert_eq!(work.rows(&work.path), [Target::Line(1)]);
    assert!(work.read(|view, _| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .to_string()
            .contains("tiếngmarked")
    }));
}

#[gpui::test]
fn active_set_change_reconciles_all_open_documents_before_retry(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let second = work.root.join("second.txt");
    fs::write(&second, SOURCE).unwrap();
    work.caret(1);
    work.keys("f3");
    work.open(&second);
    work.caret(1);
    work.keys("f3");
    work.caret(0);
    work.keys("enter");
    work.open(&work.path.clone());
    assert_eq!(work.rows(&second), [Target::Line(2)]);
    let mut other = work.disk_store();
    let before = other.in_file(&second)[0].id;
    let head = tempest_git::Head {
        branch: Some("another".into()),
        oid: None,
    };
    assert_eq!(other.follow_head(&head).unwrap(), Switch::Forked);
    work.keys("f3");
    assert_eq!(work.rows(&second), [Target::Line(2)]);
    assert_ne!(
        work.read(|view, _| view.bookmarks.as_ref().unwrap().in_file(&second)[0].id),
        before
    );
    assert!(work.read(|view, _| view.dialog.is_some()));
}
