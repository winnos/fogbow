use std::{
    env,
    ffi::OsStr,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use gpui::{Entity, TestAppContext, VisualTestContext};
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
        assert!(
            !crate::state::actions::ActionId::RunTestsInFile
                .spec()
                .enabled(&view.action_context(), true)
        );
        assert!(view.tests.requests.is_empty());
    });
}

#[gpui::test]
fn direct_test_runs_are_refused_during_quit_or_project_switch(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    set_runner_manifest(&fixture.project);
    let bin = fixture.project.join("node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    symlink("/usr/bin/true", bin.join("jest")).unwrap();
    let file = example(&fixture);
    let view = open(&fixture, &file, cx);
    view.update(cx, |view, cx| {
        assert!(
            view.test_runner(view.documents.active().unwrap())
                .unwrap()
                .bin
                .is_some()
        );
        for (quitting, switching) in [(true, false), (false, true)] {
            view.quit_started = quitting;
            view.project_switch_waiting = switching;
            assert!(view.run_tests(Scope::File(file.clone()), cx).is_err());
            assert!(view.tests.requests.is_empty());
            assert!(!view.tests.state.running);
        }
        view.quit_started = false;
        view.project_switch_waiting = false;
    });
}

pub(crate) fn wait_for_worker(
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

pub(crate) fn fixture_slot(kind: RunnerKind) -> &'static Mutex<()> {
    match kind {
        RunnerKind::Jest => &JEST_FIXTURE,
        RunnerKind::Vitest => &VITEST_FIXTURE,
        _ => unreachable!("real UI fixtures cover Jest and Vitest"),
    }
}

fn real_runner_case(cx: &mut TestAppContext, kind: RunnerKind, name: &str) {
    let _guard = fixture_slot(kind)
        .lock()
        .unwrap_or_else(|error| error.into_inner());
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
    view.update(cx, |view, _| {
        assert_eq!(
            view.test_runner(view.documents.active().unwrap())
                .unwrap()
                .kind,
            kind
        );
        view.run_environment = Some(path_env);
        view.tests.spawn_worker = true;
    });
    for names in [
        &["math", "add", "adds two numbers"][..],
        &["top level (parens) passes"][..],
    ] {
        let row = view.read_with(cx, |view, _| {
            view.tests
                .state
                .gutter_tests(&file)
                .into_iter()
                .find(|test| test.chain == names)
                .unwrap()
                .row
        });
        choose_gutter_row(&fixture, &view, row, cx);
        view.read_with(cx, |view, _| {
            assert!(matches!(&view.tests.state.last.as_ref().unwrap().scope,
                Scope::Test { file: selected, names: chain } if selected == &file && chain == names));
        });
        wait_for_worker(&view, cx, |view| !view.tests.state.running);
        view.read_with(cx, |view, _| {
            let state = &view.tests.state;
            assert!(state.tree.complete, "{:?}", state.error);
            let mut children = state.tree.file(&file).unwrap().children.as_slice();
            for (index, &name) in names.iter().enumerate() {
                let node = children.iter().find(|test| test.name == name).unwrap();
                if index == names.len() - 1 {
                    assert_eq!(node.status, Status::Passed);
                    assert!(node.duration_ms.is_some());
                    if kind == RunnerKind::Vitest && names.len() == 1 {
                        assert!(
                            node.output
                                .iter()
                                .any(|text| text.contains("hello from test"))
                        );
                    } else {
                        assert!(node.output.is_empty());
                    }
                }
                children = &node.children;
            }
        });
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        assert_eq!(
            crate::run_lane_tests::paint(&mut visual).icons[&row].0,
            Status::Passed
        );
    }
    cx.quit();
}

#[gpui::test]
fn real_vitest_gutter_run_reports_statuses_and_durations(cx: &mut TestAppContext) {
    real_runner_case(
        cx,
        RunnerKind::Vitest,
        "real_vitest_gutter_run_reports_statuses_and_durations",
    );
}

#[gpui::test]
fn real_jest_gutter_run_reports_statuses_and_durations(cx: &mut TestAppContext) {
    real_runner_case(
        cx,
        RunnerKind::Jest,
        "real_jest_gutter_run_reports_statuses_and_durations",
    );
}

pub(crate) fn choose_gutter_row(
    fixture: &Fixture,
    view: &Entity<Foundation>,
    row: usize,
    cx: &mut TestAppContext,
) {
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    let icon = crate::run_lane_tests::paint(&mut visual).icons[&row]
        .2
        .center();
    crate::git_gutter_tests::click(&mut visual, icon);
    view.read_with(&visual, |view, _| {
        assert!(view.tests.menu_target.is_some());
        assert!(view.menu.as_ref().unwrap().state.levels[0].rows[0].enabled);
    });
    visual.simulate_keystrokes("down enter");
    visual.run_until_parked();
}

fn install_stub_runner(fixture: &Fixture, body: &str) -> PathBuf {
    set_runner_manifest(&fixture.project);
    let bin = fixture.project.join("node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    symlink("/bin/sh", bin.join("node")).unwrap();
    let runner = bin.join("jest");
    fs::write(&runner, body).unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

#[gpui::test]
fn choosing_run_starts_a_run_with_the_rows_scope(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    install_stub_runner(&fixture, "#!/bin/sh\nexit 0\n");
    let file = example(&fixture);
    let view = open(&fixture, &file, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert_eq!(
        crate::run_lane_tests::paint(&mut visual)
            .icons
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [0, 1]
    );
    choose_gutter_row(&fixture, &view, 1, cx);
    view.update(cx, |view, cx| {
        assert_eq!(
            view.tests.requests.last().unwrap().scope,
            Scope::Test {
                file: file.clone(),
                names: vec!["math".into(), "adds".into()],
            }
        );
        view.stop_tests(cx);
    });
    choose_gutter_row(&fixture, &view, 0, cx);
    view.update(cx, |view, cx| {
        assert_eq!(
            view.tests.requests.last().unwrap().scope,
            Scope::Failed(vec![(file.clone(), vec!["math".into(), "adds".into()]),])
        );
        view.stop_tests(cx);
    });

    view.update(cx, |view, cx| {
        let id = view.documents.active.unwrap();
        let doc = view.documents.get_mut(id).unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let start = buffer.to_string().find("'adds'").unwrap();
        doc.apply(
            &Transaction::new(
                vec![Change::new(start..start + "'adds'".len(), "name")],
                doc.selections.clone(),
                SelectionSet::caret(0),
            ),
            EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
        cx.notify();
    });
    cx.run_until_parked();
    cx.executor().advance_clock(DISCOVERY_DEBOUNCE);
    cx.run_until_parked();
    choose_gutter_row(&fixture, &view, 0, cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.tests.requests.last().unwrap().scope, Scope::File(file));
    });
}

#[gpui::test]
fn run_tests_in_file_runs_the_file_scope(cx: &mut TestAppContext) {
    use crate::{actions::RunTestsInFile, state::actions::ActionId};

    let fixture = Fixture::new(cx, true);
    install_stub_runner(&fixture, "#!/bin/sh\nexit 0\n");
    let file = example(&fixture);
    let view = open(&fixture, &file, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.update(|window, cx| {
        assert!(view.read_with(cx, |view, _| {
            ActionId::RunTestsInFile
                .spec()
                .enabled(&view.action_context(), true)
        }));
        view.update(cx, |view, cx| view.focus_editor(window, cx));
        window.dispatch_action(Box::new(RunTestsInFile), cx);
    });
    view.read_with(&visual, |view, _| {
        assert_eq!(view.tests.requests[0].scope, Scope::File(file));
        assert!(
            !ActionId::RunTestsInFile
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
}

#[gpui::test]
fn the_run_menu_keeps_tests_that_share_a_line_reachable_after_horizontal_scroll(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx, true);
    install_stub_runner(&fixture, "#!/bin/sh\nexit 0\n");
    let file = fixture.project.join("same-line.test.js");
    fs::write(
        &file,
        format!(
            "const {} = 0;\ntest('first', () => {{}}); test('second', () => {{}});\n",
            "a".repeat(500)
        ),
    )
    .unwrap();
    let view = open(&fixture, &file, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    let before = crate::run_lane_tests::paint(&mut visual).icons[&1]
        .2
        .center();
    view.update(&mut visual, |view, cx| view.scroll_editor(300., 0., cx));
    let icon = crate::run_lane_tests::paint(&mut visual).icons[&1]
        .2
        .center();
    assert_eq!(icon, before);
    view.read_with(&visual, |view, _| {
        assert!(view.documents.active().unwrap().viewport.borrow().x >= 300.);
    });
    crate::git_gutter_tests::click(&mut visual, icon);
    view.read_with(&visual, |view, _| {
        let menu = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(
            menu.iter().map(|row| row.title()).collect::<Vec<_>>(),
            [
                "Run 'first'",
                "Run 'second'",
                "Debug 'first'",
                "Debug 'second'",
                "Run 'first' with Coverage",
                "Run 'second' with Coverage",
            ]
        );
    });
    visual.simulate_keystrokes("down down enter");
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.tests.requests[0].scope,
            Scope::Test {
                file,
                names: vec!["second".into()],
            }
        );
    });
}

#[gpui::test]
fn a_stub_runner_run_updates_the_gutter_icons(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let bin = install_stub_runner(
        &fixture,
        r#"#!/bin/sh
printf '%s{"event":"start","file":"%s","names":["math","adds"]}\n' "$TEMPEST_TEST_MARKER" "$PWD/example.test.js"
printf '%s{"event":"result","file":"%s","names":["math","adds"],"status":"passed","duration":7,"messages":[]}\n' "$TEMPEST_TEST_MARKER" "$PWD/example.test.js"
"#,
    );
    let file = example(&fixture);
    let view = open(&fixture, &file, cx);
    view.update(cx, |view, _| {
        view.run_environment = Some(bin.into());
        view.tests.spawn_worker = true;
    });
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    assert_eq!(
        crate::run_lane_tests::paint(&mut visual).icons[&1].0,
        Status::Unknown
    );
    choose_gutter_row(&fixture, &view, 1, cx);
    wait_for_worker(&view, cx, |view| !view.tests.state.running);
    assert_eq!(
        crate::run_lane_tests::paint(&mut visual).icons[&1].0,
        Status::Passed
    );
    cx.quit();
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

fn debug_gutter_menu(
    fixture: &Fixture,
    view: &Entity<Foundation>,
    row: usize,
    cx: &mut TestAppContext,
) -> VisualTestContext {
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.update(|window, app| view.update(app, |view, cx| view.focus_editor(window, cx)));
    let icon = crate::run_lane_tests::paint(&mut visual).icons[&row]
        .2
        .center();
    crate::git_gutter_tests::click(&mut visual, icon);
    visual.run_until_parked();
    visual
}

fn debug_runner_fixture(
    fixture: &Fixture,
    kind: RunnerKind,
    cx: &mut TestAppContext,
) -> (PathBuf, PathBuf, Entity<Foundation>) {
    let package = kind.package();
    fs::write(
        fixture.project.join("package.json"),
        format!(r#"{{"devDependencies":{{"{package}":"*"}}}}"#),
    )
    .unwrap();
    let modules = fixture.project.join("node_modules");
    let dir = modules.join(package);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("package.json"),
        format!(r#"{{"bin":{{"{}":"cli.js"}}}}"#, kind.name()),
    )
    .unwrap();
    let entry = dir.join("cli.js");
    fs::write(&entry, "").unwrap();
    fs::create_dir_all(modules.join(".bin")).unwrap();
    symlink("/usr/bin/true", modules.join(".bin").join(kind.name())).unwrap();
    let file = example(fixture);
    let source = match kind {
        RunnerKind::Mocha => Some("describe('math', () => {\n  it('adds', () => {});\n});\n"),
        RunnerKind::Playwright => {
            Some("test.describe('math', () => {\n  test('adds', () => {});\n});\n")
        }
        RunnerKind::Karma => Some("describe('math', () => {\n  it('adds', () => {});\n});\n"),
        _ => None,
    };
    if let Some(source) = source {
        fs::write(&file, source).unwrap();
    }
    let view = open(fixture, &file, cx);
    (file, entry, view)
}

#[gpui::test]
fn debugging_a_mocha_test_launches_the_mocha_entry(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (file, entry, view) = debug_runner_fixture(&fixture, RunnerKind::Mocha, cx);
    let mut visual = debug_gutter_menu(&fixture, &view, 1, cx);
    visual.simulate_keystrokes("down down enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        assert_eq!(
            request.target,
            crate::state::debug::LaunchKind::Program(entry)
        );
        assert_eq!(
            request.args,
            [
                file.to_str().unwrap(),
                "--grep",
                "^math adds$",
                "--timeout",
                "0"
            ]
        );
    });
}

#[gpui::test]
fn debugging_a_playwright_test_launches_cli_js(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (file, entry, view) = debug_runner_fixture(&fixture, RunnerKind::Playwright, cx);
    assert_eq!(
        fs::read_to_string(&file).unwrap().lines().nth(1),
        Some("  test('adds', () => {});")
    );
    let mut visual = debug_gutter_menu(&fixture, &view, 1, cx);
    visual.simulate_keystrokes("down down enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        assert_eq!(
            request.target,
            crate::state::debug::LaunchKind::Program(entry)
        );
        assert!(
            request.args[1].ends_with(r"/example\.test\.js:2"),
            "{:?}",
            request.args
        );
        assert_eq!(
            &request.args[2..],
            [
                "-g",
                r"(^| )(math adds)( @\S+)*$",
                "--workers=1",
                "--timeout=0"
            ]
        );
    });
}

#[gpui::test]
fn debugging_a_playwright_result_keeps_the_title_for_a_stale_line(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (file, _, view) = debug_runner_fixture(&fixture, RunnerKind::Playwright, cx);
    view.update(cx, |view, cx| {
        view.close_document(view.documents.active.unwrap(), cx);
        view.sync_test_discovery(cx);
    });
    fs::write(
        &file,
        "test('replacement', () => {});\ntest('selected', () => {});\n",
    )
    .unwrap();
    let key = vec![
        "results".into(),
        file.to_string_lossy().into_owned(),
        "selected".into(),
    ];
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            view.show_tool_window(crate::state::dock::ToolWindowId::Tests, window, cx);
            let epoch = view.tests.state.begin(crate::state::test_runs::LastRun {
                package_dir: fixture.project.clone(),
                scope: Scope::File(file.clone()),
                options: Default::default(),
                coverage: false,
            });
            view.tests.last_runner = Some(RunnerKind::Playwright);
            let mut report = tempest_test::parse_report(
                serde_json::json!({"testResults": [{
                    "name": file, "status": "passed", "assertionResults": [
                        {"title": "selected", "status": "passed", "project": "chromium"}
                    ]
                }]})
                .to_string()
                .as_bytes(),
            )
            .unwrap();
            report.files[0].tests[0].line = Some(1);
            view.update_test_run(
                epoch,
                Ok(tempest_test::TestEvent::Completed {
                    report: Some(report),
                    code: Some(0),
                    signal: None,
                }),
                cx,
            );
            view.tests.state.flush_rows();
            view.tests.state.rows.select(Some(key.clone()));
            cx.notify();
        });
    });
    visual.run_until_parked();
    visual.update(|window, app| {
        view.update(app, |view, cx| view.debug_test_result(&key, window, cx));
    });
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        assert!(request.args[1].ends_with(r"/example\.test\.js:1"));
        assert_eq!(&request.args[2..4], ["-g", r"(^| )(selected)( @\S+)*$"]);
    });
}

#[gpui::test]
fn debugging_a_dirty_playwright_test_keeps_the_title_filter(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (file, _, view) = debug_runner_fixture(&fixture, RunnerKind::Playwright, cx);
    let original = fs::read_to_string(&file).unwrap();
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
    cx.executor().advance_clock(DISCOVERY_DEBOUNCE);
    cx.run_until_parked();

    let mut visual = debug_gutter_menu(&fixture, &view, 2, cx);
    visual.simulate_keystrokes("down down enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        assert!(view.documents.active().unwrap().dirty);
        assert!(request.args[1].ends_with(r"/example\.test\.js"));
        assert_eq!(
            &request.args[2..],
            [
                "-g",
                r"(^| )(math adds)( @\S+)*$",
                "--workers=1",
                "--timeout=0"
            ]
        );
    });
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
}

#[gpui::test]
fn the_gutter_menu_enables_debug_for_mocha_and_playwright(cx: &mut TestAppContext) {
    for kind in [RunnerKind::Mocha, RunnerKind::Playwright] {
        let fixture = Fixture::new(cx, true);
        let (_, _, view) = debug_runner_fixture(&fixture, kind, cx);
        let visual = debug_gutter_menu(&fixture, &view, 1, cx);
        view.read_with(&visual, |view, _| {
            let row = &view.menu.as_ref().unwrap().state.levels[0].rows[1];
            assert_eq!(row.title(), "Debug 'adds'");
            assert!(row.enabled, "{kind:?}: {:?}", row.disabled_reason);
        });
    }
}

#[gpui::test]
fn debug_stays_disabled_for_karma_with_the_new_reason(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (_, _, view) = debug_runner_fixture(&fixture, RunnerKind::Karma, cx);
    let visual = debug_gutter_menu(&fixture, &view, 1, cx);
    view.read_with(&visual, |view, _| {
        let row = &view.menu.as_ref().unwrap().state.levels[0].rows[1];
        assert_eq!(row.title(), "Debug 'adds'");
        assert!(!row.enabled);
        assert_eq!(
            row.disabled_reason,
            Some("Debug is available for Jest, Vitest, Mocha and Playwright")
        );
    });
}

#[gpui::test]
fn a_playwright_spec_in_a_vite_package_lists_and_runs_with_playwright(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (_, entry, _) = debug_runner_fixture(&fixture, RunnerKind::Playwright, cx);
    fs::write(
        fixture.project.join("package.json"),
        r#"{"devDependencies":{"vitest":"5","@playwright/test":"1"}}"#,
    )
    .unwrap();
    let file = fixture.project.join("auth.spec.js");
    fs::write(&file, "import { test } from '@playwright/test';\ntest.describe('auth', () => {\n  test('logs in', () => {});\n});\n").unwrap();
    let view = open(&fixture, &file, cx);
    view.read_with(cx, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(view.test_runner(doc).unwrap().kind, RunnerKind::Playwright);
        assert_eq!(
            view.tests.state.gutter_tests(&file)[1].chain,
            ["auth", "logs in"]
        );
    });
    let mut visual = debug_gutter_menu(&fixture, &view, 2, cx);
    visual.simulate_keystrokes("down down enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        assert_eq!(
            request.target,
            crate::state::debug::LaunchKind::Program(entry)
        );
    });
    view.update(&mut visual, |view, cx| {
        let scope = view
            .tests
            .state
            .scope_for(&file, &["auth".into(), "logs in".into()], Some(3));
        view.run_tests(scope, cx).unwrap();
        assert_eq!(view.tests.last_runner, Some(RunnerKind::Playwright));
        assert_eq!(
            view.tests.requests[0].scope,
            Scope::Test {
                file,
                names: vec!["auth".into(), "logs in".into()]
            }
        );
    });
}

fn tests_window_fixture(
    source: &str,
    cx: &mut TestAppContext,
) -> (Fixture, PathBuf, Entity<Foundation>, VisualTestContext) {
    let fixture = Fixture::new(cx, true);
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    let file = fixture.project.join("example.test.js");
    fs::write(&file, source).unwrap();
    let view = open(&fixture, &file, cx);
    view.update(cx, |view, cx| {
        view.run_tests(Scope::All, cx).unwrap();
        view.stop_tests(cx);
        view.tests.requests.clear();
    });
    let visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.run_until_parked();
    (fixture, file, view, visual)
}

fn click_tests_control(visual: &mut VisualTestContext, selector: &'static str) {
    let at = visual.debug_bounds(selector).expect(selector).center();
    visual.simulate_click(at, Default::default());
    visual.run_until_parked();
}

fn right_click_tests_control(visual: &mut VisualTestContext, selector: &'static str) {
    let at = visual.debug_bounds(selector).expect(selector).center();
    visual.simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
    visual.simulate_mouse_up(at, gpui::MouseButton::Right, Default::default());
    visual.run_until_parked();
}

const TESTS_WINDOW_SOURCE: &str =
    "describe('math', () => {\n  test('adds', () => {});\n  test('subtracts', () => {});\n});\n";

#[gpui::test]
fn the_tests_toolbar_runs_the_selected_test(cx: &mut TestAppContext) {
    let (fixture, file, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    click_tests_control(&mut visual, "tests-row-3");
    click_tests_control(&mut visual, "tests-run");
    view.read_with(&visual, |view, _| {
        let [request] = view.tests.requests.as_slice() else {
            panic!("expected one run: {:?}", view.tests.requests);
        };
        assert_eq!(request.package_dir, fixture.project);
        assert_eq!(
            request.scope,
            Scope::Test {
                file,
                names: vec!["math".into(), "adds".into()]
            }
        );
    });
}

#[gpui::test]
fn a_selected_suite_runs_its_descendant_leaves(cx: &mut TestAppContext) {
    let (_fixture, file, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    click_tests_control(&mut visual, "tests-row-2");
    click_tests_control(&mut visual, "tests-run");
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.tests.requests[0].scope,
            Scope::Failed(vec![
                (file.clone(), vec!["math".into(), "adds".into()]),
                (file, vec!["math".into(), "subtracts".into()]),
            ])
        );
    });
}

#[gpui::test]
fn a_selected_suite_with_a_dynamic_test_runs_the_file(cx: &mut TestAppContext) {
    let (_fixture, file, view, mut visual) = tests_window_fixture(
        "const title = 'adds';\ndescribe('math', () => { test(title, () => {}); });\n",
        cx,
    );
    click_tests_control(&mut visual, "tests-row-2");
    click_tests_control(&mut visual, "tests-run");
    view.read_with(&visual, |view, _| {
        assert_eq!(view.tests.requests[0].scope, Scope::File(file));
    });
}

#[gpui::test]
fn a_selected_file_row_runs_the_file(cx: &mut TestAppContext) {
    let (_fixture, file, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    click_tests_control(&mut visual, "tests-row-1");
    click_tests_control(&mut visual, "tests-run");
    view.read_with(&visual, |view, _| {
        assert_eq!(view.tests.requests[0].scope, Scope::File(file));
    });
}

#[gpui::test]
fn run_is_disabled_without_a_selection_with_a_reason(cx: &mut TestAppContext) {
    let (_fixture, _, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    click_tests_control(&mut visual, "tests-row-0");
    click_tests_control(&mut visual, "tests-run");
    view.read_with(&visual, |view, _| {
        assert!(view.tests.requests.is_empty());
        assert_eq!(
            view.tooltips.content_for("tests-run").unwrap().lines(),
            ["Select a test or test file to run"]
        );
    });
}

#[gpui::test]
fn the_row_menu_offers_run_and_debug(cx: &mut TestAppContext) {
    let (_fixture, file, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    right_click_tests_control(&mut visual, "tests-row-3");
    view.read_with(&visual, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(
            rows.iter()
                .map(|row| (row.title(), row.enabled))
                .collect::<Vec<_>>(),
            [
                ("Run 'adds'", true),
                ("Debug 'adds'", true),
                ("Run 'adds' with Coverage", true)
            ],
        );
    });
    click_tests_control(&mut visual, "menu-row-0-0");
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.tests.requests[0].scope,
            Scope::Test {
                file,
                names: vec!["math".into(), "adds".into()]
            }
        );
    });
}

#[gpui::test]
fn the_row_menu_debug_uses_the_rows_source_chain(cx: &mut TestAppContext) {
    let (_fixture, _, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    click_tests_control(&mut visual, "tests-row-3");
    right_click_tests_control(&mut visual, "tests-row-4");
    visual.simulate_keystrokes("down down enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        assert_eq!(&request.args[2..4], ["-t", "^math subtracts$"]);
        assert!(view.tests.requests.is_empty());
    });
}

#[gpui::test]
fn a_stopped_newer_test_debug_launch_cannot_be_replaced_by_an_older_lookup(
    cx: &mut TestAppContext,
) {
    use crate::state::debug::{DebugAction, DebugCommand, Phase};
    use tempest_dap::{EndReason, SessionEvent};

    let fixture = Fixture::new(cx, true);
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    let file = example(&fixture);
    let view = open(&fixture, &file, cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.run_until_parked();
    let (release, gate) = futures::channel::oneshot::channel();
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            assert!(view.test_debug_disabled_reason(&file, None).is_none());
            view.tests.debug_lookup_gate = Some(gate);
            view.debug_test(&file, &["math".into()], Some(1), None, window, cx);
            view.debug_test(
                &file,
                &["math".into(), "adds".into()],
                Some(2),
                None,
                window,
                cx,
            );
        });
    });
    visual.run_until_parked();
    view.update(&mut visual, |view, cx| {
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected the newer launch: {:?}", view.debug_commands());
        };
        assert_eq!(request.name, "adds");
        view.debug_act(DebugAction::Stop);
        view.debug_inject(
            SessionEvent::Ended {
                reason: EndReason::Disconnected,
            },
            cx,
        );
    });
    release.send(()).unwrap();
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.debug_commands()
                .iter()
                .filter(|cmd| matches!(cmd, DebugCommand::Launch(_)))
                .count(),
            1,
            "the older lookup launched after Stop",
        );
        assert_eq!(view.debug.controller.phase, Phase::Idle);
    });
}

#[gpui::test]
fn the_gutter_menu_offers_debug_after_run(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    let view = open(&fixture, &example(&fixture), cx);
    let visual = debug_gutter_menu(&fixture, &view, 1, cx);
    view.read_with(&visual, |view, _| {
        let level = &view.menu.as_ref().unwrap().state.levels[0];
        let rows = level
            .rows
            .iter()
            .map(|row| (row.title(), row.enabled))
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [
                ("Run 'adds'", true),
                ("Debug 'adds'", true),
                ("Run 'adds' with Coverage", true)
            ]
        );
    });
}

#[gpui::test]
fn the_typescript_test_gutter_also_runs_the_file_with_node(cx: &mut TestAppContext) {
    use crate::state::menu::Effect;

    let fixture = Fixture::new(cx, true);
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    let file = example(&fixture).with_extension("ts");
    fs::rename(file.with_extension("js"), &file).unwrap();
    let node = fixture.project.with_file_name("bin").join("node");
    fs::write(
        &node,
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo v24.1.0; else echo \"$1\" > ran-file; fi\n",
    )
    .unwrap();
    fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
    let view = open(&fixture, &file, cx);
    let mut visual = debug_gutter_menu(&fixture, &view, 1, cx);
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
            assert_eq!(
                rows.iter().map(|row| row.title()).collect::<Vec<_>>(),
                [
                    "Run 'adds'",
                    "Debug 'adds'",
                    "Run File with Node",
                    "Run 'adds' with Coverage"
                ]
            );
            assert!(rows[2].enabled);
            view.menu_effect(Effect::Pick(2), window, cx);
        });
    });
    crate::run_tests::wait(cx, |cx| {
        view.read_with(cx, |view, _| {
            view.runs
                .model
                .current()
                .is_some_and(|run| matches!(run.state, crate::state::runs::State::Exited(_)))
        })
    });
    assert_eq!(
        fs::read_to_string(fixture.project.join("ran-file")).unwrap(),
        "example.test.ts\n"
    );
}

#[gpui::test]
fn choosing_debug_launches_the_runner_entry_with_the_name_filter(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    let file = example(&fixture);
    let view = open(&fixture, &file, cx);
    let mut visual = debug_gutter_menu(&fixture, &view, 1, cx);
    visual.simulate_keystrokes("down down enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        assert_eq!(
            request.target,
            crate::state::debug::LaunchKind::Program(
                fixture.project.join("node_modules/jest/cli.js")
            )
        );
        assert_eq!(request.cwd, fixture.project);
        assert_eq!(
            request.args,
            [
                "--runTestsByPath",
                file.to_str().unwrap(),
                "-t",
                "^math adds$",
                "-i",
                "--testTimeout=86400000",
            ]
        );
        assert!(view.tests.state.last.is_none());
        assert!(view.tests.requests.is_empty());
    });
}

#[gpui::test]
fn debugging_a_describe_passes_its_descendant_leaves(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    let file = fixture.project.join("example.test.js");
    fs::write(&file, "describe('math', () => {\n  test('adds', () => {});\n  describe('nested', () => {\n    test('subtracts', () => {});\n  });\n});\n").unwrap();
    let view = open(&fixture, &file, cx);
    let mut visual = debug_gutter_menu(&fixture, &view, 0, cx);
    visual.simulate_keystrokes("down down enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        assert_eq!(
            &request.args[2..4],
            ["-t", "^(math adds|math nested subtracts)$"]
        );
    });
}

#[gpui::test]
fn debugging_a_describe_with_a_dynamic_descendant_uses_the_whole_file(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    let file = fixture.project.join("example.test.js");
    fs::write(
        &file,
        "const name = 'adds';\ndescribe('math', () => {\n  test(name, () => {});\n});\n",
    )
    .unwrap();
    let view = open(&fixture, &file, cx);
    let mut visual = debug_gutter_menu(&fixture, &view, 1, cx);
    visual.simulate_keystrokes("down down enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let [crate::state::debug::DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        assert_eq!(
            request.args,
            [
                "--runTestsByPath",
                file.to_str().unwrap(),
                "-i",
                "--testTimeout=86400000"
            ]
        );
    });
}

#[gpui::test]
fn debug_is_disabled_with_a_reason_when_the_runner_entry_is_missing(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    install_stub_runner(&fixture, "#!/bin/sh\nexit 0\n");
    let view = open(&fixture, &example(&fixture), cx);
    let visual = debug_gutter_menu(&fixture, &view, 1, cx);
    view.read_with(&visual, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(rows[0].enabled);
        assert!(!rows[1].enabled);
        assert_eq!(
            view.tooltips.content_for("menu-0-1").unwrap().lines(),
            ["The runner entry is missing or the runner is outside the project"]
        );
        assert!(view.debug_commands().is_empty());
    });
}

#[gpui::test]
fn rerun_while_running_kills_the_old_runner_and_tracks_only_the_new_one(cx: &mut TestAppContext) {
    let (fixture, view, old) = live_test_run(cx);
    let file = fixture.project.join("example.test.js");
    let pid_file = fixture.project.join("runner.pid");
    fs::remove_file(&pid_file).unwrap();
    let first_epoch = view.update(cx, |view, cx| {
        assert!(view.tests_can_rerun());
        let epoch = (1..=8)
            .find(|epoch| view.tests.state.accepts(*epoch))
            .expect("the live run's epoch");
        view.rerun_tests(false, cx);
        epoch
    });
    wait_for_worker(&view, cx, |view| {
        view.tests
            .state
            .gutter_tests(&file)
            .iter()
            .any(|test| test.status == Status::Running)
    });
    let deadline = Instant::now() + WORKER_TIMEOUT;
    while old.alive() && Instant::now() < deadline {
        cx.run_until_parked();
        std::thread::yield_now();
    }
    assert!(!old.alive(), "the first runner is killed by the rerun");
    let new = RunnerProcess(
        fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap(),
    );
    assert_ne!(new.0, old.0);
    assert!(new.alive());
    view.update(cx, |view, cx| {
        assert!(view.tests.state.running);
        assert!(!view.tests.state.accepts(first_epoch));
        view.update_test_run(
            first_epoch,
            Ok(tempest_test::TestEvent::Completed {
                report: None,
                code: Some(0),
                signal: None,
            }),
            cx,
        );
        assert!(view.tests.state.running);
    });
    cx.quit();
    assert!(!new.alive());
}

#[gpui::test]
fn the_debug_gutter_scene_opens_the_menu_once_and_reaches_readiness(cx: &mut TestAppContext) {
    use crate::{
        state::scenes::TestScene,
        test_scenes::{GUTTER_FILE, GUTTER_SOURCE, prepare_test_debug_menu_fixture},
    };

    let fixture = Fixture::new(cx, false);
    let owner = fixture.view(cx);
    owner.update(cx, |view, cx| view.answer_folder_trust(false, cx));
    prepare_test_debug_menu_fixture(&fixture.next).unwrap();
    fs::write(fixture.next.join(GUTTER_FILE), GUTTER_SOURCE).unwrap();
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let initial_generation = owner.read_with(&visual, |view, _| view.menu_generation);
    let kind = TestScene::GutterMenuDebug;
    for _ in 0..8 {
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                if !view.test_scene_ready(kind) {
                    view.arrange_test_scene(kind, &fixture.next, window, cx);
                }
            });
        });
        visual.run_until_parked();
        crate::run_lane_tests::paint(&mut visual);
    }
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.menu_generation - initial_generation,
            1,
            "the polling scene repeatedly reopened and repainted the menu"
        );
        assert!(
            view.test_scene_ready(kind),
            "the Debug row never became ready"
        );
    });
}

#[gpui::test]
fn debugging_a_test_carries_breakpoint_options(cx: &mut TestAppContext) {
    use crate::state::{breakpoints::Options, debug::DebugCommand};
    use tempest_dap::protocol::SourceBreakpoint;

    let fixture = Fixture::new(cx, true);
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    let file = example(&fixture);
    let view = open(&fixture, &file, cx);
    view.update(cx, |view, cx| {
        view.toggle_breakpoint_at(1, cx);
        let document = view.documents.active.unwrap();
        view.documents
            .get_mut(document)
            .unwrap()
            .breakpoints
            .set_options(
                1,
                Options {
                    hit_condition: Some("3".into()),
                    ..Options::default()
                },
            );
    });
    let mut visual = debug_gutter_menu(&fixture, &view, 1, cx);
    visual.simulate_keystrokes("down down enter");
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!("expected one debug launch: {:?}", view.debug_commands());
        };
        let mut breakpoint = SourceBreakpoint::line(2);
        breakpoint.hit_condition = Some("3".into());
        assert_eq!(request.breakpoints, [(file, vec![breakpoint])]);
    });
}

fn failure_with_frames(
    cx: &mut TestAppContext,
) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    let fixture = Fixture::new(cx, true);
    fs::write(
        fixture.project.join(crate::test_scenes::RESULTS_FILE),
        crate::test_scenes::RESULTS_SOURCE,
    )
    .unwrap();
    let helper = fixture.project.join("helper.js");
    fs::write(&helper, "\n  helper();\n").unwrap();
    let library = fixture.project.join("node_modules/mocha/runner.js");
    fs::create_dir_all(library.parent().unwrap()).unwrap();
    fs::write(&library, "internal();\n").unwrap();
    let file = fixture.project.join(crate::test_scenes::RESULTS_FILE);
    let mut message = format!(
        "Assertion failed\n    at helper ({}:2:3)\n    at runner ({}:1:1)",
        helper.display(),
        library.display()
    );
    for line in 3..=12 {
        message.push_str(&format!("\n    at /external/tool.js:{line}:1"));
    }
    let raw = serde_json::json!({"testResults":[{
        "name":file, "status":"failed", "assertionResults":[{
            "ancestorTitles":[], "title":"fails", "status":"failed", "failureMessages":[message]
        }]
    }]});
    let report = tempest_test::parse_report(raw.to_string().as_bytes()).unwrap();
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.simulate_resize(gpui::size(
        crate::theme_adapter::length(980.),
        crate::theme_adapter::length(760.),
    ));
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            use crate::state::{
                dock::{Limits, Side, ToolWindowId},
                test_runs::LastRun,
            };
            view.show_tool_window(ToolWindowId::Tests, window, cx);
            view.dock.resize(
                Side::Bottom,
                530.,
                700.,
                Limits {
                    min: 100.,
                    editor_min: 100.,
                },
            );
            let state = &mut view.tests.state;
            let epoch = state.begin(LastRun {
                package_dir: fixture.project.clone(),
                scope: Scope::File(file.clone()),
                options: Default::default(),
                coverage: false,
            });
            state.apply(
                epoch,
                &tempest_test::TestEvent::Completed {
                    report: Some(report),
                    code: Some(1),
                    signal: None,
                },
            );
            state.flush_rows();
            state.rows.select(Some(vec![
                "results".into(),
                file.to_string_lossy().into_owned(),
                "fails".into(),
            ]));
            cx.notify();
        });
    });
    visual.run_until_parked();
    (fixture, owner, visual)
}

fn click_failure_frame(visual: &mut VisualTestContext, selector: &'static str) {
    let at = visual.debug_bounds(selector).unwrap().center();
    visual.simulate_click(at, Default::default());
    visual.run_until_parked();
}

#[gpui::test]
fn a_failure_lists_ten_frames_and_show_more_reveals_the_rest(cx: &mut TestAppContext) {
    let (_fixture, _owner, mut visual) = failure_with_frames(cx);
    for selector in [
        "tests-failure-0-frame-0",
        "tests-failure-0-frame-1",
        "tests-failure-0-frame-2",
        "tests-failure-0-frame-3",
        "tests-failure-0-frame-4",
        "tests-failure-0-frame-5",
        "tests-failure-0-frame-6",
        "tests-failure-0-frame-7",
        "tests-failure-0-frame-8",
        "tests-failure-0-frame-9",
    ] {
        assert!(visual.debug_bounds(selector).is_some(), "{selector}");
    }
    assert!(visual.debug_bounds("tests-failure-0-frame-10").is_none());
    click_failure_frame(&mut visual, "tests-failure-0-more");
    assert!(visual.debug_bounds("tests-failure-0-frame-11").is_some());
    assert!(visual.debug_bounds("tests-failure-0-more").is_none());
    assert!(visual.debug_bounds("tests-failure-location-0").is_none());
}

#[gpui::test]
fn clicking_a_project_frame_opens_its_location(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = failure_with_frames(cx);
    click_failure_frame(&mut visual, "tests-failure-0-frame-0");
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.name(), "helper.js");
        assert_eq!(doc.selections.selections[0].head, 3);
    });
}

#[gpui::test]
fn library_frames_are_not_links(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual) = failure_with_frames(cx);
    let active = owner.read_with(&visual, |view, _| view.documents.active);
    click_failure_frame(&mut visual, "tests-failure-0-frame-1");
    assert_eq!(
        owner.read_with(&visual, |view, _| view.documents.active),
        active
    );
}

fn playwright_panel(
    cx: &mut TestAppContext,
    trusted: bool,
    runner: &str,
) -> (Fixture, PathBuf, Entity<Foundation>, VisualTestContext) {
    let fixture = Fixture::new(cx, trusted);
    let bin = fixture.project.join("node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    symlink("/bin/sh", bin.join("node")).unwrap();
    fs::write(bin.join("playwright"), runner).unwrap();
    fs::set_permissions(bin.join("playwright"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        fixture.project.join("package.json"),
        r#"{"devDependencies":{"@playwright/test":"1"}}"#,
    )
    .unwrap();
    let file = fixture.project.join("auth.spec.js");
    fs::write(
        &file,
        "import { test } from '@playwright/test';\ntest('login', () => {});\n",
    )
    .unwrap();
    let view = open(&fixture, &file, cx);
    view.update(cx, |view, cx| {
        if !trusted {
            view.answer_folder_trust(false, cx);
        }
        view.run_environment = Some(bin.into());
    });
    let visual = VisualTestContext::from_window(fixture.window.into(), cx);
    (fixture, file, view, visual)
}

fn show_playwright_tests(view: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        view.update(app, |view, cx| {
            view.show_tool_window(crate::state::dock::ToolWindowId::Tests, window, cx);
        });
    });
    visual.run_until_parked();
}

#[gpui::test]
fn running_a_retained_playwright_row_uses_its_runner_after_a_mocha_run(cx: &mut TestAppContext) {
    let (fixture, file, view, _) = playwright_panel(
        cx,
        true,
        r#"#!/bin/sh
for arg do
    if [ "$arg" = --list ]; then
        exit 0
    fi
done
printf 'playwright\n' >> invocations
printf '{"testResults":[{"name":"%s/auth.spec.js","status":"passed","assertionResults":[{"title":"login","status":"passed","project":"chromium"}]}]}' "$PWD" > "$TEMPEST_TEST_REPORT"
"#,
    );
    let mocha = fixture.project.join("node_modules/.bin/mocha");
    fs::write(&mocha, "#!/bin/sh\nprintf 'mocha\n' >> invocations\n").unwrap();
    fs::set_permissions(&mocha, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        fixture.project.join("package.json"),
        r#"{"devDependencies":{"@playwright/test":"1","mocha":"1"}}"#,
    )
    .unwrap();
    let mocha_file = fixture.project.join("unit.test.js");
    fs::write(
        &mocha_file,
        "import { it } from 'mocha';\nit('unit', () => {});\n",
    )
    .unwrap();

    view.update(cx, |view, cx| {
        view.set_power_save(true, cx);
        view.tests.spawn_worker = true;
        view.run_tests(Scope::File(file.clone()), cx).unwrap();
    });
    wait_for_worker(&view, cx, |view| !view.tests.state.running);
    view.update(cx, |view, cx| {
        view.close_document(view.documents.active.unwrap(), cx);
        view.sync_test_discovery(cx);
        view.open_document(mocha_file.clone(), cx);
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.run_tests(Scope::File(mocha_file), cx).unwrap()
    });
    wait_for_worker(&view, cx, |view| !view.tests.state.running);
    view.update(cx, |view, cx| {
        assert_eq!(view.tests.last_runner, Some(RunnerKind::Mocha));
        let key = vec![
            "results".into(),
            file.to_string_lossy().into_owned(),
            "login".into(),
        ];
        view.tests.state.flush_rows();
        assert!(view.tests.state.visible_rows().get(&key).is_some());
        view.run_test_result(&key, cx);
    });
    cx.run_until_parked();
    wait_for_worker(&view, cx, |view| !view.tests.state.running);
    assert_eq!(
        fs::read_to_string(fixture.project.join("invocations")).unwrap(),
        "playwright\nmocha\nplaywright\n"
    );
}

#[gpui::test]
fn the_project_selector_and_headed_toggle_show_only_for_playwright(cx: &mut TestAppContext) {
    let (_fixture, _, _, mut jest) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    assert!(jest.debug_bounds("tests-project-select").is_none());
    assert!(jest.debug_bounds("tests-headed").is_none());
    let (_fixture, _, view, mut playwright) = playwright_panel(cx, true, "#!/bin/sh\nexit 0\n");
    view.update(&mut playwright, |view, cx| view.set_power_save(true, cx));
    show_playwright_tests(&view, &mut playwright);
    assert!(playwright.debug_bounds("tests-project-select").is_some());
    assert!(playwright.debug_bounds("tests-headed").is_some());
}

#[gpui::test]
fn selecting_a_project_and_headed_reaches_the_request(cx: &mut TestAppContext) {
    let (_fixture, file, view, mut visual) = playwright_panel(cx, true, "#!/bin/sh\nexit 0\n");
    view.update(&mut visual, |view, cx| {
        view.set_power_save(true, cx);
        view.run_tests(Scope::All, cx).unwrap();
        let epoch = view.tests.state.current_epoch();
        view.update_test_run(
            epoch,
            Ok(tempest_test::TestEvent::Projects(vec![
                "chromium".into(),
                "webkit".into(),
            ])),
            cx,
        );
        view.stop_tests(cx);
    });
    show_playwright_tests(&view, &mut visual);
    click_tests_control(&mut visual, "tests-project-select");
    click_tests_control(&mut visual, "menu-row-0-2");
    click_tests_control(&mut visual, "tests-headed");
    view.update(&mut visual, |view, cx| {
        view.run_tests(Scope::File(file), cx).unwrap();
        let options = &view.tests.requests.last().unwrap().options;
        assert!(options.headed);
        assert_eq!(options.projects, ["webkit"]);
    });
}

#[gpui::test]
fn rerun_failed_only_runs_each_test_in_its_failing_projects(cx: &mut TestAppContext) {
    let (fixture, file, view, mut visual) = playwright_panel(
        cx,
        true,
        r#"#!/bin/sh
for arg do
    if [ "$arg" = --list ]; then
        printf '%s{"event":"root","path":"%s"}\n' "$TEMPEST_TEST_MARKER" "$PWD"
        exit 0
    fi
done
for arg do
    case "$arg" in
        --project=*) printf '%s\n' "$arg" >> rerun-jobs ;;
        --test-list=*) /bin/cat "${arg#*=}" >> rerun-jobs ;;
    esac
done
"#,
    );
    view.update(&mut visual, |view, cx| {
        view.set_power_save(true, cx);
        view.run_tests(Scope::All, cx).unwrap();
        let report = tempest_test::parse_report(
            serde_json::json!({"testResults": [{
                "name": file,
                "status": "failed",
                "assertionResults": [
                    {"ancestorTitles":[], "title":"Alpha", "status":"failed", "project":"chromium"},
                    {"ancestorTitles":[], "title":"Alpha", "status":"passed", "project":"firefox"},
                    {"ancestorTitles":[], "title":"Beta", "status":"passed", "project":"chromium"},
                    {"ancestorTitles":[], "title":"Beta", "status":"failed", "project":"firefox"}
                ]
            }]})
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let epoch = view.tests.state.current_epoch();
        view.update_test_run(
            epoch,
            Ok(tempest_test::TestEvent::Completed {
                report: Some(report),
                code: Some(1),
                signal: None,
            }),
            cx,
        );
        view.tests.spawn_worker = true;
        view.rerun_tests(true, cx);
    });
    wait_for_worker(&view, cx, |view| !view.tests.state.running);
    assert_eq!(
        fs::read_to_string(fixture.project.join("rerun-jobs")).unwrap(),
        "--project=chromium\nauth.spec.js › Alpha\n--project=firefox\nauth.spec.js › Beta\n"
    );
}

#[gpui::test]
fn the_project_list_preflight_is_skipped_in_power_save(cx: &mut TestAppContext) {
    let (fixture, _, view, mut visual) = playwright_panel(cx, true, "#!/bin/sh\n: > listed\n");
    view.update(&mut visual, |view, cx| view.set_power_save(true, cx));
    show_playwright_tests(&view, &mut visual);
    assert!(!view.read_with(&visual, |view, _| view.project_preflight_pending()));
    assert!(!fixture.project.join("listed").exists());
}

#[gpui::test]
fn the_project_list_preflight_does_not_run_in_an_untrusted_folder(cx: &mut TestAppContext) {
    let (fixture, _, view, mut visual) = playwright_panel(cx, false, "#!/bin/sh\n: > listed\n");
    view.update(&mut visual, |view, cx| {
        view.tests.last_runner = Some(RunnerKind::Playwright);
        view.tests.state.begin(crate::state::test_runs::LastRun {
            package_dir: fixture.project.clone(),
            scope: Scope::All,
            options: Default::default(),
            coverage: false,
        });
        view.stop_tests(cx);
    });
    show_playwright_tests(&view, &mut visual);
    assert!(!view.read_with(&visual, |view, _| view.project_preflight_pending()));
    assert!(!fixture.project.join("listed").exists());
}

fn live_playwright_preflight(
    cx: &mut TestAppContext,
) -> (Fixture, Entity<Foundation>, RunnerProcess) {
    use std::io::{BufRead, BufReader, Write};

    let (fixture, _, view, mut visual) = playwright_panel(
        cx,
        true,
        r#"#!/bin/sh
case " $* " in
  *" --list "*)
    printf '%s\n' "$$" > preflight-started
    exec 3<>preflight-hold
    exec /bin/cat <&3
    ;;
esac
exit 2
"#,
    );
    let fifo_path = fixture.project.join("preflight-started");
    assert!(
        std::process::Command::new("/usr/bin/mkfifo")
            .arg(&fifo_path)
            .arg(fixture.project.join("preflight-hold"))
            .status()
            .unwrap()
            .success()
    );
    let mut fifo = fs::File::options()
        .read(true)
        .write(true)
        .open(fifo_path)
        .unwrap();
    let mut reader = BufReader::new(fifo.try_clone().unwrap());
    let (ready, started) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut pid = String::new();
        reader.read_line(&mut pid).unwrap();
        let _ = ready.send(pid);
    });
    show_playwright_tests(&view, &mut visual);
    let pid = started.recv_timeout(WORKER_TIMEOUT);
    if pid.is_err() {
        writeln!(fifo).unwrap();
    }
    reader.join().unwrap();
    let pid = pid
        .expect("the Playwright preflight did not start")
        .trim()
        .parse()
        .unwrap();
    assert!(pid > 1);
    let process = RunnerProcess(pid);
    assert!(process.alive());
    (fixture, view, process)
}

#[gpui::test]
fn switching_projects_cancels_the_project_list_preflight(cx: &mut TestAppContext) {
    let (fixture, view, process) = live_playwright_preflight(cx);
    cx.update(|app| {
        app.dispatch_action(&OpenRecentProject {
            path: fixture.next.clone(),
        })
    });
    assert!(view.read_with(cx, |view, _| view.project_switch_waiting));
    let deadline = Instant::now() + WORKER_TIMEOUT;
    while fixture.view(cx).read_with(cx, |view, _| {
        view.project_root.as_ref() != Some(&fixture.next)
    }) {
        cx.run_until_parked();
        assert!(Instant::now() < deadline, "project switch did not complete");
        std::thread::yield_now();
    }
    assert_eq!(
        fixture
            .view(cx)
            .read_with(cx, |view, _| view.project_root.clone()),
        Some(fixture.next.clone())
    );
    assert!(!process.alive());
}

#[gpui::test]
fn quitting_cancels_the_project_list_preflight(cx: &mut TestAppContext) {
    let (_fixture, _view, process) = live_playwright_preflight(cx);
    cx.quit();
    assert!(!process.alive());
}

fn live_cargo_test(cx: &mut TestAppContext) -> (Fixture, Entity<Foundation>, [RunnerProcess; 2]) {
    let fixture = Fixture::new(cx, true);
    let bin = fixture.project.join("bin");
    fs::create_dir(&bin).unwrap();
    let cargo = bin.join("cargo");
    fs::write(
        &cargo,
        r#"#!/bin/sh
set -eu
test "$1" = test && test "$2" = --no-fail-fast
test "$*" = "test --no-fail-fast --color never --workspace --features trace,cli -- --color never"
/bin/sleep 60 &
child=$!
trap 'wait "$child" || :; exit 0' TERM
printf '%s %s\n' "$$" "$child" > cargo-test.pid
printf 'Running unittests src/lib.rs (opaque/test)\n' >&2
printf '\nrunning 1 test\ntest works ... ok\n'
wait "$child"
"#,
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let file = fixture.project.join("src/lib.rs");
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(&file, "#[test] fn works() {}\n").unwrap();
    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        view.prepare_rust_scene_driver(bin.into());
        view.tests.spawn_worker = true;
        view.open_document(file.clone(), cx);
    });
    cx.run_until_parked();
    // The document opens before the manifest exists, so no toolchain can start
    // before the fixture's PATH has been installed.
    fs::write(
        fixture.project.join("Cargo.toml"),
        "[package]\nname = 'example'\n",
    )
    .unwrap();
    view.update(cx, |view, cx| {
        view.settings.rust_cargo_features = "trace, cli".into();
        view.run_tests(Scope::All, cx).unwrap();
    });
    wait_for_worker(&view, cx, |view| {
        view.tests.state.tree.file(&file).is_some_and(|row| {
            row.children
                .iter()
                .any(|test| test.name == "works" && test.status == Status::Passed)
        })
    });
    let pids = fs::read_to_string(fixture.project.join("cargo-test.pid")).unwrap();
    let (pid, child) = pids.trim().split_once(' ').unwrap();
    let (pid, child) = (pid.parse().unwrap(), child.parse().unwrap());
    assert_eq!(unsafe { libc::getpgid(child) }, pid);
    (fixture, view, [RunnerProcess(pid), RunnerProcess(child)])
}

#[gpui::test]
fn rust_cargo_test_group_exits_on_cmd_q(cx: &mut TestAppContext) {
    let (fixture, view, processes) = live_cargo_test(cx);
    cx.simulate_keystrokes(fixture.window.into(), "cmd-q");
    assert!(view.read_with(cx, |view, _| view.quit_started));
    cx.quit();
    assert!(processes.iter().all(|process| !process.alive()));
}

#[gpui::test]
fn rust_cargo_test_group_exits_on_project_switch(cx: &mut TestAppContext) {
    let (fixture, view, processes) = live_cargo_test(cx);
    cx.update(|app| {
        app.dispatch_action(&OpenRecentProject {
            path: fixture.next.clone(),
        })
    });
    wait_for_worker(&view, cx, |_| {
        processes.iter().all(|process| !process.alive())
    });
    assert!(!view.read_with(cx, |view, _| view.tests.state.running));
    cx.quit();
}

fn trace_package(installed_at: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let cwd = root.join("packages/app");
    let runner = root
        .join(installed_at)
        .join("node_modules/@playwright/test");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&runner).unwrap();
    fs::write(
        runner.join("package.json"),
        r#"{"bin":{"playwright":"cli.js"}}"#,
    )
    .unwrap();
    fs::write(runner.join("cli.js"), "").unwrap();
    (temp, root, cwd)
}

#[test]
fn a_trace_link_composes_a_show_trace_run() {
    use crate::test_runs::trace_target;
    let (_temp, root, cwd) = trace_package("packages/app");
    assert_eq!(
        trace_target(&root, &cwd, &cwd.join("test-results/trace.zip")),
        Some(tempest_run::Target::Command {
            cwd: cwd.clone(),
            line: "node './node_modules/@playwright/test/cli.js' show-trace './test-results/trace.zip'"
                .into(),
        }),
    );
    assert!(trace_target(&root, &cwd, &cwd.join("line\nbreak.zip")).is_none());
}

#[test]
fn a_trace_path_with_a_quote_is_quoted_not_executed() {
    use crate::test_runs::trace_target;
    let (_temp, root, cwd) = trace_package("packages/app");
    assert_eq!(
        trace_target(&root, &cwd, &root.join("test-results/bob's $(test).zip")),
        Some(tempest_run::Target::Command {
            cwd,
            line: r"node './node_modules/@playwright/test/cli.js' show-trace '../../test-results/bob'\''s $(test).zip'".into(),
        }),
    );
}

#[test]
fn a_screenshot_uses_an_encoded_file_url_and_other_files_are_reveal_only() {
    use crate::tests_panel::attachment_media_url;
    assert_eq!(
        attachment_media_url(Path::new("/project/test results/a #é.PNG")).as_deref(),
        Some("file:///project/test%20results/a%20%23%C3%A9.PNG"),
    );
    for name in [
        "run.command",
        "App.app",
        "notes.txt",
        "trace.zip",
        "photo.png.sh",
    ] {
        assert_eq!(
            attachment_media_url(&Path::new("/project").join(name)),
            None
        );
    }
}

fn send_coverage(
    view: &mut Foundation,
    package: &Path,
    files: Vec<PathBuf>,
    cx: &mut gpui::Context<Foundation>,
) -> u64 {
    use crate::state::coverage::CoverageResult;
    use tempest_test::{Coverage, FileCoverage, LineHits};
    let epoch = view.tests.state.current_epoch();
    let result = CoverageResult::collect_for_run(
        package,
        Coverage {
            complete: true,
            files: files
                .into_iter()
                .map(|path| FileCoverage {
                    path,
                    lines: vec![LineHits { line: 1, hits: 3 }],
                    branches: Vec::new(),
                })
                .collect(),
        },
        view.tests.state.coverage_started_at.unwrap(),
    );
    view.tests.state.receive_coverage(epoch, result);
    cx.notify();
    epoch
}

fn complete_tests(view: &mut Foundation, epoch: u64, cx: &mut gpui::Context<Foundation>) {
    view.update_test_run(
        epoch,
        Ok(tempest_test::TestEvent::Completed {
            report: None,
            code: Some(0),
            signal: None,
        }),
        cx,
    );
}

#[gpui::test]
fn run_with_coverage_sets_the_request_flag(cx: &mut TestAppContext) {
    let (_fixture, file, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    click_tests_control(&mut visual, "tests-rerun-coverage");
    view.read_with(&visual, |view, _| {
        assert_eq!(view.tests.requests[0].scope, Scope::All);
        assert!(view.tests.requests[0].coverage);
    });
    view.update(&mut visual, |view, cx| view.stop_tests(cx));
    visual.run_until_parked();
    right_click_tests_control(&mut visual, "tests-row-3");
    click_tests_control(&mut visual, "menu-row-0-2");
    view.read_with(&visual, |view, _| {
        assert_eq!(
            view.tests.requests[1].scope,
            Scope::Test {
                file,
                names: vec!["math".into(), "adds".into()],
            }
        );
        assert!(view.tests.requests[1].coverage);
    });
}

#[gpui::test]
fn a_coverage_result_replaces_the_previous_one_on_completed(cx: &mut TestAppContext) {
    let (fixture, file, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    let other = fixture.project.join("other.js");
    fs::write(&other, "export const x = 1;").unwrap();
    view.update(&mut visual, |view, cx| {
        view.rerun_tests_with_coverage(cx);
        let epoch = send_coverage(view, &fixture.project, vec![file.clone()], cx);
        assert!(view.tests.state.coverage.files.is_empty());
        complete_tests(view, epoch, cx);
        assert!(view.tests.state.coverage.files.contains_key(&file));
        view.rerun_tests(false, cx);
        let epoch = send_coverage(view, &fixture.project, vec![other.clone()], cx);
        assert!(view.tests.state.coverage.files.contains_key(&file));
        complete_tests(view, epoch, cx);
        assert_eq!(
            view.tests.state.coverage.files.keys().collect::<Vec<_>>(),
            [&other]
        );
    });
}

#[gpui::test]
fn a_run_without_coverage_keeps_the_previous_result(cx: &mut TestAppContext) {
    let (fixture, file, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    view.update(&mut visual, |view, cx| {
        view.rerun_tests_with_coverage(cx);
        let epoch = send_coverage(view, &fixture.project, vec![file.clone()], cx);
        complete_tests(view, epoch, cx);
        let coverage_epoch = view.tests.state.coverage.epoch;
        view.run_tests(Scope::File(file.clone()), cx).unwrap();
        let epoch = view.tests.state.current_epoch();
        complete_tests(view, epoch, cx);
        assert_eq!(view.tests.state.coverage.epoch, coverage_epoch);
        assert!(view.tests.state.coverage.files.contains_key(&file));
    });
}

#[gpui::test]
fn rerun_and_rerun_failed_repeat_coverage_mode(cx: &mut TestAppContext) {
    let (_fixture, file, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    view.update(&mut visual, |view, cx| {
        view.rerun_tests_with_coverage(cx);
        let epoch = view.tests.state.current_epoch();
        let report = tempest_test::parse_report(
            serde_json::json!({"testResults": [{
                "name": file,
                "status": "failed",
                "assertionResults": [
                    {"ancestorTitles":["math"], "title":"adds", "status":"failed"}
                ]
            }]})
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        view.update_test_run(
            epoch,
            Ok(tempest_test::TestEvent::Completed {
                report: Some(report),
                code: Some(1),
                signal: None,
            }),
            cx,
        );
        view.rerun_tests(false, cx);
        view.rerun_tests(true, cx);
        assert_eq!(view.tests.requests.len(), 3);
        assert!(view.tests.requests.iter().all(|request| request.coverage));
        assert_eq!(
            view.tests.requests[2].scope,
            Scope::Failed(vec![(file, vec!["math".into(), "adds".into()])])
        );
    });
}

#[gpui::test]
fn the_gutter_menu_offers_run_with_coverage(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (file, _, view) = debug_runner_fixture(&fixture, RunnerKind::Mocha, cx);
    let mut visual = debug_gutter_menu(&fixture, &view, 1, cx);
    view.read_with(&visual, |view, _| {
        let row = &view.menu.as_ref().unwrap().state.levels[0].rows[2];
        assert_eq!(row.title(), "Run 'adds' with Coverage");
        assert!(row.enabled);
    });
    click_tests_control(&mut visual, "menu-row-0-2");
    view.read_with(&visual, |view, _| {
        assert!(view.tests.requests[0].coverage);
        assert_eq!(
            view.tests.requests[0].scope,
            Scope::Test {
                file,
                names: vec!["math".into(), "adds".into()],
            }
        );
    });
}

#[gpui::test]
fn coverage_rows_are_disabled_for_playwright_with_a_reason(cx: &mut TestAppContext) {
    let (fixture, _, view, mut visual) = playwright_panel(cx, true, "#!/bin/sh\nexit 0\n");
    view.update(&mut visual, |view, cx| {
        view.set_power_save(true, cx);
        view.run_tests(Scope::All, cx).unwrap();
        view.stop_tests(cx);
    });
    show_playwright_tests(&view, &mut visual);
    assert_eq!(
        view.read_with(&visual, |view, _| {
            view.tooltips
                .content_for("tests-rerun-coverage")
                .unwrap()
                .lines()
                .to_vec()
        }),
        ["Coverage is available for Jest, Vitest and Mocha"]
    );
    right_click_tests_control(&mut visual, "tests-row-2");
    view.read_with(&visual, |view, _| {
        let row = &view.menu.as_ref().unwrap().state.levels[0].rows[2];
        assert!(!row.enabled);
        assert_eq!(
            row.disabled_reason,
            Some("Coverage is available for Jest, Vitest and Mocha")
        );
    });
    let gutter = debug_gutter_menu(&fixture, &view, 1, cx);
    view.read_with(&gutter, |view, _| {
        let row = &view.menu.as_ref().unwrap().state.levels[0].rows[2];
        assert!(!row.enabled);
        assert_eq!(
            row.disabled_reason,
            Some("Coverage is available for Jest, Vitest and Mocha")
        );
    });
}

#[gpui::test]
fn coverage_unavailable_shows_in_the_tests_error_line(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, true);
    let (_, _, view) = debug_runner_fixture(&fixture, RunnerKind::Mocha, cx);
    let bin = fixture.project.join("node_modules/.bin");
    symlink("/bin/sh", bin.join("node")).unwrap();
    view.update(cx, |view, cx| {
        view.run_tests(Scope::All, cx).unwrap();
        view.stop_tests(cx);
        view.run_environment = Some(bin.into());
        view.tests.spawn_worker = true;
        view.rerun_tests_with_coverage(cx);
    });
    wait_for_worker(&view, cx, |view| view.tests.state.error.is_some());
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.tests.state.error.as_deref(),
            Some("Coverage is unavailable for mocha")
        );
    });
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.run_until_parked();
    assert!(visual.debug_bounds("tests-run-error").is_some());
}

#[gpui::test]
fn a_file_changed_on_disk_after_the_run_is_stale_without_paint_io(cx: &mut TestAppContext) {
    let (fixture, file, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    view.update(&mut visual, |view, cx| {
        view.rerun_tests_with_coverage(cx);
        let epoch = send_coverage(view, &fixture.project, vec![file.clone()], cx);
        complete_tests(view, epoch, cx);
    });
    visual.run_until_parked();
    let has_marks = |visual: &VisualTestContext| {
        view.read_with(visual, |view, _| {
            view.coverage_marks(view.documents.active().unwrap())
                .is_some()
        })
    };
    assert!(has_marks(&visual));
    fs::remove_file(&file).unwrap();
    assert!(has_marks(&visual), "a cached coverage lookup touched disk");
    fs::write(&file, "// changed on disk\n").unwrap();
    view.update(&mut visual, |view, cx| {
        view.reload_document(view.documents.active.unwrap(), cx)
    });
    visual.run_until_parked();
    assert!(!has_marks(&visual));
    view.read_with(&visual, |view, _| {
        assert!(view.tests.state.coverage.files.contains_key(&file));
        assert!(!view.documents.active().unwrap().dirty);
    });
}

#[gpui::test]
fn the_project_selector_does_not_offer_the_unnamed_default_project(cx: &mut TestAppContext) {
    // A Playwright config without `projects` runs one project named "".
    let (_fixture, file, view, mut visual) = playwright_panel(cx, true, "#!/bin/sh\nexit 0\n");
    view.update(&mut visual, |view, cx| {
        view.set_power_save(true, cx);
        view.run_tests(Scope::All, cx).unwrap();
        let epoch = view.tests.state.current_epoch();
        view.update_test_run(
            epoch,
            Ok(tempest_test::TestEvent::Projects(vec![String::new()])),
            cx,
        );
        view.stop_tests(cx);
    });
    show_playwright_tests(&view, &mut visual);
    click_tests_control(&mut visual, "tests-project-select");
    assert!(visual.debug_bounds("menu-row-0-0").is_some());
    assert!(
        visual.debug_bounds("menu-row-0-1").is_none(),
        "an empty project row is offered"
    );
    view.update(&mut visual, |view, cx| {
        view.run_tests(Scope::File(file), cx).unwrap();
        assert!(
            view.tests
                .requests
                .last()
                .unwrap()
                .options
                .projects
                .is_empty()
        );
    });
}

#[test]
fn a_trace_link_resolves_playwright_installed_at_the_workspace_root() {
    let (_temp, root, cwd) = trace_package("");

    assert_eq!(
        crate::test_runs::trace_target(&root, &cwd, &cwd.join("test-results/trace.zip")),
        Some(tempest_run::Target::Command {
            cwd,
            line: "node '../../node_modules/@playwright/test/cli.js' show-trace './test-results/trace.zip'"
                .into(),
        }),
    );
}

#[gpui::test]
fn a_file_saved_during_a_coverage_run_does_not_show_marks(cx: &mut TestAppContext) {
    let (fixture, file, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    view.update(&mut visual, |view, cx| view.rerun_tests_with_coverage(cx));
    let mut saved = fs::File::options()
        .write(true)
        .truncate(true)
        .open(&file)
        .unwrap();
    use std::io::Write as _;
    saved.write_all(b"// saved during the run\n").unwrap();
    saved
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(1))
        .unwrap();
    view.update(&mut visual, |view, cx| {
        view.reload_document(view.documents.active.unwrap(), cx);
        let epoch = send_coverage(view, &fixture.project, vec![file.clone()], cx);
        complete_tests(view, epoch, cx);
    });
    visual.run_until_parked();
    view.read_with(&visual, |view, _| {
        let document = view.documents.active().unwrap();
        assert!(!document.dirty);
        assert!(view.tests.state.coverage.files.contains_key(&file));
        assert!(
            view.coverage_marks(document).is_none(),
            "stale marks are visible"
        );
    });
}

#[gpui::test]
fn the_coverage_action_matches_the_run_handlers_eligibility(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;
    let (_fixture, _file, view, mut visual) = tests_window_fixture(TESTS_WINDOW_SOURCE, cx);
    view.update(&mut visual, |view, cx| {
        let enabled = |view: &Foundation| {
            ActionId::RunTestsWithCoverage
                .spec()
                .enabled(&view.action_context(), true)
        };
        assert!(enabled(view));
        view.rerun_tests_with_coverage(cx);
        assert!(view.tests.state.running);
        assert!(
            !enabled(view),
            "coverage is enabled while tests are running"
        );
        view.stop_tests(cx);
        view.tests.last_runner = Some(RunnerKind::Playwright);
        assert!(!enabled(view), "coverage is enabled for Playwright");
    });
}

#[gpui::test]
fn rust_test_runs_from_the_gutter_and_updates_the_tests_window(cx: &mut TestAppContext) {
    use crate::{
        actions::{RunAllTests, RunTestsInFile},
        cargo_run_tests::{Fixture, crate_at},
        run_lane_tests::paint,
        state::{actions::ActionId, dock::ToolWindowId, test_runs::RowKind, theme::Appearance},
        theme_adapter::{ThemeAdapter, length},
    };

    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let alias = fixture.root.with_file_name("linked project");
    symlink(&fixture.root, &alias).unwrap();
    let file = fixture.root.join("src/main.rs");
    fs::write(
        &file,
        "fn main() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn accepts() {}\n    #[test]\n    fn rejects() {}\n}\n",
    )
    .unwrap();
    let mut work = fixture.open(&alias, true, false, cx);
    let path = work.read(|view, _| view.run_environment.clone().unwrap());
    let cargo = PathBuf::from(path).join("cargo");
    // Swap the shim atomically: the metadata probe may already be executing the fixture's shim.
    let staged = cargo.with_file_name("cargo.next");
    fs::write(
        &staged,
        r#"#!/bin/sh
set -eu
if [ "$*" = "metadata --format-version 1 --no-deps --offline --manifest-path $(/bin/pwd -P)/Cargo.toml" ]; then
    exec /bin/cat metadata.json
fi
printf '%s\n' "$*" >> cargo-invocations
scoped='test --no-fail-fast --color never -p app --bin app --features trace,cli -- --color never'
workspace='test --no-fail-fast --color never --workspace --features trace,cli -- --color never'
case "$*" in
    "$scoped --exact tests::rejects") exact=1 ;;
    "$scoped tests::"|"$scoped"|"$workspace") exact=0 ;;
    *) exit 64 ;;
esac
printf 'Running unittests src/main.rs (opaque/app)\n' >&2
if [ "$exact" = 1 ]; then
    printf '\nrunning 1 test\n'
else
    printf '\nrunning 2 tests\ntest tests::accepts ... ok\n'
fi
printf '%s\n' 'test tests::rejects ... FAILED' '' 'failures:' '' \
    '---- tests::rejects stdout ----' 'rejection output from Rust' \
    "thread 'tests::rejects' panicked at src/main.rs:8:5:" 'expected rejection' '' \
    'failures:' '    tests::rejects' ''
printf 'test result: FAILED. %s passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n' "$((1 - exact))"
exit 101
"#,
    )
    .unwrap();
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(staged, cargo).unwrap();
    work.update(|view, window, cx| {
        view.tests.spawn_worker = true;
        view.settings.rust_cargo_features = "trace, cli".into();
        window.activate_window();
        window.resize(gpui::size(length(1440.), length(900.)));
        view.focus_editor(window, cx);
    });
    work.open(&file);
    work.until(
        "Rust discovery did not publish the three gutter rows",
        |work| {
            work.read(|view, _| {
                view.tests.state.gutter_tests(&file).len() == 3 && view.cargo_gutter_scene_ready()
            })
        },
    );
    let observed = paint(&mut work.visual);
    for row in [0, 3, 5, 7] {
        assert_eq!(observed.icons[&row].0, Status::Unknown, "row {row}");
    }
    crate::git_gutter_tests::click(&mut work.visual, observed.icons[&7].2.center());
    work.read(|view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(
            rows.iter()
                .map(|row| (row.title(), row.enabled, row.disabled_reason))
                .collect::<Vec<_>>(),
            [
                ("Run 'rejects'", true, None),
                (
                    "Debug 'rejects'",
                    false,
                    Some("Debugging Rust tests is not supported yet")
                ),
                (
                    "Run 'rejects' with Coverage",
                    false,
                    Some("Coverage is available for Jest, Vitest and Mocha")
                ),
            ]
        );
    });
    work.click("menu-row-0-0");
    work.until("the scoped Cargo run did not finish", |work| {
        work.read(|view, _| view.tests.state.last.is_some() && !view.tests.state.running)
    });
    assert_eq!(
        paint(&mut work.visual).icons[&7].0,
        Status::Failed,
        "Cargo invocation: {:?}",
        fs::read_to_string(fixture.root.join("cargo-invocations"))
    );
    work.read(|view, _| {
        assert!(view.dock.showing(ToolWindowId::Tests));
        assert_eq!(view.tests.state.error, None);
        let state = &view.tests.state;
        let tree = state.visible_rows();
        let rows = tree
            .rows()
            .iter()
            .map(|row| {
                let result = tree.get(&row.key).unwrap();
                (row.depth, result.kind, result.name.as_str())
            })
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [
                (0, RowKind::Root, "Test results"),
                (1, RowKind::CargoTarget, "app · bin app"),
                (2, RowKind::File, "src/main.rs"),
                (3, RowKind::Suite, "tests"),
                (4, RowKind::Test, "accepts"),
                (4, RowKind::Test, "rejects"),
            ]
        );
        let failed = &tree.rows()[5].key;
        assert!(
            state
                .output_for(failed)
                .console
                .contains("rejection output from Rust")
        );
        assert_eq!(
            state.output_for(failed).failures[0]
                .location
                .as_ref()
                .unwrap()
                .file,
            file
        );
        assert_eq!(state.gutter_tests(&file)[1].status, Status::Unknown);
    });
    work.click("tests-row-5");
    for appearance in [Appearance::Light, Appearance::Dark] {
        work.update(|_, window, cx| {
            cx.set_global(ThemeAdapter::new(appearance));
            window.refresh();
        });
        work.settle();
        assert!(work.bounds("tests-console").is_some(), "{appearance:?}");
    }

    let menu_at = paint(&mut work.visual).icons[&3].2.center();
    crate::git_gutter_tests::click(&mut work.visual, menu_at);
    work.read(|view, _| {
        assert_eq!(
            view.menu.as_ref().unwrap().state.levels[0].rows[0].title(),
            "Run 'tests'"
        );
    });
    work.click("menu-row-0-0");
    work.until("the module run did not update the other test", |work| {
        work.read(|view, _| {
            !view.tests.state.running
                && view.tests.state.gutter_tests(&file)[1].status == Status::Passed
        })
    });
    assert_eq!(paint(&mut work.visual).icons[&5].0, Status::Passed);

    for action in [
        Box::new(RunTestsInFile) as Box<dyn gpui::Action>,
        Box::new(RunAllTests),
    ] {
        work.update(|view, window, cx| {
            assert!(
                ActionId::RunAllTests
                    .spec()
                    .enabled(&view.action_context(), true)
            );
            window.dispatch_action(action, cx);
        });
        work.until("the Cargo action did not finish", |work| {
            work.read(|view, _| !view.tests.state.running)
        });
    }
    assert_eq!(
        fs::read_to_string(fixture.root.join("cargo-invocations"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "test --no-fail-fast --color never -p app --bin app --features trace,cli -- --color never --exact tests::rejects",
            "test --no-fail-fast --color never -p app --bin app --features trace,cli -- --color never tests::",
            "test --no-fail-fast --color never -p app --bin app --features trace,cli -- --color never",
            "test --no-fail-fast --color never --workspace --features trace,cli -- --color never",
        ]
    );
    work.update(|view, window, cx| {
        view.focus_editor(window, cx);
        view.select_at(0, false, false, cx);
        view.edit(
            tempest_text::EditCommand::Insert("\n"),
            EditKind::Isolated,
            cx,
        );
    });
    work.settle();
    work.read(|view, _| assert_eq!(view.tests.state.gutter_tests(&file)[0].row, 3));
    cx.executor().advance_clock(DISCOVERY_DEBOUNCE);
    work.until(
        "edited Rust tests did not move after the debounce",
        |work| work.read(|view, _| view.tests.state.gutter_tests(&file)[0].row == 4),
    );
    cx.quit();
}

#[gpui::test]
fn rust_test_runs_require_trust_and_a_cargo_manifest(cx: &mut TestAppContext) {
    use crate::{
        cargo_run_tests::{Fixture, crate_at},
        run_lane_tests::paint,
    };

    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let file = fixture.root.join("src/lib.rs");
    fs::write(&file, "#[test]\nfn works() {}\n").unwrap();
    let mut untrusted = fixture.open(&fixture.root, false, false, cx);
    untrusted.update(|view, _, cx| view.answer_folder_trust(false, cx));
    untrusted.open(&file);
    assert!(paint(&mut untrusted.visual).icons.is_empty());
    untrusted.update(|view, _, cx| {
        let reason = Some("Running tests requires a trusted folder");
        assert_eq!(view.test_run_disabled_reason(), reason);
        assert_eq!(view.run_tests(Scope::File(file.clone()), cx).err(), reason);
    });
    assert!(!fixture.root.join("metadata.calls").exists());

    let mut trusted = fixture.open(&fixture.root, true, false, cx);
    trusted.open(&file);
    trusted.until("Rust test-only file did not get its own lane", |work| {
        work.read(|view, _| view.has_rust_test_gutter(view.documents.active().unwrap()))
    });
    assert_eq!(paint(&mut trusted.visual).icons[&1].0, Status::Unknown);

    let standalone = Fixture::new();
    let file = standalone.root.join("loose.rs");
    fs::write(&file, "#[test]\nfn works() {}\n").unwrap();
    let mut trusted = standalone.open(&standalone.root, true, false, cx);
    trusted.open(&file);
    trusted.until("standalone Rust discovery did not settle", |work| {
        work.read(|view, _| view.test_discovery_ready(view.documents.active().unwrap()))
    });
    assert!(paint(&mut trusted.visual).icons.is_empty());
    assert_eq!(
        trusted.read(|view, _| view.test_run_disabled_reason()),
        Some("No installed test runner for the active file")
    );
    cx.quit();
}

#[gpui::test]
fn rust_test_runs_skip_deleted_failures_after_a_green_workspace_run(cx: &mut TestAppContext) {
    use crate::cargo_run_tests::{Fixture, crate_at};

    let fixture = Fixture::new();
    let root = &fixture.root;
    crate_at(root);
    fs::write(
        root.join("src/main.rs"),
        "fn main() {}\n#[test] fn passes() {}\n",
    )
    .unwrap();
    fs::create_dir(root.join("tests")).unwrap();
    let deleted = root.join("tests/it.rs");
    fs::write(&deleted, "#[test] fn fails() {}\n").unwrap();
    let mut work = fixture.open(root, true, false, cx);
    let cargo =
        PathBuf::from(work.read(|view, _| view.run_environment.clone().unwrap())).join("cargo");
    fs::write(cargo, r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then exec /bin/cat metadata.json; fi
if [ "$1" = locate-project ]; then printf '%s\n' "$PWD/Cargo.toml"; exit 0; fi
case "$*" in
    'test --no-fail-fast --color never --workspace --no-run --message-format=json')
        printf '{"reason":"compiler-artifact","executable":"%s/app","manifest_path":"%s/Cargo.toml"}\n' "$PWD" "$PWD"
        if [ -f tests/it.rs ]; then
            printf '{"reason":"compiler-artifact","executable":"%s/it","manifest_path":"%s/Cargo.toml"}\n' "$PWD" "$PWD"
        fi ;;
    'test --no-fail-fast --color never --workspace -- --color never')
        printf 'Running unittests src/main.rs (app)\n\nrunning 1 test\ntest passes ... ok\n\n'
        printf 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n'
        if [ -f tests/it.rs ]; then
            printf 'Running tests/it.rs (it)\n\nrunning 1 test\ntest fails ... FAILED\n\n'
            printf 'test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n'
            exit 101
        fi ;;
    *) exit 64 ;;
esac
"#).unwrap();
    work.update(|view, _, _| view.tests.spawn_worker = true);
    work.open(&root.join("src/main.rs"));
    work.until("Cargo test runner did not load", |work| {
        work.read(|view, _| view.test_runner(view.documents.active().unwrap()).is_some())
    });
    let run_workspace = |work: &mut crate::refactor_test_support::Workbench| {
        work.update(|view, _, cx| view.run_tests(Scope::All, cx).unwrap());
        work.until("Cargo workspace run did not finish", |work| {
            work.read(|view, _| !view.tests.state.running)
        });
        assert_eq!(work.read(|view, _| view.tests.state.error.clone()), None);
    };
    run_workspace(&mut work);
    assert!(work.read(|view, _| {
        view.tests
            .state
            .failed_for_last(RunnerKind::Cargo)
            .any(|(path, _)| path == deleted)
    }));

    fs::remove_file(deleted).unwrap();
    run_workspace(&mut work);
    let epoch = work.read(|view, _| view.tests.state.current_epoch());
    work.update(|view, _, cx| view.rerun_tests(true, cx));
    work.until("Cargo rerun did not settle", |work| {
        work.read(|view, _| !view.tests.state.running)
    });
    work.read(|view, _| {
        assert_eq!(view.tests.state.error, None);
        let tree = view.tests.state.visible_rows();
        let console = view.tests.state.output_for(&tree.rows()[0].key).console;
        assert!(
            !console.contains("No Cargo test target contains"),
            "{console}"
        );
        assert_eq!(view.tests.state.current_epoch(), epoch);
        assert!(
            view.tests
                .state
                .failed_for_last(RunnerKind::Cargo)
                .next()
                .is_none()
        );
    });
    cx.quit();
}

#[gpui::test]
fn rust_test_runs_rerun_only_failed_cargo_tests(cx: &mut TestAppContext) {
    use crate::{actions::RerunFailedTests, cargo_run_tests::Fixture, state::actions::ActionId};

    let fixture = Fixture::new();
    let root = &fixture.root;
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = ['alpha', 'beta']\n",
    )
    .unwrap();
    for (package, path, source) in [
        (
            "alpha",
            "src/main.rs",
            "fn main() {}\n#[test] fn rejects() {}",
        ),
        (
            "alpha",
            "src/lib.rs",
            "/// Example.\n/// ```\n/// assert!(true);\n/// ```\npub struct Example;\nmod cases;\n#[test] fn accepts() {}",
        ),
        (
            "alpha",
            "src/cases.rs",
            "#[test] #[ignore] fn slow() {}\nmacro_rules! generate { () => { mod generated { #[test] fn rejects() {} } } }\ngenerate!();",
        ),
        ("beta", "tests/it.rs", "#[test] fn integration() {}"),
    ] {
        let package_dir = root.join(package);
        let file = package_dir.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            package_dir.join("Cargo.toml"),
            format!("[package]\nname = '{package}'\n"),
        )
        .unwrap();
        fs::write(file, source).unwrap();
    }
    let mut work = fixture.open(root, true, false, cx);
    fs::write(
        root.join("artifacts"),
        [("alpha", "lib"), ("alpha", "bin"), ("beta", "it")]
            .into_iter()
            .map(|(member, executable)| {
                serde_json::json!({
                    "reason": "compiler-artifact",
                    "executable": root.join(executable),
                    "manifest_path": root.join(member).join("Cargo.toml"),
                })
                .to_string()
                    + "\n"
            })
            .collect::<String>(),
    )
    .unwrap();
    let cargo =
        PathBuf::from(work.read(|view, _| view.run_environment.clone().unwrap())).join("cargo");
    fs::write(&cargo, r#"#!/bin/sh
set -eu
case "$1" in
    metadata) exit 1 ;;
    locate-project) printf '%s\n' "$PWD/../Cargo.toml"; exit 0 ;;
esac
case "${PWD##*/}" in
    alpha|beta) cd .. ;;
esac
printf '%s\n' "$*" >> cargo-invocations
prefix='test --no-fail-fast --color never'
workspace="$prefix --workspace"
report() {
    printf '%s\n\nrunning 1 test\ntest %s ... %s\n\n' "$1" "$2" "$3"
    printf 'test result: %s. %s passed; %s failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n' "$4" "$5" "$6"
}
bin='Running unittests src/main.rs (bin)'
lib='Running unittests src/lib.rs (lib)'
it='Running tests/it.rs (it)'
doc='Doc-tests alpha'
doctest='alpha/src/lib.rs - Example (line 2)'
case "$*" in
    "$workspace --no-run --message-format=json") exec /bin/cat artifacts ;;
    "$workspace -- --color never")
        if [ -f extra-failures ]; then
            printf '%s\n\nrunning 3 tests\ntest accepts ... ok\ntest cases::slow ... ignored\ntest cases::generated::rejects ... FAILED\n\n' "$lib"
            printf 'test result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s\n'
            report "$bin" rejects ok ok 1 0
            report "$it" integration ok ok 1 0
            report "$doc" "$doctest" FAILED FAILED 0 1
        else
            printf '%s\n\nrunning 2 tests\ntest accepts ... ok\ntest cases::slow ... ignored\n\n' "$lib"
            printf 'test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s\n'
            report "$bin" rejects FAILED FAILED 0 1
            report "$it" integration FAILED FAILED 0 1
        fi
        exit 101 ;;
    "$prefix -p alpha --bin alpha -- --color never --exact rejects")
        report "$bin" rejects ok ok 1 0 ;;
    "$prefix -p beta --test it -- --color never --exact integration")
        report "$it" integration ok ok 1 0 ;;
    "$prefix -p alpha --lib -- --color never --exact cases::generated::rejects")
        report "$lib" cases::generated::rejects ok ok 1 0 ;;
    "$prefix -p alpha --doc -- --color never --exact $doctest")
        report "$doc" "$doctest" ok ok 1 0 ;;
    *) exit 64 ;;
esac
"#).unwrap();
    work.update(|view, _, _| view.tests.spawn_worker = true);
    work.open(&root.join("alpha/src/main.rs"));

    let rerun_enabled = |view: &Foundation| {
        ActionId::RerunFailedTests
            .spec()
            .enabled(&view.action_context(), true)
    };
    let snapshot = |view: &Foundation| {
        use crate::state::test_runs::RowKind;
        let state = &view.tests.state;
        let tree = state.visible_rows();
        tree.rows()
            .iter()
            .filter_map(|row| tree.get(&row.key))
            .filter(|row| row.kind == RowKind::Test)
            .map(|row| {
                let Scope::Test { file, names } = state.scope_for_result(row).unwrap() else {
                    panic!("expected a named Cargo test");
                };
                let relative = file.strip_prefix(root).unwrap().display();
                (format!("{relative}::{}", names.join("::")), row.status)
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let invocations = root.join("cargo-invocations");
    for (extra, failures, expected) in [
        (
            false,
            [
                "alpha/src/main.rs::rejects",
                "beta/tests/it.rs::integration",
            ],
            [
                "test --no-fail-fast --color never -p alpha --bin alpha -- --color never --exact rejects",
                "test --no-fail-fast --color never -p beta --test it -- --color never --exact integration",
            ],
        ),
        (
            true,
            [
                "alpha/src/lib.rs::cases::generated::rejects",
                "alpha/src/lib.rs::Example (line 2)",
            ],
            [
                "test --no-fail-fast --color never -p alpha --doc -- --color never --exact alpha/src/lib.rs - Example (line 2)",
                "test --no-fail-fast --color never -p alpha --lib -- --color never --exact cases::generated::rejects",
            ],
        ),
    ] {
        if extra {
            fs::write(root.join("extra-failures"), "").unwrap();
        }
        work.update(|view, _, cx| view.run_tests(Scope::All, cx).unwrap());
        work.until("the workspace run did not finish", |work| {
            work.read(|view, _| !view.tests.state.running)
        });
        if extra {
            work.open(&root.join("alpha/src/lib.rs"));
            work.until("Rust discovery did not finish", |work| {
                work.read(|view, _| {
                    view.documents
                        .active()
                        .is_some_and(|doc| view.test_runner(doc).is_some())
                })
            });
        }
        let mut before = work.read(|view, _| {
            assert_eq!(view.tests.state.error, None);
            assert!(rerun_enabled(view));
            snapshot(view)
        });
        assert_eq!(before["alpha/src/lib.rs::accepts"], Status::Passed);
        assert_eq!(before["alpha/src/cases.rs::slow"], Status::Skipped);
        for name in failures {
            assert_eq!(
                before.insert(name.into(), Status::Passed),
                Some(Status::Failed),
                "{name}"
            );
        }
        fs::write(&invocations, "").unwrap();
        work.update(|_, window, cx| window.dispatch_action(Box::new(RerunFailedTests), cx));
        work.until("the failed-only Cargo run did not finish", |work| {
            work.read(|view, _| !view.tests.state.running)
        });
        let actual = fs::read_to_string(&invocations).unwrap();
        assert_eq!(actual.lines().collect::<Vec<_>>(), expected);
        work.read(|view, _| {
            assert_eq!(view.tests.state.error, None);
            assert_eq!(snapshot(view), before);
            assert!(!rerun_enabled(view));
        });
        work.update(|_, window, cx| window.dispatch_action(Box::new(RerunFailedTests), cx));
        work.settle();
        assert_eq!(fs::read_to_string(&invocations).unwrap(), actual);
    }
    cx.quit();
}

fn cargo_member_rows(linked: bool, cx: &mut TestAppContext) {
    use crate::{cargo_run_tests::Fixture, state::test_runs::RowKind};

    let fixture = Fixture::new();
    let root = &fixture.root;
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = ['alpha']\n",
    )
    .unwrap();
    let member = root.join("alpha");
    fs::create_dir_all(member.join("src")).unwrap();
    fs::write(member.join("Cargo.toml"), "[package]\nname = 'alpha'\n").unwrap();
    fs::write(
        member.join("src/lib.rs"),
        "#[test]\nfn accepts() {}\n#[test]\nfn rejects() { panic!(\"no\") }\n",
    )
    .unwrap();
    let alias = root.with_file_name("linked workspace");
    symlink(root, &alias).unwrap();
    let opened_root = if linked { alias.clone() } else { root.clone() };
    let mut work = fixture.open(&opened_root, true, false, cx);
    let cargo =
        PathBuf::from(work.read(|view, _| view.run_environment.clone().unwrap())).join("cargo");
    fs::write(
        &cargo,
        r#"#!/bin/sh
set -eu
case "$1" in
    metadata) exit 1 ;;
    locate-project) printf '%s/Cargo.toml\n' "$(cd .. && pwd -P)"; exit 0 ;;
esac
case "${PWD##*/}" in
    alpha) cd .. ;;
esac
printf '%s\n' "$*" >> cargo-invocations
case "$*" in
    *--no-run*)
        printf '{"reason":"compiler-artifact","executable":"%s/alpha-lib","manifest_path":"%s/alpha/Cargo.toml"}\n' \
            "$(pwd -P)" "$(pwd -P)"
        exit 0 ;;
esac
printf 'Running unittests src/lib.rs (alpha-lib)\n' >&2
printf '%s\n' '' 'running 2 tests' 'test accepts ... ok' 'test rejects ... FAILED' '' 'failures:' '' \
    '---- rejects stdout ----' "thread 'rejects' panicked at alpha/src/lib.rs:4:16:" 'no' '' \
    'failures:' '    rejects' '' \
    'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'
exit 101
"#,
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    work.update(|view, _, _| view.tests.spawn_worker = true);
    // The Project tree opens files through the root the user chose.
    let opened = opened_root.join("alpha/src/lib.rs");
    work.update(|view, window, cx| {
        view.open_document(opened.clone(), cx);
        view.focus_editor(window, cx);
    });
    work.until("Rust discovery did not finish", |work| {
        work.read(|view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.file.is_some() && view.test_runner(doc).is_some())
        })
    });
    work.update(|view, _, cx| view.run_tests(Scope::All, cx).unwrap());
    work.until("the Cargo run did not finish", |work| {
        work.read(|view, _| view.tests.state.last.is_some() && !view.tests.state.running)
    });
    work.read(|view, _| {
        let state = &view.tests.state;
        assert_eq!(state.error, None);
        let tree = state.visible_rows();
        let rows = tree
            .rows()
            .iter()
            .map(|row| {
                let result = tree.get(&row.key).unwrap();
                (row.depth, result.kind, result.name.clone(), result.status)
            })
            .collect::<Vec<_>>();
        for (_, _, name, _) in &rows {
            assert!(
                !name.contains(&*root.to_string_lossy())
                    && !name.contains(&*alias.to_string_lossy()),
                "absolute path shown in the Tests window: {rows:?}"
            );
        }
        let names = rows
            .iter()
            .map(|(depth, kind, name, _)| (*depth, *kind, name.as_str()))
            .collect::<Vec<_>>();
        assert!(
            names.contains(&(2, RowKind::File, "alpha/src/lib.rs")),
            "{rows:?}; cargo: {:?}",
            fs::read_to_string(root.join("cargo-invocations"))
        );
        let failed = rows
            .iter()
            .position(|(_, kind, name, _)| *kind == RowKind::Test && name == "rejects")
            .unwrap_or_else(|| panic!("{rows:?}"));
        assert_eq!(rows[failed].3, Status::Failed);
        let location = state.output_for(&tree.rows()[failed].key).failures[0]
            .location
            .clone()
            .unwrap();
        assert_eq!(
            location.file.canonicalize().unwrap(),
            member.join("src/lib.rs")
        );
    });
    assert_eq!(
        fs::read_to_string(root.join("cargo-invocations")).unwrap(),
        "test --no-fail-fast --color never --workspace --no-run --message-format=json\n\
         test --no-fail-fast --color never --workspace -- --color never\n"
    );
    cx.quit();
}

#[gpui::test]
fn rust_test_rows_stay_project_relative_for_a_workspace_member(cx: &mut TestAppContext) {
    cargo_member_rows(false, cx);
}

#[gpui::test]
fn rust_test_rows_stay_project_relative_for_a_member_under_a_symlinked_root(
    cx: &mut TestAppContext,
) {
    cargo_member_rows(true, cx);
}

#[gpui::test]
fn jest_gutter_debug_is_available_under_a_symlinked_root(cx: &mut TestAppContext) {
    use crate::state::dock::ToolWindowId;

    let fixture = Fixture::new(cx, true);
    crate::test_scenes::prepare_test_debug_menu_fixture(&fixture.project).unwrap();
    let file = example(&fixture).with_extension("ts");
    fs::rename(file.with_extension("js"), &file).unwrap();
    let alias = fixture.project.with_file_name("linked project");
    symlink(&fixture.project, &alias).unwrap();

    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        view.open_project(alias.clone(), cx);
        view.begin_folder_trust(fixture.project.with_file_name("support"), cx);
        view.open_document(alias.join(file.file_name().unwrap()), cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.project_root.as_ref(), Some(&alias));
        assert_eq!(view.server_trust(), Some(true));
        assert!(!view.dock.showing(ToolWindowId::Tests));
        assert_eq!(
            view.tests.state.gutter_tests(&file)[1].chain,
            ["math", "adds"]
        );
    });

    let visual = debug_gutter_menu(&fixture, &view, 1, cx);
    view.read_with(&visual, |view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(rows[0].enabled);
        assert_eq!(rows[1].title(), "Debug 'adds'");
        assert_eq!(rows[1].disabled_reason, None);
        assert!(rows[1].enabled);
    });
}

#[gpui::test]
fn pytest_result_menu_keeps_its_debug_reason_after_a_cargo_run(cx: &mut TestAppContext) {
    use crate::state::tooltip::Rect;

    let fixture = Fixture::new(cx, true);
    let python = fixture.project.join("test_example.py");
    fs::write(&python, "def test_python():\n    pass\n").unwrap();
    let view = open(&fixture, &python, cx);
    view.read_with(cx, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(view.test_runner(doc).unwrap().kind, RunnerKind::Pytest);
    });

    let cargo = fixture.project.with_file_name("bin").join("cargo");
    fs::write(
        &cargo,
        r#"#!/bin/sh
set -eu
test "$1" = test
printf 'Running unittests src/lib.rs (opaque/test)\n' >&2
printf '\nrunning 1 test\ntest works ... ok\n'
printf '\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n'
"#,
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let rust = fixture.project.join("src/lib.rs");
    fs::create_dir(rust.parent().unwrap()).unwrap();
    fs::write(&rust, "#[test] fn works() {}\n").unwrap();
    fs::write(
        fixture.project.join("Cargo.toml"),
        "[package]\nname = 'example'\n",
    )
    .unwrap();
    view.update(cx, |view, _| {
        view.settings.rust_analyzer_path = "missing-rust-analyzer".into();
        view.tests.spawn_worker = true;
    });
    let view = open(&fixture, &rust, cx);
    view.update(cx, |view, cx| view.run_tests(Scope::All, cx).unwrap());
    wait_for_worker(&view, cx, |view| !view.tests.state.running);

    view.update(cx, |view, cx| {
        assert_eq!(view.tests.last_runner, Some(RunnerKind::Cargo));
        assert_eq!(view.tests.state.error, None);
        for (file, label, reason) in [
            (&rust, "works", "Debugging Rust tests is not supported yet"),
            (
                &python,
                "test_python",
                "Debugging pytest tests is not supported yet",
            ),
        ] {
            let state = &view.tests.state;
            let rows = state.visible_rows();
            let key = rows
                .rows()
                .iter()
                .find(|visible| {
                    let row = rows.get(&visible.key).unwrap();
                    row.name == label && state.file_for(row) == Some(file.as_path())
                })
                .unwrap()
                .key
                .clone();
            view.open_test_result_menu(&key, Rect::default(), cx);
            let debug = &view.menu.as_ref().unwrap().state.levels[0].rows[1];
            assert_eq!(debug.title(), format!("Debug '{label}'"));
            assert!(!debug.enabled);
            assert_eq!(debug.disabled_reason, Some(reason));
        }
    });
}
