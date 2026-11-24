use std::{fs, path::Path};
use tempest_project::{ProjectKeyError, path_key, project_key};

#[test]
fn path_key_matches_the_sha256_of_the_path_bytes() {
    assert_eq!(
        path_key(Path::new("/project")),
        "ea0135bca5e3bd815f5b7b8f8c83d86f584697bc29e0cc3b30937153abef2844"
    );
}

#[test]
fn a_non_git_project_uses_its_root() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();

    assert_eq!(project_key(&root).unwrap(), path_key(&root));
}

#[test]
fn a_nested_project_uses_the_repository_git_directory() {
    let repository = tempfile::tempdir().unwrap();
    let root = repository.path().canonicalize().unwrap();
    let git = root.join(".git");
    let nested = root.join("nested");
    fs::create_dir(&git).unwrap();
    fs::create_dir(&nested).unwrap();

    assert_eq!(
        project_key(&nested).unwrap(),
        path_key(&git.canonicalize().unwrap())
    );
}

#[test]
fn a_linked_worktree_shares_the_main_repository_key() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let main = root.join("main");
    let worktree = root.join("linked");
    let git_dir = main.join(".git/worktrees/linked");
    fs::create_dir_all(&git_dir).unwrap();
    fs::create_dir(&worktree).unwrap();
    fs::write(
        worktree.join(".git"),
        "gitdir: ../main/.git/worktrees/linked\n",
    )
    .unwrap();
    fs::write(git_dir.join("commondir"), "../..\n").unwrap();

    assert_eq!(project_key(&worktree).unwrap(), project_key(&main).unwrap());
}

#[test]
fn an_invalid_gitdir_prefix_reports_the_marker_path() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let marker = root.join(".git");
    fs::write(&marker, "invalid marker\n").unwrap();

    assert!(matches!(
        project_key(&root),
        Err(ProjectKeyError::InvalidGitMarker(path)) if path == marker
    ));
}

#[test]
fn invalid_utf8_in_commondir_reports_its_path() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let git_dir = root.join("git-dir");
    fs::create_dir(&git_dir).unwrap();
    fs::write(root.join(".git"), "gitdir: git-dir\n").unwrap();
    let common = git_dir.join("commondir");
    fs::write(&common, [0xff]).unwrap();

    assert!(matches!(
        project_key(&root),
        Err(ProjectKeyError::InvalidGitMarker(path)) if path == common
    ));
}
