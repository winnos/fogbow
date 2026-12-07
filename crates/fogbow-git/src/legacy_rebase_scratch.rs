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
