use std::{fs, path::Path};

use tempest_git::{Change, ConflictKind, Entry, Head};

use crate::support::Fixture;

#[test]
fn distinguishes_untracked_index_and_worktree_changes() {
    use Change::{Added, Deleted, Modified, Unmodified};

    let fixture = Fixture::new();
    for file in ["modified", "deleted", "unstaged"] {
        fs::write(fixture.root.join(file), "original\n").unwrap();
    }
    fixture.commit_all("initial");
    fs::write(fixture.root.join("added"), "staged\n").unwrap();
    fs::remove_file(fixture.root.join("deleted")).unwrap();
    fs::write(fixture.root.join("modified"), "staged\n").unwrap();
    fixture.git(&["add", "-A"]);
    fs::write(fixture.root.join("modified"), "unstaged again\n").unwrap();
    fs::write(fixture.root.join("unstaged"), "unstaged\n").unwrap();
    fs::write(fixture.root.join("untracked"), "untracked\n").unwrap();

    let status = fixture.open(&fixture.root).status().unwrap();
    let tracked = |path: &str, index, worktree| Entry::Tracked {
        path: path.into(),
        orig_path: None,
        index,
        worktree,
    };
    assert_eq!(
        status.entries,
        [
            tracked("added", Added, Unmodified),
            tracked("deleted", Deleted, Unmodified),
            tracked("modified", Modified, Modified),
            tracked("unstaged", Unmodified, Modified),
            Entry::Untracked {
                path: "untracked".into()
            },
        ]
    );
}

#[test]
fn detects_a_rename_and_preserves_literal_filename_bytes() {
    let fixture = Fixture::new();
    let original = "original\tname.txt";
    let renamed = "new\tname 猫.txt";
    fs::write(fixture.root.join(original), "contents\n").unwrap();
    fixture.commit_all("initial");
    fixture.git(&["mv", original, renamed]);

    assert_eq!(
        fixture.open(&fixture.root).status().unwrap().entries,
        [Entry::Tracked {
            path: renamed.into(),
            orig_path: Some(original.into()),
            index: Change::Renamed,
            worktree: Change::Unmodified,
        }]
    );
}

#[test]
fn reports_unborn_and_detached_head() {
    let fixture = Fixture::new();
    let repo = fixture.open(&fixture.root);
    assert_eq!(
        repo.status().unwrap().head,
        Head {
            branch: Some("main".into()),
            oid: None
        }
    );
    fixture.git(&["commit", "--allow-empty", "-m", "initial"]);
    let oid = fixture.git(&["rev-parse", "HEAD"]);
    let oid = String::from_utf8(oid).unwrap().trim_end().to_owned();
    fixture.git(&["switch", "--detach"]);
    assert_eq!(
        repo.status().unwrap().head,
        Head {
            branch: None,
            oid: Some(oid)
        }
    );
}

#[test]
fn reports_both_modified_and_modify_delete_conflicts_with_stage_ids() {
    let fixture = Fixture::new();
    for file in ["both", "delete"] {
        fs::write(fixture.root.join(file), "base\n").unwrap();
    }
    fixture.commit_all("initial");
    fixture.git(&["switch", "-c", "other"]);
    fs::write(fixture.root.join("both"), "theirs\n").unwrap();
    fs::remove_file(fixture.root.join("delete")).unwrap();
    fixture.commit_all("theirs");
    fixture.git(&["switch", "main"]);
    for file in ["both", "delete"] {
        fs::write(fixture.root.join(file), "ours\n").unwrap();
    }
    fixture.commit_all("ours");
    assert_eq!(
        fixture.git_output(&["merge", "other"]).status.code(),
        Some(1)
    );

    let oid = |spec: &str| {
        Some(
            String::from_utf8(fixture.git(&["rev-parse", "--verify", spec]))
                .unwrap()
                .trim_end()
                .to_owned(),
        )
    };
    assert_eq!(
        fixture.open(&fixture.root).status().unwrap().entries,
        [
            Entry::Conflicted {
                path: "both".into(),
                kind: ConflictKind::BothModified,
                stages: [oid(":1:both"), oid(":2:both"), oid(":3:both")],
            },
            Entry::Conflicted {
                path: "delete".into(),
                kind: ConflictKind::DeletedByThem,
                stages: [oid(":1:delete"), oid(":2:delete"), None],
            },
        ]
    );
}

#[test]
fn restricts_ancestor_worktree_status_to_the_opened_folder() {
    let fixture = Fixture::new();
    let project = fixture.root.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("inside"), "inside\n").unwrap();
    fs::write(fixture.root.join("outside"), "outside\n").unwrap();

    fixture.trust(&fixture.root);
    let repo = fixture.open(&project);
    assert_eq!(repo.worktree(), fixture.root);
    assert_eq!(
        repo.status().unwrap().entries,
        [Entry::Untracked {
            path: Path::new("project").join("inside")
        }]
    );
}
