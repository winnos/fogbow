use std::path::Path;

use tempest_langlevel::{set_folder_level, set_project_level};

use super::*;

#[test]
fn creates_the_project_configuration() {
    let project = Project::new();
    assert!(!project.root.join(".tempest").exists());
    set_project_level(&project.root, Some(Level::Es6)).unwrap();
    assert!(project.root.join(CONFIG_PATH).is_file());
    let resolution = project.resolve("app.js");
    assert_eq!(resolution.configured, Level::Es6);
    assert_eq!(resolution.source, Source::Project);
}

#[test]
fn updates_and_removes_settings_without_losing_other_folders() {
    let project = Project::new();
    project.write_config(r#"{"level":"es6","folders":{"other":"es5.1"}}"#);
    set_project_level(&project.root, None).unwrap();
    assert_eq!(project.resolve("app.js").source, Source::Default);

    let folder = Path::new("legacy");
    for level in [Level::Es5_1, Level::Es6] {
        set_folder_level(&project.root, folder, Some(level)).unwrap();
        let resolution = project.resolve("legacy/app.js");
        assert_eq!(resolution.configured, level);
        assert_eq!(resolution.source, Source::Folder(folder.to_owned()));
    }
    set_folder_level(&project.root, folder, None).unwrap();
    assert_eq!(project.resolve("legacy/app.js").source, Source::Default);
    let other = project.resolve("other/app.js");
    assert_eq!(other.configured, Level::Es5_1);
    assert_eq!(other.source, Source::Folder("other".into()));
}

#[test]
fn normalizes_folder_arguments_and_preserves_bytes_on_invalid_arguments() {
    let project = Project::new();
    let path = project.write_config(r#"{"folders":{"a/b":"es5.1"}}"#);
    set_folder_level(&project.root, Path::new("a/b/"), Some(Level::Es6)).unwrap();
    let resolution = project.resolve("a/b/app.js");
    assert_eq!(resolution.configured, Level::Es6);
    assert_eq!(resolution.source, Source::Folder("a/b".into()));
    let bytes = fs::read(&path).unwrap();
    for folder in ["", "/absolute", ".", "a/./b", "../x", "a//b"] {
        assert!(matches!(
            set_folder_level(&project.root, Path::new(folder), Some(Level::Latest)),
            Err(LangLevelError::InvalidFolder(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    let oversized = "a".repeat(1024 * 1024);
    assert!(matches!(
        set_folder_level(&project.root, Path::new(&oversized), Some(Level::Latest)),
        Err(LangLevelError::Config(_))
    ));
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn rejects_existing_invalid_configuration_without_rewriting_it() {
    let project = Project::new();
    let source = r#"{"level":"bad"}"#;
    let path = project.write_config(source);
    assert!(matches!(
        set_project_level(&project.root, Some(Level::Es6)),
        Err(LangLevelError::Config(_))
    ));
    assert!(matches!(
        set_folder_level(&project.root, Path::new("src"), Some(Level::Es6)),
        Err(LangLevelError::Config(_))
    ));
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}

#[test]
fn rewrites_jsonc_as_json() {
    let project = Project::new();
    let path = project.write_config("{\n  // A comment\n  \"folders\": {\"src\": \"es5.1\",},\n}");
    set_project_level(&project.root, Some(Level::Es6)).unwrap();
    let bytes = fs::read(path).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["folders"]["src"], "es5.1");
    assert_eq!(project.resolve("src/app.js").configured, Level::Es5_1);
    assert_eq!(project.resolve("app.js").configured, Level::Es6);
}

#[test]
fn writes_identical_bytes_regardless_of_edit_order() {
    let first = Project::new();
    let second = Project::new();
    let folders = [
        ("z", Level::Es5_1),
        ("a/z", Level::Latest),
        ("a.y", Level::Es6),
    ];
    set_project_level(&first.root, Some(Level::Es6)).unwrap();
    for (folder, level) in folders {
        set_folder_level(&first.root, Path::new(folder), Some(level)).unwrap();
    }
    for (folder, level) in folders.into_iter().rev() {
        set_folder_level(&second.root, Path::new(folder), Some(level)).unwrap();
    }
    set_project_level(&second.root, Some(Level::Es6)).unwrap();

    let first = fs::read_to_string(first.root.join(CONFIG_PATH)).unwrap();
    let second = fs::read_to_string(second.root.join(CONFIG_PATH)).unwrap();
    assert_eq!(first, second);
    let positions = ["\"level\"", "\"folders\"", "\"a.y\"", "\"a/z\"", "\"z\""]
        .map(|key| first.find(key).unwrap());
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
}

#[cfg(unix)]
#[test]
fn confines_both_the_directory_and_the_file_before_publishing() {
    use std::os::unix::fs::symlink;

    let project = Project::new();
    let outside = project.root.parent().unwrap().join("outside");
    let config_dir = project.root.join(".tempest");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, &config_dir).unwrap();
    assert!(matches!(
        set_project_level(&project.root, Some(Level::Es6)),
        Err(LangLevelError::OutsideProject)
    ));
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);

    fs::remove_file(&config_dir).unwrap();
    fs::create_dir(&config_dir).unwrap();
    let config = project.root.join(CONFIG_PATH);
    let destination = outside.join("settings.json");
    symlink(&destination, &config).unwrap();
    assert!(matches!(
        set_folder_level(&project.root, Path::new("src"), Some(Level::Es6)),
        Err(LangLevelError::OutsideProject)
    ));
    assert!(!destination.exists());

    fs::write(&destination, "{}").unwrap();
    assert!(matches!(
        set_project_level(&project.root, Some(Level::Es6)),
        Err(LangLevelError::OutsideProject)
    ));
    assert_eq!(fs::read_to_string(&destination).unwrap(), "{}");

    fs::remove_file(&config).unwrap();
    let inside = project.root.join("settings.json");
    symlink(&inside, &config).unwrap();
    set_project_level(&project.root, Some(Level::Es6)).unwrap();
    assert!(config.is_symlink());
    assert!(inside.is_file());
    assert_eq!(project.resolve("app.js").configured, Level::Es6);
}
