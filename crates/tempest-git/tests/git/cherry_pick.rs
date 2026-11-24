use std::fs;

use tempest_git::{GitError, MergeMode, Sequence, SequenceOutcome};

use crate::{merge::mergeable, sequence::diverged, support::Fixture};

fn add_second_commit(fixture: &Fixture) {
    fixture.git(&["switch", "other"]);
    fs::write(fixture.root.join("next"), "next\n").unwrap();
    fixture.commit_all("next");
    fixture.git(&["switch", "main"]);
}

fn start_conflicted_pick(fixture: &Fixture) -> tempest_git::Repository {
    add_second_commit(fixture);
    let repo = fixture.open(&fixture.root);
    let result = repo.cherry_pick(&["other~1", "other"], false, None);
    assert!(
        matches!(
            result,
            SequenceOutcome::Stopped(Sequence::CherryPick { .. })
        ),
        "{result:?}"
    );
    repo
}

#[test]
fn applies_commits_in_the_given_order() {
    let fixture = mergeable(true);
    add_second_commit(&fixture);
    let repo = fixture.open(&fixture.root);
    let result = repo.cherry_pick(&["other", "other~1"], false, None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    assert_eq!(
        fixture.git(&["log", "-3", "--format=%s"]),
        b"other\nnext\nmain\n"
    );
}

#[test]
fn records_the_origin_when_asked() {
    let fixture = mergeable(true);
    let repo = fixture.open(&fixture.root);
    let result = repo.cherry_pick(&["other"], true, None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    let oid = String::from_utf8(fixture.git(&["rev-parse", "other"])).unwrap();
    assert_eq!(
        fixture.git(&["log", "-1", "--format=%B"]),
        format!(
            "other\n\n(cherry picked from commit {})\n\n",
            oid.trim_end()
        )
        .as_bytes()
    );
}

#[test]
fn stops_on_conflict_then_continues_to_the_remaining_commits() {
    let fixture = diverged();
    let repo = start_conflicted_pick(&fixture);
    fs::write(fixture.root.join("f"), "resolved\n").unwrap();
    fixture.git(&["add", "f"]);
    let result = repo.sequence_continue(None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    assert_eq!(
        fixture.git(&["log", "-3", "--format=%s"]),
        b"next\nother\nmain\n"
    );
    assert_eq!(fixture.git(&["show", "HEAD:f"]), b"resolved\n");
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
}

#[test]
fn skip_drops_the_conflicting_commit() {
    let fixture = diverged();
    let repo = start_conflicted_pick(&fixture);
    let result = repo.sequence_skip(None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    assert_eq!(fixture.git(&["log", "-2", "--format=%s"]), b"next\nmain\n");
    assert_eq!(fixture.git(&["show", "HEAD:f"]), b"ours\n");
}

#[test]
fn abort_returns_to_the_starting_commit() {
    let fixture = diverged();
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let repo = start_conflicted_pick(&fixture);
    repo.sequence_abort().unwrap();
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), head);
    assert!(fixture.git(&["status", "--porcelain=v2"]).is_empty());
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"ours\n");
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
}

#[test]
fn refuses_while_another_sequence_is_in_progress() {
    let fixture = diverged();
    let repo = fixture.open(&fixture.root);
    assert!(matches!(
        repo.merge("other", MergeMode::Default, None),
        SequenceOutcome::Stopped(_)
    ));
    assert!(matches!(
        repo.cherry_pick(&["other"], false, None),
        SequenceOutcome::Failed(GitError::SequenceInProgress)
    ));
}

#[test]
fn cherry_pick_refuses_a_dirty_worktree() {
    let fixture = mergeable(true);
    let repo = fixture.open(&fixture.root);
    let head = fixture.git(&["rev-parse", "HEAD"]);
    fs::write(fixture.root.join("base"), "dirty\n").unwrap();
    for stage in [false, true] {
        if stage {
            fixture.git(&["add", "base"]);
        }
        assert!(matches!(
            repo.cherry_pick(&["other"], false, None),
            SequenceOutcome::Failed(GitError::Dirty)
        ));
        assert_eq!(fixture.git(&["rev-parse", "HEAD"]), head);
        assert_eq!(fs::read(fixture.root.join("base")).unwrap(), b"dirty\n");
    }
}
