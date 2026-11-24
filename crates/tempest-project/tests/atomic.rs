use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};
use tempest_project::atomic;

#[test]
fn replaces_content_and_preserves_permissions() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file.txt");
    fs::write(&path, b"original").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();

    atomic::write(&path, b"new").unwrap();

    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

#[test]
fn replaces_a_destination_symlink_and_leaves_its_target_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("target.txt");
    let link = directory.path().join("link.txt");
    fs::write(&target, b"original").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    symlink(&target, &link).unwrap();

    atomic::write(&link, b"new").unwrap();

    assert!(!link.is_symlink());
    assert_eq!(fs::read(&link).unwrap(), b"new");
    let metadata = fs::symlink_metadata(&link).unwrap();
    assert!(metadata.is_file());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read(&target).unwrap(), b"original");
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
}
