use std::{fs, path::Path};

use fogbow_project::legacy::{check_config_write, config_file, is_config_path};

#[test]
fn legacy_config_is_selected_only_for_missing_current_files() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let legacy = root.join(".tempest/run.json");
    let current = root.join(".fogbow/run.json");
    assert_eq!(config_file(root, "run.json"), current);
    fs::create_dir(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, "legacy").unwrap();
    fs::create_dir(current.parent().unwrap()).unwrap();
    fs::write(root.join(".fogbow/other.json"), "other").unwrap();
    assert_eq!(config_file(root, "run.json"), legacy);
    fs::write(&current, "current").unwrap();
    assert_eq!(config_file(root, "run.json"), current);
}

#[test]
fn legacy_config_paths_match_at_the_project_root() {
    assert!(is_config_path(Path::new(".tempest/run.json"), "run.json"));
    assert!(is_config_path(Path::new(".fogbow/run.json"), "run.json"));
    assert!(!is_config_path(
        Path::new("child/.tempest/run.json"),
        "run.json"
    ));
    assert!(!is_config_path(
        Path::new(".tempest/other.json"),
        "run.json"
    ));
}

#[cfg(unix)]
#[test]
fn legacy_config_directory_cannot_be_written_through_a_current_symlink() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::create_dir(root.join(".tempest")).unwrap();
    std::os::unix::fs::symlink(".tempest", root.join(".fogbow")).unwrap();
    assert!(check_config_write(root, &root.join(".fogbow/run.json")).is_err());
}
