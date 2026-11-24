use std::{fs, path::Path};

use tempest_git::PathChange;

use crate::support::Fixture;

#[test]
fn path_file_history_follows_renames_and_pages_by_commit() {
    let f = Fixture::new();
    fs::write(f.root.join("old"), "line one\nline two\n").unwrap();
    f.commit_at("create", 1_700_000_001);
    f.git(&["mv", "old", "new"]);
    f.commit_at("rename", 1_700_000_002);
    fs::write(f.root.join("new"), "line one\nchanged\n").unwrap();
    f.commit_at("edit", 1_700_000_003);
    let repo = f.open(&f.root);
    let history = repo.file_history(Path::new("new"), 0, 10).unwrap();
    assert_eq!(
        history
            .iter()
            .map(|entry| entry.commit.subject.as_str())
            .collect::<Vec<_>>(),
        ["edit", "rename", "create"]
    );
    assert_eq!(history[0].change, PathChange::Modified);
    assert_eq!(history[1].change, PathChange::Renamed);
    assert_eq!(history[1].path, Path::new("new"));
    assert_eq!(history[1].previous_path.as_deref(), Some(Path::new("old")));
    assert_eq!(history[2].path, Path::new("old"));
    assert_eq!(history[2].change, PathChange::Added);
    assert_eq!(
        repo.file_history(Path::new("new"), 1, 1).unwrap(),
        history[1..2]
    );
    assert_eq!(
        repo.file_history(Path::new("new"), 2, 1).unwrap(),
        history[2..]
    );
    assert!(
        repo.file_history(Path::new("missing"), 0, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn path_file_history_keeps_literal_special_path_bytes() {
    let f = Fixture::new();
    let path = Path::new(": mixed 名前.txt");
    fs::write(f.root.join(path), "one\n").unwrap();
    f.commit_all("create");
    let history = f.open(&f.root).file_history(path, 0, 10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].path, path);
}

#[test]
fn path_folder_history_excludes_siblings() {
    let f = Fixture::new();
    fs::create_dir(f.root.join("folder")).unwrap();
    fs::create_dir(f.root.join("sibling")).unwrap();
    fs::write(f.root.join("folder/one"), "one\n").unwrap();
    fs::write(f.root.join("folder/two"), "two\n").unwrap();
    fs::write(f.root.join("sibling/extra"), "extra\n").unwrap();
    f.commit_at("create", 1_700_000_001);
    fs::remove_file(f.root.join("folder/one")).unwrap();
    f.commit_at("remove one", 1_700_000_002);
    let repo = f.open(&f.root);
    let history = repo.folder_history(Path::new("folder"), 0, 10).unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history[0].change, PathChange::Deleted);
    assert_eq!(history[0].path, Path::new("folder/one"));
    assert!(
        history[1..]
            .iter()
            .all(|entry| entry.change == PathChange::Added)
    );
    assert!(history.iter().all(|entry| entry.path.starts_with("folder")));
    assert_eq!(
        repo.folder_history(Path::new("folder"), 1, 1).unwrap(),
        history[1..]
    );
}

#[test]
fn path_folder_history_ignores_configured_follow() {
    let f = Fixture::new();
    fs::write(f.root.join("old"), "one\ntwo\n").unwrap();
    f.commit_at("base", 1_700_000_001);
    f.git(&["mv", "old", "folder"]);
    f.commit_at("rename", 1_700_000_002);
    fs::remove_file(f.root.join("folder")).unwrap();
    fs::create_dir(f.root.join("folder")).unwrap();
    fs::write(f.root.join("folder/one"), "fresh\n").unwrap();
    f.commit_at("folder", 1_700_000_003);
    f.git(&["config", "log.follow", "true"]);
    let repo = f.open(&f.root);
    let history = repo.folder_history(Path::new("folder"), 0, 10).unwrap();
    assert_eq!(history.len(), 3);
    assert!(history.iter().all(|entry| entry.path.starts_with("folder")));
    assert_eq!(history[2].change, PathChange::Added);
    assert_eq!(history[2].commit.subject, "rename");
}

#[test]
fn path_history_uses_worktree_paths_for_a_project_opened_in_a_subfolder() {
    let f = Fixture::new();
    let project = f.root.join("package");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("file"), "tracked\n").unwrap();
    f.commit_all("create");
    f.trust(&f.root);
    let repo = f.open(&project);
    let path = Path::new("package/file");
    assert_eq!(repo.file_history(path, 0, 10).unwrap()[0].path, path);
    assert_eq!(
        repo.folder_history(Path::new("package"), 0, 10).unwrap()[0].path,
        path
    );
}

#[test]
fn path_file_history_follows_a_rename_from_a_merged_side_branch() {
    let f = Fixture::new();
    fs::write(f.root.join("old"), "one\ntwo\n").unwrap();
    f.commit_at("base", 1_700_000_001);
    f.git(&["switch", "-c", "side"]);
    f.git(&["mv", "old", "new"]);
    f.commit_at("side rename", 1_700_000_002);
    f.git(&["switch", "main"]);
    fs::write(f.root.join("unrelated"), "other work\n").unwrap();
    f.commit_at("main edit", 1_700_000_003);
    f.git(&["merge", "--no-ff", "-m", "merge", "side"]);
    let history = f
        .open(&f.root)
        .file_history(Path::new("new"), 0, 10)
        .unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].change, PathChange::Renamed);
    assert_eq!(history[0].commit.subject, "side rename");
    assert_eq!(history[0].previous_path.as_deref(), Some(Path::new("old")));
    assert_eq!(history[1].commit.subject, "base");
    assert_eq!(history[1].path, Path::new("old"));
}
