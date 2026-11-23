use std::fs;

use tempest_git::{Discovered, discover};

use crate::support::Fixture;

#[test]
fn finds_root_and_nested_file() {
    let fixture = Fixture::new();
    let file = fixture.root.join("nested/file.txt");
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(&file, "text").unwrap();
    let expected = Discovered {
        worktree: fixture.root.clone(),
        git_dir: fixture.root.join(".git"),
    };
    assert_eq!(discover(&fixture.root), Some(expected.clone()));
    assert_eq!(discover(&file), Some(expected));
}

#[test]
fn finds_the_repository_for_missing_files_and_directories() {
    let fixture = Fixture::new();
    let existing = fixture.root.join("existing");
    fs::create_dir(&existing).unwrap();
    let expected = discover(&fixture.root).unwrap();
    for file in [
        existing.join("deleted.txt"),
        existing.join("new/sub/file.txt"),
    ] {
        assert!(!file.exists());
        assert_eq!(discover(&file), Some(expected.clone()));
    }
}

#[test]
fn finds_linked_worktrees_with_absolute_and_relative_gitdirs() {
    let fixture = Fixture::new();
    fixture.git(&["commit", "--allow-empty", "-m", "initial"]);
    for (name, relative) in [("absolute", "false"), ("relative", "true")] {
        let linked = fixture.root.parent().unwrap().join(name);
        fixture.git(&[
            "-c",
            &format!("worktree.useRelativePaths={relative}"),
            "worktree",
            "add",
            "-b",
            name,
            linked.to_str().unwrap(),
        ]);
        if name == "relative" {
            assert!(
                fs::read(linked.join(".git"))
                    .unwrap()
                    .starts_with(b"gitdir: ../")
            );
        }
        assert_eq!(
            discover(&linked),
            Some(Discovered {
                worktree: linked,
                git_dir: fixture.root.join(".git/worktrees").join(name),
            })
        );
    }
}

#[test]
fn ignores_paths_without_a_repository_or_with_a_malformed_marker() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(discover(dir.path()), None);
    fs::write(dir.path().join(".git"), "garbage\n").unwrap();
    assert_eq!(discover(dir.path()), None);
}

#[cfg(unix)]
#[test]
fn follows_a_symlink_to_the_canonical_root() {
    let fixture = Fixture::new();
    let alias = fixture.root.parent().unwrap().join("alias");
    std::os::unix::fs::symlink(&fixture.root, &alias).unwrap();
    assert_eq!(discover(&alias).unwrap().worktree, fixture.root);
}
