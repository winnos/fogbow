use std::{fs, path::Path};

use tempest_git::{Entry, GitError, MergeMode, Sequence, SequenceOutcome};

use crate::{sequence::diverged, support::Fixture};

pub(super) fn mergeable(diverge: bool) -> Fixture {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("base"), "base\n").unwrap();
    fixture.commit_all("base");
    fixture.git(&["switch", "-c", "other"]);
    fs::write(fixture.root.join("other"), "other\n").unwrap();
    fixture.commit_all("other");
    fixture.git(&["switch", "main"]);
    if diverge {
        fs::write(fixture.root.join("main"), "main\n").unwrap();
        fixture.commit_all("main");
    }
    fixture
}

#[test]
fn fast_forwards_to_the_other_branch() {
    let fixture = mergeable(false);
    let repo = fixture.open(&fixture.root);
    fs::write(fixture.root.join("untracked"), "keep me\n").unwrap();
    let result = repo.merge("other", MergeMode::Default, None);
    let SequenceOutcome::Completed { head } = result else {
        panic!("{result:?}")
    };
    assert_eq!(
        format!("{head}\n").as_bytes(),
        fixture.git(&["rev-parse", "other"])
    );
    assert_eq!(
        fs::read(fixture.root.join("untracked")).unwrap(),
        b"keep me\n"
    );
}

#[test]
fn creates_a_merge_commit_without_waiting_for_an_editor() {
    let fixture = mergeable(false);
    fixture.git(&["config", "core.editor", "false"]);
    let repo = fixture.open(&fixture.root);
    let result = repo.merge("other", MergeMode::NoFastForward, None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    assert_eq!(
        fixture.git(&["rev-parse", "HEAD^2"]),
        fixture.git(&["rev-parse", "other"])
    );
}

#[test]
fn refuses_a_non_fast_forward_when_asked() {
    let fixture = mergeable(true);
    let repo = fixture.open(&fixture.root);
    let before = fixture.git(&["rev-parse", "HEAD"]);
    assert!(matches!(
        repo.merge("other", MergeMode::FastForwardOnly, None),
        SequenceOutcome::Failed(GitError::Failed { .. })
    ));
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), before);
}

#[test]
fn squash_merge_stages_without_committing() {
    let fixture = mergeable(false);
    let repo = fixture.open(&fixture.root);
    let before = fixture.git(&["rev-parse", "HEAD"]);
    let result = repo.merge("other", MergeMode::Squash, None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), before);
    assert_eq!(fixture.git(&["show", ":other"]), b"other\n");
}

#[test]
fn conflicting_squash_merge_can_be_aborted() {
    let fixture = diverged();
    let repo = fixture.open(&fixture.root);
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let index = fixture.git(&["ls-files", "--stage"]);
    let file = fixture.root.join("f");
    let original = fs::read(&file).unwrap();
    let result = repo.merge("other", MergeMode::Squash, None);
    assert!(matches!(result, SequenceOutcome::Stopped(_)), "{result:?}");
    assert!(!fixture.git(&["ls-files", "-u"]).is_empty());
    assert!(matches!(
        repo.sequence_continue(None),
        SequenceOutcome::Failed(GitError::UnresolvedConflicts { .. })
    ));
    repo.sequence_abort().unwrap();
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
    assert!(!fixture.root.join(".git/SQUASH_MSG").exists());
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(fixture.git(&["ls-files", "--stage"]), index);
    assert_eq!(fs::read(&file).unwrap(), original);
}

#[test]
fn stops_on_conflict_and_lists_the_paths() {
    let fixture = diverged();
    let repo = fixture.open(&fixture.root);
    let result = repo.merge("other", MergeMode::Default, None);
    assert!(
        matches!(result, SequenceOutcome::Stopped(Sequence::Merge { .. })),
        "{result:?}"
    );
    assert!(
        matches!(&repo.status().unwrap().entries[..], [Entry::Conflicted { path, .. }] if path == Path::new("f"))
    );
}

#[test]
fn fails_for_an_unknown_revision() {
    let fixture = mergeable(false);
    let repo = fixture.open(&fixture.root);
    assert!(matches!(
        repo.merge("missing", MergeMode::Default, None),
        SequenceOutcome::Failed(GitError::Failed { .. })
    ));
}

#[test]
fn merge_refuses_a_dirty_worktree() {
    let fixture = mergeable(false);
    let repo = fixture.open(&fixture.root);
    let before = fixture.git(&["rev-parse", "HEAD"]);
    fs::write(fixture.root.join("base"), "dirty\n").unwrap();
    for stage in [false, true] {
        if stage {
            fixture.git(&["add", "base"]);
        }
        assert!(matches!(
            repo.merge("other", MergeMode::Default, None),
            SequenceOutcome::Failed(GitError::Dirty)
        ));
        assert_eq!(fixture.git(&["rev-parse", "HEAD"]), before);
        assert_eq!(fs::read(fixture.root.join("base")).unwrap(), b"dirty\n");
    }
}

#[test]
fn merge_ignores_user_autostash_and_ff_settings() {
    let fixture = mergeable(true);
    fixture.git(&["config", "merge.ff", "only"]);
    fixture.git(&["config", "merge.autoStash", "true"]);
    fixture.hook("pre-merge-commit", "test ! -e .git/MERGE_AUTOSTASH");
    let repo = fixture.open(&fixture.root);
    let result = repo.merge("other", MergeMode::Default, None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    assert_eq!(
        fixture.git(&["rev-parse", "HEAD^2"]),
        fixture.git(&["rev-parse", "other"])
    );
    assert!(fixture.git(&["stash", "list"]).is_empty());
}
