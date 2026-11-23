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
fn writes_to_a_symlink_target_and_preserves_the_link() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("target.txt");
    let link = directory.path().join("link.txt");
    fs::write(&path, b"original").unwrap();
    symlink(&path, &link).unwrap();

    atomic::write(&link, b"new").unwrap();

    assert_eq!(fs::read_link(&link).unwrap(), path);
    assert_eq!(fs::read(&path).unwrap(), b"new");
}
