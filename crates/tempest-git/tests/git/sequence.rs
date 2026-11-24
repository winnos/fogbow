use std::{fs, path::PathBuf};

use tempest_git::{Sequence, StopReason};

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
        matches!(&repo.status().unwrap().entries[..], [tempest_git::Entry::Conflicted { path, .. }] if path == &PathBuf::from("f"))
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
fn reports_a_cherry_pick_sequence_after_a_manual_commit() {
    let fixture = diverged();
    fixture.git(&["switch", "other"]);
    fs::write(fixture.root.join("next"), "next\n").unwrap();
    fixture.commit_all("next");
    fixture.git(&["switch", "main"]);
    assert_eq!(
        fixture
            .git_output(&["cherry-pick", "other~1", "other"])
            .status
            .code(),
        Some(1)
    );
    fs::write(fixture.root.join("f"), "resolved\n").unwrap();
    fixture.commit_all("resolved");
    assert!(!fixture.root.join(".git/CHERRY_PICK_HEAD").exists());
    let repo = fixture.open(&fixture.root);
    assert_eq!(
        repo.sequence().unwrap(),
        Sequence::CherryPick { head: None }
    );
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
