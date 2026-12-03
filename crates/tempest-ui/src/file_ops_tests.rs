use super::{PendingTrash, TRASH_BUTTON, TrashIdentity, file_ops};
use crate::state::{
    dialog::{Choice, Dialog},
    documents::{DocumentId, Documents},
    lsp::tests::{Fixture, assert_process_groups_stopped, runtime},
    navigation::{Direction, Location},
    theme::Appearance,
};
use crate::{foundation::Foundation, theme_adapter::ThemeAdapter};
use gpui::{
    App, Context, Entity, EntityInputHandler, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, Window,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempest_text::{EditCommand, EditKind as TextEditKind};
use tempfile::TempDir;

struct Workbench {
    owner: Entity<Foundation>,
    visual: VisualTestContext,
    root: PathBuf,
}

#[gpui::test]
fn git_view_renaming_the_file_leaves_the_diff_tab_alone(cx: &mut TestAppContext) {
    use crate::state::git_view::{DiffBase, DiffTab, GitView};

    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.txt");
    let new = temp.path().join("new.txt");
    fs::write(&old, "before").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let file = work.open(&old);
    let diff = work.visual.update(|_, cx| {
        work.owner.update(cx, |view, _| {
            view.documents.open_view(
                old.clone(),
                GitView::Diff(DiffTab::new(old.clone(), DiffBase::HeadVsWorktree)),
            )
        })
    });
    work.rename(&old, &new);
    assert!(!old.exists());
    assert_eq!(fs::read_to_string(&new).unwrap(), "before");
    work.read(|view, _| {
        let doc = view.documents.get(diff).unwrap();
        assert_eq!(doc.path, old);
        assert!(doc.is_diff());
        assert_eq!(
            view.documents.get(file).unwrap().path,
            new.canonicalize().unwrap()
        );
    });
}

impl Workbench {
    fn new(root: &Path, cx: &mut TestAppContext) -> Self {
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_project(root.to_owned(), cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        Self {
            owner,
            visual,
            root: root.to_owned(),
        }
    }

    fn update(&mut self, f: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>)) {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| f(view, window, cx)));
    }

    fn read<R>(&self, f: impl FnOnce(&Foundation, &App) -> R) -> R {
        self.owner.read_with(&self.visual, f)
    }

    fn settle(&mut self) {
        self.visual.run_until_parked();
    }

    fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.settle();
    }

    fn open(&mut self, path: &Path) -> DocumentId {
        self.update(|view, _, cx| view.open_document(path.to_owned(), cx));
        self.settle();
        self.read(|view, _| view.documents.active().unwrap().id)
    }

    fn tree_menu(&mut self, path: &Path, keys: &str) {
        self.update(|view, _, cx| {
            let tree = view.project.clone().unwrap();
            tree.update(cx, |tree, cx| assert!(tree.request_context_path(path, cx)));
        });
        self.settle();
        self.keys(keys);
    }

    fn set_name(&mut self, name: &str) {
        self.keys("cmd-a");
        self.visual.simulate_input(name);
        self.settle();
    }

    fn mark(&mut self, text: &str) {
        self.update(|view, window, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx)
        });
        self.settle();
    }

    fn click_editor(&mut self) {
        let editor = self.visual.debug_bounds("editor-column").unwrap();
        self.visual
            .simulate_mouse_down(editor.center(), MouseButton::Left, Modifiers::default());
        self.settle();
    }

    fn select(&mut self, path: &Path) {
        self.update(|view, _, cx| {
            view.project.as_ref().unwrap().update(cx, |tree, cx| {
                let key = tree.state.key_for_path(path).unwrap();
                tree.state.select(key);
                cx.notify();
            })
        });
    }

    fn selected(&self) -> Option<PathBuf> {
        self.read(|view, cx| {
            let state = &view.project.as_ref().unwrap().read(cx).state;
            Some(state.row_for_key(state.selected()?)?.path.clone())
        })
    }

    fn rename(&mut self, old: &Path, new: &Path) {
        self.update(|view, _, cx| view.prepare_rename(old.to_owned(), new.to_owned(), cx));
        self.settle();
    }

    fn redirect_trash(&mut self) -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        self.update(|view, _, _| view.test_trash_directory = Some(dir.path().to_owned()));
        dir
    }

    fn dirty(&mut self) {
        self.update(|view, _, cx| {
            view.edit(EditCommand::Insert("edited "), TextEditKind::Isolated, cx)
        });
        self.settle();
    }

    fn new_file(&mut self) {
        self.keys("cmd-n");
        assert!(self.visual.debug_bounds("tree-name-row").is_some());
    }
}

fn load(docs: &mut Documents, path: &Path) -> DocumentId {
    let id = docs.request_open(path.to_owned(), None).unwrap().id;
    docs.complete_open(id, Ok(tempest_project::open_file(path).unwrap()));
    id
}

#[test]
fn retarget_keeps_the_id_buffer_history_and_dirty_state() {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.ts");
    let new = temp.path().join("new.ts");
    fs::write(&old, "before").unwrap();
    let mut docs = Documents::default();
    let id = load(&mut docs, &old);
    let doc = docs.get_mut(id).unwrap();
    let before = doc.key().unwrap().clone();
    let transaction = tempest_text::Transaction::new(
        vec![tempest_text::Change::new(0..0, "edited ")],
        tempest_text::SelectionSet::caret(0),
        tempest_text::SelectionSet::caret(7),
    );
    doc.apply(&transaction, TextEditKind::Isolated, Duration::ZERO)
        .unwrap();
    let version = doc.version;
    let history = doc.history.version();
    let viewport = doc.viewport.clone();
    file_ops::exclusive_rename(&old, &new).unwrap();
    assert_eq!(
        docs.retarget(id, tempest_project::open_file(&new).unwrap().disk),
        Some(before)
    );
    let doc = docs.active().unwrap();
    assert_eq!(doc.id, id);
    assert_eq!(doc.path, fs::canonicalize(new).unwrap());
    assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "edited before");
    assert!(doc.dirty && doc.history.can_undo());
    assert_eq!(doc.version, version);
    assert_eq!(doc.history.version(), history);
    assert_eq!(doc.selections, tempest_text::SelectionSet::caret(7));
    assert!(std::rc::Rc::ptr_eq(&viewport, &doc.viewport));
}

#[test]
fn retarget_is_refused_while_loading_or_saving() {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.ts");
    let new = temp.path().join("new.ts");
    fs::write(&old, "").unwrap();
    fs::write(&new, "").unwrap();
    let mut docs = Documents::default();
    let id = docs.request_open(old.clone(), None).unwrap().id;
    let disk = || tempest_project::open_file(&new).unwrap().disk;
    assert_eq!(docs.retarget(id, disk()), None);
    assert_eq!(docs.active().unwrap().path, old);
    docs.complete_open(id, Ok(tempest_project::open_file(&old).unwrap()));
    let doc = docs.get_mut(id).unwrap();
    let original_disk = doc.file.take().unwrap();
    assert_eq!(docs.retarget(id, disk()), None);
    assert_eq!(docs.active().unwrap().key(), Some(original_disk.key()));
    assert!(docs.active().unwrap().file.is_none());
}

#[test]
fn the_old_path_no_longer_matches_a_renamed_tab() {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.ts");
    let new = temp.path().join("new.ts");
    fs::write(&old, "").unwrap();
    let mut docs = Documents::default();
    let id = load(&mut docs, &old);
    file_ops::exclusive_rename(&old, &new).unwrap();
    docs.retarget(id, tempest_project::open_file(&new).unwrap().disk)
        .unwrap();
    assert!(
        docs.request_open(fs::canonicalize(new).unwrap(), None)
            .is_none()
    );
    assert_ne!(docs.request_open(old, None).unwrap().id, id);
}

#[gpui::test]
fn new_file_from_the_tree_menu_creates_opens_and_selects_it(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("src");
    fs::create_dir(&parent).unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.tree_menu(&parent, "down down right enter");
    work.set_name("new.ts");
    work.keys("enter");
    let file = parent.join("new.ts");
    assert_eq!(fs::read_to_string(&file).unwrap(), "");
    assert_eq!(work.selected(), Some(file.clone()));
    work.read(|view, _| {
        assert_eq!(
            view.documents.active().unwrap().path,
            fs::canonicalize(file).unwrap()
        )
    });
}

#[gpui::test]
fn new_folder_is_created_expanded_and_selected(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("existing.ts");
    fs::write(&file, "").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.tree_menu(&file, "down down right down enter");
    work.set_name("nested");
    work.keys("enter");
    let folder = temp.path().join("nested");
    assert!(folder.is_dir());
    assert_eq!(work.selected(), Some(folder.clone()));
    work.read(|view, cx| {
        let tree = view.project.as_ref().unwrap().read(cx);
        let key = tree.state.key_for_path(&folder).unwrap();
        assert!(tree.state.is_expanded(&key) && tree.state.is_loaded(&key));
        assert!(view.documents.tabs.is_empty());
    });
}

#[gpui::test]
fn cmd_n_targets_the_selection_or_the_root_and_shows_a_hidden_panel(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("src");
    let file = parent.join("existing.ts");
    fs::create_dir(&parent).unwrap();
    fs::write(&file, "").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.update(|view, window, cx| view.toggle_project(window, cx));
    work.settle();
    assert!(work.visual.debug_bounds("project-region").is_none());
    work.new_file();
    work.read(|view, _| assert_eq!(view.tree_edit.as_ref().unwrap().parent, temp.path()));
    work.keys("escape");
    work.select(&parent);
    work.new_file();
    work.read(|view, _| assert_eq!(view.tree_edit.as_ref().unwrap().parent, parent));
    work.keys("escape");
    work.select(&file);
    work.new_file();
    work.read(|view, _| assert_eq!(view.tree_edit.as_ref().unwrap().parent, parent));
}

#[gpui::test]
fn enter_commits_marked_text_before_the_name(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.new_file();
    work.mark("tiếng việt.ts");
    work.keys("enter");
    assert!(!temp.path().join("tiếng việt.ts").exists());
    work.read(|view, _| {
        let input = view.line_input.as_ref().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.to_string(), "tiếng việt.ts");
    });
    work.keys("enter");
    assert!(temp.path().join("tiếng việt.ts").exists());
}

#[gpui::test]
fn escape_cancels_the_row_and_clears_marked_text(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.new_file();
    work.mark("tiếng.ts");
    work.keys("escape");
    work.read(|view, _| {
        assert!(
            view.tree_edit.is_none() && view.line_input.is_none() && view.composition().is_none()
        )
    });
    assert!(!temp.path().join("tiếng.ts").exists());
}

#[gpui::test]
fn an_invalid_name_keeps_the_row_open_with_its_message(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("taken.ts"), "original").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.new_file();
    for (name, message) in [
        ("a/b", "Names cannot contain a slash or NUL"),
        ("taken.ts", "An item with this name already exists"),
    ] {
        work.set_name(name);
        work.keys("enter");
        work.read(|view, _| {
            assert_eq!(
                view.tree_edit.as_ref().unwrap().error.as_deref(),
                Some(message)
            )
        });
    }
    assert_eq!(
        fs::read_to_string(temp.path().join("taken.ts")).unwrap(),
        "original"
    );
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[gpui::test]
fn the_collision_message_fits_at_the_default_tree_width(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("src/session");
    fs::create_dir_all(&folder).unwrap();
    let source = folder.join("source.ts");
    fs::write(&source, "source").unwrap();
    fs::write(folder.join("taken.ts"), "existing").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    for path in ["src", "src/session"] {
        work.update(|view, _, cx| {
            view.project
                .as_ref()
                .unwrap()
                .update(cx, |tree, cx| tree.expand_path(path, cx));
        });
        work.settle();
    }
    work.tree_menu(&source, "down down down down down down enter");
    work.set_name("taken.ts");
    work.keys("enter");
    let label = work.visual.debug_bounds("tree-name-error").unwrap();
    work.read(|view, _| {
        assert_eq!(
            view.tooltips.content_for("tree-name-error"),
            Some(crate::state::tooltip::Content::Text(
                file_ops::NAME_COLLISION.into()
            ))
        );
    });
    work.visual.update(|window, app| {
        let a = app.global::<ThemeAdapter>();
        let text = super::COLLISION_LABEL;
        let font = gpui::font(a.ui_family());
        let width = window
            .text_system()
            .shape_line(
                text.into(),
                gpui::px(a.scales.typography.ui_sm.size),
                &[gpui::TextRun {
                    len: text.len(),
                    font,
                    ..Default::default()
                }],
                None,
            )
            .width;
        let available = label.size.width - gpui::px(a.scales.space.step_1_5 * 2.);
        assert!(
            width <= available,
            "collision message is {width:?} wide with {available:?} available"
        );
    });
}

#[gpui::test]
fn clicking_away_commits_a_valid_changed_name_only(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("old.ts");
    fs::write(&file, "").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.tree_menu(&file, "down down down down down down enter");
    work.click_editor();
    assert!(file.exists());
    work.new_file();
    work.set_name("a/b");
    work.click_editor();
    assert!(!temp.path().join("a").exists());
    work.new_file();
    work.set_name("new.ts");
    work.click_editor();
    assert!(temp.path().join("new.ts").exists());
    work.read(|view, _| assert!(view.tree_edit.is_none()));
}

#[gpui::test]
fn clicking_away_while_composing_commits_the_mark_first(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.new_file();
    work.mark("tiếng việt.ts");
    work.click_editor();
    assert!(temp.path().join("tiếng việt.ts").exists());
    work.read(|view, _| assert!(view.line_input.is_none() && view.composition().is_none()));
}

#[gpui::test]
fn opening_the_palette_cancels_the_inline_row(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.new_file();
    work.set_name("unfinished.ts");
    work.keys("cmd-shift-p");
    work.read(|view, _| {
        assert!(view.tree_edit.is_none() && view.popup.is_some());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "");
    });
    assert!(!temp.path().join("unfinished.ts").exists());
}

#[gpui::test]
fn a_relisting_during_an_edit_keeps_the_row(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("src");
    fs::create_dir(&parent).unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.select(&parent);
    work.new_file();
    work.mark("tiếng.ts");
    fs::create_dir(temp.path().join("earlier")).unwrap();
    let root = temp.path().to_owned();
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.refresh_after_file_operation(root, None, cx);
        })
    });
    work.settle();
    assert!(work.visual.debug_bounds("tree-name-row").is_some());
    work.read(|view, _| {
        assert_eq!(view.tree_edit.as_ref().unwrap().parent, parent);
        assert_eq!(view.line_input.as_ref().unwrap().text(), "tiếng.ts");
    });
    fs::remove_dir(&parent).unwrap();
    let root = temp.path().to_owned();
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.refresh_after_file_operation(root, None, cx);
        })
    });
    work.settle();
    work.read(|view, _| assert!(view.tree_edit.is_none() && view.line_input.is_none()));
}

#[gpui::test]
fn renaming_an_open_file_keeps_its_tab_undo_history_and_unsaved_text(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.ts");
    let new = temp.path().join("new.ts");
    fs::write(&old, "before").unwrap();
    fs::write(
        temp.path().join(".editorconfig"),
        "[new.ts]
indent_size = 7
",
    )
    .unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let id = work.open(&old);
    work.dirty();
    work.tree_menu(&old, "down down down down down down enter");
    work.read(|view, _| {
        let input = view.line_input.as_ref().unwrap();
        assert_eq!(input.selections.selections[0].range(), 0..3);
    });
    work.set_name("new.ts");
    work.keys("enter");
    assert!(!old.exists());
    assert_eq!(work.selected(), Some(new.clone()));
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.id, id);
        assert_eq!(doc.path, fs::canonicalize(&new).unwrap());
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "edited before");
        assert!(doc.dirty);
        assert_eq!(doc.indentation(&view.settings).size, 7);
    });
    work.update(|view, window, cx| view.focus_editor(window, cx));
    work.keys("cmd-z");
    work.keys("cmd-shift-z");
    work.keys("cmd-s");
    assert_eq!(fs::read_to_string(&new).unwrap(), "edited before");
    assert!(!old.exists());
    work.read(|view, _| assert!(!view.documents.active().unwrap().dirty));
}

#[gpui::test]
fn rename_is_refused_when_the_open_file_changed_on_disk(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.ts");
    let new = temp.path().join("new.ts");
    fs::write(&old, "before").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let id = work.open(&old);
    let file = fs::File::options().write(true).open(&old).unwrap();
    file.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(123))
        .unwrap();
    work.rename(&old, &new);
    assert!(old.exists() && !new.exists());
    work.read(|view, _| {
        assert!(
            view.dialog
                .as_ref()
                .unwrap()
                .body
                .contains("changed on disk")
        );
        assert!(view.documents.get(id).unwrap().file.is_some());
    });
}

#[gpui::test]
fn rename_and_trash_are_refused_while_a_save_is_in_flight(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.ts");
    let new = temp.path().join("new.ts");
    fs::write(&old, "before").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let trash = work.redirect_trash();
    let id = work.open(&old);
    let mut file = None;
    work.update(|view, _, _| file = view.documents.get_mut(id).unwrap().file.take());
    work.rename(&old, &new);
    work.read(|view, _| assert!(view.dialog.as_ref().unwrap().body.contains("in progress")));
    work.keys("enter");
    work.update(|view, _, cx| view.request_trash(old.clone(), cx));
    work.settle();
    work.read(|view, _| assert!(view.dialog.as_ref().unwrap().body.contains("in progress")));
    assert!(old.exists() && !new.exists());
    assert_eq!(fs::read_dir(trash.path()).unwrap().count(), 0);
    work.update(|view, _, _| view.documents.get_mut(id).unwrap().file = file.take());
}

#[gpui::test]
fn a_save_requested_during_a_rename_does_not_write_the_old_path(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.ts");
    let new = temp.path().join("new.ts");
    fs::write(&old, "before").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let id = work.open(&old);
    work.dirty();
    work.update(|view, _, cx| {
        view.rename_tree_item(
            old.clone(),
            new.clone(),
            fs::canonicalize(temp.path()).unwrap(),
            cx,
        );
        assert!(view.documents.get(id).unwrap().file.is_none());
        view.save_document(id, cx);
    });
    work.settle();
    assert!(!old.exists());
    assert_eq!(fs::read_to_string(&new).unwrap(), "before");
    work.read(|view, _| assert!(view.documents.get(id).unwrap().dirty));
    work.update(|view, _, cx| view.save_document(id, cx));
    work.settle();
    assert_eq!(fs::read_to_string(&new).unwrap(), "edited before");
}

#[gpui::test]
fn rename_never_overwrites_an_existing_file(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.ts");
    let new = temp.path().join("new.ts");
    fs::write(&old, "source").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let id = work.open(&old);
    // The destination appeared after the initial listing validated the name.
    fs::write(&new, "racer").unwrap();
    work.rename(&old, &new);
    work.read(|view, _| {
        assert_eq!(view.dialog.as_ref().unwrap().title, "Could not rename item");
        assert!(view.documents.get(id).unwrap().file.is_some());
    });
    assert_eq!(fs::read_to_string(new).unwrap(), "racer");
    assert_eq!(fs::read_to_string(old).unwrap(), "source");
}

#[gpui::test]
fn renaming_a_folder_retargets_every_open_descendant(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old");
    let new = temp.path().join("new");
    fs::create_dir_all(old.join("nested")).unwrap();
    let a = old.join("a.ts");
    let b = old.join("nested/b.ts");
    let c = old.join("c.ts");
    for path in [&a, &b, &c] {
        fs::write(path, "text").unwrap();
    }
    let mut work = Workbench::new(temp.path(), cx);
    let a = work.open(&a);
    let b = work.open(&b);
    let c = work.open(&c);
    work.update(|view, _, cx| {
        let closed = Location::active(&view.documents).unwrap();
        view.close_document(c, cx);
        let current = Location::active(&view.documents).unwrap();
        view.history.jumped(closed, current);
    });
    work.rename(&old, &new);
    assert!(!old.exists());
    work.read(|view, _| {
        for (id, suffix) in [(a, "a.ts"), (b, "nested/b.ts")] {
            let path = fs::canonicalize(new.join(suffix)).unwrap();
            let doc = view.documents.get(id).unwrap();
            assert_eq!(doc.path, path);
            assert_eq!(doc.key().unwrap().path(), path);
        }
        let closed = fs::canonicalize(new.join("c.ts")).unwrap();
        assert!(view.documents.recent.keys().any(|key| key.path() == closed));
        assert_eq!(
            view.history.target(Direction::Back).unwrap().key.path(),
            closed
        );
    });
}

#[gpui::test]
fn go_back_after_a_rename_lands_in_the_renamed_file(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.ts");
    let new = temp.path().join("new.ts");
    let other = temp.path().join("other.ts");
    fs::write(&old, "one").unwrap();
    fs::write(&other, "two").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let id = work.open(&old);
    let origin = work.read(|view, _| Location::active(&view.documents).unwrap());
    work.open(&other);
    work.update(|view, _, _| {
        view.history
            .jumped(origin, Location::active(&view.documents).unwrap())
    });
    work.rename(&old, &new);
    work.update(|view, window, cx| view.navigate_history(Direction::Back, window, cx));
    work.settle();
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.id, id);
        assert_eq!(doc.path, fs::canonicalize(new).unwrap());
    });
}

#[gpui::test]
fn trashing_a_clean_open_file_closes_its_tab_without_asking(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("clean.ts");
    fs::write(&file, "disk").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let trash = work.redirect_trash();
    work.open(&file);
    work.tree_menu(&file, "up up enter");
    work.read(|view, _| {
        assert!(view.dialog.is_none() && view.documents.tabs.is_empty());
        assert_eq!(view.documents.recent.keys().count(), 0);
    });
    assert!(!file.exists());
    assert_eq!(
        fs::read_to_string(trash.path().join("clean.ts")).unwrap(),
        "disk"
    );
}

#[gpui::test]
fn trashing_files_and_folders_discards_open_and_parked_breakpoints(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("folder");
    fs::create_dir(&folder).unwrap();
    let standalone = temp.path().join("single.ts");
    let open = folder.join("open.ts");
    let closed = folder.join("closed.ts");
    let other = temp.path().join("folder-other.ts");
    let mut work = Workbench::new(temp.path(), cx);
    let _trash = work.redirect_trash();
    for file in [&standalone, &other, &closed, &open] {
        fs::write(file, "const value = 1;").unwrap();
        let id = work.open(file);
        work.update(|view, _, cx| {
            view.toggle_breakpoint_at(0, cx);
            if file == &closed {
                view.documents.close(id);
            }
        });
    }

    work.update(|view, _, cx| view.request_trash(standalone.clone(), cx));
    work.settle();
    assert!(!standalone.exists());
    let sources = work.read(|view, _| view.breakpoint_sources());
    assert!(!sources.iter().any(|(path, _)| path.ends_with("single.ts")));

    work.update(|view, _, cx| view.request_trash(folder.clone(), cx));
    work.settle();
    assert!(!folder.exists());
    let sources = work.read(|view, _| view.breakpoint_sources());
    assert_eq!(sources, [(other.canonicalize().unwrap(), vec![1])]);

    fs::create_dir(&folder).unwrap();
    fs::write(&closed, "const replacement = 2;").unwrap();
    work.open(&closed);
    work.read(|view, _| {
        assert!(
            view.documents
                .active()
                .unwrap()
                .breakpoints
                .rows()
                .is_empty()
        )
    });
}

#[gpui::test]
fn trashing_dirty_files_asks_once_and_never_offers_save(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("dirty.ts");
    fs::write(&file, "disk").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let trash = work.redirect_trash();
    work.open(&file);
    work.dirty();
    for keys in ["enter", "tab escape"] {
        work.tree_menu(&file, "up up enter");
        work.read(|view, _| {
            let dialog = view.dialog.as_ref().unwrap();
            assert_eq!(
                dialog
                    .buttons
                    .iter()
                    .map(|button| button.title)
                    .collect::<Vec<_>>(),
                ["Cancel", TRASH_BUTTON]
            );
            assert_eq!(dialog.focused, 0);
        });
        work.keys(keys);
        assert!(file.exists());
        work.read(|view, _| {
            assert!(view.dialog.is_none() && view.documents.active().unwrap().dirty)
        });
    }
    work.tree_menu(&file, "up up enter");
    work.keys("tab enter");
    work.read(|view, _| assert!(view.dialog.is_none() && view.documents.tabs.is_empty()));
    assert!(!file.exists());
    assert_eq!(
        fs::read_to_string(trash.path().join("dirty.ts")).unwrap(),
        "disk"
    );
}

#[gpui::test]
fn a_replaced_dialog_does_not_answer_the_trash_prompt(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("dirty.ts");
    fs::write(&file, "disk").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let _trash = work.redirect_trash();
    work.open(&file);
    work.dirty();
    work.tree_menu(&file, "up up enter");
    work.update(|view, _, cx| {
        assert!(view.pending_trash.is_some());
        view.dialog = Some(Dialog::notice(
            "Save failed".into(),
            "Test replacement".into(),
        ));
        view.respond_workbench_dialog(Choice::Ok, cx);
    });
    work.settle();
    assert!(file.exists());
    work.read(|view, _| {
        assert!(view.pending_trash.is_none() && view.documents.active().unwrap().dirty)
    });
}

#[gpui::test]
fn trashing_a_folder_closes_every_open_descendant(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("folder");
    fs::create_dir_all(folder.join("sub")).unwrap();
    let a = folder.join("a.ts");
    let b = folder.join("sub/b.ts");
    fs::write(&a, "a").unwrap();
    fs::write(&b, "b").unwrap();
    let closed = folder.join("closed.ts");
    let other = temp.path().join("other.ts");
    fs::write(&closed, "closed").unwrap();
    fs::write(&other, "other").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let trash = work.redirect_trash();
    for path in [&closed, &other] {
        let id = work.open(path);
        work.update(|view, _, _| {
            view.documents.close(id);
        });
    }
    let other_key = tempest_project::DocumentKey::new(&other).unwrap();
    work.open(&a);
    let initial = work.read(|view, _| Location::active(&view.documents).unwrap());
    work.open(&b);
    work.update(|view, _, _| {
        view.history
            .jumped(initial, Location::active(&view.documents).unwrap())
    });
    work.tree_menu(&folder, "up enter");
    work.read(|view, _| {
        assert_eq!(
            view.documents.recent.keys().collect::<Vec<_>>(),
            [&other_key]
        );
        assert!(view.documents.tabs.is_empty());
        assert!(view.history.target(Direction::Back).is_none());
    });
    assert!(!folder.exists());
    assert_eq!(
        fs::read_to_string(trash.path().join("folder/sub/b.ts")).unwrap(),
        "b"
    );
}

#[gpui::test]
fn a_new_file_with_an_ignored_name_opens_but_stays_hidden(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join(".gitignore"),
        "*.log
",
    )
    .unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.new_file();
    work.set_name("ignore.log");
    work.keys("enter");
    let file = temp.path().join("ignore.log");
    work.read(|view, cx| {
        assert_eq!(
            view.documents.active().unwrap().path,
            fs::canonicalize(&file).unwrap()
        );
        assert!(
            view.project
                .as_ref()
                .unwrap()
                .read(cx)
                .state
                .key_for_path(&file)
                .is_none()
        );
    });
}

fn wait_for_messages(
    work: &mut Workbench,
    fixture: &Fixture,
    count: usize,
) -> Vec<serde_json::Value> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        work.settle();
        let messages: Vec<_> = fixture
            .messages()
            .into_iter()
            .filter(|msg| {
                matches!(
                    msg["method"].as_str(),
                    Some("textDocument/didOpen" | "textDocument/didClose")
                )
            })
            .collect();
        if messages.len() >= count {
            return messages;
        }
        assert!(
            Instant::now() < deadline,
            "expected {count} document messages, got {messages:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn with_server(cx: &mut TestAppContext, test: impl FnOnce(&mut Workbench, &Fixture)) {
    cx.executor().allow_parking();
    let fixture = Fixture::new(false);
    let mut work = Workbench::new(&fixture.root, cx);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        work.update(|view, _, cx| {
            view.lsp_environment = fixture.environment.clone();
            view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
        });
        work.settle();
        work.update(|view, _, cx| view.respond_dialog(Choice::Trust, cx));
        work.settle();
        test(&mut work, &fixture);
    }));
    let mut session = None;
    work.update(|view, _, _| session = view.take_language_server_for_shutdown());
    if let Some(session) = session {
        runtime().block_on(session.shutdown());
    }
    let pids = fixture.pids();
    assert_process_groups_stopped(&pids);
    if let Err(failure) = result {
        std::panic::resume_unwind(failure);
    }
    assert!(
        !pids.is_empty(),
        "the fixture did not record a server launch"
    );
}

#[gpui::test]
fn renaming_an_open_file_closes_the_old_uri_and_opens_the_new_one(cx: &mut TestAppContext) {
    with_server(cx, |work, fixture| {
        let old = work.root.join("old.ts");
        let new = work.root.join("new.ts");
        fs::write(&old, "const value = 1;").unwrap();
        work.open(&old);
        wait_for_messages(work, fixture, 1);
        work.dirty();
        let version = work.read(|view, _| view.documents.active().unwrap().version);
        work.rename(&old, &new);
        let messages = wait_for_messages(work, fixture, 3);
        assert_eq!(messages[1]["method"], "textDocument/didClose");
        assert!(
            messages[1]["params"]["textDocument"]["uri"]
                .as_str()
                .unwrap()
                .ends_with("/old.ts")
        );
        assert_eq!(messages[2]["method"], "textDocument/didOpen");
        let document = &messages[2]["params"]["textDocument"];
        assert!(document["uri"].as_str().unwrap().ends_with("/new.ts"));
        assert_eq!(document["text"], "edited const value = 1;");
        let protocol_version = document["version"].as_i64().unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            work.settle();
            let synced = work.read(|view, _| {
                let doc = view.documents.active().unwrap();
                assert_eq!(doc.version, version);
                view.lsp_versions
                    .iter()
                    .any(|((_, key), &(local, protocol))| {
                        Some(key) == doc.key()
                            && local == version
                            && i64::from(protocol) == protocol_version
                    })
            });
            if synced {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "renamed URI was never acknowledged at the current version"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    });
}

#[gpui::test]
fn changing_the_extension_attaches_or_detaches_the_document(cx: &mut TestAppContext) {
    with_server(cx, |work, fixture| {
        let old = work.root.join("file.ts");
        let markdown = work.root.join("file.md");
        let new = work.root.join("file.tsx");
        fs::write(&old, "const value = 1;").unwrap();
        let id = work.open(&old);
        wait_for_messages(work, fixture, 1);
        work.rename(&old, &markdown);
        let messages = wait_for_messages(work, fixture, 2);
        assert_eq!(messages[1]["method"], "textDocument/didClose");
        work.read(|view, _| assert!(!view.lsp_attached.contains_key(&id)));
        work.rename(&markdown, &new);
        let messages = wait_for_messages(work, fixture, 3);
        assert_eq!(messages[2]["method"], "textDocument/didOpen");
        assert_eq!(
            messages[2]["params"]["textDocument"]["languageId"],
            "typescriptreact"
        );
        work.read(|view, _| assert!(view.active_syntax_ready()));
    });
}

#[gpui::test]
fn a_failed_trash_keeps_the_dirty_tab_and_lets_it_save(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("dirty.ts");
    fs::write(&file, "disk").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let trash = work.redirect_trash();
    // An item with the same name already in the redirected Trash makes the move fail.
    fs::write(trash.path().join("dirty.ts"), "older").unwrap();
    let id = work.open(&file);
    work.dirty();
    work.tree_menu(&file, "up up enter");
    work.keys("tab enter");
    work.read(|view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "Could not move item to Trash"
        );
        assert!(!view.file_operation);
        let doc = view.documents.get(id).unwrap();
        assert!(doc.dirty && doc.file.is_some());
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "edited disk");
    });
    assert_eq!(fs::read_to_string(&file).unwrap(), "disk");
    assert_eq!(
        fs::read_to_string(trash.path().join("dirty.ts")).unwrap(),
        "older"
    );
    work.keys("enter");
    work.update(|view, _, cx| view.save_document(id, cx));
    work.settle();
    assert_eq!(fs::read_to_string(&file).unwrap(), "edited disk");
    work.read(|view, _| assert!(!view.documents.get(id).unwrap().dirty));
}

#[gpui::test]
fn an_item_deleted_before_the_trash_is_confirmed_keeps_the_unsaved_tab(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("dirty.ts");
    fs::write(&file, "disk").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let trash = work.redirect_trash();
    let id = work.open(&file);
    work.dirty();
    work.tree_menu(&file, "up up enter");
    work.read(|view, _| assert!(view.pending_trash.is_some()));
    fs::remove_file(&file).unwrap();
    work.keys("tab enter");
    work.read(|view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "Could not move item to Trash"
        );
        assert_eq!(view.documents.tabs.len(), 1);
        let doc = view.documents.get(id).unwrap();
        assert!(doc.dirty && doc.file.is_some());
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "edited disk");
    });
    assert_eq!(fs::read_dir(trash.path()).unwrap().count(), 0);
}

#[gpui::test]
fn renaming_a_folder_keeps_the_ids_and_unsaved_text_of_open_descendants(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old");
    let new = temp.path().join("new");
    fs::create_dir_all(old.join("nested")).unwrap();
    for name in ["a.ts", "nested/b.ts"] {
        fs::write(old.join(name), "text").unwrap();
    }
    let mut work = Workbench::new(temp.path(), cx);
    let a = work.open(&old.join("a.ts"));
    work.dirty();
    let b = work.open(&old.join("nested/b.ts"));
    work.rename(&old, &new);
    assert!(!old.exists());
    work.read(|view, _| {
        assert!(view.dialog.is_none());
        assert_eq!(
            view.documents
                .tabs
                .iter()
                .map(|doc| doc.id)
                .collect::<Vec<_>>(),
            [a, b]
        );
        let doc = view.documents.get(a).unwrap();
        assert_eq!(doc.path, fs::canonicalize(new.join("a.ts")).unwrap());
        assert!(doc.dirty);
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "edited text");
        assert!(!view.documents.get(b).unwrap().dirty);
    });
    work.update(|view, _, cx| view.save_document(a, cx));
    work.settle();
    assert_eq!(fs::read_to_string(new.join("a.ts")).unwrap(), "edited text");
    assert!(!old.exists());
}

#[gpui::test]
fn a_folder_rename_is_refused_when_an_open_descendant_changed_on_disk(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old");
    let new = temp.path().join("new");
    fs::create_dir_all(old.join("nested")).unwrap();
    for name in ["a.ts", "nested/b.ts"] {
        fs::write(old.join(name), "text").unwrap();
    }
    let mut work = Workbench::new(temp.path(), cx);
    let a = work.open(&old.join("a.ts"));
    let b = work.open(&old.join("nested/b.ts"));
    let file = fs::File::options()
        .write(true)
        .open(old.join("nested/b.ts"))
        .unwrap();
    file.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(123))
        .unwrap();
    work.rename(&old, &new);
    assert!(old.join("a.ts").exists() && !new.exists());
    let canonical_old = fs::canonicalize(&old).unwrap();
    work.read(|view, _| {
        assert!(
            view.dialog
                .as_ref()
                .unwrap()
                .body
                .contains("changed on disk")
        );
        for id in [a, b] {
            let doc = view.documents.get(id).unwrap();
            assert!(doc.file.is_some());
            assert!(doc.path.starts_with(&canonical_old));
        }
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn a_case_only_rename_of_an_open_dirty_file_keeps_its_document(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    if !file_ops::case_insensitive(temp.path()) {
        eprintln!("Case-only rename requires a case-insensitive volume");
        return;
    }
    let old = temp.path().join("foo.ts");
    let new = temp.path().join("Foo.ts");
    fs::write(&old, "text").unwrap();
    let names = || {
        fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>()
    };
    let mut work = Workbench::new(temp.path(), cx);
    let id = work.open(&old);
    work.dirty();
    work.rename(&old, &new);
    assert_eq!(names(), ["Foo.ts"]);
    work.read(|view, _| {
        assert!(
            view.dialog.is_none(),
            "{:?}",
            view.dialog.as_ref().map(|d| &d.body)
        );
        assert_eq!(view.documents.tabs.len(), 1);
        let doc = view.documents.get(id).unwrap();
        assert_eq!(doc.path.file_name().unwrap(), "Foo.ts");
        assert_eq!(doc.key().unwrap().path().file_name().unwrap(), "Foo.ts");
        assert!(doc.dirty);
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "edited text");
    });
    work.update(|view, _, cx| view.save_document(id, cx));
    work.settle();
    assert_eq!(names(), ["Foo.ts"]);
    assert_eq!(fs::read_to_string(&new).unwrap(), "edited text");
}

#[gpui::test]
fn the_rename_row_commits_marked_text_before_renaming_and_escape_keeps_the_name(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("old.ts");
    let renamed = temp.path().join("tên.ts");
    fs::write(&file, "text").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.tree_menu(&file, "down down down down down down enter");
    work.mark("tên");
    work.keys("escape");
    work.read(|view, _| {
        assert!(
            view.tree_edit.is_none() && view.line_input.is_none() && view.composition().is_none()
        )
    });
    assert!(file.exists() && !renamed.exists());

    work.tree_menu(&file, "down down down down down down enter");
    work.mark("tên");
    work.keys("enter");
    assert!(file.exists() && !renamed.exists());
    work.read(|view, _| {
        assert!(view.tree_edit.is_some());
        let input = view.line_input.as_ref().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.text(), "tên.ts");
    });
    work.keys("enter");
    assert!(!file.exists());
    assert_eq!(fs::read_to_string(&renamed).unwrap(), "text");
}

#[gpui::test]
fn clicking_away_from_the_rename_row_while_composing_renames_with_the_mark(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("old.ts");
    let renamed = temp.path().join("tên.ts");
    fs::write(&file, "text").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.tree_menu(&file, "down down down down down down enter");
    work.mark("tên");
    work.click_editor();
    assert!(!file.exists());
    assert_eq!(fs::read_to_string(&renamed).unwrap(), "text");
    work.read(|view, _| assert!(view.line_input.is_none() && view.composition().is_none()));
}

#[gpui::test]
fn opening_the_palette_while_composing_drops_the_mark_and_creates_nothing(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.new_file();
    work.mark("tiếng");
    work.keys("cmd-shift-p");
    work.read(|view, _| {
        assert!(view.tree_edit.is_none() && view.popup.is_some());
        assert!(view.composition().is_none());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "");
    });
    work.keys("escape");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[gpui::test]
fn unrelated_save_keeps_the_trash_dialog_and_editor_lock(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("save.txt");
    let second = temp.path().join("trash.txt");
    fs::write(&first, "original").unwrap();
    fs::write(&second, "disk").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let trash = work.redirect_trash();
    let saved = work.open(&first);
    work.dirty();
    let trashed = work.open(&second);
    let (release, gate) = futures::channel::oneshot::channel();
    work.update(|view, _, cx| {
        view.test_trash_gate = Some(gate);
        assert!(view.start_save(saved, false, false, cx));
        view.trash_item(
            PendingTrash {
                path: second.clone(),
                canonical: second.canonicalize().unwrap(),
                identity: TrashIdentity::at(&second).unwrap(),
            },
            vec![trashed],
            cx,
        );
    });
    work.settle();
    assert_eq!(fs::read_to_string(&first).unwrap(), "edited original");
    work.read(|view, _| {
        assert!(view.file_operation);
        assert!(
            view.dialog.as_ref().is_some_and(|dialog| dialog.busy),
            "save dismissed the Trash dialog"
        );
        assert!(!view.editor_focused());
    });
    // Exercise the independent edit lock even if UI code replaces the busy dialog.
    work.update(|view, _, cx| {
        view.dialog = None;
        cx.notify();
    });
    work.settle();
    work.read(|view, _| {
        use crate::state::actions::ActionId;

        assert!(!view.editor_focused(), "Trash alone must block edits");
        assert!(
            !ActionId::Paste.spec().enabled(&view.action_context(), true),
            "Trash alone must block actions that edit the tab"
        );
    });
    release.send(()).unwrap();
    work.settle();
    work.read(|view, _| assert!(view.documents.get(trashed).is_none()));
    assert_eq!(
        fs::read_to_string(trash.path().join("trash.txt")).unwrap(),
        "disk"
    );
}

#[gpui::test]
fn trash_completion_keeps_a_document_that_became_dirty(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("changed.txt");
    fs::write(&path, "disk").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let trash = work.redirect_trash();
    let id = work.open(&path);
    work.update(|view, _, cx| {
        view.trash_item(
            PendingTrash {
                path: path.clone(),
                canonical: path.canonicalize().unwrap(),
                identity: TrashIdentity::at(&path).unwrap(),
            },
            vec![id],
            cx,
        );
        view.edit(EditCommand::Insert("late "), TextEditKind::Isolated, cx);
    });
    work.settle();
    assert!(trash.path().join("changed.txt").exists());
    work.read(|view, _| {
        let doc = view
            .documents
            .get(id)
            .expect("Trash closed a newly dirty tab");
        assert!(doc.dirty && doc.file.is_some());
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "late disk");
        assert!(view.dialog.is_some());
    });
}

#[gpui::test]
fn an_external_write_after_rename_still_requires_conflict_resolution(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("before.txt");
    let new = temp.path().join("after.txt");
    fs::write(&old, "original").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let id = work.open(&old);
    work.dirty();
    work.update(|view, _, _| {
        view.test_after_rename = Some(|path| fs::write(path, "external").unwrap());
    });
    work.rename(&old, &new);
    work.update(|view, _, cx| {
        let doc = view.documents.get(id).unwrap();
        assert!(doc.path.ends_with("after.txt") && doc.dirty);
        if view.save_conflict_visible() {
            view.respond_dialog(Choice::Cancel, cx);
        }
        view.save_document(id, cx);
    });
    work.settle();
    assert_eq!(fs::read_to_string(&new).unwrap(), "external");
    work.update(|view, _, cx| {
        assert!(view.save_conflict_visible());
        view.respond_dialog(Choice::Reload, cx);
    });
    work.settle();
    work.read(|view, _| {
        let doc = view.documents.get(id).unwrap();
        assert!(!doc.dirty);
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "external");
    });
    work.dirty();
    work.update(|view, _, cx| view.save_document(id, cx));
    work.settle();
    assert_eq!(fs::read_to_string(&new).unwrap(), "edited external");
}

#[gpui::test]
fn opening_a_renamed_descendant_waits_and_joins_its_original_tab(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old");
    let new = temp.path().join("new");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("file.txt"), "disk").unwrap();
    let alias = temp.path().join("alias");
    std::os::unix::fs::symlink(&new, &alias).unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let id = work.open(&old.join("file.txt"));
    work.dirty();
    let (release, gate) = futures::channel::oneshot::channel();
    work.update(|view, _, cx| {
        view.test_rename_gate = Some(gate);
        view.prepare_rename(old, new.clone(), cx);
    });
    work.settle();
    assert!(new.join("file.txt").is_file());
    work.update(|view, _, cx| view.open_document(alias.join("file.txt"), cx));
    work.settle();
    let during_rename = work.read(|view, _| view.open_document_ids());
    release.send(()).unwrap();
    work.settle();
    assert_eq!(
        during_rename,
        [id],
        "the new path opened before retargeting"
    );
    work.read(|view, _| {
        assert_eq!(view.open_document_ids(), [id]);
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.id, id);
        assert_eq!(
            doc.key().unwrap().path(),
            new.join("file.txt").canonicalize().unwrap()
        );
        assert!(doc.dirty);
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "edited disk");
    });
}

#[test]
fn retarget_refuses_a_key_held_by_another_tab() {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.txt");
    let new = temp.path().join("new.txt");
    fs::write(&old, "first").unwrap();
    fs::write(&new, "second").unwrap();
    let mut docs = Documents::default();
    let first = load(&mut docs, &old);
    let second = load(&mut docs, &new);

    let disk = tempest_project::open_file(&new).unwrap().disk;
    assert!(
        docs.retarget(first, disk).is_none(),
        "retarget duplicated the key"
    );
    assert_ne!(
        docs.get(first).unwrap().key(),
        docs.get(second).unwrap().key()
    );
}

#[gpui::test]
fn deferred_definition_keeps_the_targets_editorconfig(cx: &mut TestAppContext) {
    with_server(cx, |work, _| {
        use crate::state::lsp::DefinitionTarget;
        use tempest_lsp::{lifecycle::Encoding, sync::Position};
        use tempest_project::editorconfig::IndentSize;

        let old = work.root.join("old");
        let new = work.root.join("new");
        let origin = work.root.join("origin.ts");
        let target = new.join("target.ts");
        fs::create_dir(&old).unwrap();
        fs::write(&origin, "export const origin = 1;").unwrap();
        fs::write(old.join("target.ts"), "export const target = 1;   \n").unwrap();
        fs::write(
            old.join(".editorconfig"),
            "root = true\n[*.ts]\nindent_style = space\nindent_size = 7\ntrim_trailing_whitespace = true\n",
        )
        .unwrap();
        let origin = work.open(&origin);
        let deadline = Instant::now() + Duration::from_secs(8);
        while !work.read(|view, _| view.language_server_ready()) {
            assert!(
                Instant::now() < deadline,
                "language server startup timed out"
            );
            work.settle();
            std::thread::sleep(Duration::from_millis(5));
        }

        let (release, gate) = futures::channel::oneshot::channel();
        work.update(|view, _, cx| {
            view.test_rename_gate = Some(gate);
            view.prepare_rename(old, new, cx);
        });
        work.settle();
        assert!(target.is_file());
        work.update(|view, _, cx| {
            let generation = view.lsp_status.connection.as_ref().unwrap().generation;
            let request = view
                .navigation
                .request(&view.documents, generation)
                .unwrap();
            view.navigate_symbol_target(
                request,
                DefinitionTarget {
                    key: tempest_project::open_file(&target)
                        .unwrap()
                        .disk
                        .key()
                        .clone(),
                    position: Position {
                        line: 0,
                        character: 0,
                    },
                    encoding: Encoding::Utf16,
                },
                cx,
            );
        });
        work.settle();
        work.read(|view, _| {
            assert!(!view.definition_pending());
            assert_eq!(view.open_document_ids(), [origin]);
        });
        release.send(()).unwrap();
        work.settle();
        let id = work.read(|view, _| {
            let doc = view.documents.active().unwrap();
            assert_eq!(doc.path, target.canonicalize().unwrap());
            assert_eq!(
                doc.editorconfig
                    .as_ref()
                    .and_then(|config| config.indent_size),
                Some(IndentSize::Columns(7)),
                "deferred definition lost the target's EditorConfig"
            );
            doc.id
        });
        work.dirty();
        work.update(|view, _, cx| view.save_document(id, cx));
        work.settle();
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "edited export const target = 1;\n"
        );
    });
}

#[gpui::test]
fn deferred_plain_open_preserves_a_later_tab_choice(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old.txt");
    let new = temp.path().join("new.txt");
    let other = temp.path().join("other.txt");
    fs::write(&old, "old").unwrap();
    fs::write(&other, "other").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let other_id = work.open(&other);
    let renamed_id = work.open(&old);

    let (release, gate) = futures::channel::oneshot::channel();
    work.update(|view, _, cx| {
        view.test_rename_gate = Some(gate);
        view.prepare_rename(old, new.clone(), cx);
    });
    work.settle();
    assert!(new.is_file());
    work.update(|view, window, cx| {
        view.open_document(new.clone(), cx);
        view.switch_document(other_id, window, cx);
    });
    release.send(()).unwrap();
    work.settle();
    work.read(|view, _| {
        assert_eq!(view.open_document_ids(), [other_id, renamed_id]);
        assert_eq!(
            view.documents.get(renamed_id).unwrap().path,
            new.canonicalize().unwrap()
        );
        assert_eq!(
            view.documents.active,
            Some(other_id),
            "deferred open stole the active tab"
        );
    });
}

#[gpui::test]
fn open_error_cancels_the_replaced_close_prompt(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("dirty.txt");
    fs::write(&file, "original").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.open(&file);
    work.dirty();
    work.update(|view, _, cx| {
        view.open_document(temp.path().join("missing.txt"), cx);
        view.close_group_action(false, cx);
        assert!(view.quit_dialog_visible());
    });
    work.settle();
    work.update(|view, _, cx| {
        assert_eq!(view.dialog.as_ref().unwrap().title, "Could not open file");
        view.respond_dialog(Choice::Cancel, cx);
        assert!(
            view.close_targets.is_none(),
            "open error stranded close targets"
        );
        view.request_quit(cx);
        assert!(view.quit_dialog_visible());
        view.respond_dialog(Choice::DontSave, cx);
        assert!(view.quit_started);
    });
}

#[gpui::test]
fn create_error_cancels_the_replaced_close_prompt(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("dirty.txt");
    fs::write(&file, "original").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.open(&file);
    work.dirty();
    work.update(|view, _, cx| {
        view.create_tree_item(file, true, cx);
        view.close_group_action(false, cx);
        assert!(view.quit_dialog_visible());
    });
    work.settle();
    work.update(|view, _, cx| {
        assert_eq!(view.dialog.as_ref().unwrap().title, "Could not create item");
        view.respond_dialog(Choice::Cancel, cx);
        assert!(
            view.close_targets.is_none(),
            "create error stranded close targets"
        );
        view.request_quit(cx);
        assert!(view.quit_dialog_visible());
        view.respond_dialog(Choice::DontSave, cx);
        assert!(view.quit_started);
    });
}

#[gpui::test]
fn create_refuses_a_parent_redirected_outside_the_project(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let parent = temp.path().join("parent");
    fs::create_dir(&parent).unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.update(|view, _, cx| {
        view.create_tree_item(parent.join("created"), true, cx);
        fs::rename(&parent, temp.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(outside.path(), &parent).unwrap();
    });
    work.settle();
    assert!(
        !outside.path().join("created").exists(),
        "created a folder outside the project"
    );
    work.read(|view, _| assert_eq!(view.dialog.as_ref().unwrap().title, "Could not create item"));
}

#[gpui::test]
fn rename_refuses_a_parent_redirected_outside_the_project(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let parent = temp.path().join("parent");
    fs::create_dir(&parent).unwrap();
    fs::write(parent.join("old.txt"), "inside").unwrap();
    fs::write(outside.path().join("old.txt"), "outside").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.update(|view, _, cx| {
        view.rename_tree_item(
            parent.join("old.txt"),
            parent.join("new.txt"),
            parent.canonicalize().unwrap(),
            cx,
        );
        fs::rename(&parent, temp.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(outside.path(), &parent).unwrap();
    });
    work.settle();
    assert!(
        !outside.path().join("new.txt").exists(),
        "renamed a file outside the project"
    );
    assert_eq!(
        fs::read_to_string(outside.path().join("old.txt")).unwrap(),
        "outside"
    );
    work.read(|view, _| assert_eq!(view.dialog.as_ref().unwrap().title, "Could not rename item"));
}

#[cfg(target_os = "macos")]
mod tree_import_updates {
    use super::{Location, Path, TestAppContext, fs};
    use crate::{
        refactor_test_support::{Workbench, edit_file, uri, with_server},
        state::{actions::ActionId, focus::FocusRegion, lsp::tests::Fixture, refactor::Direction},
        tree::ContextMenuRequest,
    };
    use serde_json::{Value, json};

    const SCRIPT: &str = r#"
    if method == 'workspace/willRenameFiles':
        from urllib.parse import urlparse, unquote
        rename = message['params']['files'][0]
        assert os.path.exists(unquote(urlparse(rename['oldUri']).path))
        assert not os.path.exists(unquote(urlparse(rename['newUri']).path))
        with open(log + '.edit') as edit:
            send(dict(id=message['id'], result=json.load(edit)))
    if method == 'textDocument/codeAction':
        send(dict(id=message['id'], result=[]))
"#;
    const OLD: &str = "import './util';\n";
    const RENAMED: &str = "import './moved';\n";
    const MOVED: &str = "import './sub/util';\n";

    fn server(
        cx: &mut TestAppContext,
        test: impl FnOnce(&mut Workbench, &Fixture, crate::state::documents::DocumentId),
    ) {
        with_server(cx, SCRIPT, |work, fixture| {
            let original = fs::read_to_string(&fixture.server).unwrap();
            let script = original.replace(
                "capabilities=dict(executeCommandProvider=",
                "capabilities=dict(codeActionProvider=True, workspace=dict(fileOperations=dict(willRename=dict(filters=[dict(scheme='file', pattern=dict(glob='**'))]))), executeCommandProvider=",
            );
            assert_ne!(script, original);
            fs::write(&fixture.server, script).unwrap();
            let import = work.write("open.ts", OLD);
            let id = work.open(&import);
            work.until("TypeScript server did not open the import", |work| {
                work.read(|view, _| {
                    view.language_server_ready()
                        && view
                            .lsp_versions
                            .keys()
                            .any(|(_, key)| key.path() == import)
                })
            });
            test(work, fixture, id);
        });
    }

    fn set_response(fixture: &Fixture, edits: Vec<Value>) {
        let edit = json!({ "documentChanges": edits });
        fs::write(fixture.log.with_extension("jsonl.edit"), edit.to_string()).unwrap();
    }

    fn requested(fixture: &Fixture, from: &str, to: &str) -> usize {
        let messages = fixture.messages();
        let requests: Vec<_> = messages
            .iter()
            .enumerate()
            .filter(|(_, message)| message["method"] == "workspace/willRenameFiles")
            .collect();
        assert_eq!(requests.len(), 1);
        let (index, message) = requests[0];
        assert_eq!(
            message["params"],
            json!({"files":[{"oldUri": from, "newUri": to}]})
        );
        index
    }

    fn idle(work: &mut Workbench) {
        work.until("tree refactor did not finish", |work| {
            work.read(|view, _| !view.file_operation)
        });
    }

    fn open_move(work: &mut Workbench, path: &Path) {
        work.update(|view, window, cx| view.open_move_dialog(path.to_owned(), window, cx));
        work.settle();
        work.mark("sub");
        work.keys("enter");
    }

    fn rename_inline(work: &mut Workbench, path: &Path) {
        let relative = path.strip_prefix(&work.root).unwrap();
        let path = work.read(|view, _| view.project_root.as_ref().unwrap().join(relative));
        work.update(|view, _, cx| view.refresh_file_parent(&path, None, cx));
        work.until("rename source did not appear in the tree", |work| {
            work.read(|view, cx| {
                view.project
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .state
                    .key_for_path(&path)
                    .is_some()
            })
        });
        work.update(|view, window, cx| {
            let key = view
                .project
                .as_ref()
                .unwrap()
                .read(cx)
                .state
                .key_for_path(&path)
                .unwrap();
            view.start_tree_edit(
                ActionId::Rename,
                Some(ContextMenuRequest {
                    key,
                    path,
                    folder: false,
                    expanded: false,
                    pointer: Default::default(),
                    label: Default::default(),
                }),
                window,
                cx,
            );
        });
        work.mark("moved");
        work.keys("enter");
        work.read(|view, _| {
            assert_eq!(view.line_input.as_ref().unwrap().text(), "moved.ts");
            assert!(view.tree_edit.is_some());
        });
        work.keys("enter");
        work.until("inline rename did not submit", |work| {
            work.read(|view, _| view.tree_edit.is_none())
        });
        idle(work);
    }

    fn assert_bytes(path: &Path, text: &str) {
        assert_eq!(
            fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display())),
            text.as_bytes(),
            "{}",
            path.display()
        );
    }

    fn accept_tree_replay(work: &mut Workbench, chord: &str, title: &str) {
        work.update(|view, window, cx| view.focus_region(FocusRegion::Tree, window, cx));
        work.keys(chord);
        work.read(|view, _| assert_eq!(view.dialog.as_ref().unwrap().title, title));
        work.keys("tab enter");
    }

    #[gpui::test]
    fn bookmark_review_workspace_replay_moves_closed_file_bookmarks(cx: &mut TestAppContext) {
        use tempest_bookmarks::{BookmarkStore, Mnemonic, NewBookmark, Target};

        server(cx, |work, fixture, _| {
            let config = tempfile::tempdir().unwrap();
            let old = work.write("util.ts", "export {};\n");
            let root = work.root.clone();
            let new = root.join("moved.ts");
            let open = root.join("open.ts");
            work.update(|view, _, _| {
                view.config_directory = Some(config.path().to_owned());
                view.open_bookmarks(&root);
                view.bookmarks
                    .as_mut()
                    .unwrap()
                    .add(NewBookmark {
                        path: &old,
                        target: Target::Line(0),
                        text: Some("export {};\n"),
                        mnemonic: Mnemonic::new('3'),
                        description: "",
                        replace: false,
                    })
                    .unwrap();
            });
            set_response(
                fixture,
                vec![edit_file(
                    &open,
                    OLD.trim_end().len() as u32,
                    RENAMED.trim_end(),
                    None,
                )],
            );
            rename_inline(work, &old);

            let assert_bookmark = |expected: &Path| {
                let relative = expected.strip_prefix(&root).unwrap();
                let store = BookmarkStore::open(config.path(), &root).unwrap();
                let mark = store.by_mnemonic(Mnemonic::new('3').unwrap()).unwrap();
                assert_eq!(mark.path, relative);
                assert_eq!(mark.target, Target::Line(0));
            };
            assert_bookmark(&new);
            accept_tree_replay(work, "cmd-z", "Undo Rename 'util.ts' (2 files)?");
            assert!(old.exists());
            assert_bookmark(&old);
            accept_tree_replay(work, "shift-cmd-z", "Redo Rename 'util.ts' (2 files)?");
            assert!(new.exists());
            assert_bookmark(&new);
        });
    }

    #[gpui::test]
    fn inline_rename_updates_open_and_unopened_imports_in_one_tree_history_step(
        cx: &mut TestAppContext,
    ) {
        server(cx, |work, fixture, id| {
            let old = work.write("util.ts", "export {};");
            let new = work.root.join("moved.ts");
            let open = work.root.join("open.ts");
            let closed = work.write("closed.ts", OLD);
            let (old_uri, new_uri) = (uri(&old), uri(&new));
            set_response(
                fixture,
                vec![
                    edit_file(&open, OLD.trim_end().len() as u32, RENAMED.trim_end(), None),
                    edit_file(
                        &closed,
                        OLD.trim_end().len() as u32,
                        RENAMED.trim_end(),
                        None,
                    ),
                ],
            );
            rename_inline(work, &old);
            assert!(
                !old.exists(),
                "{:?}",
                work.read(|view, _| { view.dialog.as_ref().map(|dialog| dialog.body.clone()) })
            );
            assert_bytes(&new, "export {};");
            assert_bytes(&open, RENAMED);
            assert_bytes(&closed, RENAMED);
            assert_eq!(work.text(id), RENAMED);
            let request = requested(fixture, &old_uri, &new_uri);
            work.until("open import edit was not synced", |_| {
                fixture
                    .messages()
                    .iter()
                    .any(|frame| frame["method"] == "textDocument/didChange")
            });
            assert!(
                fixture
                    .messages()
                    .iter()
                    .position(|frame| frame["method"] == "textDocument/didChange")
                    .unwrap()
                    > request
            );
            accept_tree_replay(work, "cmd-z", "Undo Rename 'util.ts' (3 files)?");
            assert_bytes(&old, "export {};");
            assert!(!new.exists());
            assert_bytes(&open, OLD);
            assert_bytes(&closed, OLD);
            accept_tree_replay(work, "shift-cmd-z", "Redo Rename 'util.ts' (3 files)?");
            assert!(!old.exists());
            assert_bytes(&open, RENAMED);
            assert_bytes(&closed, RENAMED);
        });
    }

    #[gpui::test]
    fn tree_rename_rolls_back_when_an_open_file_cannot_be_retargeted(cx: &mut TestAppContext) {
        use std::os::unix::fs::PermissionsExt;
        server(cx, |work, fixture, id| {
            let old = work.write("util.ts", "export {};");
            let new = work.root.join("moved.ts");
            let importer = work.root.join("open.ts");
            work.open(&old);
            work.update(|view, _, cx| {
                let old = Location::active(&view.documents).unwrap();
                view.close_document(view.documents.active.unwrap(), cx);
                let current = Location::active(&view.documents).unwrap();
                view.history.jumped(old, current);
            });
            let moved = work.open(&old);
            set_response(
                fixture,
                vec![edit_file(
                    &importer,
                    OLD.trim_end().len() as u32,
                    RENAMED.trim_end(),
                    None,
                )],
            );
            work.update(|view, _, _| {
                view.test_after_rename = Some(|path| {
                    fs::set_permissions(path, fs::Permissions::from_mode(0o200)).unwrap();
                });
            });
            rename_inline(work, &old);
            let published_path = if old.exists() { &old } else { &new };
            fs::set_permissions(published_path, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(old.is_file());
            assert!(!new.exists());
            assert_bytes(&old, "export {};");
            assert_bytes(&importer, OLD);
            assert_eq!(work.text(id), OLD);
            work.read(|view, _| {
                assert_eq!(view.documents.get(moved).unwrap().path, old);
                assert!(view.documents.recent.keys().any(|key| key.path() == old));
                assert!(!view.documents.recent.keys().any(|key| key.path() == new));
                assert!(view.history.keys().any(|key| key.path() == old));
                assert!(!view.history.keys().any(|key| key.path() == new));
                assert!(
                    view.workspace_history
                        .newest(crate::state::refactor::Direction::Undo)
                        .is_none()
                );
            });
        });
    }

    #[gpui::test]
    fn vcs_reload_respects_the_refactor_reservation(cx: &mut TestAppContext) {
        use crate::{
            file_ops::TreeRename,
            git_test_support::Fixture,
            refactor::Origin,
            state::git::{Ready, Repo},
        };

        let fixture = Fixture::new();
        let repo = fixture.open();
        let status = repo.status().unwrap();
        let ready = Ready {
            worktree: repo.worktree().to_owned(),
            head: status.head,
            entries: status.entries,
            sequence: repo.sequence().unwrap(),
        };
        let mut work = Workbench::new(&fixture.root, cx);
        let source = work.write("util.ts", "source");
        let target = work.root.join("moved.ts");
        let importer = work.write("open.ts", "old");
        let id = work.open(&importer);
        let plan = work.plan(json!({"documentChanges": [
            edit_file(&importer, 3, "new", None),
            {"kind": "rename", "oldUri": uri(&source), "newUri": uri(&target)},
        ]}));
        let mut origin = Origin::new("Rename");
        origin.tree_rename = Some(TreeRename {
            old: source.clone(),
            new: target.clone(),
            canonical_old: source,
            canonical_new: target.clone(),
            warn_imports: false,
        });
        let (release, gate) = futures::channel::oneshot::channel();
        work.update(|view, _, cx| {
            view.test_rename_gate = Some(gate);
            view.start_refactor(plan, origin, cx);
        });
        work.until("rename did not reach its disk boundary", |_| {
            target.exists()
        });
        assert_eq!(work.text(id), "new");
        assert_bytes(&importer, "new");
        work.update(|view, _, cx| {
            assert!(view.refactor_document_busy(id));
            assert!(!view.documents.get(id).unwrap().dirty);
            view.git.state.repo = Repo::Ready(ready);
            fs::write(&importer, "independent").unwrap();
            let file = fs::File::open(&importer).unwrap();
            file.set_times(fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH))
                .unwrap();
            view.refresh_vcs_documents(cx);
        });
        work.settle();
        let during_refactor = work.text(id);
        release.send(()).unwrap();
        idle(&mut work);
        assert_eq!(during_refactor, "new");
        assert_bytes(&importer, "independent");
    }

    #[gpui::test]
    fn move_awaits_clean_source_save_and_retargets_the_open_tab(cx: &mut TestAppContext) {
        server(cx, |work, fixture, id| {
            let old = work.write("util.ts", "old");
            let open = work.root.join("open.ts");
            let closed = work.write("closed.ts", OLD);
            fs::create_dir(work.root.join("sub")).unwrap();
            let new = work.root.join("sub/util.ts");
            let (old_uri, new_uri) = (uri(&old), uri(&new));
            let moved = work.open(&old);
            set_response(
                fixture,
                vec![
                    edit_file(&old, 3, "saved before move", None),
                    edit_file(&open, OLD.trim_end().len() as u32, MOVED.trim_end(), None),
                    edit_file(&closed, OLD.trim_end().len() as u32, MOVED.trim_end(), None),
                ],
            );
            let (release, gate) = futures::channel::oneshot::channel();
            work.update(|view, _, _| view.test_rename_gate = Some(gate));
            open_move(work, &old);
            work.keys("enter");
            work.until("move did not reach the rename boundary", |work| {
                new.exists() && work.read(|view, _| view.file_operation)
            });
            work.update(|view, window, cx| view.open_move_dialog(closed.clone(), window, cx));
            work.read(|view, _| {
                assert_eq!(
                    view.dialog.as_ref().unwrap().title,
                    "File operation in progress"
                );
                assert!(view.move_dialog.is_none());
            });
            work.keys("enter");
            release.send(()).unwrap();
            work.until("move did not finish", |work| {
                new.exists() && work.read(|view, _| !view.file_operation)
            });
            assert!(!old.exists());
            assert_bytes(&new, "saved before move");
            assert_bytes(&open, MOVED);
            assert_bytes(&closed, MOVED);
            assert_eq!(work.text(id), MOVED);
            work.read(|view, _| {
                let doc = view.documents.get(moved).unwrap();
                assert_eq!(doc.path, new);
                assert!(!doc.dirty);
            });
            requested(fixture, &old_uri, &new_uri);
            accept_tree_replay(work, "cmd-z", "Undo Move 'util.ts' (3 files)?");
            assert_bytes(&old, "old");
            assert_bytes(&open, OLD);
            assert_bytes(&closed, OLD);
            assert!(!new.exists());
        });
    }

    #[gpui::test]
    fn a_destination_race_rolls_back_open_and_disk_edits_without_recording_history(
        cx: &mut TestAppContext,
    ) {
        server(cx, |work, fixture, id| {
            let old = work.write("util.ts", "before");
            let new = work.root.join("moved.ts");
            let open = work.root.join("open.ts");
            let closed = work.write("closed.ts", OLD);
            set_response(
                fixture,
                vec![
                    edit_file(&open, OLD.trim_end().len() as u32, RENAMED.trim_end(), None),
                    edit_file(
                        &closed,
                        OLD.trim_end().len() as u32,
                        RENAMED.trim_end(),
                        None,
                    ),
                ],
            );
            work.update(|view, _, _| {
                view.test_before_tree_rename = Some(|target| {
                    let parent = target.parent().unwrap();
                    assert_bytes(&parent.join("open.ts"), RENAMED);
                    assert_bytes(&parent.join("closed.ts"), RENAMED);
                    fs::write(target, "other writer").unwrap();
                });
            });
            rename_inline(work, &old);
            assert_bytes(&old, "before");
            assert_bytes(&new, "other writer");
            assert_bytes(&open, OLD);
            assert_bytes(&closed, OLD);
            assert_eq!(work.text(id), OLD);
            work.read(|view, _| {
                assert!(view.workspace_history.newest(Direction::Undo).is_none());
                assert!(view.workspace_history.newest(Direction::Redo).is_none());
                assert!(view.dialog.as_ref().unwrap().body.contains("File exists"));
                assert!(!view.file_operation);
            });
        });
    }

    #[gpui::test]
    fn folder_preview_moves_a_folder_and_keeps_open_descendant_ids(cx: &mut TestAppContext) {
        server(cx, |work, fixture, _| {
            fs::create_dir(work.root.join("sub")).unwrap();
            let old = work.root.join("library");
            fs::create_dir(&old).unwrap();
            let source = work.write("library/util.ts", "export {};");
            let id = work.open(&source);
            let target = work.root.join("sub/library");
            let import = work.write("closed.ts", "import './library/util';\n");
            let (old_uri, new_uri) = (uri(&old), uri(&target));
            set_response(
                fixture,
                vec![edit_file(&import, 24, "import './sub/library/util';", None)],
            );
            open_move(work, &old);
            work.keys("tab enter");
            work.until("preview did not open", |work| {
                work.read(|view, _| view.refactor.preview.is_some())
            });
            assert!(source.exists());
            assert!(!target.exists());
            assert_bytes(&import, "import './library/util';\n");
            work.keys("cmd-enter");
            work.until("folder did not move", |work| {
                target.exists() && work.read(|view, _| !view.file_operation)
            });
            assert!(!old.exists());
            assert_bytes(&target.join("util.ts"), "export {};");
            assert_bytes(&import, "import './sub/library/util';\n");
            assert_eq!(
                work.read(|view, _| view.documents.get(id).unwrap().path.clone()),
                target.join("util.ts")
            );
            requested(fixture, &old_uri, &new_uri);
        });
    }

    #[gpui::test]
    fn an_entirely_unopened_entry_can_be_undone_and_redone_from_the_tree(cx: &mut TestAppContext) {
        server(cx, |work, fixture, id| {
            work.update(|view, _, cx| view.close_document(id, cx));
            let old = work.write("util.ts", "export {};");
            let new = work.root.join("moved.ts");
            let closed = work.write("closed.ts", OLD);
            set_response(
                fixture,
                vec![edit_file(
                    &closed,
                    OLD.trim_end().len() as u32,
                    RENAMED.trim_end(),
                    None,
                )],
            );
            rename_inline(work, &old);
            work.read(|view, _| {
                assert!(view.documents.tabs.is_empty());
                assert!(
                    !view
                        .workspace_history
                        .newest(Direction::Undo)
                        .unwrap()
                        .has_open_member(&view.documents)
                );
            });
            assert_bytes(&closed, RENAMED);
            accept_tree_replay(work, "cmd-z", "Undo Rename 'util.ts' (2 files)?");
            assert!(old.exists() && !new.exists());
            assert_bytes(&closed, OLD);
            accept_tree_replay(work, "shift-cmd-z", "Redo Rename 'util.ts' (2 files)?");
            assert!(!old.exists() && new.exists());
            assert_bytes(&closed, RENAMED);
        });
    }

    #[gpui::test]
    fn an_untrusted_move_performs_the_plain_operation_and_explains_imports(
        cx: &mut TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut work = Workbench::new(&root, cx);
        let old = work.write("util.ts", "export {};");
        let import = work.write("closed.ts", OLD);
        fs::create_dir(root.join("sub")).unwrap();
        let new = root.join("sub/util.ts");
        open_move(&mut work, &old);
        work.keys("enter");
        work.until("plain move did not finish", |work| {
            new.exists() && work.read(|view, _| !view.file_operation)
        });
        assert_bytes(&new, "export {};");
        assert_bytes(&import, OLD);
        work.read(|view, _| {
            assert_eq!(
                view.tree_import_status(),
                Some("Imports were not updated: TypeScript server not ready")
            );
        });
        assert!(work.bounds("tree-import-notice").is_some());
    }

    #[gpui::test]
    fn refactor_this_opens_move_for_the_current_file(cx: &mut TestAppContext) {
        server(cx, |work, _, id| {
            work.keys("ctrl-t");
            work.until("project action did not arrive", |work| {
                work.read(|view, _| {
                    view.intentions
                        .as_ref()
                        .is_some_and(|popup| popup.list.loaded)
                })
            });
            work.keys("enter");
            work.read(|view, _| {
                assert!(view.move_dialog.is_some());
                assert_eq!(view.documents.active, Some(id));
            });
        });
    }

    fn open_copy(work: &mut Workbench, source: &Path, name: &str, folder: &str) {
        work.update(|view, window, cx| view.open_copy_dialog(source.to_owned(), window, cx));
        work.mark(name);
        work.keys("enter tab");
        work.mark(folder);
        work.keys("enter");
    }

    #[gpui::test]
    fn copy_rewrites_only_the_new_files_imports_and_uses_one_undo_step(cx: &mut TestAppContext) {
        server(cx, |work, fixture, importer| {
            let before = "import './dep';";
            let after = "import '../dep';";
            let source = work.write("example.ts", before);
            let source_tab = work.open(&source);
            let closed = work.write("closed.ts", OLD);
            fs::create_dir(work.root.join("sub")).unwrap();
            let target = work.root.join("sub/copied-example.ts");
            set_response(
                fixture,
                vec![
                    edit_file(&source, before.len() as u32, after, None),
                    edit_file(
                        &work.root.join("open.ts"),
                        (OLD.len() - 1) as u32,
                        MOVED.trim_end(),
                        None,
                    ),
                    edit_file(&closed, (OLD.len() - 1) as u32, MOVED.trim_end(), None),
                    json!({"kind": "delete", "uri": uri(&closed)}),
                ],
            );
            open_copy(work, &source, "copied-example.ts", "sub");
            work.keys("tab enter");
            work.until("Copy preview did not open", |work| {
                work.read(|view, _| view.refactor.preview.is_some())
            });
            assert!(!target.exists());
            assert!(work.bounds("refactor-preview-row-2").is_some());
            work.keys("cmd-enter");
            work.until("TypeScript copy did not finish", |work| {
                target.exists() && work.read(|view, _| !view.file_operation)
            });
            assert_bytes(&target, after);
            assert_bytes(&source, before);
            assert_eq!(work.text(source_tab), before);
            assert_bytes(&closed, OLD);
            assert_bytes(&work.root.join("open.ts"), OLD);
            assert_eq!(work.text(importer), OLD);
            assert!(
                !fixture
                    .messages()
                    .iter()
                    .any(|frame| frame["method"] == "textDocument/didChange")
            );
            requested(fixture, &uri(&source), &uri(&target));
            accept_tree_replay(work, "cmd-z", "Undo Copy 'example.ts' (1 file)?");
            assert!(!target.exists());
            assert_bytes(&source, before);
            work.read(|view, _| assert!(view.workspace_history.newest(Direction::Undo).is_none()));
            fs::write(&source, "changed after Copy").unwrap();
            accept_tree_replay(work, "shift-cmd-z", "Redo Copy 'example.ts' (1 file)?");
            assert_bytes(&target, after);
            assert_bytes(&source, "changed after Copy");
        });
    }

    #[gpui::test]
    fn folder_copy_updates_nested_imports_and_preserves_raw_files(cx: &mut TestAppContext) {
        server(cx, |work, fixture, _| {
            let before = "import '../../dep';";
            let after = "import '../../../dep';";
            fs::create_dir_all(work.root.join("source/nested/empty")).unwrap();
            fs::create_dir(work.root.join("sub")).unwrap();
            let source = work.root.join("source");
            let target = work.root.join("sub/copied-folder");
            let original = work.write("source/nested/index.ts", before);
            let binary = [0, 255, 13, 10];
            work.write("source/nested/picture.bin", binary);
            let copy = target.join("nested/index.ts");
            let mut edit = edit_file(&original, before.len() as u32, after, None);
            edit["textDocument"]["uri"] = json!(format!("{}/nested/index.ts", uri(&target)));
            set_response(fixture, vec![edit]);
            open_copy(work, &source, "copied-folder", "sub");
            work.keys("enter");
            work.until("Copy did not publish the folder", |work| {
                target.exists() && work.read(|view, _| !view.file_operation)
            });
            requested(fixture, &uri(&source), &uri(&target));
            assert_bytes(&original, before);
            assert_bytes(&copy, after);
            assert_eq!(fs::read(target.join("nested/picture.bin")).unwrap(), binary);
            assert!(target.join("nested/empty").is_dir());
            let opened = work.open(&copy);
            accept_tree_replay(work, "cmd-z", "Undo Copy 'source' (1 file)?");
            assert!(!target.exists());
            assert!(work.read(|view, _| view.documents.get(opened).is_none()));
            accept_tree_replay(work, "shift-cmd-z", "Redo Copy 'source' (1 file)?");
            assert_bytes(&copy, after);
        });
    }

    #[gpui::test]
    fn copy_undo_refuses_a_changed_descendant(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut work = Workbench::new(&root, cx);
        let source = root.join("source");
        fs::create_dir_all(source.join("nested")).unwrap();
        let original = work.write("source/nested/item.txt", "old");
        let copy = root.join("copy/nested/item.txt");
        open_copy(&mut work, &source, "copy", ".");
        work.keys("enter");
        work.until("Copy did not publish the folder", |work| {
            copy.exists() && work.read(|view, _| !view.file_operation)
        });
        let modified = fs::metadata(&copy).unwrap().modified().unwrap();
        fs::write(&copy, "new").unwrap();
        fs::File::open(&copy)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
        accept_tree_replay(&mut work, "cmd-z", "Undo Copy 'source' (1 file)?");
        assert_bytes(&copy, "new");
        assert_bytes(&original, "old");
        work.read(|view, _| {
            assert!(view.workspace_history.newest(Direction::Undo).is_some());
            assert!(view.workspace_history.newest(Direction::Redo).is_none());
            assert!(
                view.dialog
                    .as_ref()
                    .unwrap()
                    .body
                    .contains("The copied item changed on disk")
            );
        });
    }

    #[gpui::test]
    fn copy_preview_refuses_a_destination_created_after_planning(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut work = Workbench::new(&root, cx);
        let source = work.write("source.txt", "original");
        open_copy(&mut work, &source, "copy.txt", ".");
        work.keys("tab enter");
        work.until("Copy preview did not open", |work| {
            work.read(|view, _| view.refactor.preview.is_some())
        });
        let occupied = work.write("copy.txt", "other writer");
        work.keys("cmd-enter");
        work.until("Copy preview did not report the collision", |work| {
            work.read(|view, _| {
                view.refactor
                    .preview
                    .as_ref()
                    .and_then(|panel| panel.stale_reason())
                    .is_some()
            })
        });
        assert_bytes(&source, "original");
        assert_bytes(&occupied, "other writer");
        work.read(|view, _| assert!(view.workspace_history.newest(Direction::Undo).is_none()));
    }

    #[gpui::test]
    fn copy_refuses_a_symbolic_link_descendant_without_publishing(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut work = Workbench::new(&root, cx);
        let source = root.join("source");
        fs::create_dir(&source).unwrap();
        let external = outside.path().join("item.txt");
        fs::write(&external, "outside bytes").unwrap();
        let original = work.write("source/local.txt", "inside bytes");
        std::os::unix::fs::symlink(&external, source.join("link.txt")).unwrap();
        open_copy(&mut work, &source, "copy", ".");
        work.keys("enter");
        work.until("Copy did not report the unsafe source", |work| {
            work.read(|view, _| view.dialog.is_some() && !view.file_operation)
        });
        assert!(!root.join("copy").exists());
        assert!(fs::read_dir(&root).unwrap().all(|item| {
            !item
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".tempest-refactor-")
        }));
        assert_bytes(&external, "outside bytes");
        assert_bytes(&original, "inside bytes");
        work.read(|view, _| assert!(view.workspace_history.newest(Direction::Undo).is_none()));
    }

    #[gpui::test]
    fn refactor_this_opens_copy_for_the_current_file(cx: &mut TestAppContext) {
        server(cx, |work, _, id| {
            work.keys("ctrl-t");
            work.until("project action did not arrive", |work| {
                work.read(|view, _| {
                    view.intentions
                        .as_ref()
                        .is_some_and(|popup| popup.list.loaded)
                })
            });
            work.keys("c o p y enter");
            work.read(|view, _| {
                assert!(view.move_dialog.is_some());
                assert_eq!(view.move_text().unwrap().text(), "open.ts");
                assert_eq!(view.documents.active, Some(id));
            });
            assert!(work.bounds("tree-copy-dialog").is_some());
        });
    }
}

#[gpui::test]
fn trash_refuses_a_parent_redirected_outside_the_project(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let parent = temp.path().join("parent");
    fs::create_dir(&parent).unwrap();
    fs::write(parent.join("target.txt"), "inside").unwrap();
    fs::write(outside.path().join("target.txt"), "outside").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let trash = work.redirect_trash();
    work.update(|view, _, cx| {
        view.request_trash(parent.join("target.txt"), cx);
        fs::rename(&parent, temp.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(outside.path(), &parent).unwrap();
    });
    work.settle();
    assert!(
        !trash.path().join("target.txt").exists(),
        "trashed a file outside the project"
    );
    assert_eq!(
        fs::read_to_string(outside.path().join("target.txt")).unwrap(),
        "outside"
    );
    work.read(|view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "Could not move item to Trash"
        )
    });
}

#[gpui::test]
fn trash_refuses_a_file_replaced_at_the_same_path_after_confirmation_is_shown(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("target.txt");
    fs::write(&path, "original").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let trash = work.redirect_trash();
    let id = work.open(&path);
    work.dirty();
    work.update(|view, _, cx| view.request_trash(path.clone(), cx));
    work.settle();
    work.read(|view, _| assert!(view.trash_prompt_matches()));
    fs::rename(&path, temp.path().join("original.txt")).unwrap();
    fs::write(&path, "replacement").unwrap();
    work.update(|view, _, cx| view.respond_workbench_dialog(Choice::DontSave, cx));
    work.settle();
    assert!(
        !trash.path().join("target.txt").exists(),
        "trashed the replacement file"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "replacement");
    work.read(|view, _| {
        assert!(view.documents.get(id).unwrap().dirty);
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "Could not move item to Trash"
        );
    });
}

#[gpui::test]
fn escape_in_the_tree_keeps_its_tree_meaning(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("old.ts");
    fs::write(&file, "text").unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.tree_menu(&file, "down down down down down down enter");
    work.read(|view, _| assert!(view.tree_edit.is_some()));
    work.keys("escape");
    work.read(|view, _| {
        assert!(view.tree_edit.is_none());
        assert!(view.dock.showing(crate::state::dock::ToolWindowId::Project));
        assert!(view.focus.owns(crate::state::focus::FocusRegion::Tree));
    });
    assert!(file.exists());
}
