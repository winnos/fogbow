use super::*;

fn assert_config_error(project: &Project, line: usize, column: usize, message: &str) {
    let error = LanguageLevels::load(&project.root).unwrap_err();
    let LangLevelError::Config(error) = error else {
        panic!("Expected a configuration error, got {error:?}");
    };
    assert_eq!(error.file, project.root.join(CONFIG_PATH).to_str().unwrap());
    assert_eq!((error.line, error.column), (line, column), "{error}");
    assert!(error.message.contains(message), "{error}");
}

#[test]
fn rejects_malformed_roots_and_project_levels() {
    let project = Project::new();
    for (source, line, column, message) in [
        ("\n  []", 2, 3, "Expected a configuration object"),
        ("{\n  \"extra\": true\n}", 2, 3, "Unknown configuration key"),
        (
            "{\n  \"level\": 5\n}",
            2,
            12,
            "Expected a language level name",
        ),
        (
            "{\n  \"level\": \"ES5\"\n}",
            2,
            12,
            "Unknown language level",
        ),
        ("{\n  @\n}", 2, 3, "Unexpected"),
        (
            "{\"level\":\"es6\",\n  \"level\":\"latest\"}",
            2,
            3,
            "Duplicate configuration key",
        ),
    ] {
        project.write_config(source);
        assert_config_error(&project, line, column, message);
    }
}

#[test]
fn rejects_malformed_folder_levels() {
    let project = Project::new();
    for (source, line, column, message) in [
        (
            "{\n  \"folders\": []\n}",
            2,
            14,
            "Expected a folders object",
        ),
        (
            "{\"folders\":{\n  \"legacy\": \"es8\"\n}}",
            2,
            13,
            "Unknown language level",
        ),
    ] {
        project.write_config(source);
        assert_config_error(&project, line, column, message);
    }
}

#[test]
fn rejects_invalid_folder_keys_at_the_key() {
    let project = Project::new();
    for folder in ["", "/tmp", ".", "a/./b", "../x", "a/../b", "a//b"] {
        project.write_config(format!("{{\"folders\":{{\n  \"{folder}\": \"es6\"\n}}}}"));
        assert_config_error(&project, 2, 3, "Invalid folder");
    }
}

#[test]
fn rejects_duplicate_normalized_folders_at_the_second_key() {
    let project = Project::new();
    project.write_config("{\"folders\":{\n  \"a/b\": \"es6\",\n  \"a/b/\": \"latest\"\n}}");
    assert_config_error(&project, 3, 3, "Duplicate folder");
}

#[test]
fn bounds_config_size_and_requires_utf8() {
    let project = Project::new();
    let mut bytes = b"{\"level\":\"es6\"}".to_vec();
    bytes.resize(1024 * 1024, b' ');
    project.write_config(&bytes);
    assert_eq!(project.resolve("app.js").configured, Level::Es6);
    bytes.push(b' ');
    project.write_config(bytes);
    assert_config_error(&project, 1, 1, "exceeds 1 MiB");
    project.write_config(b"{\n  \xff\n}");
    assert_config_error(&project, 2, 3, "Expected UTF-8");
}

#[test]
fn rejects_non_files_and_escaping_config_symlinks() {
    let project = Project::new();
    let path = project.root.join(CONFIG_PATH);
    fs::create_dir_all(&path).unwrap();
    assert!(matches!(
        LanguageLevels::load(&project.root),
        Err(LangLevelError::Io(error)) if error.kind() == std::io::ErrorKind::InvalidData
    ));

    #[cfg(unix)]
    {
        fs::remove_dir(&path).unwrap();
        let outside = project.root.parent().unwrap().join("outside.json");
        fs::write(&outside, r#"{"level":"es6"}"#).unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        assert!(matches!(
            LanguageLevels::load(&project.root),
            Err(LangLevelError::OutsideProject)
        ));
        fs::remove_file(outside).unwrap();
        assert!(matches!(
            LanguageLevels::load(&project.root),
            Err(LangLevelError::OutsideProject)
        ));
    }
}
