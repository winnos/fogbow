mod support;

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};
use support::TestDirectory;
use tempest_project::list_dir;

#[test]
fn list_dir_reads_one_level_only() {
    let root = TestDirectory::new();
    fs::create_dir_all(root.0.join("child/nested")).unwrap();
    fs::write(root.0.join("child/nested/hidden.ts"), "").unwrap();
    fs::write(root.0.join(".gitignore"), "ignored.ts").unwrap();
    fs::write(root.0.join("ignored.ts"), "").unwrap();
    let path = root.0.clone();
    let entries = std::thread::spawn(move || list_dir(path))
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(entries.len(), 3);
    assert!(
        entries
            .iter()
            .all(|entry| entry.path.parent() == Some(root.0.as_path()))
    );
    assert!(entries.iter().any(|entry| entry.name == "ignored.ts"));
    let child = list_dir(root.0.join("child")).unwrap();
    assert_eq!(child.len(), 1);
    assert_eq!(child[0].name, "nested");
}

#[test]
fn list_dir_sorts_dirs_first() {
    let root = TestDirectory::new();
    for name in ["z-dir", "a-dir"] {
        fs::create_dir(root.0.join(name)).unwrap();
    }
    for name in ["z.ts", "a.ts"] {
        fs::write(root.0.join(name), "").unwrap();
    }
    let entries = list_dir(&root.0).unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.name.to_str().unwrap())
            .collect::<Vec<_>>(),
        ["a-dir", "z-dir", "a.ts", "z.ts"]
    );
    assert!(entries[..2].iter().all(|entry| entry.is_dir));
    assert!(entries[2..].iter().all(|entry| !entry.is_dir));
}

#[test]
fn list_dir_on_unreadable_dir_returns_error_not_panic() {
    let root = TestDirectory::new();
    let locked = root.0.join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let result = list_dir(&locked);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        result.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(list_dir(root.0.join("missing")).is_err());
}

#[test]
fn list_dir_preserves_unicode_names_and_does_not_follow_symlinks() {
    let root = TestDirectory::new();
    let name = std::ffi::OsString::from("tiếng Việt.ts");
    fs::write(root.0.join(&name), "").unwrap();
    symlink(root.0.join("missing"), root.0.join("broken")).unwrap();
    symlink(&root.0, root.0.join("loop")).unwrap();
    let entries = list_dir(&root.0).unwrap();
    assert_eq!(entries.len(), 3);
    assert!(entries.iter().any(|entry| entry.name == name));
    assert!(entries.iter().all(|entry| !entry.is_dir));
}
