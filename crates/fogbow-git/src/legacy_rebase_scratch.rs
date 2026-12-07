use std::fs;

use super::remove_rebase_scratch;

#[test]
fn legacy_rebase_scratch_is_removed_alongside_current_scratch() {
    let repo = tempfile::tempdir().unwrap();
    let git = repo.path().join(".git");
    let legacy = git.join("tempest/rebase");
    let current = git.join("fogbow/rebase");
    for scratch in [&legacy, &current] {
        fs::create_dir_all(scratch.join("pending-plan")).unwrap();
        fs::write(scratch.join("pending-plan/todo"), "pick abc").unwrap();
        fs::write(scratch.parent().unwrap().join("other-data"), "preserved").unwrap();
    }
    remove_rebase_scratch(&git).unwrap();
    for scratch in [&legacy, &current] {
        assert!(!scratch.exists(), "left behind {}", scratch.display());
        assert!(scratch.parent().unwrap().join("other-data").is_file());
    }
    remove_rebase_scratch(&git).unwrap();
}

#[cfg(unix)]
#[test]
fn legacy_rebase_scratch_leaves_symlinked_parent_alone() {
    use std::os::unix::fs::symlink;

    let repo = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let git = repo.path().join(".git");
    let current = git.join("fogbow/rebase");
    let legacy_parent = git.join("tempest");
    let external_rebase = external.path().join("rebase");
    fs::create_dir_all(&current).unwrap();
    fs::create_dir(&external_rebase).unwrap();
    let todo = external_rebase.join("todo");
    fs::write(&todo, "pick abc").unwrap();
    symlink(external.path(), &legacy_parent).unwrap();

    remove_rebase_scratch(&git).unwrap();

    assert!(!current.exists());
    assert_eq!(fs::read_link(legacy_parent).unwrap(), external.path());
    assert_eq!(fs::read_to_string(todo).unwrap(), "pick abc");
}
