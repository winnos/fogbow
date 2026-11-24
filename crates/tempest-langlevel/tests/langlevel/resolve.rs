use std::path::Path;

use super::*;

#[test]
fn missing_project_level_defaults_to_latest() {
    let project = Project::new();
    assert_eq!(CONFIG_PATH, ".tempest/language-level.json");
    let resolution = project.resolve("app.js");
    assert_eq!(resolution.configured, Level::Latest);
    assert_eq!(resolution.source, Source::Default);

    project.write_config(r#"{"folders": {"legacy": "es5.1"}}"#);
    let resolution = project.resolve("app.js");
    assert_eq!(resolution.configured, Level::Latest);
    assert_eq!(resolution.source, Source::Default);
}

#[test]
fn project_level_applies_to_all_files() {
    let project = Project::new();
    project.write_config(r#"{"level": "es6"}"#);
    for file in ["app.js", "src/nested/app.js"] {
        let resolution = project.resolve(file);
        assert_eq!(resolution.configured, Level::Es6);
        assert_eq!(resolution.source, Source::Project);
    }
}

#[test]
fn longest_folder_prefix_wins() {
    let project = Project::new();
    project.write_config(
        r#"{ "level": "es6", "folders": { "legacy": "es5.1", "legacy/modern": "latest" } }"#,
    );
    for (file, level, source) in [
        ("app.js", Level::Es6, Source::Project),
        (
            "legacy/sub/app.js",
            Level::Es5_1,
            Source::Folder("legacy".into()),
        ),
        (
            "legacy/modern/app.js",
            Level::Latest,
            Source::Folder("legacy/modern".into()),
        ),
    ] {
        let resolution = project.resolve(file);
        assert_eq!(resolution.configured, level);
        assert_eq!(resolution.source, source);
    }
}

#[test]
fn prefixes_match_whole_components() {
    let project = Project::new();
    project.write_config(r#"{"folders": {"legacy": "es5.1"}}"#);
    let resolution = project.resolve("legacy-old/app.js");
    assert_eq!(resolution.configured, Level::Latest);
    assert_eq!(resolution.source, Source::Default);
}

#[test]
fn resolves_unsaved_paths_and_checks_canonical_confinement() {
    let project = Project::new();
    project.write_config(r#"{"folders": {"src/legacy": "es5.1", "vendor/legacy": "es6"}}"#);
    let levels = project.load();
    let resolution = levels
        .resolve(&project.root.join("new/unsaved.js"))
        .unwrap();
    assert_eq!(resolution.configured, Level::Latest);
    let outside = project.root.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    for file in [Path::new("relative.js").to_owned(), outside.join("app.js")] {
        assert!(matches!(
            levels.resolve(&file),
            Err(LangLevelError::OutsideProject)
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        fs::create_dir_all(project.root.join("vendor/legacy")).unwrap();
        fs::write(project.root.join("vendor/legacy/app.js"), "").unwrap();
        fs::create_dir(project.root.join("src")).unwrap();
        symlink("../vendor/legacy", project.root.join("src/legacy")).unwrap();
        for file in ["src/legacy/app.js", "src/legacy/unsaved.js"] {
            let resolution = levels.resolve(&project.root.join(file)).unwrap();
            assert_eq!(resolution.configured, Level::Es6);
            assert_eq!(resolution.source, Source::Folder("vendor/legacy".into()));
        }
        symlink(&outside, project.root.join("escape")).unwrap();
        assert!(matches!(
            levels.resolve(&project.root.join("escape/unsaved.js")),
            Err(LangLevelError::OutsideProject)
        ));
    }
}

#[test]
fn levels_are_ordered() {
    assert!(Level::Es5_1 < Level::Es6);
    assert!(Level::Es6 < Level::Latest);
}

#[test]
fn accepts_comments_and_trailing_commas() {
    let project = Project::new();
    project.write_config(
        r#"{
  // A folder may override the project level.
  "level": "es6",
  "folders": {
    "legacy": "es5.1",
    "legacy/modern": "latest",
  },
}"#,
    );
    let resolution = project.resolve("legacy/app.js");
    assert_eq!(resolution.configured, Level::Es5_1);
    assert_eq!(resolution.source, Source::Folder("legacy".into()));
}

#[test]
fn nearest_override_wins_across_gaps_for_a_non_canonical_root() {
    let temp = tempfile::tempdir().unwrap();
    // On macOS the temporary directory is reached through the /var symlink.
    let root = temp.path().join("project");
    fs::create_dir(&root).unwrap();
    let config = root.join(CONFIG_PATH);
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        r#"{"level":"latest","folders":{"a":"es5.1","a/b/c":"es6"}}"#,
    )
    .unwrap();
    let levels = LanguageLevels::load(&root).unwrap();
    for (file, level, source) in [
        ("a/x.js", Level::Es5_1, Source::Folder("a".into())),
        ("a/b/x.js", Level::Es5_1, Source::Folder("a".into())),
        ("a/b/c.js", Level::Es5_1, Source::Folder("a".into())),
        ("a/b/c/x.js", Level::Es6, Source::Folder("a/b/c".into())),
        ("a/b/c/d/e/x.js", Level::Es6, Source::Folder("a/b/c".into())),
        ("a.js", Level::Latest, Source::Project),
    ] {
        let resolution = levels.resolve(&root.join(file)).unwrap();
        assert_eq!(resolution.configured, level, "{file}");
        assert_eq!(resolution.source, source, "{file}");
    }
}
