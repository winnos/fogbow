mod support;

use std::{fs, os::unix::fs::symlink, path::PathBuf};
use support::TestDirectory;
use tempest_project::index_files;

#[test]
fn index_lists_nested_files_as_relative_paths() {
    let root = TestDirectory::new();
    fs::create_dir_all(root.0.join("src/nested")).unwrap();
    for name in [
        "README.md",
        ".hidden",
        "src/main.ts",
        "src/nested/tiếng Việt.ts",
    ] {
        fs::write(root.0.join(name), "").unwrap();
    }
    let path = root.0.clone();
    let files = std::thread::spawn(move || index_files(path))
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(
        files,
        [
            ".hidden",
            "README.md",
            "src/main.ts",
            "src/nested/tiếng Việt.ts"
        ]
        .map(PathBuf::from)
    );
    assert!(files.iter().all(|path| path.is_relative()));
}

#[test]
fn index_excludes_node_modules_and_gitignored_paths() {
    let root = TestDirectory::new();
    for directory in [
        ".git",
        "node_modules",
        "src/node_modules",
        "build",
        "src/cache",
    ] {
        fs::create_dir_all(root.0.join(directory)).unwrap();
        fs::write(root.0.join(directory).join("excluded.ts"), "").unwrap();
    }
    fs::write(root.0.join(".gitignore"), "ignored.ts\n*.log\n/build/\n").unwrap();
    fs::write(root.0.join("src/.gitignore"), "cache/\n").unwrap();
    for name in [
        "ignored.ts",
        "src/ignored.ts",
        "src/debug.log",
        "src/kept.ts",
    ] {
        fs::write(root.0.join(name), "").unwrap();
    }
    assert_eq!(
        index_files(&root.0).unwrap(),
        [".gitignore", "src/.gitignore", "src/kept.ts"].map(PathBuf::from)
    );
    // Removing the rule must make both matching paths visible on the next scan.
    fs::write(root.0.join(".gitignore"), "*.log\n/build/\n").unwrap();
    assert_eq!(
        index_files(&root.0).unwrap(),
        [
            ".gitignore",
            "ignored.ts",
            "src/.gitignore",
            "src/ignored.ts",
            "src/kept.ts"
        ]
        .map(PathBuf::from)
    );
}

#[test]
fn index_does_not_follow_symlinks() {
    let root = TestDirectory::new();
    let outside = TestDirectory::new();
    fs::write(root.0.join("real.ts"), "").unwrap();
    fs::write(outside.0.join("outside.ts"), "").unwrap();
    symlink(&outside.0, root.0.join("external")).unwrap();
    symlink(root.0.join("real.ts"), root.0.join("linked.ts")).unwrap();
    symlink(root.0.join("missing"), root.0.join("broken")).unwrap();
    symlink(&root.0, root.0.join("loop")).unwrap();
    assert_eq!(index_files(&root.0).unwrap(), [PathBuf::from("real.ts")]);
    assert!(index_files(root.0.join("external")).is_err());
}

#[test]
fn index_of_an_empty_project_is_empty() {
    let root = TestDirectory::new();
    assert_eq!(index_files(&root.0).unwrap(), Vec::<PathBuf>::new());
}

#[test]
fn index_keeps_a_decomposed_filename_byte_for_byte() {
    let root = TestDirectory::new();
    let nfd = "tie\u{302}\u{301}ng.ts";
    fs::write(root.0.join(nfd), "").unwrap();
    let files = index_files(&root.0).unwrap();
    assert_eq!(files, [PathBuf::from(nfd)]);
    assert!(fs::metadata(root.0.join(&files[0])).is_ok());
}

#[test]
fn index_skips_an_unreadable_directory_and_lists_the_rest() {
    use std::os::unix::fs::PermissionsExt;
    let root = TestDirectory::new();
    fs::create_dir(root.0.join("locked")).unwrap();
    fs::write(root.0.join("locked/secret.ts"), "").unwrap();
    fs::write(root.0.join("kept.ts"), "").unwrap();
    fs::set_permissions(root.0.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();
    let result = index_files(&root.0);
    fs::set_permissions(root.0.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(result.unwrap(), [PathBuf::from("kept.ts")]);
}

#[test]
fn index_reports_skipped_entries_but_root_open_failure_is_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let root = TestDirectory::new();
    fs::create_dir(root.0.join("locked")).unwrap();
    fs::set_permissions(root.0.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();
    let result = tempest_project::index_files_with_skipped(&root.0);
    let root_result = index_files(root.0.join("locked"));
    fs::set_permissions(root.0.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(result.unwrap(), (vec![], 1));
    assert!(root_result.is_err());
}
