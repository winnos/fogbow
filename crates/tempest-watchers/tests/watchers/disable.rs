use super::*;
use tempest_watchers::Failure;

fn expect_disabled(watchers: &Watchers, expected: Failure) {
    match receive(watchers) {
        WatcherEvent::Disabled { rule, failure } => {
            assert_eq!(rule, "check");
            assert_eq!(failure, expected);
        }
        other => panic!("expected check to be disabled, got {other:?}"),
    }
    assert_eq!(watchers.disabled(), ["check"]);
}

#[test]
fn missing_program_disables_the_rule() {
    let project = Project::new();
    project.rule("");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    expect_disabled(&watchers, Failure::ProgramNotFound);
}

#[test]
fn missing_cwd_disables_the_rule() {
    let project = Project::new();
    project.rule(r#""cwd":"$ProjectRoot$/missing","#);
    project.tool("exit 0");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    expect_disabled(&watchers, Failure::BadCwd(project.root.join("missing")));
}

#[test]
fn unresolved_macro_disables_the_rule() {
    let project = Project::new();
    project.rule(r#""cwd":"$Missing$","#);
    project.tool("exit 0");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    expect_disabled(&watchers, Failure::UnresolvedMacro("$Missing$".into()));
}

#[test]
fn non_zero_exit_reports_finished_and_keeps_the_rule_enabled() {
    let project = Project::new();
    project.rule(&filter(FILTER));
    project.tool("printf 'check.ts:3:4: bad value\\n' >&2\nexit 7");
    let file = project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    for contents in ["first edit", "second edit"] {
        fs::write(&file, contents).unwrap();
        changes(&tx, &["check.ts"]);
        assert_eq!(started(&watchers), None);
        assert_eq!(
            finished(&watchers),
            (
                Some(ExitStatus::Code(7)),
                vec![Problem {
                    path: file.clone(),
                    line: 3,
                    column: Some(4),
                    message: "bad value".into(),
                }]
            )
        );
        assert!(watchers.disabled().is_empty());
    }
}

#[test]
fn disabled_rule_does_not_run_on_later_changes() {
    let project = Project::new();
    project.rule("");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    expect_disabled(&watchers, Failure::ProgramNotFound);
    project.tool("exit 0");
    project.file("another.ts", "");
    changes(&tx, &["another.ts"]);
    assert_quiet(&watchers);
}

#[test]
fn enable_clears_the_disabled_state() {
    let project = Project::new();
    project.rule("");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    expect_disabled(&watchers, Failure::ProgramNotFound);
    project.tool("exit 0");
    watchers.enable("check");
    assert!(watchers.disabled().is_empty());
    changes(&tx, &["check.ts"]);
    successful_run(&watchers);
}

#[test]
fn editing_the_rule_clears_the_disabled_state() {
    let project = Project::new();
    project.rules(&rule("check", "nonexistent", ""));
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    expect_disabled(&watchers, Failure::ProgramNotFound);
    project.tool("exit 0");
    project.rule("");
    changes(&tx, &[".tempest/watchers.json", "check.ts"]);
    assert!(matches!(
        receive(&watchers),
        WatcherEvent::RulesReloaded(Ok(1))
    ));
    assert!(watchers.disabled().is_empty());
    successful_run(&watchers);
}

#[test]
fn editing_another_rule_does_not_clear_it() {
    let project = Project::new();
    let check = rule("check", "tool", "");
    let other = rule("other", "tool", r#""enabled": false,"#);
    project.rules(&format!("{check},{other}"));
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    expect_disabled(&watchers, Failure::ProgramNotFound);
    project.tool("exit 0");
    let other = rule("other", "different-tool", r#""enabled": false,"#);
    project.rules(&format!("{check},{other}"));
    tx.send(ProjectEvent::Rescan).unwrap();
    assert!(matches!(
        receive(&watchers),
        WatcherEvent::RulesReloaded(Ok(2))
    ));
    assert_eq!(watchers.disabled(), ["check"]);
    changes(&tx, &["check.ts"]);
    assert_quiet(&watchers);
}

#[test]
fn new_watchers_instance_starts_with_nothing_disabled() {
    let project = Project::new();
    project.rule("");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    expect_disabled(&watchers, Failure::ProgramNotFound);
    drop(watchers);
    project.tool("exit 0");
    let (fresh, tx) = project.watch();
    assert!(fresh.disabled().is_empty());
    changes(&tx, &["check.ts"]);
    successful_run(&fresh);
}

#[test]
fn disable_writes_nothing_to_watchers_json() {
    let project = Project::new();
    project.rule("");
    project.tool("exit 0");
    fs::write(
        project.root.join("bin/tool"),
        "#!/nonexistent/tempest-watcher-interpreter\n",
    )
    .unwrap();
    let before = fs::read(project.config()).unwrap();
    let modified = project.config().metadata().unwrap().modified().unwrap();
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    assert!(
        matches!(receive(&watchers), WatcherEvent::Disabled { rule, failure: Failure::Spawn(_) } if rule == "check")
    );
    assert_eq!(watchers.disabled(), ["check"]);
    assert_eq!(fs::read(project.config()).unwrap(), before);
    assert_eq!(
        project.config().metadata().unwrap().modified().unwrap(),
        modified
    );
}

#[test]
fn reload_with_a_syntax_error_keeps_the_previous_rules() {
    let project = Project::new();
    project.rule("");
    project.tool("exit 0");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    fs::write(project.config(), "{\"watchers\":[").unwrap();
    changes(&tx, &[".tempest/watchers.json"]);
    assert!(
        matches!(receive(&watchers), WatcherEvent::RulesReloaded(Err(error)) if Path::new(&error.file) == project.config())
    );
    changes(&tx, &["check.ts"]);
    successful_run(&watchers);
}
