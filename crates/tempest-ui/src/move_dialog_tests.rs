use crate::{
    actions,
    refactor_test_support::Workbench,
    state::{
        actions::ActionId,
        focus::FocusRegion,
        refactor_scenes::RefactorScene,
        scenes::{Step, find},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Keystroke, TestAppContext};
use std::{fs, path::PathBuf};

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir(root.join("sub")).unwrap();
    let source = root.join("util.ts");
    fs::write(&source, "export const value = 1;").unwrap();
    let mut work = Workbench::new(&root, cx);
    work.update(|view, window, cx| {
        if !view.panel.visible {
            view.toggle_project(window, cx);
        }
    });
    (temp, work, source)
}

fn composing(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench, PathBuf) {
    let (temp, mut work, source) = setup(cx);
    work.update(|view, window, cx| view.open_move_dialog(source.clone(), window, cx));
    work.settle();
    work.mark("tiếng");
    work.read(|view, _| {
        let field = view.move_text().unwrap();
        assert_eq!(field.text(), "tiếng");
        assert_eq!(field.buffer.serialize(), ".");
        assert!(field.composition().is_some());
    });
    (temp, work, source)
}

#[gpui::test]
fn enter_commits_the_mark_and_keeps_move_open(cx: &mut TestAppContext) {
    let (_temp, mut work, source) = composing(cx);
    work.keys("enter");
    work.read(|view, _| {
        let field = view.move_text().unwrap();
        assert_eq!(field.buffer.serialize(), "tiếng");
        assert!(field.composition().is_none());
        assert!(!view.move_dialog.as_ref().unwrap().pending);
    });
    assert!(source.exists());
}

#[gpui::test]
fn escape_clears_the_mark_and_keeps_move_open(cx: &mut TestAppContext) {
    let (_temp, mut work, source) = composing(cx);
    work.keys("escape");
    work.read(|view, _| {
        let field = view.move_text().unwrap();
        assert_eq!(field.text(), ".");
        assert!(field.composition().is_none());
    });
    assert!(source.exists());
    work.keys("escape");
    assert!(work.read(|view, _| view.move_dialog.is_none()));
}

#[gpui::test]
fn tab_keeps_the_mark_and_destination_focus(cx: &mut TestAppContext) {
    let (_temp, mut work, source) = composing(cx);
    for key in ["tab", "shift-tab"] {
        work.keys(key);
        work.read(|view, _| {
            let field = view.move_text().expect("destination must keep focus");
            assert_eq!(field.text(), "tiếng");
            assert!(field.composition().is_some());
        });
    }
    assert!(source.exists());
}

#[gpui::test]
fn move_shortcut_is_scoped_to_tree_focus_and_f5_is_reserved_for_copy(cx: &mut TestAppContext) {
    let (_temp, mut work, source) = setup(cx);
    work.open(&source);
    work.keys("f5 f6");
    assert!(work.read(|view, _| view.move_dialog.is_none()));
    work.until("tree did not list source", |work| {
        work.read(|view, cx| {
            view.project
                .as_ref()
                .unwrap()
                .read(cx)
                .state
                .key_for_path(&source)
                .is_some()
        })
    });
    work.update(|view, window, cx| {
        view.focus_region(FocusRegion::Tree, window, cx);
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.state.select(tree.state.key_for_path(&source).unwrap());
            cx.notify();
        });
    });
    work.settle();
    let binding = |work: &mut Workbench, key: &'static str, id: ActionId| {
        work.update(|_, window, cx| {
            let stroke = Keystroke::parse(key).unwrap();
            let (matches, _) = cx
                .key_bindings()
                .borrow()
                .bindings_for_input(&[stroke], &window.context_stack());
            matches
                .iter()
                .any(|binding| actions::action(id).partial_eq(binding.action()))
        })
    };
    assert!(binding(&mut work, "f5", ActionId::CopyFile));
    work.keys("f5");
    assert!(work.read(|view, _| view.move_dialog.is_none()));
    work.keys("f6");
    work.read(|view, _| assert_eq!(view.move_dialog.as_ref().unwrap().source, source));
    work.keys("escape");
    work.update(|view, window, cx| view.focus_editor(window, cx));
    work.settle();
    assert!(!binding(&mut work, "f5", ActionId::CopyFile));
    assert!(!binding(&mut work, "f6", ActionId::MoveFile));
}

#[gpui::test]
fn destination_collision_keeps_move_open_with_an_inline_error(cx: &mut TestAppContext) {
    let (_temp, mut work, source) = setup(cx);
    let target = work.write("sub/util.ts", "occupied");
    work.update(|view, window, cx| view.open_move_dialog(source.clone(), window, cx));
    work.mark("sub");
    work.keys("enter enter");
    work.until("dialog did not show collision", |work| {
        work.read(|view, _| {
            view.move_dialog.as_ref().is_some_and(|form| {
                form.error.as_deref() == Some(crate::state::file_ops::NAME_COLLISION)
            })
        })
    });
    assert!(source.exists());
    assert_eq!(fs::read_to_string(target).unwrap(), "occupied");
    assert!(work.bounds("move-error").is_some());
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn move_without_a_server_can_preview_the_filesystem_change(cx: &mut TestAppContext) {
    let (_temp, mut work, source) = setup(cx);
    let target = work.root.join("sub/util.ts");
    work.update(|view, window, cx| view.open_move_dialog(source.clone(), window, cx));
    work.mark("sub");
    work.keys("enter tab enter");
    work.until("move preview did not appear", |work| {
        work.read(|view, _| view.refactor.preview.is_some())
    });
    assert!(source.exists() && !target.exists());
    work.keys("cmd-enter");
    work.until("previewed move did not complete", |work| {
        target.exists() && work.read(|view, _| !view.file_operation)
    });
    assert!(!source.exists());
    assert_eq!(
        fs::read_to_string(target).unwrap(),
        "export const value = 1;"
    );
    assert!(work.bounds("tree-import-notice").is_some());
}

#[gpui::test]
fn three_move_scenes_render_in_both_squall_themes(cx: &mut TestAppContext) {
    let (_temp, mut work, _) = setup(cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        work.update(|_, _, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for (name, scene) in [
            ("tree-move-dialog", RefactorScene::TreeMoveDialog),
            ("tree-move-dialog-telex", RefactorScene::TreeMoveDialogTelex),
            ("tree-move-error", RefactorScene::TreeMoveError),
        ] {
            assert!(find(name).unwrap().steps.contains(&Step::Refactor(scene)));
            work.update(|view, window, cx| view.arrange_refactor_scene(scene, window, cx));
            work.settle();
            assert!(work.read(|view, _| view.refactor_scene_ready(scene)));
            assert!(work.bounds("move-destination").is_some());
            work.update(|view, window, cx| view.dismiss_move_dialog(window, cx));
        }
    }
}
