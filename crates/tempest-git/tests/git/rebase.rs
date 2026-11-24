use std::{fs, time::Duration};

use tempest_git::{GitError, Sequence, SequenceOutcome, StopReason};

use crate::{merge::mergeable, sequence::diverged, support::SleepingHook};

#[test]
fn replays_the_branch_onto_upstream() {
    let fixture = mergeable(true);
    let repo = fixture.open(&fixture.root);
    let result = repo.rebase("other", None, None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    assert_eq!(
        fixture.git(&["log", "-3", "--format=%s"]),
        b"main\nother\nbase\n"
    );
    assert_eq!(
        fixture.git(&["rev-parse", "HEAD^"]),
        fixture.git(&["rev-parse", "other"])
    );
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
}

#[test]
fn rebases_onto_a_separate_base() {
    let fixture = mergeable(true);
    fixture.git(&["switch", "-c", "destination", "other"]);
    fs::write(fixture.root.join("dest"), "dest\n").unwrap();
    fixture.commit_all("destination");
    fixture.git(&["switch", "main"]);
    let repo = fixture.open(&fixture.root);
    let result = repo.rebase("other", Some("destination"), None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    assert_eq!(
        fixture.git(&["log", "-4", "--format=%s"]),
        b"main\ndestination\nother\nbase\n"
    );
}

#[test]
fn stops_on_conflict_then_continues_to_the_expected_history() {
    let fixture = diverged();
    fs::write(fixture.root.join("next"), "next\n").unwrap();
    fixture.commit_all("next");
    let repo = fixture.open(&fixture.root);
    let result = repo.rebase("other", None, None);
    assert!(
        matches!(
            result,
            SequenceOutcome::Stopped(Sequence::Rebase {
                reason: StopReason::Conflict { .. },
                ..
            })
        ),
        "{result:?}"
    );
    fs::write(fixture.root.join("f"), "resolved\n").unwrap();
    fixture.git(&["add", "f"]);
    let result = repo.sequence_continue(None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    assert_eq!(
        fixture.git(&["log", "-4", "--format=%s"]),
        b"next\nmain\nother\nbase\n"
    );
    assert_eq!(fixture.git(&["show", "HEAD:f"]), b"resolved\n");
}

#[test]
fn abort_restores_the_branch_ref_head_index_and_worktree() {
    let fixture = diverged();
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let index = fixture.git(&["ls-files", "--stage"]);
    let bytes = fs::read(fixture.root.join("f")).unwrap();
    let repo = fixture.open(&fixture.root);
    assert!(matches!(
        repo.rebase("other", None, None),
        SequenceOutcome::Stopped(_)
    ));
    repo.sequence_abort().unwrap();
    assert_eq!(fixture.git(&["symbolic-ref", "HEAD"]), b"refs/heads/main\n");
    assert_eq!(
        fixture.git(&["rev-parse", "HEAD", "main"]),
        [&head[..], &head[..]].concat()
    );
    assert_eq!(fixture.git(&["ls-files", "--stage"]), index);
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), bytes);
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
}

#[test]
fn refuses_a_dirty_worktree() {
    let fixture = mergeable(true);
    let repo = fixture.open(&fixture.root);
    fs::write(fixture.root.join("main"), "dirty\n").unwrap();
    assert!(matches!(
        repo.rebase("other", None, None),
        SequenceOutcome::Failed(GitError::Dirty)
    ));
    assert_eq!(fs::read(fixture.root.join("main")).unwrap(), b"dirty\n");
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
}

#[test]
fn ignores_user_autosquash_and_autostash_settings() {
    let fixture = mergeable(true);
    fs::write(fixture.root.join("fix"), "fix\n").unwrap();
    fixture.commit_all("fixup! main");
    fixture.git(&["config", "rebase.autoSquash", "true"]);
    fixture.git(&["config", "rebase.autoStash", "true"]);
    let repo = fixture.open(&fixture.root);
    fs::write(fixture.root.join("main"), "dirty\n").unwrap();
    assert!(matches!(
        repo.rebase("other", None, None),
        SequenceOutcome::Failed(GitError::Dirty)
    ));
    fixture.git(&["restore", "main"]);
    let result = repo.rebase("other", None, None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    assert_eq!(
        fixture.git(&["log", "-3", "--format=%s"]),
        b"fixup! main\nmain\nother\n"
    );
    assert!(fixture.git(&["stash", "list"]).is_empty());
}

#[test]
fn rebase_hook_timeout_kills_its_descendant() {
    let fixture = mergeable(true);
    let repo = fixture.open(&fixture.root);
    let hook = SleepingHook::install(&fixture, "pre-rebase", "");
    let result = repo.rebase("other", None, Some(Duration::from_secs(2)));
    hook.assert_gone();
    assert!(
        matches!(result, SequenceOutcome::Failed(GitError::TimedOut)),
        "{result:?}"
    );
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
}
