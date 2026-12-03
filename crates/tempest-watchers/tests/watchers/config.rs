use super::*;
use tempest_project::jsonc::ConfigError;
use tempest_watchers::{Rule, WatchersError, load_rules};

fn error(project: &Project, contents: &str) -> ConfigError {
    fs::write(project.config(), contents).unwrap();
    let Err(WatchersError::Config(error)) = load_rules(&project.root, &project.trust) else {
        panic!("expected a configuration error");
    };
    assert_eq!(Path::new(&error.file), project.config());
    error
}

#[test]
fn missing_file_is_an_empty_rule_list() {
    let project = Project::new();
    assert!(
        load_rules(&project.root, &project.trust)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn rule_defaults_are_applied() {
    let project = Project::new();
    project.rule("");
    assert_eq!(
        load_rules(&project.root, &project.trust).unwrap(),
        [Rule {
            name: "check".into(),
            enabled: true,
            files: vec!["**/*.ts".into()],
            exclude: Vec::new(),
            program: "tool".into(),
            args: Vec::new(),
            cwd: "$ProjectRoot$".into(),
            debounce_ms: 300,
            output_filter: None,
            output_paths: Vec::new(),
            auto_save: false,
        }]
    );
}

#[test]
fn comments_and_trailing_commas_are_accepted() {
    let project = Project::new();
    fs::write(
        project.config(),
        r#"{
  // Run the configured tool after a save.
  "watchers": [{"name":"check", "program":"tool", "files":["*.ts",],},],
}"#,
    )
    .unwrap();
    let rules = load_rules(&project.root, &project.trust).unwrap();
    assert_eq!(rules[0].files, ["*.ts"]);
}

#[test]
fn missing_required_key_reports_its_position() {
    let project = Project::new();
    let error = error(
        &project,
        "{\"watchers\":[\n  {\"name\":\"check\",\"files\":[\"*.ts\"]}\n]}",
    );
    assert_eq!((error.line, error.column), (2, 3));
    assert!(error.message.contains("program"));
}

#[test]
fn unknown_key_is_rejected() {
    let project = Project::new();
    let error = error(
        &project,
        "{\"watchers\":[{\"name\":\"check\",\"files\":[],\"program\":\"tool\",\n \"oops\":true}]}",
    );
    assert_eq!((error.line, error.column), (2, 2));
    assert!(error.message.contains("oops"));
}

#[test]
fn duplicate_rule_name_is_rejected() {
    let project = Project::new();
    let error = error(
        &project,
        "{\"watchers\":[{\"name\":\"check\",\"files\":[],\"program\":\"tool\"},\n{\"name\":\"check\",\"files\":[],\"program\":\"tool\"}]}",
    );
    assert_eq!((error.line, error.column), (2, 9));
    assert!(error.message.contains("Duplicate rule name 'check'"));
}

#[test]
fn invalid_glob_is_rejected() {
    let project = Project::new();
    let error = error(
        &project,
        "{\"watchers\":[{\"name\":\"check\",\"program\":\"tool\",\"files\":[\n  \"[\"\n]}]}",
    );
    assert_eq!((error.line, error.column), (2, 3));
    assert!(error.message.contains("glob"));
}

#[test]
fn invalid_output_filter_is_rejected() {
    let project = Project::new();
    let error = error(
        &project,
        "{\"watchers\":[{\"name\":\"check\",\"files\":[],\"program\":\"tool\",\n\"output_filter\":\"$FILE_PATH$: $MESSAGE$\"}]}",
    );
    assert_eq!((error.line, error.column), (2, 17));
    assert!(error.message.contains("$LINE$"));
}

#[test]
fn output_paths_and_auto_save_are_parsed() {
    let project = Project::new();
    project.rule(r#""output_paths":["dist/$FileName$"], "auto_save":true,"#);
    let rules = load_rules(&project.root, &project.trust).unwrap();
    assert_eq!(rules[0].output_paths, ["dist/$FileName$"]);
    assert!(rules[0].auto_save);
}

#[test]
fn both_new_keys_default_when_absent() {
    let project = Project::new();
    project.rule("");
    let rules = load_rules(&project.root, &project.trust).unwrap();
    assert!(rules[0].output_paths.is_empty());
    assert!(!rules[0].auto_save);
}
