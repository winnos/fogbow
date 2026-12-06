use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use gpui::{Entity, TestAppContext};
use tempest_test::{RunnerKind, Scope, Status};

use crate::{
    actions,
    foundation::Foundation,
    python_test_support::{python_environment, write_python_tool},
    run_tests::{Fixture, wait},
    state::virtual_tree::Key,
    test_runs_tests::{choose_gutter_row, wait_for_worker},
};

const FAKE: &[u8] = include_bytes!("../../tempest-test/tests/fixtures/fake-pytest-python.py");
pub(crate) const SAMPLE: &str =
    include_str!("../../../fixtures/python-sample/tests/test_models.py");
pub(crate) const TEST_FILE: &str = "tests/test_models.py";

fn configure(f: &Fixture, installed: bool) -> (PathBuf, PathBuf) {
    let bin = python_environment(&f.project);
    let interpreter = write_python_tool(&bin, "python", FAKE);
    if installed {
        let module = f.project.join(".venv/lib/python3.12/site-packages/pytest");
        fs::create_dir_all(&module).unwrap();
        fs::write(module.join("__init__.py"), "").unwrap();
    }
    let file = f.project.join(TEST_FILE);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, SAMPLE).unwrap();
    fs::write(f.project.join("pytest.ini"), "[pytest]\n").unwrap();
    (file, interpreter)
}

fn open(
    f: &Fixture,
    file: &Path,
    interpreter: Option<&Path>,
    cx: &mut TestAppContext,
) -> Entity<Foundation> {
    let view = f.view(cx);
    view.update(cx, |view, cx| {
        if let Some(interpreter) = interpreter {
            view.select_python_interpreter(interpreter, cx);
        }
        view.open_document(file.to_owned(), cx);
    });
    wait(cx, |cx| {
        view.read_with(cx, |view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.buffer.is_some())
        })
    });
    view
}

pub(crate) fn setup_worker(f: &Fixture, cx: &mut TestAppContext) -> (PathBuf, Entity<Foundation>) {
    let (file, interpreter) = configure(f, true);
    let view = open(f, &file, Some(&interpreter), cx);
    wait_ready(&view, cx);
    (file, view)
}

fn wait_ready(view: &Entity<Foundation>, cx: &mut TestAppContext) {
    wait(cx, |cx| {
        view.read_with(cx, |view, _| view.test_run_disabled_reason().is_none())
    });
    view.update(cx, |view, _| view.tests.spawn_worker = true);
}

fn complete(view: &Entity<Foundation>, cx: &mut TestAppContext) {
    wait_for_worker(view, cx, |view| !view.tests.state.running);
    view.read_with(cx, |view, _| assert_eq!(view.tests.state.error, None));
}

fn run_file(view: &Entity<Foundation>, file: &Path, cx: &mut TestAppContext) {
    view.update(cx, |view, cx| {
        view.run_tests(Scope::File(file.to_owned()), cx).unwrap()
    });
    complete(view, cx);
}

fn argv(f: &Fixture) -> Vec<String> {
    serde_json::from_slice(&fs::read(f.project.join("pytest-argv.json")).unwrap()).unwrap()
}

fn scale_row(file: &Path, case: &str) -> Key {
    vec![
        "results".into(),
        file.to_str().unwrap().into(),
        "TestModel".into(),
        "test_scale".into(),
        case.into(),
    ]
}

#[gpui::test]
fn a_python_test_file_gets_gutter_rows(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, view) = setup_worker(&f, cx);
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.test_runner(view.documents.active().unwrap())
                .unwrap()
                .kind,
            RunnerKind::Pytest
        );
        let rows = view.tests.state.gutter_tests(&file);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows.last().unwrap().chain, ["TestModel", "test_scale"]);
        assert_eq!(rows.last().unwrap().row, 18);
    });
}

#[gpui::test]
fn a_non_test_python_file_gets_none(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (_, interpreter) = configure(&f, true);
    let file = f.project.join("models.py");
    fs::write(&file, SAMPLE).unwrap();
    let view = open(&f, &file, Some(&interpreter), cx);
    view.read_with(cx, |view, _| {
        assert!(view.test_runner(view.documents.active().unwrap()).is_none());
        assert!(view.tests.state.gutter_tests(&file).is_empty());
    });
}

#[gpui::test]
fn the_gutter_runs_one_test_by_nodeid(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, view) = setup_worker(&f, cx);
    choose_gutter_row(&f, &view, 18, cx);
    complete(&view, cx);
    assert_eq!(
        argv(&f)[5..],
        [format!("{}::TestModel::test_scale", file.display())]
    );
}

#[gpui::test]
fn parametrized_cases_appear_as_children_after_the_first_run(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, view) = setup_worker(&f, cx);
    view.update(cx, |view, _| {
        view.tests.state.flush_rows();
        assert!(
            view.tests
                .state
                .visible_rows()
                .get(&scale_row(&file, "[1-2]"))
                .is_none()
        );
    });
    run_file(&view, &file, cx);
    view.update(cx, |view, _| {
        view.tests.state.flush_rows();
        for (case, status) in [
            ("[1-2]", Status::Passed),
            ("[2-4]", Status::Passed),
            ("[3-7]", Status::Failed),
        ] {
            assert_eq!(
                view.tests
                    .state
                    .visible_rows()
                    .get(&scale_row(&file, case))
                    .unwrap()
                    .status,
                status
            );
        }
    });
}

#[gpui::test]
fn a_child_reruns_its_exact_nodeid(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, view) = setup_worker(&f, cx);
    run_file(&view, &file, cx);
    view.update(cx, |view, cx| {
        view.tests.state.flush_rows();
        view.run_test_result(&scale_row(&file, "[2-4]"), cx);
    });
    complete(&view, cx);
    assert_eq!(
        argv(&f)[5..],
        [format!("{}::TestModel::test_scale[2-4]", file.display())]
    );
}

#[gpui::test]
fn rerun_failed_passes_only_the_failed_nodeids(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, view) = setup_worker(&f, cx);
    run_file(&view, &file, cx);
    cx.dispatch_action(f.window.into(), actions::RerunFailedTests);
    complete(&view, cx);
    assert_eq!(
        argv(&f)[5..],
        [format!("{}::TestModel::test_scale[3-7]", file.display())]
    );
}

#[gpui::test]
fn the_run_uses_the_selected_environment_on_the_path(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, interpreter) = configure(&f, true);
    let fallback = f.project.join("fallback");
    fs::create_dir(&fallback).unwrap();
    write_python_tool(
        &fallback,
        "python",
        b"#!/bin/sh\nprintf wrong > wrong-interpreter\n",
    );
    let selected = interpreter.with_file_name("python3");
    fs::rename(&interpreter, &selected).unwrap();
    write_python_tool(interpreter.parent().unwrap(), "python", FAKE);
    let view = f.view(cx);
    view.update(cx, |view, _| view.run_environment = Some(fallback.into()));
    open(&f, &file, Some(&selected), cx);
    wait_ready(&view, cx);
    run_file(&view, &file, cx);
    assert_eq!(argv(&f)[0], selected.to_str().unwrap());
    assert!(!f.project.join("wrong-interpreter").exists());
}

#[gpui::test]
fn discovery_is_paused_under_power_save_and_resumes(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, interpreter) = configure(&f, true);
    f.view(cx)
        .update(cx, |view, cx| view.set_power_save(true, cx));
    let view = open(&f, &file, Some(&interpreter), cx);
    view.read_with(cx, |view, _| {
        assert!(view.tests.state.gutter_tests(&file).is_empty())
    });
    view.update(cx, |view, cx| view.set_power_save(false, cx));
    wait_ready(&view, cx);
    view.read_with(cx, |view, _| {
        assert!(!view.tests.state.gutter_tests(&file).is_empty())
    });
    view.update(cx, |view, cx| view.set_power_save(true, cx));
    run_file(&view, &file, cx);
}

#[gpui::test]
fn an_untrusted_folder_lists_no_tests(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    let (file, _) = configure(&f, true);
    let view = open(&f, &file, None, cx);
    view.update(cx, |view, cx| {
        view.answer_folder_trust(false, cx);
        assert_eq!(view.server_trust(), Some(false));
        assert!(view.tests.state.gutter_tests(&file).is_empty());
        assert!(view.run_tests(Scope::File(file), cx).is_err());
    });
}

#[gpui::test]
fn a_jest_file_is_discovered_as_before(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    fs::write(
        f.project.join("package.json"),
        r#"{"devDependencies":{"jest":"30"}}"#,
    )
    .unwrap();
    let file = f.project.join("app.test.js");
    fs::write(&file, "test('ordinary Jest test', () => {});\n").unwrap();
    let view = open(&f, &file, None, cx);
    wait(cx, |cx| {
        view.read_with(cx, |view, _| {
            view.test_runner(view.documents.active().unwrap())
                .is_some_and(|runner| runner.kind == RunnerKind::Jest)
        })
    });
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.tests.state.gutter_tests(&file)[0].chain,
            ["ordinary Jest test"]
        )
    });
}

#[gpui::test]
fn debug_test_is_disabled_for_pytest(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, view) = setup_worker(&f, cx);
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.test_debug_disabled_reason(&file, None),
            Some(super::DEBUG_UNAVAILABLE)
        );
    });
}

#[gpui::test]
fn stopping_the_run_reaps_the_process(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, view) = setup_worker(&f, cx);
    fs::write(f.project.join("sleep-pytest"), "").unwrap();
    view.update(cx, |view, cx| {
        view.run_tests(Scope::File(file), cx).unwrap()
    });
    let job = f.wait_for_job("test", 0, cx);
    view.update(cx, |view, cx| view.stop_tests(cx));
    wait(cx, |_| job.stopped());
    job.assert_stopped();
}

#[gpui::test]
fn missing_pytest_disables_run_and_offers_an_install_command(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, interpreter) = configure(&f, false);
    let view = open(&f, &file, Some(&interpreter), cx);
    wait(cx, |cx| {
        view.read_with(cx, |view, _| view.pytest_hint().is_some())
    });
    view.update(cx, |view, cx| {
        assert_eq!(view.test_run_disabled_reason(), Some(super::PYTEST_MISSING));
        let hint = view.pytest_hint().unwrap();
        assert_eq!(hint.command, ".venv/bin/python -m pip install pytest");
        assert_eq!(
            view.run_tests(Scope::File(file), cx),
            Err(super::PYTEST_MISSING)
        );
    });
}

#[gpui::test]
fn pytest_results_use_the_opened_root_alias_for_relative_paths(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, interpreter) = configure(&f, true);
    let alias = f.project.with_file_name("project alias");
    symlink(&f.project, &alias).unwrap();
    f.view(cx)
        .update(cx, |view, _| view.project_root = Some(alias.clone()));
    let view = open(&f, &alias.join(TEST_FILE), Some(&interpreter), cx);
    wait_ready(&view, cx);
    run_file(&view, &file, cx);
    view.update(cx, |view, _| {
        view.tests.state.flush_rows();
        let tree = view.tests.state.visible_rows();
        let key = scale_row(&file, "[3-7]");
        let row = tree.get(&key).unwrap();
        assert_eq!(view.tests.state.file_for(row), Some(file.as_path()));
        assert_eq!(tree.get(&key[..2].to_vec()).unwrap().name, "test_models.py");
    });
}

#[gpui::test]
fn a_system_interpreter_with_pytest_outside_its_prefix_is_runnable(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, fake) = configure(&f, false);
    let bin = f.project.join("system/bin");
    fs::create_dir_all(&bin).unwrap();
    let probed = f.project.join("pytest-probed");
    let shim = format!(
        r#"#!/bin/sh
if [ "$1" = -I ] && [ "$2" = -c ]; then
    case "$3" in
        *find_spec*pytest*) : > '{}'; printf '1\n' ;;
        *) exit 1 ;;
    esac
    exit
fi
exec '{}' "$@"
"#,
        probed.display(),
        fake.display(),
    );
    let interpreter = write_python_tool(&bin, "python3", shim.as_bytes());
    f.view(cx).update(cx, |view, _| {
        view.lsp_environment.path = bin.into_os_string();
    });
    let view = open(&f, &file, Some(&interpreter), cx);
    wait_ready(&view, cx);
    wait(cx, |cx| {
        view.read_with(cx, |view, _| {
            view.python
                .model
                .current()
                .is_some_and(|entry| entry.source == tempest_python::detect::Source::System)
        })
    });
    wait(cx, |_| probed.is_file());
    run_file(&view, &file, cx);
    assert!(!argv(&f).is_empty());
}

#[gpui::test]
fn pytest_probe_uses_the_same_working_directory_as_the_run(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let (file, fake) = configure(&f, false);
    let bin = f.project.join("system/bin");
    fs::create_dir_all(&bin).unwrap();
    let probed = f.project.join("pytest-probe-cwd");
    let ran = f.project.join("pytest-run-cwd");
    let shim = format!(
        r#"#!/bin/sh
cwd=$(pwd -P)
if [ "$1" = -I ] && [ "$2" = -c ]; then
    case "$3" in
        *find_spec*pytest*)
            if [ "$cwd" = '{}' ]; then printf '1\n'; else printf '0\n'; fi
            printf '%s\n' "$cwd" > '{}'
            ;;
        *) exit 1 ;;
    esac
    exit
fi
printf '%s\n' "$cwd" > '{}'
exec '{}' "$@"
"#,
        f.project.canonicalize().unwrap().display(),
        probed.display(),
        ran.display(),
        fake.display(),
    );
    let interpreter = write_python_tool(&bin, "python3", shim.as_bytes());
    f.view(cx).update(cx, |view, _| {
        view.lsp_environment.path = bin.into_os_string();
    });
    let view = open(&f, &file, Some(&interpreter), cx);
    wait_ready(&view, cx);
    wait(cx, |_| probed.is_file());
    run_file(&view, &file, cx);
    assert_eq!(
        fs::read_to_string(probed).unwrap().trim(),
        fs::read_to_string(ran).unwrap().trim(),
        "pytest availability must be checked from the package that runs it"
    );
    wait(cx, |cx| {
        view.read_with(cx, |view, _| view.pytest_confirmed(&interpreter))
    });
}
