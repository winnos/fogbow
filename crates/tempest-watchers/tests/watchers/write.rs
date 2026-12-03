use super::*;
use tempest_watchers::{Rule, RuleFile, save_rules};

const FIRST: &str = r#"{"name":"first", "files":["*.ts"], "program":"tool"}"#;
const SECOND: &str = r#"{"name":"second","files":["*.css"],"program":"other",}"#;

fn fixture() -> (Project, String, RuleFile) {
    let project = Project::new();
    let source = format!(
        "{{\n  // watcher config\n  \"watchers\": [\n\t{FIRST}, // first\n\t/* second, inline */ {SECOND},\n  ],\n}}\n"
    );
    fs::write(project.config(), &source).unwrap();
    let loaded = RuleFile::load(&project.root).unwrap();
    (project, source, loaded)
}

fn entries(loaded: &RuleFile) -> Vec<(Option<usize>, Rule)> {
    loaded
        .rules()
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, rule)| (Some(index), rule))
        .collect()
}

#[test]
fn comments_and_untouched_rules_survive_an_edit() {
    let (project, source, loaded) = fixture();
    let mut rules = entries(&loaded);
    rules[0].1.name = "renamed".into();
    save_rules(&project.root, &project.trust, &loaded, &rules).unwrap();
    assert_eq!(
        fs::read_to_string(project.config()).unwrap(),
        source.replacen("\"first\"", "\"renamed\"", 1)
    );
}

#[test]
fn a_new_rule_is_appended_with_the_file_indentation() {
    let (project, _, loaded) = fixture();
    let mut rules = entries(&loaded);
    let mut added = rules[0].1.clone();
    added.name = "third".into();
    rules.push((None, added));
    let saved = save_rules(&project.root, &project.trust, &loaded, &rules).unwrap();
    let text = fs::read_to_string(project.config()).unwrap();
    assert!(text.contains(&format!("{SECOND},\n\t{{\n\t\t\"name\": \"third\"")));
    assert_eq!(saved.rules()[2].name, "third");
}

#[test]
fn removing_a_rule_removes_only_its_text() {
    let (project, source, loaded) = fixture();
    save_rules(
        &project.root,
        &project.trust,
        &loaded,
        &[(Some(1), loaded.rules()[1].clone())],
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(project.config()).unwrap(),
        source.replacen(&format!("{FIRST},"), "", 1)
    );
}

#[test]
fn a_missing_file_is_created_with_the_rules_key() {
    let (sample, _, loaded) = fixture();
    let project = Project::new();
    fs::remove_dir(project.config().parent().unwrap()).unwrap();
    let missing = RuleFile::load(&project.root).unwrap();
    save_rules(
        &project.root,
        &project.trust,
        &missing,
        &[(None, loaded.rules()[0].clone())],
    )
    .unwrap();
    let text = fs::read_to_string(project.config()).unwrap();
    assert!(text.starts_with("{\n  \"watchers\": [\n    {\n"));
    assert_eq!(
        tempest_watchers::load_rules(&project.root, &project.trust).unwrap(),
        &loaded.rules()[..1]
    );
    drop(sample);
}

#[test]
fn the_written_file_parses_to_the_given_rules() {
    let (project, _, loaded) = fixture();
    let mut rules = entries(&loaded);
    rules.remove(1);
    rules[0].1.args = vec!["--flag=a;b".into(), "\"quoted\\\nă".into()];
    rules[0].1.auto_save = true;
    rules[0].1.output_filter = Some(FILTER.into());
    let saved = save_rules(&project.root, &project.trust, &loaded, &rules).unwrap();
    assert_eq!(
        tempest_watchers::load_rules(&project.root, &project.trust).unwrap(),
        vec![rules[0].1.clone()]
    );
    rules[0].1.output_filter = None;
    save_rules(&project.root, &project.trust, &saved, &rules).unwrap();
    assert_eq!(
        RuleFile::load(&project.root).unwrap().rules(),
        &[rules[0].1.clone()]
    );
}

#[test]
fn comments_in_an_edited_list_and_after_the_last_rule_survive() {
    let project = Project::new();
    fs::write(
        project.config(),
        r#"{
  "watchers": [
    {"name":"first", "files":[/* input */ "*.ts" /* keep */], "program":"tool"}, // existing rule
  ]
}"#,
    )
    .unwrap();
    let loaded = RuleFile::load(&project.root).unwrap();
    let mut rules = entries(&loaded);
    rules[0].1.files = vec!["*.scss".into(), "*.css".into()];
    let mut added = rules[0].1.clone();
    added.name = "second".into();
    rules.push((None, added));
    save_rules(&project.root, &project.trust, &loaded, &rules).unwrap();
    let source = fs::read_to_string(project.config()).unwrap();
    assert!(source.contains(r#"[/* input */ "*.scss", /* keep */ "*.css"]"#));
    assert!(source.contains("// existing rule\n    {\n      \"name\": \"second\""));
}

#[test]
fn crlf_line_endings_are_kept() {
    let (project, source, _) = fixture();
    fs::write(project.config(), source.replace('\n', "\r\n")).unwrap();
    let loaded = RuleFile::load(&project.root).unwrap();
    let mut rules = entries(&loaded);
    let mut added = loaded.rules()[0].clone();
    added.name = "third".into();
    rules.push((None, added));
    save_rules(&project.root, &project.trust, &loaded, &rules).unwrap();
    let text = fs::read_to_string(project.config()).unwrap();
    assert!(text.contains("\r\n"));
    assert!(!text.replace("\r\n", "").contains('\n'));
}

#[test]
fn a_stale_load_is_refused() {
    let (project, source, loaded) = fixture();
    let changed = format!("// edited elsewhere\n{source}");
    fs::write(project.config(), &changed).unwrap();
    let error = save_rules(&project.root, &project.trust, &loaded, &entries(&loaded))
        .err()
        .unwrap();
    assert!(error.to_string().contains("changed on disk"));
    assert_eq!(fs::read_to_string(project.config()).unwrap(), changed);
}

#[test]
fn a_configuration_read_from_an_untrusted_project_cannot_be_saved() {
    let (project, _, loaded) = fixture();
    let trust = TrustStore::load(project.root.join("empty-trust"));
    assert_eq!(
        RuleFile::load(&project.root).unwrap().rules(),
        loaded.rules()
    );
    assert!(matches!(
        save_rules(&project.root, &trust, &loaded, &entries(&loaded)),
        Err(tempest_watchers::WatchersError::Untrusted)
    ));
}

#[test]
fn a_symlinked_root_saves_the_same_file_and_reports_relative_errors() {
    let (project, source, _) = fixture();
    let link = project.root.with_file_name("linked-project");
    symlink(&project.root, &link).unwrap();
    let loaded = RuleFile::load(&link).unwrap();
    let mut rules = entries(&loaded);
    rules[0].1.name = "changed".into();
    save_rules(&link, &project.trust, &loaded, &rules).unwrap();
    assert_eq!(
        fs::read_to_string(project.config()).unwrap(),
        source.replacen("\"first\"", "\"changed\"", 1)
    );
    fs::write(project.config(), "{\n  \"watchers\": +\n}").unwrap();
    let error = RuleFile::load(&link).err().unwrap().to_string();
    assert!(error.starts_with(".tempest/watchers.json:2:"));
}

#[test]
fn configuration_reads_reject_oversized_files() {
    let project = Project::new();
    let source = format!("{{\"watchers\":[]}}{}", " ".repeat(2 * 1024 * 1024));
    fs::write(project.config(), source).unwrap();
    assert!(
        RuleFile::load(&project.root)
            .err()
            .is_some_and(|error| error.to_string().contains("too large")),
        "Settings read an oversized watcher configuration"
    );
    let (_, feed) = mpsc::channel();
    assert!(
        Watchers::with_events(&project.root, &project.trust, OsStr::new("/bin"), feed)
            .err()
            .is_some_and(|error| error.to_string().contains("too large")),
        "the engine read an oversized watcher configuration"
    );
}

#[test]
fn a_contended_configuration_save_returns_a_retry_error_without_waiting() {
    let (project, source, loaded) = fixture();
    let lock = fs::File::open(&project.root).unwrap();
    lock.lock().unwrap();
    let mut rules = entries(&loaded);
    rules[0].1.name = "renamed".into();
    let (finished, result) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let saved = save_rules(&project.root, &project.trust, &loaded, &rules);
            let _ = finished.send(saved.map(|_| ()));
        });
        let contested = result.recv_timeout(Duration::from_secs(1));
        lock.unlock().unwrap();
        let error = contested
            .expect("save waited for the configuration lock")
            .unwrap_err();
        assert!(error.to_string().contains("Try Apply again"));
    });
    assert_eq!(fs::read_to_string(project.config()).unwrap(), source);
    save_rules(&project.root, &project.trust, &loaded, &rules).unwrap();
}
