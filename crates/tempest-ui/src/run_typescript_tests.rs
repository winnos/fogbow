use std::{
    fs,
    os::unix::{fs::PermissionsExt, fs::symlink},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui::{TestAppContext, Window};
use tempest_process::ExitStatus;
use tempest_run::Target;

use crate::{
    foundation::Foundation,
    run_tests::{Fixture, JOB, text, wait},
    state::{
        actions::ActionId,
        dock::ToolWindowId,
        local_history::Scope,
        menu::Effect,
        run_configs::Selection,
        runs::{RunId, State},
    },
    tree::ContextMenuRequest,
};

fn update<R>(
    fixture: &Fixture,
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut Foundation, &mut Window, &mut gpui::Context<Foundation>) -> R,
) -> R {
    let shell = fixture.view(cx);
    fixture
        .window
        .update(cx, |_, window, cx| {
            shell.update(cx, |view, cx| f(view, window, cx))
        })
        .unwrap()
}

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn fake_node(f: &Fixture, version: &str) {
    script(
        &f.project.with_file_name("bin").join("node"),
        &format!(
            r#"if [ "$1" = --version ]; then
                printf 'probe\n' >> probe.log
                printf '%s\n' '{version}'
            else
                printf 'args:%s\n' "$*"
                printf 'run\n' >> run.log
            fi"#
        ),
    );
}

fn source(f: &Fixture, path: &str) -> PathBuf {
    let path = f.project.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "console.log('sample');\n").unwrap();
    path
}

fn open(f: &Fixture, path: PathBuf, cx: &mut TestAppContext) {
    let canonical = path.canonicalize().unwrap();
    update(f, cx, |view, window, cx| {
        view.open_document(path.clone(), cx);
        view.focus_editor(window, cx);
    });
    wait(cx, |cx| {
        f.view(cx).read_with(cx, |view, _| {
            view.documents_ready()
                && view
                    .documents
                    .active()
                    .is_some_and(|doc| doc.matches_file_path(&canonical))
                && view.run_config_load.is_none()
        })
    });
}

fn key(f: &Fixture, cx: &mut TestAppContext) {
    cx.simulate_keystrokes(f.window.into(), "ctrl-shift-r");
}

fn done(f: &Fixture, cx: &mut TestAppContext) -> (RunId, String) {
    wait(cx, |cx| {
        f.view(cx).read_with(cx, |view, _| {
            view.runs
                .model
                .current()
                .is_some_and(|run| run.state == State::Exited(ExitStatus::Code(0)))
        })
    });
    let id = f
        .view(cx)
        .read_with(cx, |view, _| view.runs.model.current().unwrap().id);
    (id, text(&f.grid(id, cx)))
}

fn wait_for_second_exit(f: &Fixture, cx: &mut TestAppContext) {
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.runs.hooks.finished.len() == 2)
    });
}

#[gpui::test]
fn ctrl_shift_r_runs_from_the_nearest_package_and_opens_run(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    let file = source(&f, "packages/site/src/main.ts");
    let cwd = f.project.join("packages/site");
    fs::write(cwd.join("package.json"), "{}").unwrap();
    open(&f, file, cx);
    key(&f, cx);
    let (_, console) = done(&f, cx);
    assert!(console.contains("args:src/main.ts"));
    f.view(cx).read_with(cx, |view, _| {
        let run = view.runs.model.current().unwrap();
        assert_eq!(run.label, "main.ts");
        assert_eq!(
            run.target,
            Target::Command {
                line: "node src/main.ts".into(),
                cwd
            }
        );
        assert!(view.dock.showing(ToolWindowId::Run));
        assert_eq!(view.run_configs.selected, Some(Selection::Temporary(0)));
    });
}

#[gpui::test]
fn the_runner_explanation_is_the_first_line_on_every_spawn(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    open(&f, source(&f, "src/main.ts"), cx);
    key(&f, cx);
    let (id, console) = done(&f, cx);
    assert!(console.starts_with("Node.js v24.1.0 runs this file"));
    cx.simulate_keystrokes(f.window.into(), "cmd-r");
    wait_for_second_exit(&f, cx);
    let (rerun, console) = done(&f, cx);
    assert_eq!(rerun, id);
    assert!(console.starts_with("Node.js v24.1.0 runs this file"));
    assert_eq!(console.matches("runs this file").count(), 1);
    assert_eq!(
        fs::read_to_string(f.project.join("run.log")).unwrap(),
        "run\nrun\n"
    );
}

#[gpui::test]
fn early_node_22_uses_the_stripping_flag(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v22.10.0");
    open(&f, source(&f, "src/main.mts"), cx);
    key(&f, cx);
    let (_, console) = done(&f, cx);
    assert!(
        console.contains("args:--experimental-strip-types src/main.mts"),
        "{console}"
    );
    assert!(console.contains("experimental warning"));
}

#[gpui::test]
fn node_20_runs_the_declared_workspace_tsx(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v20.5.0");
    fs::write(
        f.project.join("package.json"),
        r#"{"devDependencies":{"tsx":"*"},"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    script(
        &f.project.join("node_modules/.bin/tsx"),
        r#"printf 'tsx ran %s\n' "$1""#,
    );
    let file = source(&f, "packages/site/src/main.cts");
    fs::write(f.project.join("packages/site/package.json"), "{}").unwrap();
    open(&f, file, cx);
    key(&f, cx);
    let (_, console) = done(&f, cx);
    assert!(console.starts_with("Using the project's tsx. Node.js v20.5.0"));
    assert!(console.contains("tsx ran src/main.cts"));
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(
            view.runs.model.current().unwrap().target,
            Target::Command {
                line: "../../node_modules/.bin/tsx src/main.cts".into(),
                cwd: f.project.join("packages/site"),
            }
        );
    });
}

#[gpui::test]
fn no_runner_explains_what_to_install_and_opens_no_run(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v20.5.0");
    open(&f, source(&f, "src/main.ts"), cx);
    key(&f, cx);
    wait(cx, |cx| {
        f.view(cx).read_with(cx, |view, _| view.dialog.is_some())
    });
    f.view(cx).read_with(cx, |view, _| {
        let notice = view.dialog.as_ref().unwrap();
        assert!(notice.body.contains("Node.js v20.5.0"));
        assert!(notice.body.contains("Install tsx or ts-node"));
        assert!(view.run_configs.temporary.is_empty());
        assert!(view.runs.model.entries().is_empty());
    });
}

#[gpui::test]
fn running_the_same_file_twice_reuses_one_tab(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    open(&f, source(&f, "src/main.ts"), cx);
    key(&f, cx);
    let (first, _) = done(&f, cx);
    key(&f, cx);
    wait_for_second_exit(&f, cx);
    assert_eq!(done(&f, cx).0, first);
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.runs.model.entries().len(), 1);
        assert_eq!(view.run_configs.temporary.len(), 1);
    });
}

#[gpui::test]
fn ctrl_shift_r_runs_the_edited_temporary_line_in_the_same_tab_without_a_note(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    open(&f, source(&f, "src/main.ts"), cx);
    key(&f, cx);
    let (first, _) = done(&f, cx);
    update(&f, cx, |view, _, cx| {
        view.run_configs.temporary[0].target = Target::Command {
            line: "printf 'custom runner\\n'".into(),
            cwd: f.project.clone(),
        };
        cx.notify();
    });
    key(&f, cx);
    wait_for_second_exit(&f, cx);
    let (second, console) = done(&f, cx);
    assert_eq!(second, first);
    assert!(console.starts_with("custom runner"), "{console}");
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.run_configs.temporary.len(), 1)
    });
}

#[gpui::test]
fn saving_the_temporary_command_suppresses_the_note_and_preserves_the_tab(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    open(&f, source(&f, "src/main.ts"), cx);
    key(&f, cx);
    let (first, _) = done(&f, cx);
    update(&f, cx, |view, _, cx| view.save_selected_configuration(cx));
    assert_eq!(
        tempest_run::load_configurations(&f.project).unwrap()[0].target,
        Target::Command {
            line: "node src/main.ts".into(),
            cwd: f.project.clone(),
        }
    );
    key(&f, cx);
    wait_for_second_exit(&f, cx);
    let (second, console) = done(&f, cx);
    assert_eq!(second, first);
    assert!(console.starts_with("args:src/main.ts"), "{console}");
}

#[gpui::test]
fn ctrl_shift_r_reuses_an_edited_saved_command_without_probing(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    open(&f, source(&f, "src/main.ts"), cx);
    update(&f, cx, |view, _, cx| {
        view.run_configs.saved.push(tempest_run::RunConfiguration {
            name: "main.ts".into(),
            target: Target::Command {
                line: "node src/main.ts".into(),
                cwd: f.project.clone(),
            },
        });
        cx.notify();
    });
    key(&f, cx);
    assert!(done(&f, cx).1.starts_with("args:src/main.ts"));
    update(&f, cx, |view, _, cx| {
        view.run_configs.saved[0].target = Target::Command {
            line: "printf 'saved override\\n'".into(),
            cwd: f.project.clone(),
        };
        cx.notify();
    });
    key(&f, cx);
    wait_for_second_exit(&f, cx);
    assert!(done(&f, cx).1.starts_with("saved override"));
    assert!(!f.project.join("probe.log").exists());
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.run_configs.selected, Some(Selection::Saved(0)))
    });
}

#[gpui::test]
fn a_reloaded_saved_config_cannot_claim_a_different_file_with_the_same_name(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    source(&f, "src/main.ts");
    let other = source(&f, "tools/main.ts");
    tempest_run::save_configurations(
        &f.project,
        &[tempest_run::RunConfiguration {
            name: "main.ts".into(),
            target: Target::Command {
                line: "node src/main.ts".into(),
                cwd: f.project.clone(),
            },
        }],
    )
    .unwrap();
    update(&f, cx, |view, _, cx| {
        view.load_run_configurations(f.project.clone(), cx)
    });
    open(&f, other, cx);
    key(&f, cx);
    let (_, console) = done(&f, cx);
    assert!(console.contains("args:tools/main.ts"), "{console}");
}

#[gpui::test]
fn a_reloaded_saved_override_with_an_unparsed_command_is_reused(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    let file = source(&f, "src/main.ts");
    tempest_run::save_configurations(
        &f.project,
        &[tempest_run::RunConfiguration {
            name: "main.ts".into(),
            target: Target::Command {
                line: "node --no-warnings src/main.ts".into(),
                cwd: f.project.clone(),
            },
        }],
    )
    .unwrap();
    update(&f, cx, |view, _, cx| {
        view.load_run_configurations(f.project.clone(), cx)
    });
    open(&f, file, cx);
    key(&f, cx);
    let (_, console) = done(&f, cx);
    assert!(
        console.starts_with("args:--no-warnings src/main.ts"),
        "{console}"
    );
    assert!(!f.project.join("probe.log").exists());
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.run_configs.selected, Some(Selection::Saved(0)))
    });
}

#[gpui::test]
fn the_probe_cache_is_reused_and_executable_replacement_invalidates_it(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    for file in ["one.ts", "two.ts"] {
        open(&f, source(&f, file), cx);
        key(&f, cx);
        wait(cx, |cx| {
            f.view(cx).read_with(cx, |view, _| {
                view.runs
                    .model
                    .current()
                    .is_some_and(|run| run.label == file)
            })
        });
        assert!(done(&f, cx).1.starts_with("Node.js v24.1.0"));
    }
    assert_eq!(
        fs::read_to_string(f.project.join("probe.log")).unwrap(),
        "probe\n"
    );
    fake_node(&f, "v22.10.0");
    open(&f, source(&f, "three.ts"), cx);
    key(&f, cx);
    wait(cx, |cx| {
        f.view(cx).read_with(cx, |view, _| {
            view.runs
                .model
                .current()
                .is_some_and(|run| run.label == "three.ts")
        })
    });
    assert!(done(&f, cx).1.starts_with("Node.js v22.10.0"));
    assert_eq!(
        fs::read_to_string(f.project.join("probe.log")).unwrap(),
        "probe\nprobe\n"
    );
}

fn slow_probe(f: &Fixture) {
    script(
        &f.project.with_file_name("bin").join("node"),
        "printf '%s\\n' \"$$\" > probe.pid\nexec /bin/sleep 60",
    );
}

#[gpui::test]
fn the_version_probe_leaves_the_ui_responsive_and_times_out(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    slow_probe(&f);
    open(&f, source(&f, "src/main.ts"), cx);
    let start = Instant::now();
    key(&f, cx);
    wait(cx, |_| f.project.join("probe.pid").exists());
    f.view(cx).read_with(cx, |view, _| {
        assert!(view.dialog.is_none());
        assert!(view.runs.model.entries().is_empty());
    });
    wait(cx, |cx| {
        f.view(cx).read_with(cx, |view, _| view.dialog.is_some())
    });
    assert!(start.elapsed() >= Duration::from_secs(5));
    assert_probe_reaped(&f);
}

fn assert_probe_reaped(f: &Fixture) {
    let pid: libc::pid_t = fs::read_to_string(f.project.join("probe.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "probe PID {pid} survived"
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[gpui::test]
fn quitting_cancels_and_reaps_the_in_flight_version_probe(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    slow_probe(&f);
    open(&f, source(&f, "src/main.ts"), cx);
    key(&f, cx);
    wait(cx, |_| f.project.join("probe.pid").exists());
    cx.quit();
    assert_probe_reaped(&f);
}

fn enabled(view: &Foundation) -> bool {
    ActionId::RunFile
        .spec()
        .enabled(&view.action_context(), true)
}

#[gpui::test]
fn run_file_is_disabled_for_unsupported_files_and_history(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.view(cx).read_with(cx, |view, _| assert!(!enabled(view)));
    update(&f, cx, |view, _, cx| {
        let untitled = view
            .documents
            .request_open("Untitled.ts".into(), None)
            .unwrap();
        assert!(!enabled(view));
        view.documents.close(untitled.id);
        cx.notify();
    });
    for file in ["component.tsx", "script.js", "types.d.ts"] {
        open(&f, source(&f, file), cx);
        f.view(cx).read_with(cx, |view, _| assert!(!enabled(view)));
    }
    open(&f, source(&f, "main.ts"), cx);
    f.view(cx).read_with(cx, |view, _| assert!(enabled(view)));
    update(&f, cx, |view, _, cx| {
        assert!(
            view.open_local_history_tab(Scope::File("main.ts".into()), None, cx)
                .is_some()
        );
        assert!(!enabled(view));
    });
}

#[gpui::test]
fn run_file_is_disabled_without_trust_and_starts_no_probe(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    fake_node(&f, "v24.1.0");
    open(&f, source(&f, "src/main.ts"), cx);
    update(&f, cx, |view, _, cx| view.answer_folder_trust(false, cx));
    f.view(cx).read_with(cx, |view, _| assert!(!enabled(view)));
    key(&f, cx);
    cx.run_until_parked();
    assert!(!f.project.join("probe.log").exists());
}

#[gpui::test]
fn the_tree_menu_runs_its_target_even_with_an_unrunnable_editor_tab(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    open(&f, source(&f, "script.js"), cx);
    let file = source(&f, "src/main.ts");
    update(&f, cx, |view, window, cx| {
        for (path, folder, expected) in [
            (f.project.join("script.js"), false, false),
            (f.project.join("src"), true, false),
            (file, false, true),
        ] {
            view.open_tree_menu(
                ContextMenuRequest {
                    key: crate::state::tree::NodeKey::new(),
                    path,
                    folder,
                    expanded: false,
                    pointer: Default::default(),
                    label: Default::default(),
                },
                cx,
            );
            let menu = view.menu.as_ref().unwrap();
            let run = menu.state.levels[0]
                .rows
                .iter()
                .find(|row| row.action == Some(ActionId::RunFile));
            assert_eq!(run.is_some(), expected);
            if let Some(row) = run {
                assert_eq!(row.title(), "Run 'main.ts'");
                assert!(row.enabled);
            }
        }
        window.refresh();
    });
    cx.run_until_parked();
    update(&f, cx, |view, window, cx| {
        view.menu_effect(Effect::Run(ActionId::RunFile), window, cx)
    });
    assert!(done(&f, cx).1.contains("args:src/main.ts"));
}

#[gpui::test]
fn the_editor_menu_offers_run_file_for_the_active_document(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    open(&f, source(&f, "src/main.ts"), cx);
    update(&f, cx, |view, _, cx| {
        view.request_editor_menu(0, gpui::Point::default(), cx);
        let row = view.menu.as_ref().unwrap().state.levels[0]
            .rows
            .iter()
            .find(|row| row.action == Some(ActionId::RunFile))
            .unwrap();
        assert_eq!(row.title(), "Run 'main.ts'");
        assert!(row.enabled);
    });
}

#[gpui::test]
fn project_and_console_paths_are_relative_under_a_symlinked_root(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    source(&f, "src/main.ts");
    let alias = f.project.with_file_name("linked");
    symlink(&f.project, &alias).unwrap();
    update(&f, cx, |view, _, _| view.project_root = Some(alias.clone()));
    open(&f, alias.join("src/main.ts"), cx);
    key(&f, cx);
    let (_, console) = done(&f, cx);
    assert!(console.contains("args:src/main.ts"));
    assert!(!console.contains(alias.to_str().unwrap()));
}

#[gpui::test]
fn closing_a_run_forgets_its_note_and_capture(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v24.1.0");
    open(&f, source(&f, "src/main.ts"), cx);
    key(&f, cx);
    let (id, _) = done(&f, cx);
    update(&f, cx, |view, _, cx| {
        assert!(view.runs.hooks.notes.contains_key(&id));
        view.runs.hooks.captures.insert(id, Default::default());
        view.close_run(id, cx);
        assert!(!view.runs.hooks.notes.contains_key(&id));
        assert!(!view.runs.hooks.captures.contains_key(&id));
    });
}

#[gpui::test]
fn run_finished_reports_each_exit_and_only_the_replacement_capture_is_publishable(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new(cx, true);
    f.manager(&format!(
        "printf 'first diagnostic\\n'\nprintf 'first stderr\\n' >&2\n{JOB}"
    ));
    let id = RunId(0);
    let capture = std::sync::Arc::new(std::sync::Mutex::new(b"stale".to_vec()));
    update(&f, cx, |view, _, _| {
        view.runs.hooks.captures.insert(id, capture.clone());
    });
    assert_eq!(f.start("build", cx), Some(id));
    let job = f.wait_for_job("build", 0, cx);
    wait(cx, |_| {
        capture.lock().unwrap().as_slice() == b"first diagnostic\n"
    });
    f.manager("printf 'second diagnostic\\n'; printf 'second stderr\\n' >&2; exit 7");
    update(&f, cx, |view, _, cx| view.rerun(id, cx));
    wait(cx, |cx| {
        f.state(id, cx) == State::Exited(ExitStatus::Code(7))
    });
    job.assert_stopped();
    assert_eq!(capture.lock().unwrap().as_slice(), b"second diagnostic\n");
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(
            view.runs.hooks.finished,
            [
                (id, State::Stopped),
                (id, State::Exited(ExitStatus::Code(7)))
            ]
        );
    });
}

const HELD_RUN: &str = r#"trap 'wait "$child"; exit 143' TERM
/bin/sleep 60 &
child=$!
printf '%s\n' "$$" >> dev.leader
printf '%s\n' "$child" >> dev.child
wait "$child""#;

fn switch_project(f: &Fixture, cx: &mut TestAppContext) {
    cx.update(|app| {
        app.dispatch_action(&crate::project_switch::OpenRecentProject {
            path: f.next.clone(),
        })
    });
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.project_root.as_ref() == Some(&f.next))
    });
}

#[gpui::test]
fn quitting_reaps_a_typescript_file_run_by_node(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    script(
        &f.project.with_file_name("bin").join("node"),
        &format!("if [ \"$1\" = --version ]; then printf 'v24.1.0\\n'; exit 0; fi\n{HELD_RUN}"),
    );
    open(&f, source(&f, "src/main.ts"), cx);
    key(&f, cx);
    let job = f.wait_for_job("dev", 0, cx);
    cx.quit();
    job.assert_stopped();
}

#[gpui::test]
fn switching_projects_reaps_a_typescript_file_run_by_tsx(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fake_node(&f, "v20.5.0");
    fs::write(
        f.project.join("package.json"),
        r#"{"devDependencies":{"tsx":"*"}}"#,
    )
    .unwrap();
    script(&f.project.join("node_modules/.bin/tsx"), HELD_RUN);
    open(&f, source(&f, "src/main.ts"), cx);
    key(&f, cx);
    let job = f.wait_for_job("dev", 0, cx);
    switch_project(&f, cx);
    job.assert_stopped();
}
