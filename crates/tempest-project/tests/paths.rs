use std::{fs, io::ErrorKind, os::unix::fs::symlink};
use tempest_project::{read_bounded, resolve_path};

#[test]
fn resolves_an_existing_path_to_its_canonical_path() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("config.json");
    fs::write(&file, b"{}").unwrap();
    let link = directory.path().join("link.json");
    symlink(&file, &link).unwrap();

    assert_eq!(resolve_path(&link).unwrap(), file.canonicalize().unwrap());
}

#[test]
fn resolves_a_missing_leaf_under_a_symlinked_directory() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("target");
    fs::create_dir(&target).unwrap();
    let link = directory.path().join("link");
    symlink(&target, &link).unwrap();

    assert_eq!(
        resolve_path(&link.join("missing.json")).unwrap(),
        target.canonicalize().unwrap().join("missing.json")
    );
}

#[test]
fn resolves_a_dangling_symlink_to_its_missing_target() {
    let directory = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let link = directory.path().join("link.json");
    symlink(outside.path().join("missing.json"), &link).unwrap();

    assert_eq!(
        resolve_path(&link).unwrap(),
        outside.path().canonicalize().unwrap().join("missing.json")
    );
}

#[test]
fn reads_content_at_the_limit_and_rejects_a_smaller_limit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file.txt");
    fs::write(&path, b"abc").unwrap();

    assert_eq!(read_bounded(&path, 3).unwrap(), b"abc");
    assert_eq!(
        read_bounded(&path, 2).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn distinguishes_a_directory_from_a_missing_file() {
    let directory = tempfile::tempdir().unwrap();

    assert_eq!(
        read_bounded(directory.path(), 8).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        read_bounded(&directory.path().join("missing"), 8)
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn reads_content_at_the_maximum_limit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file.txt");
    fs::write(&path, b"abc").unwrap();

    assert_eq!(read_bounded(&path, u64::MAX).unwrap(), b"abc");
}
