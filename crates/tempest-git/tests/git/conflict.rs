use std::{fs, path::Path};

use tempest_git::Region;

use crate::support::Fixture;

fn merge(style: Option<&str>, size: Option<usize>, path: &str) -> Fixture {
    let fixture = Fixture::new();
    if let Some(style) = style {
        fixture.git(&["config", "merge.conflictStyle", style]);
    }
    if let Some(size) = size {
        fs::write(
            fixture.root.join(".gitattributes"),
            format!("*.txt conflict-marker-size={size}\n"),
        )
        .unwrap();
    }
    fs::write(fixture.root.join(path), "base\n").unwrap();
    fixture.commit_all("base");
    fixture.git(&["switch", "-c", "other"]);
    fs::write(fixture.root.join(path), "theirs\n").unwrap();
    fixture.commit_all("other");
    fixture.git(&["switch", "main"]);
    fs::write(fixture.root.join(path), "ours\n").unwrap();
    fixture.commit_all("main");
    assert_eq!(
        fixture.git_output(&["merge", "other"]).status.code(),
        Some(1)
    );
    fixture
}

fn expected(base: Option<Vec<u8>>) -> Region {
    Region::Conflict {
        ours: b"ours\n".to_vec(),
        base,
        theirs: b"theirs\n".to_vec(),
    }
}

#[test]
fn parses_the_default_merge_style_with_no_base() {
    let fixture = merge(None, None, "f.txt");
    let repo = fixture.open(&fixture.root);
    assert_eq!(
        repo.conflict_regions(Path::new("f.txt")).unwrap(),
        [expected(None)]
    );
}

#[test]
fn parses_the_base_from_diff3_and_zdiff3() {
    for style in ["diff3", "zdiff3"] {
        let fixture = merge(Some(style), None, "f.txt");
        let repo = fixture.open(&fixture.root);
        assert_eq!(
            repo.conflict_regions(Path::new("f.txt")).unwrap(),
            [expected(Some(b"base\n".to_vec()))]
        );
    }
}

#[test]
fn honors_marker_width_for_a_path_containing_colon_and_space() {
    let path = "f: name.txt";
    let fixture = merge(None, Some(12), path);
    let repo = fixture.open(&fixture.root);
    let file = fixture.root.join(path);
    assert!(fs::read(&file).unwrap().starts_with(b"<<<<<<<<<<<< HEAD\n"));
    assert_eq!(repo.conflict_regions(&file).unwrap(), [expected(None)]);
}

#[test]
fn reports_only_the_remaining_conflict_after_a_manual_resolution() {
    let path = "f.txt";
    let fixture = Fixture::new();
    let gap = "common\n".repeat(16);
    fs::write(fixture.root.join(path), format!("base 1\n{gap}base 2\n")).unwrap();
    fixture.commit_all("base");
    fixture.git(&["switch", "-c", "other"]);
    fs::write(
        fixture.root.join(path),
        format!("theirs 1\n{gap}theirs 2\n"),
    )
    .unwrap();
    fixture.commit_all("theirs");
    fixture.git(&["switch", "main"]);
    fs::write(fixture.root.join(path), format!("ours 1\n{gap}ours 2\n")).unwrap();
    fixture.commit_all("ours");
    assert_eq!(
        fixture.git_output(&["merge", "other"]).status.code(),
        Some(1)
    );

    let repo = fixture.open(&fixture.root);
    let file = fixture.root.join(path);
    assert_eq!(repo.conflict_regions(&file).unwrap().len(), 3);
    let raw = fs::read_to_string(&file).unwrap();
    let (_, remaining) = raw.split_once(">>>>>>> other\n").unwrap();
    fs::write(&file, format!("resolved 1\n{remaining}")).unwrap();
    assert_eq!(
        repo.conflict_regions(&file).unwrap(),
        [
            Region::Common(format!("resolved 1\n{gap}").into_bytes()),
            Region::Conflict {
                ours: b"ours 2\n".to_vec(),
                base: None,
                theirs: b"theirs 2\n".to_vec()
            },
        ]
    );
}
