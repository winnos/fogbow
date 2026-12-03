use std::{
    fs,
    os::unix::fs::PermissionsExt,
    time::{Duration, SystemTime},
};

use gpui::TestAppContext;
use tempest_npm::{Lockfile, advisories::Store};
use tempest_project::TrustStore;

use crate::{
    actions::CheckDependencyVulnerabilities,
    npm_hints_tests::{Fixture, MANIFEST},
    refactor_test_support::Workbench,
    state::{actions::ActionId, git_log::date_label, npm_hints},
};

const FINDINGS: &str = "/bin/cat audit-report.json\nexit 1";

fn project(cx: &mut TestAppContext, trusted: bool, response: &str) -> (Fixture, Workbench) {
    cx.executor().allow_parking();
    let fixture = Fixture::new();
    let trust_dir = fixture.temp.path().join("trust");
    if trusted {
        TrustStore::load(&trust_dir).trust(&fixture.root).unwrap();
    }
    let bin = fixture.temp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let npm = bin.join("npm");
    fs::write(
        &npm,
        format!(
            "#!/bin/sh\n[ \"$#\" = 2 ] && [ \"$1\" = audit ] && [ \"$2\" = --json ] || exit 91\nprintf '%s\\n' \"$$\" > audit-called\n{response}\n"
        ),
    )
    .unwrap();
    fs::set_permissions(npm, fs::Permissions::from_mode(0o700)).unwrap();
    let mut work = fixture.workbench(cx);
    work.update(|view, _, cx| {
        view.lsp_environment.path = bin.into_os_string();
        view.begin_folder_trust(trust_dir, cx);
    });
    if !trusted {
        work.until("folder trust prompt did not open", |work| {
            work.read(|view, _| view.trust_dialog_visible())
        });
        work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    }
    work.until("folder trust did not settle", |work| {
        work.read(|view, _| view.server_trust() == Some(trusted))
    });
    (fixture, work)
}

fn action_enabled(work: &Workbench) -> bool {
    work.read(|view, _| {
        ActionId::CheckDependencyVulnerabilities
            .spec()
            .enabled(&view.action_context(), true)
    })
}

fn prompt(work: &mut Workbench) {
    assert!(action_enabled(work));
    work.visual.dispatch_action(CheckDependencyVulnerabilities);
    work.settle();
    assert!(!action_enabled(work));
}

fn run(work: &mut Workbench, cx: &TestAppContext) {
    prompt(work);
    cx.simulate_prompt_answer("Run");
    work.settle();
}

fn wait_for_summary(work: &mut Workbench, title: &str) {
    work.until(title, |work| {
        work.read(|view, _| {
            view.dialog
                .as_ref()
                .is_some_and(|dialog| dialog.title == title)
        })
    });
}

#[gpui::test]
fn the_action_is_disabled_when_untrusted(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, false, FINDINGS);
    assert!(!action_enabled(&work));
    work.visual.dispatch_action(CheckDependencyVulnerabilities);
    work.settle();
    assert!(cx.pending_prompt().is_none());
    assert!(!fixture.root.join("audit-called").exists());
}

#[gpui::test]
fn the_notice_names_the_registry_contact(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, true, FINDINGS);
    work.open(&fixture.root.join("audit-report.json"));
    prompt(&mut work);
    let (title, detail) = cx.pending_prompt().unwrap();
    assert_eq!(title, "Check Dependencies for Vulnerabilities");
    assert!(detail.contains("contacts the configured registry"));
    assert!(detail.contains("for package.json"));
    assert!(!detail.contains(fixture.root.to_str().unwrap()));
    cx.simulate_prompt_answer("Cancel");
    work.settle();
}

#[gpui::test]
fn cancel_runs_nothing(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, true, FINDINGS);
    prompt(&mut work);
    cx.simulate_prompt_answer("Cancel");
    work.settle();
    assert!(action_enabled(&work));
    assert!(!fixture.root.join("audit-called").exists());
    assert!(!fixture.sources.cache_dir.join("advisories").exists());
}

#[gpui::test]
fn a_finished_check_stores_direct_advisories(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, true, FINDINGS);
    let mut raw: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture.root.join("audit-report.json")).unwrap())
            .unwrap();
    raw["vulnerabilities"]["transitive"] = serde_json::json!({
        "isDirect": false,
        "effects": ["react"],
        "via": [{"source": 900003, "title": "Fixture advisory", "severity": "low", "range": "*"}]
    });
    fs::write(fixture.root.join("audit-report.json"), raw.to_string()).unwrap();
    work.update(|view, _, cx| view.set_power_save(true, cx));
    run(&mut work, cx);
    wait_for_summary(&mut work, "Dependency check complete");
    let lockfile = Lockfile::for_audit(&fixture.root, &fixture.root).unwrap();
    let report = Store::new(&fixture.sources.cache_dir)
        .load(
            &fixture.root.join("package.json"),
            &lockfile,
            std::time::SystemTime::now(),
        )
        .unwrap();
    let mut advisories = report.advisories;
    advisories.sort_by(|a, b| a.id.cmp(&b.id));
    let expected: Vec<tempest_npm::advisories::Advisory> = serde_json::from_str(include_str!(
        "../../../fixtures/npm-hints-sample/cached-advisories.json"
    ))
    .unwrap();
    assert_eq!(advisories, expected);
    assert_eq!(
        work.read(|view, _| view.dialog.as_ref().unwrap().body.clone()),
        "2 declared dependencies have advisories."
    );
}

#[gpui::test]
fn hover_gains_the_candidate_after_a_check(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, true, FINDINGS);
    let before = react_hover(&fixture);
    assert!(before.iter().any(|line| line == "Latest: 19.1.0"));
    assert!(
        before
            .iter()
            .all(|line| !line.contains(npm_hints::LAST_CHECK))
    );

    run(&mut work, cx);
    wait_for_summary(&mut work, "Dependency check complete");
    let lockfile = Lockfile::for_audit(&fixture.root, &fixture.root).unwrap();
    let report = Store::new(&fixture.sources.cache_dir)
        .load(
            &fixture.root.join("package.json"),
            &lockfile,
            SystemTime::now(),
        )
        .unwrap();
    let seconds = report
        .checked_at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let date = date_label(i64::try_from(seconds).unwrap());
    let after = react_hover(&fixture);
    assert!(after.contains(&format!(
        "Candidate 18.3.1 · no advisories in the last check ({date})"
    )));
}

fn react_hover(fixture: &Fixture) -> Vec<String> {
    let hints = fixture.hints(MANIFEST);
    let react = hints.iter().find(|hint| hint.name == "react").unwrap();
    npm_hints::hover(react, SystemTime::now())
        .contents
        .into_iter()
        .map(|markup| markup.text)
        .collect()
}

#[gpui::test]
fn an_audit_error_is_reported_and_stores_nothing(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, true, "printf 'invalid output'; exit 3");
    run(&mut work, cx);
    wait_for_summary(&mut work, "Dependency check failed");
    let body = work.read(|view, _| view.dialog.as_ref().unwrap().body.clone());
    assert!(
        body.contains("Package manager exited with code 3"),
        "{body}"
    );
    assert!(!fixture.sources.cache_dir.join("advisories").exists());
}

#[gpui::test]
fn the_check_runs_in_the_active_workspace_package(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, true, FINDINGS);
    let nested = fixture.root.join("packages/child");
    fs::create_dir_all(&nested).unwrap();
    for file in ["package.json", "audit-report.json"] {
        fs::copy(fixture.root.join(file), nested.join(file)).unwrap();
    }
    work.open(&nested.join("package.json"));
    run(&mut work, cx);
    wait_for_summary(&mut work, "Dependency check complete");
    assert!(nested.join("audit-called").exists());
    assert!(!fixture.root.join("audit-called").exists());
    let lockfile = Lockfile::for_audit(&fixture.root, &nested).unwrap();
    assert!(
        Store::new(&fixture.sources.cache_dir)
            .load(
                &nested.join("package.json"),
                &lockfile,
                std::time::SystemTime::now(),
            )
            .is_some()
    );
}

fn running(cx: &mut TestAppContext) -> (Fixture, Workbench, libc::pid_t) {
    let (fixture, mut work) = project(cx, true, "exec /bin/sleep 60");
    run(&mut work, cx);
    let marker = fixture.root.join("audit-called");
    work.until("the fixture package manager did not start", |_| {
        fs::read_to_string(&marker).is_ok_and(|text| text.ends_with('\n'))
    });
    let group = fs::read_to_string(marker).unwrap().trim().parse().unwrap();
    assert!(!action_enabled(&work));
    (fixture, work, group)
}

fn group_exited(group: libc::pid_t) -> bool {
    // SAFETY: signal 0 only checks whether the fixture process group exists.
    (unsafe { libc::killpg(group, 0) }) == -1
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[gpui::test]
fn quit_cancels_a_running_check(cx: &mut TestAppContext) {
    let (fixture, mut work, group) = running(cx);
    let exits = work.update(|view, _, cx| view.kill_child_processes(cx));
    assert!(!exits.is_empty());
    crate::project_switch::block_on_exits(exits, Duration::from_secs(3));
    assert!(group_exited(group));
    assert!(!fixture.sources.cache_dir.join("advisories").exists());
}

#[gpui::test]
fn project_switch_cancels_a_running_check(cx: &mut TestAppContext) {
    let (fixture, mut work, group) = running(cx);
    let incoming = tempfile::tempdir().unwrap();
    work.update(|view, window, cx| {
        crate::project_switch::install(
            fixture.temp.path().join("switch-settings"),
            &fixture.root,
            |_| {},
            cx,
        );
        view.request_project_switch(incoming.path().into(), window, cx);
    });
    work.until("the project switch left an audit process running", |_| {
        group_exited(group)
    });
    assert!(!fixture.sources.cache_dir.join("advisories").exists());
}

#[gpui::test]
fn the_action_uses_the_cached_root_listing_and_rechecks_on_confirmation(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, true, FINDINGS);
    work.open(&fixture.root.join("audit-report.json"));
    work.until("root listing did not load", |work| {
        work.read(|view, cx| view.project.as_ref().unwrap().read(cx).state.root_loaded())
    });
    assert!(action_enabled(&work));

    let manifest = fixture.root.join("package.json");
    let moved = fixture.temp.path().join("package.json");
    // Keep the project listing stable while the filesystem target changes.
    let enabled = work.update(|view, _, _| {
        fs::rename(&manifest, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &manifest).unwrap();
        view.action_context().can_check_dependency_vulnerabilities
    });
    assert!(
        enabled,
        "the cached root listing should still enable the action"
    );
    work.visual.dispatch_action(CheckDependencyVulnerabilities);
    work.settle();
    assert!(cx.pending_prompt().is_none());
    assert!(!fixture.root.join("audit-called").exists());
}

#[gpui::test]
fn retargeting_an_audited_alias_clears_its_candidate(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, true, FINDINGS);
    let audited = MANIFEST.replace("npm:react@^18", "npm:lodash@~4.17.20");
    fs::write(fixture.root.join("package.json"), &audited).unwrap();
    let lockfile = fixture.root.join("package-lock.json");
    let lock = fs::read_to_string(&lockfile)
        .unwrap()
        .replace("npm:react@^18", "npm:lodash@~4.17.20")
        .replace(
            r#""node_modules/react-compat": { "name": "react", "version": "18.2.0" }"#,
            r#""node_modules/react-compat": { "name": "lodash", "version": "4.17.20" }"#,
        );
    fs::write(lockfile, lock).unwrap();
    fs::write(
        fixture.root.join("audit-report.json"),
        r#"{"advisories":{"1":{
            "module_name":"lodash","title":"Fixture advisory","severity":"high",
            "vulnerable_versions":"<4.17.21",
            "findings":[{"version":"4.17.20","paths":["react-compat"]}]
        }}}"#,
    )
    .unwrap();
    run(&mut work, cx);
    wait_for_summary(&mut work, "Dependency check complete");

    let before = fixture.hints(&audited);
    let alias = before
        .iter()
        .find(|hint| hint.name == "react-compat")
        .unwrap();
    assert_eq!(alias.safe.as_deref(), Some("5.0.0"));
    let after = fixture.hints(MANIFEST);
    let alias = after
        .iter()
        .find(|hint| hint.name == "react-compat")
        .unwrap();
    assert_eq!(alias.latest.as_deref(), Some("19.1.0"));
    assert_eq!(alias.safe, None, "the audit covered lodash");
    assert_eq!(alias.advisory_checked_at, None);
}

#[gpui::test]
fn an_ignored_root_manifest_enables_the_audit_from_an_unrelated_file(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, true, FINDINGS);
    fs::write(fixture.root.join(".gitignore"), "/package.json\n").unwrap();
    work.open(&fixture.root.join("audit-report.json"));
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.handle_watch_event(Ok(tempest_project::ProjectEvent::Rescan), cx);
        });
    });
    work.until("the ignored manifest was not pruned", |work| {
        work.read(|view, cx| {
            let tree = view.project.as_ref().unwrap().read(cx);
            tree.state.root_loaded()
                && tree.is_ignored(&fixture.root.join("package.json"), false)
                && tree
                    .state
                    .key_for_path(&fixture.root.join("package.json"))
                    .is_none()
        })
    });
    assert!(
        action_enabled(&work),
        "ignoring a manifest disabled the audit"
    );
    prompt(&mut work);
    assert!(cx.pending_prompt().is_some());
    cx.simulate_prompt_answer("Cancel");
}

#[gpui::test]
fn an_audit_hit_for_a_different_package_is_not_cached_for_an_alias(cx: &mut TestAppContext) {
    let (fixture, mut work) = project(cx, true, FINDINGS);
    let audited = MANIFEST.replace("npm:react@^18", "npm:lodash@~4.17.20");
    let manifest = fixture.root.join("package.json");
    fs::write(&manifest, &audited).unwrap();
    fs::write(
        fixture.root.join("audit-report.json"),
        r#"{"advisories":{"1":{
            "module_name":"react","title":"Fixture advisory","severity":"high",
            "vulnerable_versions":"<18.3.1",
            "findings":[{"version":"18.2.0","paths":["react-compat"]}]
        }}}"#,
    )
    .unwrap();
    run(&mut work, cx);
    wait_for_summary(&mut work, "Dependency check complete");
    let lockfile = Lockfile::for_audit(&fixture.root, &fixture.root).unwrap();
    let report = Store::new(&fixture.sources.cache_dir)
        .load(&manifest, &lockfile, SystemTime::now())
        .unwrap();
    assert!(report.advisories.is_empty(), "{:?}", report.advisories);
    let hints = fixture.hints(&audited);
    let alias = hints
        .iter()
        .find(|hint| hint.name == "react-compat")
        .unwrap();
    assert_eq!(alias.safe, None);
    assert_eq!(alias.advisory_checked_at, None);
}
