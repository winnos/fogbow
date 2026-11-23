use std::{fs, path::Path};

use tempest_git::{ConflictKind, Entry, GitError, Region, ThreeWay};

use crate::support::Fixture;

#[test]
fn renders_index_stages_even_after_the_working_file_has_been_edited() {
    let fixture = Fixture::new();
    let path = fixture.root.join("f");
    fs::write(&path, b"header\nbase\nfooter\n").unwrap();
    fixture.commit_all("base");
    fixture.git(&["switch", "-c", "other"]);
    fs::write(&path, b"header\ntheirs\nfooter\n").unwrap();
    fixture.commit_all("other");
    fixture.git(&["switch", "main"]);
    fs::write(&path, b"header\nours\nfooter\n").unwrap();
    fixture.commit_all("main");
    assert_eq!(
        fixture.git_output(&["merge", "other"]).status.code(),
        Some(1)
    );

    let repo = fixture.open(&fixture.root);
    let status = repo.status().unwrap();
    let [
        entry @ Entry::Conflicted {
            kind: ConflictKind::BothModified,
            ..
        },
    ] = status.entries.as_slice()
    else {
        panic!(
            "expected one both-modified conflict, got {:?}",
            status.entries
        );
    };
    let expected = ThreeWay::Regions(vec![
        Region::Common(b"header\n".to_vec()),
        Region::Conflict {
            base: Some(b"base\n".to_vec()),
            ours: b"ours\n".to_vec(),
            theirs: b"theirs\n".to_vec(),
        },
        Region::Common(b"footer\n".to_vec()),
    ]);
    assert_eq!(repo.conflict_three_way(entry).unwrap(), expected);

    let working = b"edited resolution with no markers\n";
    fs::write(&path, working).unwrap();
    let index = fixture.root.join(".git/index");
    let old_index = fs::read(&index).unwrap();
    let status_args = [
        "--no-optional-locks",
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
    ];
    let raw_status = fixture.git(&status_args);
    assert_eq!(repo.conflict_three_way(entry).unwrap(), expected);
    assert_eq!(repo.status().unwrap(), status);
    assert_eq!(fixture.git(&status_args), raw_status);
    assert_eq!(fs::read(&index).unwrap(), old_index);
    assert_eq!(fs::read(&path).unwrap(), working);
}

#[test]
fn returns_whole_sides_for_add_add_modify_delete_and_binary_conflicts() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    fs::write(root.join("binary"), b"base\0binary").unwrap();
    fs::write(root.join("deleted"), b"base\n").unwrap();
    fixture.commit_all("base");
    fixture.git(&["switch", "-c", "other"]);
    fs::write(root.join("added"), b"added by them\n").unwrap();
    fs::write(root.join("binary"), b"theirs\0binary").unwrap();
    fs::remove_file(root.join("deleted")).unwrap();
    fixture.commit_all("other");
    fixture.git(&["switch", "main"]);
    fs::write(root.join("added"), b"added by us\n").unwrap();
    fs::write(root.join("binary"), b"ours\0binary").unwrap();
    fs::write(root.join("deleted"), b"ours\n").unwrap();
    fixture.commit_all("main");
    assert_eq!(
        fixture.git_output(&["merge", "other"]).status.code(),
        Some(1)
    );

    let repo = fixture.open(root);
    let status = repo.status().unwrap();
    assert_eq!(status.entries.len(), 3);
    let bytes = |content: &[u8]| Some(content.to_vec());
    for (name, kind, expected) in [
        (
            "added",
            ConflictKind::BothAdded,
            ThreeWay::Sides {
                base: None,
                ours: bytes(b"added by us\n"),
                theirs: bytes(b"added by them\n"),
            },
        ),
        (
            "binary",
            ConflictKind::BothModified,
            ThreeWay::Sides {
                base: bytes(b"base\0binary"),
                ours: bytes(b"ours\0binary"),
                theirs: bytes(b"theirs\0binary"),
            },
        ),
        (
            "deleted",
            ConflictKind::DeletedByThem,
            ThreeWay::Sides {
                base: bytes(b"base\n"),
                ours: bytes(b"ours\n"),
                theirs: None,
            },
        ),
    ] {
        let entry = status.entries.iter().find(|entry| matches!(entry, Entry::Conflicted { path, kind: actual, .. } if path == Path::new(name) && *actual == kind)).unwrap();
        assert_eq!(repo.conflict_three_way(entry).unwrap(), expected, "{name}");
    }
}

#[test]
fn rejects_a_non_conflicted_status_entry() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("untracked"), b"new\n").unwrap();
    let repo = fixture.open(&fixture.root);
    let status = repo.status().unwrap();
    assert_eq!(status.entries.len(), 1);
    assert!(matches!(
        repo.conflict_three_way(&status.entries[0]),
        Err(GitError::Failed { code: None, .. })
    ));
}
