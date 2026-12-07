use std::{fs, path::Path};

use fogbow_scopes::{BuiltIn, CONFIG_PATH, Matcher, Scope, ScopeFile, ScopesError, save_scopes};

fn sample_fixture() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/scopes-sample"
    ))
}

#[test]
fn the_sample_fixture_has_two_valid_scopes_and_one_positioned_error() {
    let file = ScopeFile::load(sample_fixture()).unwrap();
    let [source, docs, broken] = file.scopes() else {
        panic!("expected three scopes");
    };
    assert_eq!(
        source.scope,
        scope("src không test", "src/** && !**/*.spec.ts")
    );
    assert!(source.matcher.is_ok());
    assert_eq!(docs.scope, scope("Docs", "docs/** || *.md"));
    assert!(docs.matcher.is_ok());
    assert_eq!(broken.scope.name, "Broken");
    let expected = Matcher::new("src/** && (lib/**").unwrap_err();
    assert_eq!(broken.matcher.as_ref().unwrap_err(), &expected);
}

#[test]
fn the_sample_fixture_contains_the_main_tree_file() {
    assert!(sample_fixture().join("src/session/store.ts").is_file());
}

fn write_source(root: &Path, source: &str) {
    let file = root.join(CONFIG_PATH);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, source).unwrap();
}

fn scope(name: &str, pattern: &str) -> Scope {
    Scope {
        name: name.into(),
        pattern: pattern.into(),
    }
}

fn definitions(file: &ScopeFile) -> Vec<Scope> {
    file.scopes()
        .iter()
        .map(|entry| entry.scope.clone())
        .collect()
}

#[test]
fn a_missing_file_is_an_empty_list() {
    let project = tempfile::tempdir().unwrap();
    assert!(ScopeFile::load(project.path()).unwrap().scopes().is_empty());
}

#[test]
fn comments_and_trailing_commas_are_accepted() {
    let project = tempfile::tempdir().unwrap();
    write_source(
        project.path(),
        r#"{
        // Shared scopes
        "scopes": [
            /* Useful in Find */ { "name": "Source", "pattern": "src/**", },
        ],
    }"#,
    );
    assert_eq!(
        definitions(&ScopeFile::load(project.path()).unwrap()),
        [scope("Source", "src/**")],
    );
}

#[test]
fn a_pattern_error_disables_only_that_scope() {
    let project = tempfile::tempdir().unwrap();
    write_source(
        project.path(),
        r#"{
        "scopes": [
            { "name": "Broken", "pattern": "src/** && (lib/**" },
            { "name": "Source", "pattern": "src/**" },
        ]
    }"#,
    );
    let loaded = ScopeFile::load(project.path()).unwrap();
    let [broken, source] = loaded.scopes() else {
        panic!("expected both scopes");
    };
    assert_eq!(broken.scope.name, "Broken");
    assert_eq!(broken.matcher.as_ref().unwrap_err().offset, 17);
    assert_eq!(source.scope.name, "Source");
    assert!(
        source
            .matcher
            .as_ref()
            .unwrap()
            .is_match(Path::new("src/main.ts"))
    );
}

#[test]
fn structural_errors_fail_the_whole_file() {
    let project = tempfile::tempdir().unwrap();
    for source in [
        "{",
        "[]",
        "{}",
        r#"{ "scopes": {} }"#,
        r#"{ "scopes": [], "extra": 3 }"#,
        r#"{ "scopes": [null] }"#,
        r#"{ "scopes": [{ "pattern": "**" }] }"#,
        r#"{ "scopes": [{ "name": "A" }] }"#,
        r#"{ "scopes": [{ "name": true, "pattern": "**" }] }"#,
        r#"{ "scopes": [{ "name": "A", "pattern": false }] }"#,
        r#"{ "scopes": [{ "name": "A", "pattern": "**", "extra": 3 }] }"#,
        r#"{ "scopes": [{ "name": "A", "pattern": "**" }, {"name":"B"}] }"#,
    ] {
        write_source(project.path(), source);
        assert!(
            matches!(ScopeFile::load(project.path()), Err(ScopesError::Config(_))),
            "{source}",
        );
    }
}

#[test]
fn names_must_be_unique_non_empty_and_not_a_built_in() {
    let project = tempfile::tempdir().unwrap();
    for (names, message) in [
        (vec![""], "Scope name cannot be empty"),
        (vec!["  "], "Scope name cannot be empty"),
        (vec!["Local", "Local"], "Duplicate scope name 'Local'"),
    ] {
        let scopes: Vec<_> = names
            .iter()
            .map(|name| serde_json::json!({"name": name, "pattern": "**"}))
            .collect();
        write_source(
            project.path(),
            &serde_json::json!({"scopes": scopes}).to_string(),
        );
        let ScopesError::Config(error) = ScopeFile::load(project.path()).unwrap_err() else {
            panic!("expected a structural error");
        };
        assert_eq!(error.message, message);
    }
    for builtin in BuiltIn::ALL {
        let source = serde_json::json!({"scopes": [{"name": builtin.label(), "pattern": "**"}]});
        write_source(project.path(), &source.to_string());
        assert!(matches!(
            ScopeFile::load(project.path()),
            Err(ScopesError::Config(_))
        ));
    }
}

#[test]
fn comments_and_untouched_scopes_survive_an_edit() {
    let project = tempfile::tempdir().unwrap();
    let source = r#"{
  // Project notes
  "scopes": [
    { "name": "Source", /* default */ "pattern": "src/**" },
    // Shared tools
    { "pattern":"tools/**", "name": "Tools", },
  ],
}
"#;
    write_source(project.path(), source);
    let loaded = ScopeFile::load(project.path()).unwrap();
    let edits = [
        (Some(0), scope("Source", "src/")),
        (Some(1), scope("Tools", "tools/**")),
    ];
    let saved = save_scopes(project.path(), &loaded, &edits).unwrap();
    assert_eq!(
        definitions(&saved),
        [scope("Source", "src/"), scope("Tools", "tools/**")]
    );
    assert_eq!(
        fs::read_to_string(project.path().join(CONFIG_PATH)).unwrap(),
        source.replace(r#""src/**""#, r#""src/""#),
    );
}

#[test]
fn removed_scopes_are_omitted_and_new_ones_are_appended() {
    let project = tempfile::tempdir().unwrap();
    write_source(
        project.path(),
        r#"{
        "scopes": [
            { "name": "First", "pattern": "a/**" } /* comma, inside comment */,
            { "name": "Second", "pattern": "b/**" },
            { "name": "Third", "pattern": "c/**" }
        ]
    }"#,
    );
    let loaded = ScopeFile::load(project.path()).unwrap();
    let edits = [
        (Some(1), scope("Second", "b/**")),
        (None, scope("New", "**/*.ts")),
        (None, scope("Mới", "\"folder name/**\"")),
    ];
    save_scopes(project.path(), &loaded, &edits).unwrap();
    assert_eq!(
        definitions(&ScopeFile::load(project.path()).unwrap()),
        [
            scope("Second", "b/**"),
            scope("New", "**/*.ts"),
            scope("Mới", "\"folder name/**\"")
        ],
    );
    assert!(
        fs::read_to_string(project.path().join(CONFIG_PATH))
            .unwrap()
            .contains("/* comma, inside comment */")
    );
}

#[test]
fn a_stale_load_is_refused() {
    let project = tempfile::tempdir().unwrap();
    let loaded = ScopeFile::load(project.path()).unwrap();
    let external = r#"{ "scopes": [{ "name": "External", "pattern": "**" }] }"#;
    write_source(project.path(), external);
    let error =
        save_scopes(project.path(), &loaded, &[(None, scope("Local", "src/**"))]).unwrap_err();
    assert_eq!(
        error.to_string(),
        ".fogbow/scopes.json changed on disk. Reopen Settings to load scopes again.",
    );
    assert_eq!(
        fs::read_to_string(project.path().join(CONFIG_PATH)).unwrap(),
        external
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_root_saves_the_same_file() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let alias = temp.path().join("alias");
    fs::create_dir(&project).unwrap();
    std::os::unix::fs::symlink(&project, &alias).unwrap();
    let loaded = ScopeFile::load(&alias).unwrap();
    save_scopes(&alias, &loaded, &[(None, scope("Local", "src/**"))]).unwrap();
    let expected = [scope("Local", "src/**")];
    assert_eq!(definitions(&ScopeFile::load(&project).unwrap()), expected);
    assert_eq!(definitions(&ScopeFile::load(&alias).unwrap()), expected);
}

#[test]
fn a_file_over_one_mebibyte_is_refused() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let loaded = ScopeFile::load(root).unwrap();
    let oversized = " ".repeat(1024 * 1024 + 1);
    let edits = [(None, scope("Large", &oversized))];
    assert!(matches!(
        save_scopes(root, &loaded, &edits),
        Err(ScopesError::Io(_))
    ));
    assert!(!root.join(CONFIG_PATH).exists());
    write_source(root, &oversized);
    assert!(matches!(ScopeFile::load(root), Err(ScopesError::Io(_))));
}

#[test]
fn a_contended_save_returns_a_retry_error_without_waiting() {
    let project = tempfile::tempdir().unwrap();
    let loaded = ScopeFile::load(project.path()).unwrap();
    let lock = fs::File::open(project.path()).unwrap();
    lock.try_lock().unwrap();
    let error =
        save_scopes(project.path(), &loaded, &[(None, scope("Local", "src/**"))]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Scopes configuration is busy. Try Apply again."
    );
    assert!(!project.path().join(CONFIG_PATH).exists());
}
