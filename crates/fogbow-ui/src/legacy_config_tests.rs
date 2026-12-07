use std::fs;

use fogbow_project::{ChangeKind, ProjectChange, ProjectEvent};
use gpui::TestAppContext;

use crate::{refactor_test_support::Workbench, state::trust::FolderTrust};

#[gpui::test]
fn legacy_config_scope_changes_reload_the_registry(cx: &mut TestAppContext) {
    const SCOPES: &str = ".tempest/scopes.json";
    let project = tempfile::tempdir().unwrap();
    let file = project.path().join(SCOPES);
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(
        &file,
        r#"{"scopes":[{"name":"Source","pattern":"src/**"}]}"#,
    )
    .unwrap();
    let mut work = Workbench::new(project.path(), cx);
    work.read(|view, _| assert_eq!(view.scopes.users[0].scope.name, "Source"));

    fs::write(
        file,
        r#"{"scopes":[{"name":"Scripts","pattern":"scripts/**"}]}"#,
    )
    .unwrap();
    work.update(|view, _, cx| view.scopes_file_changed(&[changed(SCOPES)], cx));
    work.settle();
    work.read(|view, _| assert_eq!(view.scopes.users[0].scope.name, "Scripts"));
}

#[gpui::test]
fn legacy_config_watcher_changes_reload_and_report_the_source(cx: &mut TestAppContext) {
    const WATCHERS: &str = ".tempest/watchers.json";
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    let file = root.join(WATCHERS);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, r#"{"watchers":[]}"#).unwrap();
    cx.executor().allow_parking();
    let mut work = Workbench::new(&root, cx);
    work.update(|view, _, cx| {
        let (trust, result) = FolderTrust::load(root, dir.path().join("support")).persist();
        result.unwrap();
        view.folder_trust = Some(trust);
        cx.notify();
    });
    work.until("the trusted listener did not start", |work| {
        work.read(|view, _| view.file_watchers.session_started_for_test())
    });

    fs::write(
        &file,
        r#"{"watchers":[{"name":"Check","program":"/usr/bin/true","files":["src/**"]}]}"#,
    )
    .unwrap();
    work.update(|view, _, _| {
        view.file_watchers_project_event(ProjectEvent::Changes(vec![changed(WATCHERS)]))
    });
    work.until("the legacy watcher rule did not load", |work| {
        work.read(|view, _| {
            view.file_watchers
                .state
                .rules
                .iter()
                .any(|rule| rule.name == "Check")
        })
    });

    fs::write(file, "{").unwrap();
    work.update(|view, _, _| {
        view.file_watchers_project_event(ProjectEvent::Changes(vec![changed(WATCHERS)]))
    });
    work.until("the watcher error did not name the legacy file", |work| {
        work.read(|view, _| {
            view.file_watchers
                .state
                .config_error
                .as_deref()
                .is_some_and(|error| error.starts_with(".tempest/watchers.json:"))
        })
    });
}

fn changed(path: &str) -> ProjectChange {
    ProjectChange {
        path: path.into(),
        kind: ChangeKind::Changed,
    }
}
