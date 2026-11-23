use std::{ffi::OsStr, fs};

use tempest_git::{GitError, Repository, discover};
use tempest_project::TrustStore;

use crate::support::Fixture;

#[test]
fn untrusted_open_does_not_start_git() {
    let fixture = Fixture::new();
    let found = discover(&fixture.root).unwrap();
    fs::create_dir(&fixture.settings).unwrap();
    let trust = TrustStore::load(&fixture.settings);
    let result = Repository::open(found, &fixture.root, &trust, &fixture.path_env);
    assert!(!fixture.marker.exists());
    assert!(matches!(result, Err(GitError::Untrusted)));
    assert_eq!(fixture.open(&fixture.root).worktree(), fixture.root);
    assert!(fixture.marker.exists());
}

#[test]
fn reports_git_missing_from_path() {
    let fixture = Fixture::new();
    assert!(matches!(
        Repository::open(
            discover(&fixture.root).unwrap(),
            &fixture.root,
            &fixture.trust(&fixture.root),
            OsStr::new("/dev/null"),
        ),
        Err(GitError::GitNotFound)
    ));
}

#[test]
fn opens_a_symlinked_project_root() {
    let fixture = Fixture::new();
    let alias = fixture.root.parent().unwrap().join("alias");
    std::os::unix::fs::symlink(&fixture.root, &alias).unwrap();
    let repo = Repository::open(
        discover(&alias).unwrap(),
        &alias,
        &fixture.trust(&fixture.root),
        &fixture.path_env,
    )
    .unwrap();
    assert_eq!(repo.worktree(), fixture.root);
}

#[test]
fn opens_a_worktree_path_with_an_embedded_newline() {
    let fixture = Fixture::new();
    let renamed = fixture.root.with_file_name("repo\nmultiline");
    fs::rename(&fixture.root, &renamed).unwrap();
    assert_eq!(fixture.open(&renamed).worktree(), renamed);
}

#[test]
fn rejects_an_untrusted_enclosing_worktree_before_starting_git() {
    let fixture = Fixture::new();
    let project = fixture.root.join("project");
    fs::create_dir(&project).unwrap();
    let result = Repository::open(
        discover(&project).unwrap(),
        &project,
        &fixture.trust(&project),
        &fixture.path_env,
    );
    assert!(
        !fixture.marker.exists(),
        "started Git in an untrusted worktree"
    );
    assert!(matches!(result, Err(GitError::UntrustedWorktree(root)) if root == fixture.root));
}

#[test]
fn uses_the_worktree_reported_by_git() {
    let fixture = Fixture::new();
    let enclosing = fixture.root.parent().unwrap();
    fixture.git(&["config", "core.worktree", "../.."]);
    let result = Repository::open(
        discover(&fixture.root).unwrap(),
        &fixture.root,
        &fixture.trust(&fixture.root),
        &fixture.path_env,
    );
    assert!(matches!(result, Err(GitError::UntrustedWorktree(root)) if root == enclosing));
    fixture.trust(enclosing);
    let repo = fixture.open(&fixture.root);
    assert_eq!(repo.worktree(), enclosing);
    fs::remove_file(&fixture.marker).unwrap();
    fs::write(fixture.settings.join("trust.json"), b"[]").unwrap();
    fixture.trust(&fixture.root);
    assert!(matches!(repo.status(), Err(GitError::UntrustedWorktree(root)) if root == enclosing));
    assert!(!fixture.marker.exists());
}

#[test]
fn revoking_trust_stops_an_open_repository_from_spawning_git() {
    let fixture = Fixture::new();
    let repo = fixture.open(&fixture.root);
    fs::remove_file(&fixture.marker).unwrap();
    fs::write(fixture.settings.join("trust.json"), b"[]").unwrap();
    let result = repo.status();
    assert!(!fixture.marker.exists());
    assert!(matches!(result, Err(GitError::Untrusted)));
}

#[test]
fn rejects_a_nested_repository_below_the_project_root() {
    let fixture = Fixture::new();
    let enclosing = fixture.root.parent().unwrap();
    fixture.trust(&fixture.root);
    assert!(matches!(
        Repository::open(
            discover(&fixture.root).unwrap(),
            enclosing,
            &fixture.trust(enclosing),
            &fixture.path_env,
        ),
        Err(GitError::OutsideProject)
    ));
}

#[test]
fn reports_a_broken_git_setup_at_open() {
    let fixture = Fixture::new();
    let found = discover(&fixture.root).unwrap();
    fs::remove_file(fixture.root.join(".git/HEAD")).unwrap();
    assert!(matches!(
        Repository::open(
            found,
            &fixture.root,
            &fixture.trust(&fixture.root),
            &fixture.path_env,
        ),
        Err(GitError::Failed { .. })
    ));
}
