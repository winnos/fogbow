use std::{fs, path::PathBuf};

use fogbow_git::{Sequence, StopReason};

use crate::support::Fixture;

pub(super) fn diverged() -> Fixture {
    let fixture = Fixture::new();
    let path = fixture.root.join("f");
    fs::write(&path, "base\n").unwrap();
    fixture.commit_all("base");
    fixture.git(&["switch", "-c", "other"]);
    fs::write(&path, "theirs\n").unwrap();
    fixture.commit_all("other");
    fixture.git(&["switch", "main"]);
    fs::write(&path, "ours\n").unwrap();
    fixture.commit_all("main");
    fixture
}

#[test]
fn reports_none_in_a_quiet_repository() {
    let fixture = Fixture::new();
    let repo = fixture.open(&fixture.root);
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
}

#[test]
fn reports_a_conflicted_merge_with_its_paths() {
    let fixture = diverged();
    let repo = fixture.open(&fixture.root);
    assert_eq!(
        fixture.git_output(&["merge", "other"]).status.code(),
        Some(1)
    );
    assert_eq!(
        repo.sequence().unwrap(),
        Sequence::Merge {
            head: String::from_utf8(fixture.git(&["rev-parse", "other"]))
                .unwrap()
                .trim()
                .to_owned()
        }
    );
    assert!(
        matches!(&repo.status().unwrap().entries[..], [fogbow_git::Entry::Conflicted { path, .. }] if path == &PathBuf::from("f"))
    );
}

#[test]
fn reports_a_stopped_cherry_pick() {
    let fixture = diverged();
    assert_eq!(
        fixture.git_output(&["cherry-pick", "other"]).status.code(),
        Some(1)
    );
    let repo = fixture.open(&fixture.root);
    assert_eq!(
        repo.sequence().unwrap(),
        Sequence::CherryPick {
            head: Some(
                String::from_utf8(fixture.git(&["rev-parse", "other"]))
                    .unwrap()
                    .trim()
                    .to_owned()
            )
        }
    );
}

#[test]
fn reports_a_stopped_rebase_with_done_and_remaining_steps() {
    let fixture = diverged();
    fs::write(fixture.root.join("next"), "next\n").unwrap();
    fixture.commit_all("next");
    assert_eq!(
        fixture
            .git_output(&["-c", "sequence.editor=true", "rebase", "-i", "other"])
            .status
            .code(),
        Some(1)
    );
    let repo = fixture.open(&fixture.root);
    let Sequence::Rebase {
        interactive,
        done,
        remaining,
        stopped_at,
        reason,
        ..
    } = repo.sequence().unwrap()
    else {
        panic!("expected rebase")
    };
    assert!(interactive);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].command, "pick");
    assert!(done[0].arguments.ends_with(" main"));
    assert_eq!(remaining.len(), 1);
    assert!(remaining[0].arguments.ends_with(" next"));
    assert!(stopped_at.is_some());
    assert_eq!(
        reason,
        StopReason::Conflict {
            paths: vec![PathBuf::from("f")]
        }
    );
}

#[test]
fn rebase_completion_survives_scratch_cleanup_errors() {
    for abort in [true, false] {
        let fixture = diverged();
        assert_eq!(
            fixture.git_output(&["rebase", "other"]).status.code(),
            Some(1)
        );
        let repo = fixture.open(&fixture.root);
        let scratch = fixture.root.join(".git/fogbow/rebase");
        fs::create_dir_all(scratch.parent().unwrap()).unwrap();
        fs::write(&scratch, "not a scratch directory").unwrap();
        if abort {
            repo.sequence_abort().unwrap();
        } else {
            assert!(matches!(
                repo.sequence_skip(None),
                fogbow_git::SequenceOutcome::Completed { .. }
            ));
        }
        assert_eq!(repo.sequence().unwrap(), Sequence::None);
        assert_eq!(
            fs::read_to_string(scratch).unwrap(),
            "not a scratch directory"
        );
    }
}

#[test]
fn reports_a_cherry_pick_sequence_after_a_manual_commit() {
    let fixture = diverged();
    fixture.git(&["switch", "other"]);
    fs::write(fixture.root.join("next"), "next\n").unwrap();
    fixture.commit_all("next");
    fixture.git(&["switch", "main"]);
    assert_eq!(
        fixture
            .git_output(&["cherry-pick", "-x", "other~1", "other"])
            .status
            .code(),
        Some(1)
    );
    fs::write(fixture.root.join("f"), "resolved\n").unwrap();
    fixture.commit_all("resolved");
    assert!(!fixture.root.join(".git/CHERRY_PICK_HEAD").exists());
    let opts = fixture.root.join(".git/sequencer/opts");
    assert!(
        fs::read_to_string(&opts)
            .unwrap()
            .contains("record-origin = true")
    );
    let repo = fixture.open(&fixture.root);
    assert_eq!(
        repo.sequence().unwrap(),
        Sequence::CherryPick { head: None }
    );
    fs::remove_file(&opts).unwrap();
    assert_eq!(
        repo.sequence().unwrap(),
        Sequence::CherryPick { head: None }
    );
    fs::create_dir(&opts).unwrap();
    assert!(matches!(
        repo.sequence(),
        Err(fogbow_git::GitError::Process(_))
    ));
}

#[test]
fn reports_an_am_session() {
    let fixture = diverged();
    let patch = fixture.root.join(".git/change.patch");
    fs::write(
        &patch,
        fixture.git(&["format-patch", "-1", "--stdout", "other"]),
    )
    .unwrap();
    assert_eq!(
        fixture
            .git_output(&[std::ffi::OsStr::new("am"), patch.as_os_str()])
            .status
            .code(),
        Some(128)
    );
    let repo = fixture.open(&fixture.root);
    assert_eq!(repo.sequence().unwrap(), Sequence::Am);
}

#[test]
fn continue_refuses_while_paths_are_unmerged() {
    use fogbow_git::{GitError, MergeMode, SequenceOutcome};

    let fixture = diverged();
    let repo = fixture.open(&fixture.root);
    assert!(matches!(
        repo.merge("other", MergeMode::Default, None),
        SequenceOutcome::Stopped(_)
    ));
    let before = fixture.git(&["status", "--porcelain=v2"]);
    assert!(matches!(
        repo.sequence_continue(None),
        SequenceOutcome::Failed(GitError::UnresolvedConflicts { paths })
            if paths == [PathBuf::from("f")]
    ));
    assert_eq!(fixture.git(&["status", "--porcelain=v2"]), before);
}

#[test]
fn continue_completes_a_resolved_merge() {
    use fogbow_git::{MergeMode, SequenceOutcome};

    let fixture = diverged();
    fixture.git(&["config", "core.editor", "false"]);
    let repo = fixture.open(&fixture.root);
    assert!(matches!(
        repo.merge("other", MergeMode::Default, None),
        SequenceOutcome::Stopped(_)
    ));
    fs::write(fixture.root.join("f"), "resolved\n").unwrap();
    fixture.git(&["add", "f"]);
    assert!(matches!(
        repo.sequence_continue(None),
        SequenceOutcome::Completed { .. }
    ));
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
    assert_eq!(
        fixture.git(&["rev-parse", "HEAD^2"]),
        fixture.git(&["rev-parse", "other"])
    );
    assert_eq!(fixture.git(&["show", "HEAD:f"]), b"resolved\n");
}

#[test]
fn abort_restores_head_index_and_worktree_after_a_conflicted_merge() {
    use fogbow_git::{GitError, MergeMode, SequenceOutcome};

    let fixture = diverged();
    let repo = fixture.open(&fixture.root);
    fs::write(fixture.root.join("untracked"), "untouched\n").unwrap();
    let status = fixture.git(&["status", "--porcelain=v2"]);
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let bytes = fs::read(fixture.root.join("f")).unwrap();
    assert!(matches!(
        repo.merge("other", MergeMode::Default, None),
        SequenceOutcome::Stopped(_)
    ));
    assert!(matches!(
        repo.sequence_skip(None),
        SequenceOutcome::Failed(GitError::NoSequence)
    ));
    repo.sequence_abort().unwrap();
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(fixture.git(&["status", "--porcelain=v2"]), status);
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), bytes);
    assert_eq!(
        fs::read(fixture.root.join("untracked")).unwrap(),
        b"untouched\n"
    );
}

#[test]
fn reports_no_sequence_when_nothing_is_in_progress() {
    use fogbow_git::{GitError, SequenceOutcome};

    let fixture = Fixture::new();
    let repo = fixture.open(&fixture.root);
    assert!(matches!(
        repo.sequence_continue(None),
        SequenceOutcome::Failed(GitError::NoSequence)
    ));
    assert!(matches!(repo.sequence_abort(), Err(GitError::NoSequence)));
    assert!(matches!(
        repo.sequence_skip(None),
        SequenceOutcome::Failed(GitError::NoSequence)
    ));
}

#[test]
fn continue_uses_the_pinned_comment_character() {
    use fogbow_git::SequenceOutcome;

    let fixture = diverged();
    fixture.git(&["reset", "--hard", "HEAD~1"]);
    fs::write(fixture.root.join("keep"), "keep\n").unwrap();
    fixture.commit_all("first message");
    fs::write(fixture.root.join("f"), "ours\n").unwrap();
    fixture.commit_all("second message");
    fixture.git(&["config", "core.commentChar", ";"]);
    fixture.hook(
        "squash-editor",
        "sed '2s/^pick /squash /' \"$1\" > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"",
    );
    let initial = fixture.git_output(&[
        "-c",
        "sequence.editor=.git/hooks/squash-editor",
        "-c",
        "core.commentChar=#",
        "rebase",
        "-i",
        "other",
    ]);
    assert_eq!(
        initial.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&initial.stderr)
    );
    let repo = fixture.open(&fixture.root);
    assert!(matches!(
        repo.sequence().unwrap(),
        Sequence::Rebase {
            reason: StopReason::Conflict { .. },
            ..
        }
    ));
    fs::write(fixture.root.join("f"), "resolved\n").unwrap();
    fixture.git(&["add", "f"]);
    let result = repo.sequence_continue(None);
    assert!(
        matches!(result, SequenceOutcome::Completed { .. }),
        "{result:?}"
    );
    assert_eq!(
        fixture.git(&["log", "-1", "--format=%B"]),
        b"first message\n\nsecond message\n\n"
    );
}
