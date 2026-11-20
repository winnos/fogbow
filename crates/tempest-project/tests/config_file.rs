use std::fs;
use tempest_project::create_config_file;

#[test]
fn creating_a_config_file_makes_missing_directories() {
    let parent = tempfile::tempdir().unwrap();
    let path = parent
        .path()
        .join("Library/Application Support/Tempest/settings.json");
    create_config_file(&path, b"{}\n").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"{}\n");
}

#[test]
fn an_existing_or_symlinked_config_file_is_never_overwritten() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    fs::write(&path, "// mine\n{}").unwrap();
    create_config_file(&path, b"defaults").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"// mine\n{}");
    let target = directory.path().join("dotfiles-keymap.json");
    fs::write(&target, "[]").unwrap();
    let link = directory.path().join("keymap.json");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    create_config_file(&link, b"defaults").unwrap();
    assert!(link.is_symlink());
    assert_eq!(fs::read(&target).unwrap(), b"[]");
}
