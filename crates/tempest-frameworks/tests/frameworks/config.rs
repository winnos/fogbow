use super::*;

const CONFIG: &str = ".tempest/frameworks.json";

fn load(project: &Project, source: &str) -> Frameworks {
    project.write(CONFIG, source);
    Frameworks::load(&project.root).unwrap()
}

fn assert_config_error(project: &Project, line: usize, column: usize, message: &str) {
    let error = Frameworks::load(&project.root).unwrap_err();
    let FrameworksError::Config(error) = error else {
        panic!("Expected a configuration error, got {error:?}");
    };
    let file = project.root.join(CONFIG);
    assert_eq!(error.file, file.to_str().unwrap());
    assert_eq!((error.line, error.column), (line, column), "{error}");
    assert!(error.message.contains(message), "{error}");
}

#[test]
fn missing_config_matches_auto_detection() {
    assert_eq!(tempest_frameworks::CONFIG_PATH, CONFIG);
    let project = Project::new();
    project.write("package.json", r#"{"dependencies":{"react":"*"}}"#);
    let frameworks = Frameworks::load(&project.root).unwrap();
    for file in ["src/Page.vue", "src/Page.tsx"] {
        assert_eq!(
            frameworks.resolve(&project.root.join(file)).unwrap(),
            project.resolve(file)
        );
    }
}

#[test]
fn rule_overrides_extension() {
    let project = Project::new();
    let frameworks = load(
        &project,
        r#"{"frameworks":[{"files":["src/**"],"framework":"angular"}]}"#,
    );
    assert_eq!(
        frameworks
            .resolve(&project.root.join("src/Page.vue"))
            .unwrap(),
        Some(Resolved {
            framework: Framework::Angular,
            source: Source::Rule(0),
        }),
    );
}

#[test]
fn rule_overrides_manifest() {
    let project = Project::new();
    project.write("package.json", r#"{"dependencies":{"astro":"*"}}"#);
    let frameworks = load(
        &project,
        r#"{"frameworks":[{"files":["src/**"],"framework":"react"}]}"#,
    );
    assert_eq!(
        frameworks
            .resolve(&project.root.join("src/Page.tsx"))
            .unwrap(),
        Some(Resolved {
            framework: Framework::React,
            source: Source::Rule(0),
        }),
    );
}

#[test]
fn first_matching_rule_reports_its_original_index() {
    let project = Project::new();
    let frameworks = load(
        &project,
        r#"{"frameworks":[
          {"files":["test/**"],"framework":"react"},
          {"files":["lib/**","src/**"],"framework":"angular"},
          {"files":["**/*.vue"],"framework":"svelte"}
        ]}"#,
    );
    assert_eq!(
        frameworks
            .resolve(&project.root.join("src/Page.vue"))
            .unwrap(),
        Some(Resolved {
            framework: Framework::Angular,
            source: Source::Rule(1),
        }),
    );
}

#[test]
fn literal_separator_keeps_single_star_at_the_root() {
    let project = Project::new();
    let frameworks = load(
        &project,
        r#"{"frameworks":[
          {"files":["*.svelte"],"framework":"angular"},
          {"files":["**/*.svelte"],"framework":"react"}
        ]}"#,
    );
    for (path, framework, index) in [
        ("Page.svelte", Framework::Angular, 0),
        ("src/nested/Page.svelte", Framework::React, 1),
    ] {
        assert_eq!(
            frameworks.resolve(&project.root.join(path)).unwrap(),
            Some(Resolved {
                framework,
                source: Source::Rule(index),
            }),
        );
    }
}

#[test]
fn rules_match_case_sensitively() {
    let project = Project::new();
    let frameworks = load(
        &project,
        r#"{"frameworks":[{"files":["src/**/*.vue"],"framework":"angular"}]}"#,
    );
    for (file, source) in [
        ("src/Page.vue", Source::Rule(0)),
        ("Src/Page.vue", Source::Extension),
    ] {
        let actual = frameworks
            .resolve(&project.root.join(file))
            .unwrap()
            .unwrap();
        assert_eq!(actual.source, source);
    }
}

#[test]
fn nonmatching_rules_fall_through_to_auto_detection() {
    let project = Project::new();
    project.write("package.json", r#"{"dependencies":{"react":"*"}}"#);
    let frameworks = load(
        &project,
        r#"{"frameworks":[{"files":["other/**"],"framework":"angular"}]}"#,
    );
    for path in ["src/Page.vue", "src/Page.tsx"] {
        assert_eq!(
            frameworks.resolve(&project.root.join(path)).unwrap(),
            project.resolve(path)
        );
    }
}

#[test]
fn accepts_comments_and_trailing_commas() {
    let project = Project::new();
    let frameworks = load(
        &project,
        r#"{
          // Use Astro mode for pages.
          "frameworks": [
            {"files": ["pages/**",], /* one rule */ "framework": "astro",},
          ],
        }"#,
    );
    assert_eq!(
        frameworks
            .resolve(&project.root.join("pages/index.ts"))
            .unwrap(),
        Some(Resolved {
            framework: Framework::Astro,
            source: Source::Rule(0),
        }),
    );
}

#[test]
fn rejects_unknown_top_level_keys_at_the_key() {
    let project = Project::new();
    project.write(CONFIG, "{\n  \"frameworks\": [],\n  \"surprise\": true\n}");
    assert_config_error(&project, 3, 3, "Unknown configuration key 'surprise'");
}

#[test]
fn rejects_unknown_rule_keys_at_the_key() {
    let project = Project::new();
    project.write(CONFIG, "{\"frameworks\": [{\n  \"files\": [\"*.vue\"],\n  \"framework\": \"vue\",\n  \"extra\": true\n}]}");
    assert_config_error(&project, 4, 3, "Unknown rule key 'extra'");
}

#[test]
fn rejects_missing_files_at_the_rule() {
    let project = Project::new();
    project.write(
        CONFIG,
        "{\n  \"frameworks\": [\n    {\"framework\": \"vue\"}\n  ]\n}",
    );
    assert_config_error(&project, 3, 5, "Missing key 'files'");
}

#[test]
fn rejects_missing_framework_at_the_rule() {
    let project = Project::new();
    project.write(
        CONFIG,
        "{\n  \"frameworks\": [\n    {\"files\": [\"*.vue\"]}\n  ]\n}",
    );
    assert_config_error(&project, 3, 5, "Missing key 'framework'");
}

#[test]
fn rejects_empty_files_at_the_array() {
    let project = Project::new();
    project.write(
        CONFIG,
        "{\"frameworks\": [{\n  \"files\": [],\n  \"framework\": \"vue\"\n}]}",
    );
    assert_config_error(&project, 2, 12, "Expected at least one file glob");
}

#[test]
fn rejects_non_string_globs_at_the_entry() {
    let project = Project::new();
    project.write(
        CONFIG,
        "{\"frameworks\": [{\"files\": [\n  42\n], \"framework\": \"vue\"}]}",
    );
    assert_config_error(&project, 2, 3, "Expected a string glob");
}

#[test]
fn rejects_invalid_globs_at_the_entry() {
    let project = Project::new();
    project.write(
        CONFIG,
        "{\"frameworks\": [{\"files\": [\n  \"[\"\n], \"framework\": \"vue\"}]}",
    );
    assert_config_error(&project, 2, 3, "unclosed character class");
}

#[test]
fn rejects_unknown_framework_names_at_the_value() {
    let project = Project::new();
    project.write(
        CONFIG,
        "{\"frameworks\": [{\"files\": [\"*.vue\"],\n  \"framework\": \"unknown\"\n}]}",
    );
    assert_config_error(&project, 2, 16, "Unknown framework 'unknown'");
}

#[test]
fn reports_jsonc_syntax_errors_and_allows_explicit_auto_fallback() {
    let project = Project::new();
    project.write(CONFIG, "{\n  @\n}");
    assert_config_error(&project, 2, 3, "Unexpected");
    assert_eq!(
        project.resolve("src/Page.vue"),
        Some(Resolved {
            framework: Framework::Vue,
            source: Source::Extension,
        }),
    );
}

#[test]
fn reports_invalid_utf8_at_the_first_invalid_byte() {
    let project = Project::new();
    let path = project.write(CONFIG, "");
    fs::write(path, b"{\n  \xff\n}").unwrap();
    assert_config_error(&project, 2, 3, "Expected UTF-8");
}

#[cfg(unix)]
#[test]
fn rejects_config_symlinks_that_leave_the_project() {
    let project = Project::new();
    let outside = project.parent().join("outside.json");
    let source = r#"{"frameworks":[{"files":["**"],"framework":"astro"}]}"#;
    fs::write(&outside, source).unwrap();
    fs::create_dir(project.root.join(".tempest")).unwrap();
    std::os::unix::fs::symlink(&outside, project.root.join(CONFIG)).unwrap();
    assert!(matches!(
        Frameworks::load(&project.root),
        Err(FrameworksError::OutsideProject)
    ));
    fs::remove_file(outside).unwrap();
    assert!(matches!(
        Frameworks::load(&project.root),
        Err(FrameworksError::OutsideProject)
    ));
}

#[test]
fn rejects_oversized_config() {
    let project = Project::new();
    let mut source = String::from(r#"{"frameworks":[]}"#);
    source.extend(std::iter::repeat_n(' ', 2 * 1024 * 1024 - source.len()));
    project.write(CONFIG, &source);
    assert!(matches!(
        Frameworks::load(&project.root),
        Err(FrameworksError::Io(error)) if error.kind() == std::io::ErrorKind::InvalidData,
    ));
}
