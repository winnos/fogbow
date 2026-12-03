use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui::TestAppContext;
use serde_json::json;
use tempest_process::ExitStatus;
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};
use tempest_run::Target;

use crate::{
    file_watchers::CONFIG_PATH,
    refactor_test_support::Workbench,
    run_tests::{self, Fixture},
    state::{
        dock::ToolWindowId,
        runs::{Identity, State},
        trust::FolderTrust,
    },
};

const INPUT: &str = "styles/app.scss";
const OUTPUT: &str = "styles/app.css";
const TOOL: &str = include_str!("../../../fixtures/watchers-sample/tools/echo-tool.sh");
const RULES: &str = include_str!("../../../fixtures/watchers-sample/.tempest/watchers.json");
const SCSS: &str = include_str!("../../../fixtures/watchers-sample/styles/app.scss");

fn populate(root: &Path) {
    for dir in [".tempest", "tools", "styles"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(root.join(CONFIG_PATH), RULES).unwrap();
    fs::write(root.join(INPUT), SCSS).unwrap();
    let tool = root.join("tools/echo-tool.sh");
    fs::write(&tool, TOOL).unwrap();
    fs::set_permissions(tool, fs::Permissions::from_mode(0o700)).unwrap();
}

fn write_rules(root: &Path, rules: serde_json::Value) {
    fs::write(
        root.join(CONFIG_PATH),
        json!({ "watchers": rules }).to_string(),
    )
    .unwrap();
}

fn changed(path: &str) -> ProjectEvent {
    ProjectEvent::Changes(vec![ProjectChange {
        path: path.into(),
        kind: ChangeKind::Changed,
    }])
}

fn project(root: &Path, support: &Path, cx: &mut TestAppContext, trusted: bool) -> Workbench {
    cx.executor().allow_parking();
    let mut work = Workbench::new(root, cx);
    if trusted {
        approve(&mut work, support);
    }
    work
}

fn approve(work: &mut Workbench, support: &Path) {
    work.update(|view, _, cx| {
        let (trust, result) =
            FolderTrust::load(view.project_root.clone().unwrap(), support.to_owned()).persist();
        result.unwrap();
        view.folder_trust = Some(trust);
        cx.notify();
    });
}

fn ready(work: &mut Workbench) {
    work.until("file watcher engine did not load the rules", |work| {
        work.read(|view, _| {
            view.file_watchers.engine_running() && !view.file_watchers.state.rules.is_empty()
        })
    });
}

fn change(work: &mut Workbench) {
    work.update(|view, _, _| view.file_watchers_project_event(changed(INPUT)));
}

fn exit(work: &mut Workbench, code: i32) {
    work.until("watcher did not exit", |work| {
        work.read(|view, _| {
            view.runs
                .model
                .current()
                .is_some_and(|run| run.state == State::Exited(ExitStatus::Code(code)))
        })
    });
}

fn console(work: &Workbench) -> String {
    work.read(|view, _| {
        let id = view.runs.model.current().unwrap().id;
        run_tests::text(&view.runs.consoles[&id].grid)
    })
}

#[gpui::test]
fn no_engine_without_rules_or_trust(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    populate(&root);
    let support = dir.path().join("support");
    let mut work = project(&root, &support, cx, false);
    change(&mut work);
    assert!(!work.read(|view, _| view.file_watchers.engine_running()));
    fs::remove_file(root.join(CONFIG_PATH)).unwrap();
    approve(&mut work, &support);
    change(&mut work);
    work.until("the trusted listener did not start", |work| {
        work.read(|view, _| view.file_watchers.session_started_for_test())
    });
    work.update(|view, _, cx| {
        assert!(!view.file_watchers.engine_running());
        assert!(view.file_watchers.shutdown().is_none());
        cx.notify();
    });
    work.until("the trusted listener did not resume", |work| {
        work.read(|view, _| view.file_watchers.session_started_for_test())
    });
    fs::write(root.join(CONFIG_PATH), RULES).unwrap();
    work.update(|view, _, _| view.file_watchers_project_event(changed(CONFIG_PATH)));
    ready(&mut work);
}

#[gpui::test]
fn trusting_the_folder_starts_the_engine(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    populate(&root);
    let support = dir.path().join("support");
    let mut work = project(&root, &support, cx, false);
    work.update(|view, _, cx| view.begin_folder_trust(support.clone(), cx));
    work.until("trust prompt did not open", |work| {
        work.read(|view, _| view.trust_dialog_visible())
    });
    work.update(|view, _, cx| view.answer_folder_trust(true, cx));
    ready(&mut work);
}

#[gpui::test]
fn a_save_starts_the_matching_rule_once(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    populate(&root);
    write_rules(
        &root,
        json!([{
            "name":"Compile SCSS", "files":["**/*.scss"], "program":"/bin/sh", "debounce_ms":10,
            "args":["-c", "printf 'start\\n' >> starts; while [ ! -f release ]; do /bin/sleep 0.02; done"]
        }]),
    );
    let mut work = project(&root, &dir.path().join("support"), cx, true);
    ready(&mut work);
    let id = work.open(&work.root.join(INPUT));
    work.update(|view, _, cx| view.save_document(id, cx));
    work.until("save did not start the tool", |work| {
        work.read(|view, _| {
            view.runs
                .model
                .current()
                .is_some_and(|run| run.state == State::Running)
        }) && root.join("starts").exists()
    });
    // Deliver the duplicate while the tool is blocked, before its exit fingerprint exists.
    change(&mut work);
    let deadline = Instant::now() + Duration::from_millis(80);
    while Instant::now() < deadline {
        work.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    fs::write(root.join("release"), "").unwrap();
    exit(&mut work, 0);
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        work.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(fs::read_to_string(root.join("starts")).unwrap(), "start\n");
    assert_eq!(console(&work).matches("Compile SCSS").count(), 1);
}

#[gpui::test]
fn an_external_change_starts_the_rule(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    populate(&root);
    let mut work = project(&root, &dir.path().join("support"), cx, true);
    ready(&mut work);
    change(&mut work);
    exit(&mut work, 0);
    assert!(root.join(OUTPUT).is_file());
}

#[gpui::test]
fn output_reaches_the_rule_console_with_a_header_and_exit_line(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    populate(&root);
    let mut work = project(&root, &dir.path().join("support"), cx, true);
    ready(&mut work);
    change(&mut work);
    exit(&mut work, 0);
    for line in [
        "Compile SCSS · styles/app.scss",
        "Checking styles/app.scss",
        "Wrote styles/app.css",
        "Exited 0",
    ] {
        assert!(console(&work).contains(line), "missing {line:?}");
    }
}

#[gpui::test]
fn a_failed_run_focuses_its_tab_and_a_passing_run_does_not(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    populate(&root);
    let mut work = project(&root, &dir.path().join("support"), cx, true);
    ready(&mut work);
    change(&mut work);
    exit(&mut work, 0);
    assert!(!work.read(|view, _| view.dock.showing(ToolWindowId::Run)));
    fs::write(root.join(INPUT), "FAIL").unwrap();
    change(&mut work);
    exit(&mut work, 1);
    assert!(work.read(|view, _| view.dock.showing(ToolWindowId::Run)));
}

#[gpui::test]
fn two_rules_get_two_consoles(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    populate(&root);
    fs::write(
        root.join(CONFIG_PATH),
        RULES.replace("\"enabled\": false", "\"enabled\": true"),
    )
    .unwrap();
    let mut work = project(&root, &dir.path().join("support"), cx, true);
    ready(&mut work);
    change(&mut work);
    work.until("both watchers did not create tabs", |work| {
        work.read(|view, _| view.runs.model.entries().len() == 2)
    });
    work.read(|view, _| {
        for name in ["Compile SCSS", "Lint"] {
            assert!(
                view.runs
                    .model
                    .entries()
                    .iter()
                    .any(|run| run.identity == Identity::Watcher(name.into()))
            );
        }
    });
}

fn attach(work: &mut Workbench) -> crate::state::runs::RunId {
    work.update(|view, window, cx| {
        let id = view.attach_watcher_console(
            "Watcher",
            Target::Command {
                line: "/bin/false".into(),
                cwd: view.project_root.clone().unwrap(),
            },
            Instant::now(),
        );
        view.show_tool_window(ToolWindowId::Run, window, cx);
        id
    })
}

#[gpui::test]
fn stop_is_disabled_for_watcher_sessions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = project(dir.path(), &dir.path().join("support"), cx, true);
    let id = attach(&mut work);
    work.update(|view, _, cx| {
        assert!(!view.action_context().run_can_stop);
        view.stop_run(id, cx);
        assert_eq!(view.runs.model.get(id).unwrap().state, State::Running);
    });
}

#[gpui::test]
fn rerun_is_disabled_for_watcher_sessions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = project(dir.path(), &dir.path().join("support"), cx, true);
    let id = attach(&mut work);
    work.update(|view, _, cx| {
        assert!(view.can_start_run());
        assert!(!view.run_can_rerun(view.runs.model.get(id).unwrap()));
        view.runs
            .model
            .set_state(id, State::Exited(ExitStatus::Code(0)));
        view.rerun(id, cx);
        assert_eq!(
            view.runs.model.get(id).unwrap().state,
            State::Exited(ExitStatus::Code(0))
        );
    });
}

#[gpui::test]
fn save_configuration_is_unavailable_for_watcher_sessions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = project(dir.path(), &dir.path().join("support"), cx, true);
    attach(&mut work);
    work.update(|view, _, cx| {
        view.run_configs.record_temporary(
            "Build",
            Target::Command {
                line: "/bin/true".into(),
                cwd: view.project_root.clone().unwrap(),
            },
        );
        assert!(view.watcher_console_focused());
        assert!(!view.action_context().temporary_selected);
        view.save_selected_configuration(cx);
        assert!(view.run_configs.saved.is_empty());
    });
}

#[gpui::test]
fn watcher_sessions_do_not_appear_in_services(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = project(dir.path(), &dir.path().join("support"), cx, true);
    let id = attach(&mut work);
    work.update(|view, _, _| {
        view.services.selection.select(id);
        assert!(
            crate::state::services::rows(&view.runs.model)
                .next()
                .is_none()
        );
        assert!(view.selected_service().is_none());
    });
}

fn autosave_project(dir: &Path, cx: &mut TestAppContext) -> (Workbench, PathBuf) {
    let root = dir.join("project");
    populate(&root);
    write_rules(
        &root,
        json!([{
        "name":"SCSS", "files":["**/*.scss"], "program":"/usr/bin/true", "auto_save":true,
            "debounce_ms":250
        }]),
    );
    let mut work = project(&root, &dir.join("support"), cx, true);
    ready(&mut work);
    let file = work.root.join(INPUT);
    work.open(&file);
    (work, file)
}

#[gpui::test]
fn auto_save_saves_after_the_debounce(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (mut work, file) = autosave_project(dir.path(), cx);
    work.keys("x");
    work.update(|view, _, cx| view.sync_watcher_autosave(cx));
    assert_eq!(fs::read_to_string(&file).unwrap(), SCSS);
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(251));
    work.until("auto-save did not write the dirty buffer", |_| {
        fs::read_to_string(&file).unwrap() != SCSS
    });
    exit(&mut work, 0);
}

#[gpui::test]
fn auto_save_waits_while_composing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (mut work, file) = autosave_project(dir.path(), cx);
    work.keys("x");
    work.update(|view, _, cx| view.sync_watcher_autosave(cx));
    work.mark("tiếng");
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(251));
    work.settle();
    assert_eq!(fs::read_to_string(&file).unwrap(), SCSS);
    work.update(|view, _, cx| {
        assert!(view.composition().is_some());
        view.commit_composition();
        view.sync_watcher_autosave(cx);
    });
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(251));
    work.until("committed composition was not saved", |_| {
        fs::read_to_string(&file).unwrap().contains("tiếng")
    });
}

#[gpui::test]
fn power_save_holds_new_launches_and_resume_runs_them_once(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    populate(&root);
    let mut work = project(&root, &dir.path().join("support"), cx, true);
    ready(&mut work);
    work.update(|view, _, cx| view.set_power_save(true, cx));
    change(&mut work);
    change(&mut work);
    std::thread::sleep(Duration::from_millis(250));
    work.settle();
    assert!(work.read(|view, _| view.runs.model.entries().is_empty()));
    work.update(|view, _, cx| view.set_power_save(false, cx));
    exit(&mut work, 0);
    assert_eq!(console(&work).matches("Compile SCSS").count(), 1);
}

#[gpui::test]
fn output_paths_reload_a_clean_open_document(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    populate(&root);
    let output = root.join(OUTPUT);
    fs::write(&output, "/* old */").unwrap();
    let mut work = project(&root, &dir.path().join("support"), cx, true);
    ready(&mut work);
    let id = work.open(&output.canonicalize().unwrap());
    change(&mut work);
    work.until("generated CSS did not reload", |work| {
        work.text(id).contains(".banner")
    });
}

#[gpui::test]
fn header_paths_are_relative_under_a_symlinked_root(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    let link = dir.path().join("link");
    populate(&root);
    symlink(&root, &link).unwrap();
    let mut work = project(&link, &dir.path().join("support"), cx, true);
    ready(&mut work);
    change(&mut work);
    exit(&mut work, 0);
    assert!(console(&work).contains("Compile SCSS · styles/app.scss"));
    assert!(!console(&work).contains(dir.path().to_str().unwrap()));
}

#[gpui::test]
fn project_switch_and_quit_join_the_engine(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    for quit in [false, true] {
        let root = if quit {
            // The first switch replaced the workbench with the next fixture folder.
            fixture.next.clone()
        } else {
            fixture.project.clone()
        };
        populate(&root);
        write_rules(
            &root,
            json!([{
                "name":"Stay running", "files":["**/*.scss"], "program":"/bin/sh", "debounce_ms":0,
                "args":["-c", "printf '%s\\n' \"$$\" > watcher.pid; exec /bin/sleep 60"]
            }]),
        );
        let support = fixture.project.parent().unwrap().join("support");
        let owner = fixture.view(cx);
        owner.update(cx, |view, cx| {
            let (trust, result) = FolderTrust::load(root.clone(), support).persist();
            result.unwrap();
            view.folder_trust = Some(trust);
            if view.trust_dialog_visible() {
                view.replace_dialog(None);
            }
            cx.notify();
        });
        run_tests::wait(cx, |cx| {
            owner.read_with(cx, |view, _| view.file_watchers.session_started_for_test())
        });
        owner.update(cx, |view, _| {
            view.file_watchers_project_event(ProjectEvent::Rescan)
        });
        run_tests::wait(cx, |cx| {
            owner.read_with(cx, |view, _| view.file_watchers.engine_running())
        });
        owner.update(cx, |view, _| {
            view.file_watchers_project_event(changed(INPUT))
        });
        let mut pid = None;
        run_tests::wait(cx, |_| {
            pid = fs::read_to_string(root.join("watcher.pid"))
                .ok()
                .and_then(|text| text.trim().parse::<i32>().ok());
            pid.is_some()
        });
        let pid = pid.unwrap();
        assert_eq!(unsafe { libc::getpgid(pid) }, pid);
        if quit {
            owner.update(cx, |view, cx| view.request_quit(cx));
            run_tests::wait(cx, |_| unsafe { libc::kill(-pid, 0) } == -1);
        } else {
            cx.update(|app| {
                app.dispatch_action(&crate::project_switch::OpenRecentProject {
                    path: fixture.next.clone(),
                })
            });
            run_tests::wait(cx, |cx| {
                fixture.view(cx).read_with(cx, |view, _| {
                    view.project_root.as_ref() == Some(&fixture.next)
                })
            });
        }
        assert_eq!(
            unsafe { libc::kill(-pid, 0) },
            -1,
            "watcher group {pid} survived"
        );
    }
}

fn running_rules(count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|index| {
            json!({
                "name": format!("Watcher {index}"),
                "files": ["**/*.scss"],
                "program": "/bin/sh",
                "debounce_ms": 0,
                "args": ["-c", "exec /bin/sleep 60"],
            })
        })
        .collect()
}

#[gpui::test]
fn a_removed_or_renamed_watcher_settles_its_run_console(cx: &mut TestAppContext) {
    for rename in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        populate(root);
        let mut rules = running_rules(1);
        write_rules(root, json!(rules));
        let mut work = project(root, &root.join("support"), cx, true);
        ready(&mut work);
        change(&mut work);
        work.until("watcher console did not start", |work| {
            work.read(|view, _| {
                view.runs.model.current().is_some_and(|run| {
                    run.identity == Identity::Watcher("Watcher 0".into())
                        && run.state == State::Running
                })
            })
        });
        if rename {
            rules[0]["name"] = "Renamed".into();
        } else {
            rules.clear();
        }
        write_rules(root, json!(rules));
        work.update(|view, _, _| view.file_watchers_project_event(changed(CONFIG_PATH)));
        work.until("watcher rules did not reload", |work| {
            work.read(|view, _| {
                view.file_watchers
                    .state
                    .rules
                    .iter()
                    .all(|rule| rule.name != "Watcher 0")
            })
        });
        work.read(|view, _| {
            assert_eq!(view.runs.model.current().unwrap().state, State::Stopped);
        });
        assert!(console(&work).contains("Stopped"));
    }
}

#[gpui::test]
fn global_configuration_editor_opens_with_a_focused_watcher_console(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = project(dir.path(), &dir.path().join("support"), cx, true);
    attach(&mut work);
    work.update(|view, window, cx| {
        assert!(view.watcher_console_focused() && view.can_edit_configurations());
        view.open_run_dialog(window, cx);
        assert!(view.run_config_load.is_some());
    });
    work.until("configuration editor did not open", |work| {
        work.read(|view, _| view.run_dialog.is_some())
    });
}

#[gpui::test]
fn run_menu_offers_edit_configurations_with_a_focused_watcher_console(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = project(dir.path(), &dir.path().join("support"), cx, true);
    attach(&mut work);
    work.update(|view, _, cx| {
        assert!(view.watcher_console_focused());
        view.toggle_run_menu(cx);
        let edit = view.menu.as_ref().unwrap().state.levels[0]
            .rows
            .iter()
            .find(|row| row.action == Some(crate::state::actions::ActionId::EditConfigurations))
            .unwrap();
        assert!(
            edit.enabled,
            "global configuration editor is disabled in the Run menu"
        );
    });
}

#[gpui::test]
fn disabling_and_reenabling_a_rule_invalidates_its_pending_auto_saves(cx: &mut TestAppContext) {
    use crate::file_watchers::Update;
    use tempest_watchers::{Failure, WatcherEvent};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    populate(&root);
    let mut rules = running_rules(2);
    rules[0]["auto_save"] = true.into();
    rules[0]["debounce_ms"] = 100.into();
    rules[1]["auto_save"] = true.into();
    rules[1]["files"] = json!(["*.js"]);
    rules[1]["debounce_ms"] = 200.into();
    write_rules(&root, json!(rules));
    let mut work = project(&root, &root.join("support"), cx, true);
    ready(&mut work);
    work.update(|view, _, cx| {
        let now = Instant::now();
        let deadline = now + Duration::from_millis(100);
        let other_deadline = now + Duration::from_millis(200);
        let dirty = || [(1, 1, Path::new(INPUT)), (2, 1, Path::new("index.js"))].into_iter();
        assert_eq!(
            view.file_watchers.state.next_saves(dirty(), now, false),
            (Vec::new(), Some(deadline))
        );
        view.apply_watcher_update(
            &root,
            Update::Event(WatcherEvent::Disabled {
                rule: "Watcher 0".into(),
                failure: Failure::ProgramNotFound,
            }),
            cx,
        );
        assert_eq!(
            view.file_watchers
                .state
                .next_saves(dirty(), deadline, false),
            (Vec::new(), Some(other_deadline)),
            "the disabled rule must never save, and unrelated deadlines must survive"
        );
        view.reenable_watcher_rule("Watcher 0", cx);
        assert_eq!(
            view.file_watchers
                .state
                .next_saves(dirty(), other_deadline, false),
            (vec![2], Some(other_deadline + Duration::from_millis(100))),
            "re-enabling must start a fresh deadline for the existing edit"
        );
    });
}
