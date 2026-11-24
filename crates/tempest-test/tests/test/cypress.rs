use std::{fs, path::Path};

use tempest_test::{Scope, TestEvent};

use super::run::{CypressSleeper, Fixture, until_completed};

const DUAL_CONFIG: &str = "module.exports = defineConfig({ e2e: {}, component: {} });";
const E2E: &str = "cypress/e2e/nested/page.cy.ts";
const COMPONENT: &str = "src/Button.cy.jsx";

fn spec(fixture: &Fixture, relative: &str) -> std::path::PathBuf {
    let path = fixture.package.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "it('passes', () => {});").unwrap();
    path
}

fn config(fixture: &Fixture, extension: &str, source: &str) {
    fs::write(
        fixture.package.join(format!("cypress.config.{extension}")),
        source,
    )
    .unwrap();
}

fn check(fixture: &Fixture, scope: Scope, expected: &[(&str, Option<&Path>)]) {
    let running = fixture.start(scope);
    let events = until_completed(&running);
    assert!(
        matches!(
            events.last(),
            Some(TestEvent::Completed {
                code: Some(0),
                report: Some(_),
                signal: None
            })
        ),
        "{events:?}"
    );
    let log = fixture.scratch.join("cypress.args");
    if expected.is_empty() {
        assert!(!log.exists(), "Unexpected Cypress invocation");
        return;
    }
    let argv = fixture.read("cypress.args");
    let expected: Vec<_> = expected
        .iter()
        .flat_map(|(mode, file)| [*mode, file.and_then(Path::to_str).unwrap_or("")])
        .collect();
    assert_eq!(argv.lines().collect::<Vec<_>>(), expected);
    fixture.assert_cypress_exited();
    fs::remove_file(log).unwrap();
    fs::remove_file(fixture.scratch.join("cypress.pids")).unwrap();
}

#[test]
fn cypress_all_runs_detected_modes_in_e2e_first_order() {
    let fixture = Fixture::cypress();
    config(&fixture, "js", DUAL_CONFIG);
    spec(&fixture, COMPONENT);
    spec(&fixture, E2E);
    check(
        &fixture,
        Scope::All,
        &[("--e2e", None), ("--component", None)],
    );
}

#[test]
fn cypress_all_skips_declared_modes_without_specs_and_ignores_node_modules() {
    let fixture = Fixture::cypress();
    config(
        &fixture,
        "js",
        "module.exports = { e2e: { specPattern: 'cypress/e2e/**/*.cy.ts' }, component: { specPattern: '**/*.cy.js' } };",
    );
    spec(&fixture, E2E);
    spec(&fixture, "node_modules/dependency/ignored.cy.js");
    check(&fixture, Scope::All, &[("--e2e", None)]);
}

#[test]
fn cypress_all_does_not_complete_successfully_with_no_planned_mode() {
    let fixture = Fixture::cypress();
    config(
        &fixture,
        "js",
        "module.exports = { e2e: { specPattern: 'missing/*.spec.js' } };",
    );
    let result = fixture.run(Scope::All);
    if let Ok(running) = result {
        let events = until_completed(&running);
        assert!(
            !matches!(
                events.last(),
                Some(TestEvent::Completed { code: Some(0), report: Some(report), .. })
                    if report.all_files
            ),
            "{events:?}"
        );
    } else {
        assert_eq!(
            result.err().unwrap().to_string(),
            "No specs matched the declared Cypress modes"
        );
    }
    assert!(!fixture.scratch.join("cypress.args").exists());
}

#[test]
fn cypress_all_keeps_computed_patterns_without_default_named_specs() {
    let fixture = Fixture::cypress();
    config(
        &fixture,
        "cjs",
        "module.exports = { component: { specPattern: getSpecGlobs() } };",
    );
    spec(&fixture, "components/button.spec.js");
    check(&fixture, Scope::All, &[("--component", None)]);
}

#[test]
fn cypress_all_ignores_specs_inside_hidden_directories() {
    let fixture = Fixture::cypress();
    config(
        &fixture,
        "js",
        "module.exports = { e2e: {}, component: { specPattern: '**/*.spec.js' } };",
    );
    spec(&fixture, E2E);
    spec(&fixture, ".git/private/ignored.spec.js");
    spec(&fixture, "nested/.cache/ignored.spec.js");
    check(&fixture, Scope::All, &[("--e2e", None)]);
}

#[test]
fn cypress_all_keeps_literal_modes_when_the_entry_budget_runs_out() {
    let fixture = Fixture::cypress();
    config(
        &fixture,
        "js",
        "module.exports = { component: { specPattern: '**/*.spec.js' } };",
    );
    let sources = fixture.package.join("sources");
    fs::create_dir(&sources).unwrap();
    for index in 0..10_001 {
        fs::File::create(sources.join(format!("file-{index}"))).unwrap();
    }
    check(&fixture, Scope::All, &[("--component", None)]);
}

#[test]
fn cypress_uses_component_only_from_the_first_config() {
    let fixture = Fixture::cypress();
    config(&fixture, "js", DUAL_CONFIG);
    config(&fixture, "ts", "export default { 'component': {} };");
    spec(&fixture, COMPONENT);
    spec(&fixture, E2E);
    check(&fixture, Scope::All, &[("--component", None)]);
}

#[test]
fn cypress_uses_default_patterns_and_e2e_for_overlapping_file_matches() {
    let fixture = Fixture::cypress();
    config(&fixture, "js", DUAL_CONFIG);
    let e2e = spec(&fixture, E2E);
    let component = spec(&fixture, COMPONENT);
    check(&fixture, Scope::File(e2e.clone()), &[("--e2e", Some(&e2e))]);
    check(
        &fixture,
        Scope::Test {
            file: component.clone(),
            names: vec!["passes".into()],
        },
        &[("--component", Some(&component))],
    );
    check(
        &fixture,
        Scope::Failed(vec![
            (component.clone(), Vec::new()),
            (e2e.clone(), Vec::new()),
        ]),
        &[("--component", Some(&component)), ("--e2e", Some(&e2e))],
    );
}

#[test]
fn cypress_reads_literal_string_and_array_patterns_without_evaluating_config() {
    let fixture = Fixture::cypress();
    config(
        &fixture,
        "mjs",
        r#"throw new Error("Tempest must not evaluate this file");
           export default defineConfig({
               e2e: { specPattern: './integration/*.spec.js' },
               component: { 'specPattern': ['ui/**/*.spec.tsx', 'standalone.js'] },
           });"#,
    );
    let e2e = spec(&fixture, "integration/page.spec.js");
    let component = spec(&fixture, "ui/panels/panel.spec.tsx");
    let standalone = spec(&fixture, "standalone.js");
    check(&fixture, Scope::File(e2e.clone()), &[("--e2e", Some(&e2e))]);
    check(
        &fixture,
        Scope::File(component.clone()),
        &[("--component", Some(&component))],
    );
    check(
        &fixture,
        Scope::File(standalone.clone()),
        &[("--component", Some(&standalone))],
    );
    check(
        &fixture,
        Scope::All,
        &[("--e2e", None), ("--component", None)],
    );
}

#[test]
fn cypress_uses_mode_defaults_for_computed_patterns() {
    let fixture = Fixture::cypress();
    config(
        &fixture,
        "cjs",
        "module.exports = { e2e: { specPattern: getE2eGlobs() }, component: { specPattern: [pattern] } };",
    );
    let component = spec(&fixture, COMPONENT);
    spec(&fixture, E2E);
    check(
        &fixture,
        Scope::File(component.clone()),
        &[("--component", Some(&component))],
    );
    check(
        &fixture,
        Scope::All,
        &[("--e2e", None), ("--component", None)],
    );
}

#[test]
fn cypress_uses_e2e_when_the_config_is_computed_oversized_or_unreadable() {
    let fixture = Fixture::cypress();
    spec(&fixture, COMPONENT);
    let path = fixture.package.join("cypress.config.js");
    check(&fixture, Scope::All, &[("--e2e", None)]);
    config(&fixture, "js", "module.exports = build();");
    check(&fixture, Scope::All, &[("--e2e", None)]);
    config(&fixture, "js", "module.exports = { video: false };");
    check(&fixture, Scope::All, &[("--e2e", None)]);
    config(
        &fixture,
        "js",
        &format!(
            "module.exports = {{ component: {{}} }}; /*{}*/",
            " ".repeat(1024 * 1024)
        ),
    );
    check(&fixture, Scope::All, &[("--e2e", None)]);
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(fixture.package.join("missing-config"), path).unwrap();
    check(&fixture, Scope::All, &[("--e2e", None)]);
}

#[test]
fn cypress_cancelling_e2e_kills_the_descendant_and_does_not_start_component() {
    let fixture = Fixture::cypress();
    config(&fixture, "js", DUAL_CONFIG);
    spec(&fixture, COMPONENT);
    spec(&fixture, E2E);
    let sleeper = CypressSleeper::new(&fixture);
    let running = fixture.start(Scope::All);
    let pid = sleeper.wait_for_pid();
    assert!(running.killer().kill());
    let events = until_completed(&running);
    assert!(
        matches!(
            events.last(),
            Some(TestEvent::Completed {
                code: None,
                signal: Some(_),
                ..
            })
        ),
        "{events:?}"
    );
    sleeper.assert_gone(pid);
    assert_eq!(fixture.read("cypress.args"), "--e2e\n\n");
    fixture.assert_cypress_exited();
}
