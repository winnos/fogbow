use crate::{foundation::Foundation, input::tests::setup, tree::ProjectTree};
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn attach(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    root: &Path,
) -> Entity<ProjectTree> {
    let tree = owner.update(visual, |shell, cx| {
        shell.open_project(root.canonicalize().unwrap(), cx);
        shell.project.clone().unwrap()
    });
    visual.run_until_parked();
    tree
}

fn open(owner: &Entity<Foundation>, visual: &mut VisualTestContext, path: &Path) {
    owner.update(visual, |window, cx| {
        window.open_document(path.to_owned(), cx)
    });
    visual.run_until_parked();
}

fn selected(tree: &Entity<ProjectTree>, visual: &VisualTestContext) -> Option<PathBuf> {
    tree.read_with(visual, |tree, _| {
        tree.state
            .selected()
            .and_then(|key| tree.state.row_for_key(key))
            .map(|entry| entry.path.clone())
    })
}

#[gpui::test]
fn reveal_expands_ancestors_selects_and_scrolls_to_the_active_file(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().canonicalize().unwrap();
    let dir = root.join("one/two/three");
    fs::create_dir_all(&dir).unwrap();
    for index in 0..200 {
        fs::write(dir.join(format!("sibling-{index:03}.ts")), "").unwrap();
    }
    let file = dir.join("target.ts");
    fs::write(&file, "").unwrap();
    let tree = attach(&owner, &mut visual, &root);
    open(&owner, &mut visual, &file);
    visual.simulate_keystrokes("alt-f1");
    visual.run_until_parked();

    assert_eq!(selected(&tree, &visual), Some(file.clone()));
    let row = tree.read_with(&visual, |tree, _| {
        assert!(tree.is_focused());
        for dir in ["one", "one/two", "one/two/three"] {
            let key = tree.state.key_for_path(&root.join(dir)).unwrap();
            assert!(tree.state.is_expanded(&key), "{dir}");
        }
        let selected = tree.state.selected().unwrap();
        assert!(tree.state.index_for_key(selected).unwrap() >= 200);
        tree.label_bounds(selected).unwrap()
    });
    let panel = visual.debug_bounds("project-region").unwrap();
    assert!(row.y >= f32::from(panel.top()) && row.y + row.height <= f32::from(panel.bottom()));
}

#[gpui::test]
fn reveal_shows_a_hidden_project_panel_first(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().canonicalize().unwrap();
    let tree = attach(&owner, &mut visual, &root);
    owner.update_in(&mut visual, |shell, window, cx| {
        shell.toggle_project(window, cx)
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("project-region").is_none());
    visual.simulate_keystrokes("alt-f1");
    visual.run_until_parked();
    assert!(visual.debug_bounds("project-region").is_some());
    assert_eq!(selected(&tree, &visual), Some(root.join("a.ts")));
}

#[gpui::test]
fn reveal_is_disabled_for_an_ignored_or_out_of_root_file(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let outside = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir(root.join("node_modules")).unwrap();
    fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    let tree = attach(&owner, &mut visual, &root);
    visual.simulate_keystrokes("alt-f1");
    let selected_before = selected(&tree, &visual);
    assert_eq!(selected_before, Some(root.join("a.ts")));

    for path in [
        root.join("node_modules/hidden.ts"),
        root.join("build.log"),
        outside.path().join("outside.ts"),
    ] {
        fs::write(&path, "").unwrap();
        open(&owner, &mut visual, &path);
        owner.read_with(&visual, |shell, _| {
            assert!(!shell.action_context().can_reveal)
        });
        visual.simulate_keystrokes("alt-f1");
        visual.run_until_parked();
        assert_eq!(selected(&tree, &visual), selected_before);
    }
}

#[gpui::test]
fn a_newer_reveal_cancels_an_older_one(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("one/two")).unwrap();
    fs::create_dir_all(root.join("three/four")).unwrap();
    let first = root.join("one/two/first.ts");
    let second = root.join("three/four/second.ts");
    fs::write(&first, "").unwrap();
    fs::write(&second, "").unwrap();
    let tree = attach(&owner, &mut visual, &root);
    open(&owner, &mut visual, &first);
    open(&owner, &mut visual, &second);
    owner.update_in(&mut visual, |shell, window, cx| {
        shell.switch_document(2, window, cx);
        shell.reveal_active_file(window, cx);
        shell.switch_document(3, window, cx);
        shell.reveal_active_file(window, cx);
    });
    visual.run_until_parked();
    assert_eq!(selected(&tree, &visual), Some(second));
}

#[gpui::test]
fn changing_the_active_file_abandons_a_pending_reveal(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("one/two")).unwrap();
    let first = root.join("one/two/first.ts");
    fs::write(&first, "").unwrap();
    let tree = attach(&owner, &mut visual, &root);
    open(&owner, &mut visual, &first);
    owner.update_in(&mut visual, |shell, window, cx| {
        shell.reveal_active_file(window, cx);
        shell.switch_document(1, window, cx);
    });
    visual.run_until_parked();
    assert_eq!(selected(&tree, &visual), None);
}

#[gpui::test]
fn reveal_through_a_symlinked_folder_changes_nothing(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let outside = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::write(outside.path().join("file.ts"), "").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
    let tree = attach(&owner, &mut visual, &root);
    visual.simulate_keystrokes("alt-f1");
    open(&owner, &mut visual, &root.join("link/file.ts"));
    assert_eq!(
        owner.read_with(&visual, |shell, _| shell
            .documents
            .active()
            .unwrap()
            .path
            .clone()),
        outside.path().join("file.ts").canonicalize().unwrap()
    );
    visual.simulate_keystrokes("alt-f1");
    visual.run_until_parked();
    assert_eq!(selected(&tree, &visual), Some(root.join("a.ts")));
}
