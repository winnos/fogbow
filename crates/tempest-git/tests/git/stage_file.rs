use std::{fs, path::Path};

use tempest_git::{Change, DiffTarget, Entry};

use crate::support::Fixture;

fn tracked(path: &str, index: Change, worktree: Change) -> Entry {
    Entry::Tracked {
        path: path.into(),
        orig_path: None,
        index,
        worktree,
    }
}

#[test]
fn unstages_an_addition_on_an_unborn_branch() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("new"), "new\n").unwrap();
    let repo = fixture.open(&fixture.root);
    let path = Path::new("new");
    repo.stage(&[path]).unwrap();
    let staged = repo.status().unwrap();
    assert_eq!(staged.head.oid, None);
    assert_eq!(
        staged.entries,
        [tracked("new", Change::Added, Change::Unmodified)]
    );
    repo.unstage(&[path]).unwrap();
    assert_eq!(
        repo.status().unwrap().entries,
        [Entry::Untracked { path: path.into() }]
    );
    assert_eq!(fs::read(fixture.root.join(path)).unwrap(), b"new\n");
}

#[test]
fn stages_and_unstages_an_addition_a_modification_and_a_deletion() {
    use Change::{Added, Deleted, Modified, Unmodified};

    let fixture = Fixture::new();
    for name in ["edited", "removed"] {
        fs::write(fixture.root.join(name), "original\n").unwrap();
    }
    fixture.commit_all("initial");
    fs::write(fixture.root.join("added"), "new\n").unwrap();
    fs::write(fixture.root.join("edited"), "edited\n").unwrap();
    fs::remove_file(fixture.root.join("removed")).unwrap();
    let repo = fixture.open(&fixture.root);
    let unstaged_add = Entry::Untracked {
        path: "added".into(),
    };
    let staged_add = tracked("added", Added, Unmodified);
    let unstaged_edit = tracked("edited", Unmodified, Modified);
    let staged_edit = tracked("edited", Modified, Unmodified);
    let unstaged_removal = tracked("removed", Unmodified, Deleted);
    let staged_removal = tracked("removed", Deleted, Unmodified);

    repo.stage(&[Path::new("added")]).unwrap();
    assert_eq!(
        repo.status().unwrap().entries,
        [
            staged_add.clone(),
            unstaged_edit.clone(),
            unstaged_removal.clone()
        ]
    );
    repo.stage(&[&fixture.root.join("edited")]).unwrap();
    assert_eq!(
        repo.status().unwrap().entries,
        [
            staged_add.clone(),
            staged_edit.clone(),
            unstaged_removal.clone()
        ]
    );
    // A deleted file cannot be canonicalized, but its path still names an index entry.
    repo.stage(&[&fixture.root.join("removed")]).unwrap();
    assert_eq!(
        repo.status().unwrap().entries,
        [staged_add, staged_edit.clone(), staged_removal.clone()]
    );
    repo.unstage(&[Path::new("added")]).unwrap();
    assert_eq!(
        repo.status().unwrap().entries,
        [staged_edit, staged_removal.clone(), unstaged_add.clone()]
    );
    repo.unstage(&[Path::new("edited")]).unwrap();
    assert_eq!(
        repo.status().unwrap().entries,
        [unstaged_edit.clone(), staged_removal, unstaged_add.clone()]
    );
    repo.unstage(&[Path::new("removed")]).unwrap();
    assert_eq!(
        repo.status().unwrap().entries,
        [unstaged_edit, unstaged_removal, unstaged_add]
    );
}

#[test]
fn stages_pathspec_syntax_literally() {
    let fixture = Fixture::new();
    let literal = ":(glob)*";
    fs::write(fixture.root.join(literal), "literal\n").unwrap();
    fs::write(fixture.root.join("sibling"), "sibling\n").unwrap();
    let repo = fixture.open(&fixture.root);

    repo.stage(&[Path::new(literal)]).unwrap();
    assert_eq!(
        repo.status().unwrap().entries,
        [
            tracked(literal, Change::Added, Change::Unmodified),
            Entry::Untracked {
                path: "sibling".into()
            },
        ]
    );
}

#[test]
fn outside_paths_leave_the_entire_index_unchanged() {
    let fixture = Fixture::new();
    let outside = fixture.root.with_file_name("outside");
    let inside = Path::new("inside");
    fs::write(&outside, "outside\n").unwrap();
    fs::write(fixture.root.join(inside), "original\n").unwrap();
    fixture.commit_all("initial");
    fs::write(fixture.root.join(inside), "edited\n").unwrap();
    let repo = fixture.open(&fixture.root);
    let index = fixture.root.join(".git/index");
    let before_stage = fs::read(&index).unwrap();
    assert!(repo.stage(&[inside, &outside]).is_err());
    assert_eq!(fs::read(&index).unwrap(), before_stage);

    repo.stage(&[inside]).unwrap();
    let before_unstage = fs::read(&index).unwrap();
    assert!(repo.unstage(&[inside, &outside]).is_err());
    assert_eq!(fs::read(&index).unwrap(), before_unstage);
    assert_eq!(
        repo.status().unwrap().entries,
        [tracked("inside", Change::Modified, Change::Unmodified)]
    );
}

#[test]
fn unstaging_both_rename_paths_leaves_the_index_clean() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("old"), "content\n").unwrap();
    fixture.commit_all("initial");
    fixture.git(&["mv", "old", "new"]);
    let repo = fixture.open(&fixture.root);
    assert_eq!(
        repo.status().unwrap().entries,
        [Entry::Tracked {
            path: "new".into(),
            orig_path: Some("old".into()),
            index: Change::Renamed,
            worktree: Change::Unmodified,
        }]
    );
    repo.unstage(&[Path::new("old"), Path::new("new")]).unwrap();
    assert_eq!(
        repo.status().unwrap().entries,
        [
            tracked("old", Change::Unmodified, Change::Deleted),
            Entry::Untracked { path: "new".into() },
        ]
    );
    assert!(repo.diff(DiffTarget::IndexVsHead, None).unwrap().is_empty());
}

#[test]
fn empty_path_lists_leave_the_index_unchanged() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("staged"), "staged\n").unwrap();
    fs::write(fixture.root.join("untracked"), "untracked\n").unwrap();
    let repo = fixture.open(&fixture.root);
    repo.stage(&[Path::new("staged")]).unwrap();
    let before = repo.status().unwrap();
    repo.stage(&[]).unwrap();
    assert_eq!(repo.status().unwrap(), before);
    repo.unstage(&[]).unwrap();
    assert_eq!(repo.status().unwrap(), before);
}
