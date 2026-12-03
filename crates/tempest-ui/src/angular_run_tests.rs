use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

use gpui::TestAppContext;
use tempest_run::{Target, load_configurations};

use crate::{
    npm_scripts::TRUST_NOTICE,
    refactor_test_support::Workbench,
    state::{
        menu::Row,
        run_configs::{Invalid, Selection},
        run_dialog::{Dialog, Field},
        trust::FolderTrust,
    },
};

const ANGULAR: &str = include_str!("../../../fixtures/angular-sample/angular.json");
const LABEL: &str = "ng: app:build";
const LOCAL: &str = "node_modules/.bin/ng";

fn write_angular(root: &Path) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("angular.json"), ANGULAR).unwrap();
}

fn workspace(root: &Path, name: &str) -> PathBuf {
    let package = root.join("apps").join(name);
    write_angular(&package);
    fs::write(root.join("package.json"), r#"{"workspaces":["apps/*"]}"#).unwrap();
    fs::write(package.join("package.json"), r#"{"name":"ui"}"#).unwrap();
    package
}

fn install_cli(dir: &Path) {
    let program = dir.join(LOCAL);
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::write(
        &program,
        "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$@\" > invocation\n",
    )
    .unwrap();
    fs::set_permissions(program, fs::Permissions::from_mode(0o700)).unwrap();
}

fn open(root: &Path, support: &Path, trusted: bool, cx: &mut TestAppContext) -> Workbench {
    cx.executor().allow_parking();
    let mut work = Workbench::new(root, cx);
    if trusted {
        work.update(|view, _, cx| {
            let (trust, result) = FolderTrust::load(root.to_owned(), support.to_owned()).persist();
            result.unwrap();
            view.folder_trust = Some(trust);
            view.run_environment = Some("/usr/bin:/bin".into());
            cx.notify();
        });
    }
    work.until("Angular targets did not load at project open", |work| {
        work.read(|view, _| view.run_config_load.is_none() && view.angular_targets.len() == 4)
    });
    work
}

fn show_selector(work: &mut Workbench) {
    work.update(|view, _, cx| view.toggle_run_menu(cx));
    assert!(work.read(|view, _| view.run_menu_target));
}

fn rows(work: &Workbench) -> Vec<Row> {
    work.read(|view, _| view.menu.as_ref().unwrap().state.levels[0].rows.clone())
}

fn pick(work: &mut Workbench, label: &str) {
    if !work.read(|view, _| view.run_menu_target) {
        show_selector(work);
    }
    work.update(|view, window, cx| {
        let level = &mut view.menu.as_mut().unwrap().state;
        let index = level.levels[0]
            .rows
            .iter()
            .position(|row| row.title() == label)
            .unwrap();
        let effect = level.activate(0, index);
        view.menu_effect(effect, window, cx);
    });
}

#[gpui::test]
fn the_selector_lists_detected_targets_after_temporaries(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    write_angular(&root);
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    work.update(|view, _, _| {
        view.run_configs.record_temporary(
            "Scratch",
            Target::Command {
                line: "/usr/bin/true".into(),
                cwd: view.canonical_file_operation_root.clone().unwrap(),
            },
        );
    });
    show_selector(&mut work);
    let rows = rows(&work);
    assert_eq!(
        rows.iter()
            .filter(|row| row.configuration.is_some())
            .map(Row::title)
            .collect::<Vec<_>>(),
        [
            "Scratch",
            LABEL,
            "ng: app:serve",
            "ng: app:test",
            "ng: ui-lib:build"
        ]
    );
}

#[gpui::test]
fn a_saved_target_is_not_listed_twice(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    write_angular(&root);
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    pick(&mut work, LABEL);
    work.update(|view, _, cx| view.save_selected_configuration(cx));
    show_selector(&mut work);
    assert_eq!(
        rows(&work)
            .iter()
            .filter(|row| row.title() == LABEL)
            .count(),
        1
    );
    assert!(work.read(|view, _| view.run_configs.temporary.is_empty()));
}

#[gpui::test]
fn picking_a_target_makes_it_the_temporary_selection(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    write_angular(&root);
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    pick(&mut work, LABEL);
    work.read(|view, _| {
        assert_eq!(view.run_configs.selected, Some(Selection::Temporary(0)));
        assert_eq!(view.run_configs.selected().unwrap().name, LABEL);
        assert!(view.runs.model.entries().is_empty());
    });
    assert!(!root.join(tempest_run::CONFIG_PATH).exists());
}

#[gpui::test]
fn the_command_line_uses_the_local_ng_and_never_npx(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    write_angular(&root);
    install_cli(&root);
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    pick(&mut work, LABEL);
    work.read(|view, _| {
        let entry = view.run_configs.selected().unwrap();
        assert_eq!(
            entry.target,
            Target::Command {
                line: "node_modules/.bin/ng run app:build".to_owned(),
                cwd: root.canonicalize().unwrap(),
            }
        );
        assert!(view.configuration_problem(entry).is_none());
    });
}

#[gpui::test]
fn a_hoisted_ng_is_found_from_a_package_directory(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    let package = workspace(&root, "ui");
    install_cli(&root);
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    pick(&mut work, LABEL);
    work.read(|view, _| {
        let entry = view.run_configs.selected().unwrap();
        assert_eq!(
            entry.target,
            Target::Command {
                line: "../../node_modules/.bin/ng run app:build".to_owned(),
                cwd: package.canonicalize().unwrap(),
            }
        );
        assert!(view.configuration_problem(entry).is_none());
    });
}

#[gpui::test]
fn a_hoisted_ng_under_a_root_with_spaces_runs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Angular root with spaces");
    let package = workspace(&root, "ui package");
    install_cli(&root);
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    pick(&mut work, LABEL);
    work.update(|view, window, cx| view.run_selected(window, cx));
    work.until(
        "hoisted CLI did not run from the workspace directory",
        |work| {
            work.read(|view, _| {
                view.runs.model.current().is_some_and(|run| {
                    run.state
                        == crate::state::runs::State::Exited(tempest_process::ExitStatus::Code(0))
                })
            })
        },
    );
    assert_eq!(
        fs::read_to_string(package.join("invocation")).unwrap(),
        format!(
            "{}\nrun\napp:build\n",
            package.canonicalize().unwrap().display()
        )
    );
}

#[gpui::test]
fn a_missing_ng_is_a_configuration_problem_with_the_hint(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    write_angular(&root);
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    show_selector(&mut work);
    let rows = rows(&work);
    let row = rows.iter().find(|row| row.title() == LABEL).unwrap();
    assert!(row.enabled);
    assert_eq!(row.annotation, Some("CLI missing"));
    assert_eq!(row.disabled_reason, Some(Invalid::AngularCli.message()));
    assert!(
        row.disabled_reason
            .unwrap()
            .contains("npm i -D @angular/cli")
    );
    pick(&mut work, LABEL);
    work.read(|view, _| {
        assert_eq!(view.run_config_error, Some(Invalid::AngularCli));
        assert!(!view.action_context().can_run_selected);
    });
}

#[gpui::test]
fn untrusted_rows_carry_the_trust_notice(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    write_angular(&root);
    let mut work = open(&root, &dir.path().join("support"), false, cx);
    show_selector(&mut work);
    let rows = rows(&work);
    let angular: Vec<_> = rows
        .iter()
        .filter(|row| row.title().starts_with("ng: "))
        .collect();
    assert_eq!(angular.len(), 4);
    assert!(
        angular
            .iter()
            .all(|row| !row.enabled && row.disabled_reason == Some(TRUST_NOTICE))
    );
}

#[gpui::test]
fn saving_writes_the_command_to_run_json(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    write_angular(&root);
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    pick(&mut work, LABEL);
    let selected = work.read(|view, _| view.run_configs.selected().unwrap().clone());
    work.update(|view, _, cx| view.save_selected_configuration(cx));
    assert_eq!(load_configurations(&root).unwrap(), [selected]);
    assert!(work.read(|view, _| view.run_configs.selected == Some(Selection::Saved(0))));
}

#[gpui::test]
fn the_working_directory_is_shown_relative_under_a_symlinked_root(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    let link = dir.path().join("link");
    workspace(&root, "ui");
    symlink(&root, &link).unwrap();
    let mut work = open(&link, &dir.path().join("support"), true, cx);
    pick(&mut work, LABEL);
    work.read(|view, _| {
        let selected = view.run_configs.selected().unwrap();
        let model = Dialog::new(
            &[selected.clone()],
            None,
            view.canonical_file_operation_root.as_deref().unwrap(),
        );
        assert_eq!(
            model.current().unwrap().text(Field::WorkingDirectory),
            "apps/ui"
        );
    });
}

#[gpui::test]
fn replacing_discovered_targets_closes_a_stale_selector(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    write_angular(&root);
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    show_selector(&mut work);
    work.update(|view, _, cx| {
        let targets = view.angular_targets.clone();
        view.replace_angular_run_targets(targets.clone(), cx);
        assert!(view.run_menu_target);
        view.replace_angular_run_targets(targets.into_iter().skip(1).collect(), cx);
        assert!(!view.run_menu_target);
    });
    show_selector(&mut work);
    assert_eq!(
        rows(&work)
            .iter()
            .find(|row| row.configuration.is_some())
            .unwrap()
            .title(),
        "ng: app:serve"
    );
}

#[gpui::test]
fn editing_angular_json_refreshes_run_choices(cx: &mut TestAppContext) {
    use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    let package = workspace(&root, "ui");
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    show_selector(&mut work);
    assert!(rows(&work).iter().any(|row| row.title() == LABEL));

    fs::write(
        package.join("angular.json"),
        ANGULAR.replacen("\"build\"", "\"bundle\"", 1),
    )
    .unwrap();
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.handle_watch_event(
                Ok(ProjectEvent::Changes(vec![ProjectChange {
                    path: "apps/ui/angular.json".into(),
                    kind: ChangeKind::Changed,
                }])),
                cx,
            );
        });
    });
    work.until(
        "Angular workspace change did not refresh Run choices",
        |work| work.read(|view, _| !view.run_menu_target),
    );
    show_selector(&mut work);
    let updated = rows(&work);
    assert!(updated.iter().any(|row| row.title() == "ng: app:bundle"));
    assert!(!updated.iter().any(|row| row.title() == LABEL));
}

fn edit_build_target(work: &mut Workbench, root: &Path, target: &str) {
    use crate::tree::ProjectFilesChanged;
    use tempest_project::{ChangeKind, ProjectChange};

    fs::write(
        root.join("angular.json"),
        ANGULAR.replacen("\"build\"", &format!("\"{target}\""), 1),
    )
    .unwrap();
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |_, cx| {
            cx.emit(ProjectFilesChanged(
                [ProjectChange {
                    path: "angular.json".into(),
                    kind: ChangeKind::Changed,
                }]
                .into(),
            ));
        });
    });
}

fn has_build_target(work: &Workbench, label: &str) -> bool {
    work.read(|view, _| {
        view.angular_targets
            .iter()
            .filter_map(tempest_run::AngularTarget::configuration)
            .any(|target| target.name == label)
    })
}

#[gpui::test]
fn refreshing_run_targets_keeps_pending_template_classification(cx: &mut TestAppContext) {
    use futures::channel::oneshot;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    write_angular(&root);
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    let (release, held) = oneshot::channel();
    let (classified, mut completed) = oneshot::channel();
    work.update(|view, _, cx| {
        view.web_lsp.angular_scan = Some(cx.spawn(async move |_, _| {
            if held.await.is_ok() {
                let _ = classified.send(());
            }
        }));
    });
    edit_build_target(&mut work, &root, "bundle");
    work.until(
        "Run targets did not refresh while classification was held",
        |work| has_build_target(work, "ng: app:bundle"),
    );
    assert!(
        release.send(()).is_ok(),
        "Run refresh cancelled classification"
    );
    work.settle();
    assert_eq!(completed.try_recv(), Ok(Some(())));
}

#[gpui::test]
fn passive_angular_run_refresh_waits_for_resume_or_the_run_selector(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("angular");
    write_angular(&root);
    let mut work = open(&root, &dir.path().join("support"), true, cx);
    work.update(|view, _, cx| view.set_power_save(true, cx));
    show_selector(&mut work);
    edit_build_target(&mut work, &root, "bundle");
    // The passive event must leave both the published choices and language task alone.
    work.settle();
    assert!(work.read(|view, _| view.web_lsp.angular_scan.is_none() && view.run_menu_target));
    assert!(has_build_target(&work, LABEL));

    work.update(|view, _, cx| view.set_power_save(false, cx));
    work.until("resume did not refresh Run targets", |work| {
        has_build_target(work, "ng: app:bundle")
    });

    work.update(|view, _, cx| view.set_power_save(true, cx));
    edit_build_target(&mut work, &root, "compile");
    show_selector(&mut work);
    work.until(
        "the explicit Run selector did not refresh targets",
        |work| has_build_target(work, "ng: app:compile"),
    );
    assert!(
        rows(&work)
            .iter()
            .any(|row| row.title() == "ng: app:compile")
    );
}
