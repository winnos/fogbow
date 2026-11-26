use std::{
    env,
    ffi::OsStr,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use gpui::{Entity, TestAppContext};
use tempest_test::{RunnerKind, Scope, Status};
use tempest_text::{Change, EditKind, SelectionSet, Transaction};

use crate::{
    foundation::Foundation, project_switch::OpenRecentProject, run_tests::Fixture,
    test_runs::DISCOVERY_DEBOUNCE,
};

const WORKER_TIMEOUT: Duration = Duration::from_secs(30);
static JEST_FIXTURE: Mutex<()> = Mutex::new(());
static VITEST_FIXTURE: Mutex<()> = Mutex::new(());

fn set_runner_manifest(root: &Path) {
    fs::write(
        root.join("package.json"),
        r#"{"devDependencies":{"jest":"30.5.2"}}"#,
    )
    .unwrap();
}

fn open(fixture: &Fixture, source: &Path, cx: &mut TestAppContext) -> Entity<Foundation> {
    let view = fixture.view(cx);
    view.update(cx, |view, cx| view.open_document(source.to_owned(), cx));
    cx.run_until_parked();
    view
}

fn example(fixture: &Fixture) -> PathBuf {
    let file = fixture.project.join("example.test.js");
    fs::write(
        &file,
        "describe('math', () => {\n  test('adds', () => {});\n});\n",
    )
    .unwrap();
    file
}

#[gpui::test]
fn opening_a_test_file_lists_its_tests(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    set_runner_manifest(&fixture.project);
    let file = example(&fixture);
    let view = open(&fixture, &file, cx);
    view.read_with(cx, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(view.test_runner(doc).unwrap().kind, RunnerKind::Jest);
        let tests = view.tests.state.gutter_tests(&file);
        assert_eq!(tests.len(), 2);
        assert_eq!(tests[0].chain, ["math"]);
        assert_eq!(tests[1].chain, ["math", "adds"]);
        assert_eq!(tests[1].row, 1);
    });
}

#[gpui::test]
fn editing_relists_after_the_debounce(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    set_runner_manifest(&fixture.project);
    let file = example(&fixture);
    let view = open(&fixture, &file, cx);
    let insert_newline = |cx: &mut TestAppContext| {
        view.update(cx, |view, cx| {
            let id = view.documents.active.unwrap();
            let doc = view.documents.get_mut(id).unwrap();
            doc.apply(
                &Transaction::new(
                    vec![Change::new(0..0, "\n")],
                    doc.selections.clone(),
                    SelectionSet::caret(1),
                ),
                EditKind::Isolated,
                Duration::ZERO,
            )
            .unwrap();
            cx.notify();
        });
        cx.run_until_parked();
    };
    let rows = |cx: &TestAppContext| {
        view.read_with(cx, |view, _| {
            view.tests
                .state
                .gutter_tests(&file)
                .iter()
                .map(|test| test.row)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(rows(cx), [0, 1]);
    insert_newline(cx);
    cx.executor().advance_clock(DISCOVERY_DEBOUNCE / 2);
    cx.run_until_parked();
    insert_newline(cx);
    cx.executor().advance_clock(DISCOVERY_DEBOUNCE / 2);
    cx.run_until_parked();
    assert_eq!(rows(cx), [0, 1]);
    cx.executor().advance_clock(DISCOVERY_DEBOUNCE);
    cx.run_until_parked();
    assert_eq!(rows(cx), [2, 3]);
}

#[gpui::test]
fn a_file_without_a_runner_lists_nothing(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let file = example(&fixture);
    let view = open(&fixture, &file, cx);
    view.read_with(cx, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.buffer.is_some());
        assert!(view.test_runner(doc).is_none());
        assert!(view.tests.state.gutter_tests(&file).is_empty());
        assert!(view.tests.state.tree.file(&file).is_none());
    });
}

#[gpui::test]
fn an_untrusted_folder_does_not_list_or_start_tests(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, false);
    set_runner_manifest(&fixture.project);
    let file = example(&fixture);
    let view = open(&fixture, &file, cx);
    view.update(cx, |view, cx| {
        view.answer_folder_trust(false, cx);
        assert_eq!(view.server_trust(), Some(false));
        assert!(view.tests.state.gutter_tests(&file).is_empty());
        assert!(view.run_tests(Scope::File(file), cx).is_err());
        assert!(view.tests.requests.is_empty());
    });
}

fn wait_for_worker(
    view: &Entity<Foundation>,
    cx: &mut TestAppContext,
    ready: impl Fn(&Foundation) -> bool,
) {
    let deadline = Instant::now() + WORKER_TIMEOUT;
    loop {
        cx.run_until_parked();
        if view.read_with(cx, |view, _| ready(view)) {
            return;
        }
        view.read_with(cx, |view, _| {
            view.tests
                .wake
                .as_ref()
                .expect("test worker")
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| {
                    panic!(
                        "test runner did not settle: {error}, {:?}",
                        view.tests.state.error
                    )
                });
        });
    }
}

fn real_runner_case(cx: &mut TestAppContext, kind: RunnerKind, lock: &Mutex<()>, name: &str) {
    let _guard = lock.lock().unwrap_or_else(|error| error.into_inner());
    let runner = kind.name();
    let prepared = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(format!("{runner}-sample"))
        .canonicalize()
        .unwrap();
    let path_env = env::var_os("PATH").unwrap_or_default();
    if tempest_process::find_executable_in(OsStr::new("node"), &path_env, &prepared).is_none() {
        eprintln!("skipped: {name}: node is not on PATH");
        return;
    }
    if !prepared.join("node_modules/.bin").join(runner).is_file() {
        eprintln!("skipped: {name}: run fixtures/{runner}-sample/prepare.sh");
        return;
    }
    let fixture = Fixture::new(cx, true);
    symlink(
        prepared.join("node_modules"),
        fixture.project.join("node_modules"),
    )
    .unwrap();
    fs::copy(
        prepared.join("package.json"),
        fixture.project.join("package.json"),
    )
    .unwrap();
    fs::create_dir(fixture.project.join("src")).unwrap();
    let file = fixture.project.join("src/math.test.js");
    fs::copy(prepared.join("src/math.test.js"), &file).unwrap();
    let view = open(&fixture, &file, cx);
    let name = "top level (parens) passes";
    view.update(cx, |view, cx| {
        assert_eq!(
            view.test_runner(view.documents.active().unwrap())
                .unwrap()
                .kind,
            kind
        );
        let chain = view
            .tests
            .state
            .gutter_tests(&file)
            .into_iter()
            .find(|test| test.chain == [name])
            .unwrap()
            .chain;
        let scope = view.tests.state.scope_for(&file, &chain);
        assert!(matches!(&scope, Scope::Test { names, .. } if names == &[name]));
        view.run_environment = Some(path_env);
        view.tests.spawn_worker = true;
        view.run_tests(scope, cx).unwrap();
    });
    wait_for_worker(&view, cx, |view| !view.tests.state.running);
    view.read_with(cx, |view, _| {
        let state = &view.tests.state;
        assert!(state.tree.complete, "{:?}", state.error);
        let node = state
            .tree
            .file(&file)
            .unwrap()
            .children
            .iter()
            .find(|test| test.name == name)
            .unwrap();
        assert_eq!(node.status, Status::Passed);
        assert!(node.duration_ms.is_some());
        if kind == RunnerKind::Vitest {
            assert!(
                node.output
                    .iter()
                    .any(|text| text.contains("hello from test"))
            );
        } else {
            assert!(node.output.is_empty());
        }
    });
    cx.quit();
}

#[gpui::test]
fn real_vitest_test_run_reaches_the_workbench(cx: &mut TestAppContext) {
    real_runner_case(
        cx,
        RunnerKind::Vitest,
        &VITEST_FIXTURE,
        "real_vitest_test_run_reaches_the_workbench",
    );
}

#[gpui::test]
fn real_jest_test_run_reaches_the_workbench(cx: &mut TestAppContext) {
    real_runner_case(
        cx,
        RunnerKind::Jest,
        &JEST_FIXTURE,
        "real_jest_test_run_reaches_the_workbench",
    );
}

struct RunnerProcess(libc::pid_t);

impl RunnerProcess {
    fn alive(&self) -> bool {
        unsafe { libc::kill(self.0, 0) == 0 }
    }
}

impl Drop for RunnerProcess {
    fn drop(&mut self) {
        if self.alive() {
            unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }
}

fn live_test_run(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>, RunnerProcess) {
    let fixture = Fixture::new(cx, true);
    set_runner_manifest(&fixture.project);
    let file = example(&fixture);
    let bin = fixture.project.join("node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    symlink("/bin/sh", bin.join("node")).unwrap();
    let runner = bin.join("jest");
    fs::write(&runner, r#"#!/bin/sh
printf '%s\n' "$$" > runner.pid
printf '%s{"event":"start","file":"%s","names":["math","adds"]}\n' "$TEMPEST_TEST_MARKER" "$PWD/example.test.js"
exec /bin/sleep 60
"#).unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    let view = open(&fixture, &file, cx);
    view.update(cx, |view, cx| {
        view.run_environment = Some(bin.into());
        view.tests.spawn_worker = true;
        view.run_tests(Scope::File(file.clone()), cx).unwrap();
    });
    wait_for_worker(&view, cx, |view| {
        view.tests
            .state
            .gutter_tests(&file)
            .iter()
            .any(|test| test.status == Status::Running)
    });
    let pid = fs::read_to_string(fixture.project.join("runner.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(pid > 1);
    let process = RunnerProcess(pid);
    assert!(process.alive());
    (fixture, view, process)
}

#[gpui::test]
fn switching_projects_kills_a_running_test_run(cx: &mut TestAppContext) {
    let (fixture, view, process) = live_test_run(cx);
    cx.update(|app| {
        app.dispatch_action(&OpenRecentProject {
            path: fixture.next.clone(),
        })
    });
    wait_for_worker(&view, cx, |_| !process.alive());
    assert!(!view.read_with(cx, |view, _| view.tests.state.running));
    cx.quit();
}

#[gpui::test]
fn quitting_kills_a_running_test_run(cx: &mut TestAppContext) {
    let (_fixture, _view, process) = live_test_run(cx);
    cx.quit();
    assert!(!process.alive());
}
