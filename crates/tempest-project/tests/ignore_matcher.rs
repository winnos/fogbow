use std::{
    fs,
    path::{Path, PathBuf},
};
use tempest_project::{IgnoreMatcher, index_files};

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn matcher_agrees_with_index_files_on_a_nested_gitignore_tree() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let fixture = [
        (".gitignore", "*.tmp\n/pruned/\n!pruned/keep.ts\n"),
        (".ignore", "visible.ts\n"),
        ("visible.ts", ""),
        ("root.tmp", ""),
        (".hidden.ts", ""),
        ("src/.gitignore", "!/keep.tmp\n/deep/ignored.ts\n"),
        ("src/keep.tmp", ""),
        ("src/deep/keep.tmp", ""),
        ("src/deep/ignored.ts", ""),
        ("src/deep/visible.ts", ""),
        ("other/deep/ignored.ts", ""),
        ("pruned/.gitignore", "!keep.ts\n"),
        ("pruned/keep.ts", ""),
        ("src/node_modules/example/index.ts", ""),
        ("src/.git/config", ""),
    ];
    for (path, text) in fixture {
        write(root, path, text);
    }

    let matcher = IgnoreMatcher::new(root, false).unwrap();
    let mut matched: Vec<_> = fixture
        .iter()
        .map(|(path, _)| Path::new(path))
        .filter(|path| !matcher.is_ignored(path, false))
        .map(Path::to_owned)
        .collect();
    matched.sort();
    assert_eq!(matched, index_files(root).unwrap());
}

#[test]
fn git_and_node_modules_are_ignored_at_every_depth() {
    let directory = tempfile::tempdir().unwrap();
    write(directory.path(), ".gitignore", "!**/package.ts\n");
    let matcher = IgnoreMatcher::new(directory.path(), false).unwrap();
    for relative in [".git", "node_modules", "a/b/.git", "a/b/node_modules"] {
        let path = Path::new(relative);
        assert!(matcher.is_ignored(path, true), "{relative}");
        assert!(matcher.is_ignored(&path.join("pkg/package.ts"), false));
    }
    assert!(!matcher.is_ignored(Path::new("a/b/node_modules.ts"), false));
}

#[test]
fn node_modules_is_visible_when_requested() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    write(root, "src/node_modules/.gitignore", "ignored.ts\n");
    write(root, "src/node_modules/visible.ts", "");
    let matcher = IgnoreMatcher::new(root, true).unwrap();
    assert!(!matcher.is_ignored(Path::new("src/node_modules"), true));
    assert!(!matcher.is_ignored(Path::new("src/node_modules/visible.ts"), false));
    assert!(matcher.is_ignored(Path::new("src/node_modules/ignored.ts"), false));
    assert!(matcher.is_ignored(Path::new("src/node_modules/.git/config"), false));
}

#[test]
fn nested_gitignore_negation_overrides_the_parent() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    write(root, ".gitignore", "*.tmp\n");
    write(root, "src/.gitignore", "!keep.tmp\n");
    write(root, "src/private/.gitignore", "keep.tmp\n");
    let matcher = IgnoreMatcher::new(root, false).unwrap();
    assert!(matcher.is_ignored(Path::new("./keep.tmp"), false));
    assert!(!matcher.is_ignored(Path::new("src/keep.tmp"), false));
    assert!(matcher.is_ignored(Path::new("src/private/keep.tmp"), false));
}

#[test]
fn gitignore_above_the_root_is_not_consulted() {
    let parent = tempfile::tempdir().unwrap();
    write(parent.path(), ".gitignore", "*.ts\n");
    write(parent.path(), "project/source.ts", "");
    let root = parent.path().join("project");
    let matcher = IgnoreMatcher::new(&root, false).unwrap();
    assert!(!matcher.is_ignored(Path::new("source.ts"), false));
    assert_eq!(index_files(&root).unwrap(), [PathBuf::from("source.ts")]);
}

#[test]
fn hidden_files_are_not_ignored() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    write(root, ".hidden/.config", "");
    let matcher = IgnoreMatcher::new(root, false).unwrap();
    assert!(!matcher.is_ignored(Path::new(".hidden"), true));
    assert!(!matcher.is_ignored(Path::new(".hidden/.config"), false));
}
