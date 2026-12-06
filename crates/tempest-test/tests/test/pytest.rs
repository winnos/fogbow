use std::{fs, os::unix::fs::symlink, path::Path, process::Command};

use serde_json::Value;
use tempest_test::{MARKER_ENV, REPORT_ENV, Status, StreamSplitter, TestEvent, parse_report};

const REPORTER: &str = include_str!("../../src/reporter/tempest_pytest_reporter.py");
const MARKER: &str = "@@tempest-test-pytest@@";

#[test]
#[ignore = "Run fixtures/python-live/prepare.sh first"]
fn the_reporter_plugin_reports_real_pytest_results() {
    let python =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/python-live/.venv/bin/python");
    assert!(
        python.is_file(),
        "Run fixtures/python-live/prepare.sh first"
    );
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let stage = root.join("staged");
    let project = root.join("project");
    let alias = root.join("project link");
    fs::create_dir(&stage).unwrap();
    fs::create_dir(&project).unwrap();
    fs::write(root.join("pytest.ini"), "[pytest]\n").unwrap();
    fs::write(stage.join("tempest_pytest_reporter.py"), REPORTER).unwrap();
    symlink(&project, &alias).unwrap();
    let file = project.join("test_values file.py");
    fs::write(
        &file,
        r#"import pytest

class TestValues:
    @pytest.mark.parametrize("value, doubled", [(1, 2), (3, 7)], ids=["pass", "space :: fail"])
    def test_double(self, value, doubled):
        assert value * 2 == doubled, "unexpected result"
"#,
    )
    .unwrap();

    let report_path = stage.join("report.json");
    let selected = format!("{}::TestValues::test_double[space :: fail]", file.display());
    for (cwd, selection, count) in [
        (project.as_path(), None, 2),
        (alias.as_path(), Some(selected.as_str()), 1),
    ] {
        let result = Command::new(&python)
            .args(["-m", "pytest", "-p", "tempest_pytest_reporter"])
            .args(selection)
            .current_dir(cwd)
            .env("PYTHONPATH", &stage)
            .env("PYTEST_DISABLE_PLUGIN_AUTOLOAD", "1")
            .env_remove("PYTEST_ADDOPTS")
            .env_remove("PYTEST_PLUGINS")
            .env(MARKER_ENV, MARKER)
            .env(REPORT_ENV, &report_path)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert_eq!(
            result.status.code(),
            Some(1),
            "{}\n{}",
            stdout,
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            stdout.contains(&format!("rootdir: {}", root.display())),
            "{stdout}"
        );

        let mut splitter = StreamSplitter::new(MARKER);
        let events = splitter.push(&result.stdout);
        assert_eq!(events.iter().filter(|event| matches!(event, TestEvent::Started { file: actual, .. } if actual == &file)).count(), count);
        assert_eq!(events.iter().filter(|event| matches!(event, TestEvent::Finished { file: actual, .. } if actual == &file)).count(), count);

        let bytes = fs::read(&report_path).unwrap();
        let raw: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(
            raw["testResults"][0]["assertionResults"]
                .as_array()
                .unwrap()
                .iter()
                .any(|test| test["nodeid"].as_str() == Some(selected.as_str()))
        );
        let report = parse_report(&bytes).unwrap();
        assert_eq!(report.files.len(), 1);
        assert_eq!(report.files[0].path, file);
        assert_eq!(report.files[0].tests.len(), count);
        let fail = report.files[0]
            .tests
            .iter()
            .find(|test| test.status == Status::Failed)
            .unwrap();
        assert_eq!(fail.names, ["TestValues", "test_double", "[space :: fail]"]);
        assert_eq!(fail.line, Some(4));
        assert!(fail.duration_ms.is_some());
        assert!(fail.failures[0].message.contains("unexpected result"));
        assert_eq!(fail.failures[0].location.as_ref().unwrap().file, file);
        println!(
            "P17 pytest: {count} start and result records, canonical file and exact nodeids, failure line {}, duration and message present",
            fail.line.unwrap(),
        );
    }
    println!(
        "P17 pytest: parent rootdir detected and absolute bracketed nodeid selected exactly one case through a symlinked project root"
    );
}

use std::{os::unix::fs::PermissionsExt, path::PathBuf, time::Duration};

use tempest_project::TrustStore;
use tempest_test::{
    RunnerKind, RunnerOptions, Scope, TestError, TestRequest, TestRun, TestTree, arguments, pytest,
    run,
};

const SAMPLE: &str = include_str!("../../../../fixtures/python-sample/tests/test_models.py");
const FAKE_PYTHON: &[u8] = include_bytes!("../fixtures/fake-pytest-python.py");

struct Fixture {
    _temporary: tempfile::TempDir,
    root: PathBuf,
    file: PathBuf,
    bin: PathBuf,
    trust: TrustStore,
}

impl Fixture {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let parent = temporary.path().canonicalize().unwrap();
        let root = parent.join("project");
        let bin = root.join(".venv/bin");
        fs::create_dir_all(&bin).unwrap();
        let file = root.join("tests/test_models.py");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, SAMPLE).unwrap();
        executable(&bin.join("python"), FAKE_PYTHON);
        let mut trust = TrustStore::load(parent.join("trust"));
        trust.trust(&root).unwrap();
        Self {
            _temporary: temporary,
            root,
            file,
            bin,
            trust,
        }
    }

    fn request(&self, scope: Scope) -> TestRequest<'_> {
        TestRequest {
            project_root: &self.root,
            package_dir: &self.root,
            scope,
            runner: Some(RunnerKind::Pytest),
            coverage: false,
            options: RunnerOptions::default(),
            invocation_events: false,
            path_env: self.bin.as_os_str(),
        }
    }

    fn run(&self, scope: Scope) -> Vec<TestEvent> {
        collect(run(&self.request(scope), &self.trust).unwrap())
    }
}

fn executable(path: &Path, source: &[u8]) {
    fs::write(path, source).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn collect(run: TestRun) -> Vec<TestEvent> {
    let mut events = Vec::new();
    loop {
        let event = run.events().recv_timeout(Duration::from_secs(10)).unwrap();
        let done = matches!(event, TestEvent::Completed { .. });
        events.push(event);
        if done {
            return events;
        }
    }
}

fn completed(events: &[TestEvent]) -> (&tempest_test::Report, Option<i32>) {
    let Some(TestEvent::Completed {
        report: Some(report),
        code,
        ..
    }) = events.last()
    else {
        panic!("expected pytest report, got {events:?}");
    };
    (report, *code)
}

fn chain(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn top_level_and_class_tests_are_listed_with_lines() {
    let nodes = pytest::list_tests(
        Path::new("test_names.py"),
        "def test_outer():\n    pass\n\nclass TestInner:\n    @mark\n    def test_method(self):\n        pass\n",
    );
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[0].name.as_deref(), Some("test_outer"));
    assert_eq!(nodes[0].line, 1);
    assert_eq!(nodes[1].name.as_deref(), Some("TestInner"));
    assert_eq!(nodes[1].line, 4);
    let method = &nodes[1].children[0];
    assert_eq!(method.name.as_deref(), Some("test_method"));
    assert_eq!(method.line, 6);
}

#[test]
fn unittest_testcase_methods_are_listed() {
    let nodes = pytest::list_tests(
        Path::new("legacy_test.py"),
        "class Legacy(unittest.TestCase):\n    def testLegacy(self): pass\n    def setUp(self): pass\n",
    );
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].name.as_deref(), Some("Legacy"));
    assert_eq!(nodes[0].children.len(), 1);
    assert_eq!(nodes[0].children[0].name.as_deref(), Some("testLegacy"));
}

#[test]
fn a_helper_function_is_not_a_test() {
    assert!(
        pytest::list_tests(
            Path::new("test_helper.py"),
            "def helper():\n    def test_nested(): pass\n"
        )
        .is_empty()
    );
}

#[test]
fn only_pytest_file_names_are_scanned() {
    for file in ["test_models.py", "models_test.py"] {
        assert!(!pytest::list_tests(Path::new(file), SAMPLE).is_empty());
    }
    for file in [
        "models.py",
        "conftest.py",
        "test_models.pyi",
        "test_models.pyw",
        "test_models.py.bak",
    ] {
        assert!(
            pytest::list_tests(Path::new(file), SAMPLE).is_empty(),
            "{file}"
        );
    }
}

#[test]
fn a_chain_maps_to_a_nodeid_with_its_parameter_id() {
    let args = arguments(
        RunnerKind::Pytest,
        &Scope::Test {
            file: PathBuf::from("/project with spaces/tests/test model.py"),
            names: chain(&["TestModel", "test_scale", "[3 :: 7]"]),
        },
        Path::new("reporter"),
        Path::new("output"),
        None,
    );
    assert_eq!(args.len(), 1);
    assert_eq!(
        args[0],
        [
            "-m",
            "pytest",
            "-p",
            "tempest_pytest_reporter",
            "/project with spaces/tests/test model.py::TestModel::test_scale[3 :: 7]"
        ]
    );
}

#[test]
fn failed_scopes_pass_exact_nodeids_as_separate_arguments() {
    let fixture = Fixture::new();
    let other = fixture.root.join("tests/other test.py");
    fs::write(&other, "def test_one(): pass\n").unwrap();
    let failed = vec![
        (
            fixture.file.clone(),
            chain(&["TestModel", "test_scale", "[3-7]"]),
        ),
        (other.clone(), chain(&["test_one"])),
    ];
    let events = fixture.run(Scope::Failed(failed));
    let (report, _) = completed(&events);
    assert!(report.partial && !report.all_files);
    let args: Vec<String> =
        serde_json::from_slice(&fs::read(fixture.root.join("pytest-argv.json")).unwrap()).unwrap();
    assert_eq!(args.len(), 7);
    assert_eq!(
        args[5],
        format!("{}::TestModel::test_scale[3-7]", fixture.file.display())
    );
    assert_eq!(args[6], format!("{}::test_one", other.display()));
}

#[test]
fn the_runner_is_detected_from_a_config_or_an_installed_package() {
    let temp = tempfile::tempdir().unwrap();
    assert!(pytest::detect(temp.path(), false).is_none());
    assert_eq!(
        pytest::detect(temp.path(), true).unwrap().kind,
        RunnerKind::Pytest
    );
    let pyproject = temp.path().join("pyproject.toml");
    fs::write(
        &pyproject,
        "[project]\ndescription = '''\n[tool.pytest.ini_options]\n'''\n",
    )
    .unwrap();
    assert!(pytest::detect(temp.path(), false).is_none());
    fs::write(&pyproject, "[tool.pytest.ini_options]\n").unwrap();
    assert_eq!(
        pytest::detect(temp.path(), false).unwrap().kind,
        RunnerKind::Pytest
    );
    fs::remove_file(pyproject).unwrap();
    for name in ["pytest.ini", "conftest.py"] {
        let path = temp.path().join(name);
        fs::write(&path, "").unwrap();
        assert!(pytest::detect(temp.path(), false).is_some(), "{name}");
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn a_run_streams_started_and_finished_events() {
    let fixture = Fixture::new();
    let events = fixture.run(Scope::All);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, TestEvent::Started { .. }))
            .count(),
        5
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, TestEvent::Finished { .. }))
            .count(),
        5
    );
    assert_eq!(completed(&events).1, Some(1));
}

#[test]
fn parametrized_cases_become_children_of_their_function() {
    let fixture = Fixture::new();
    let mut tree = TestTree::new();
    let listing = pytest::list_tests(&fixture.file, SAMPLE);
    tree.set_listed(&fixture.file, &listing);
    for event in fixture.run(Scope::All) {
        tree.apply(&event);
    }
    tree.set_listed(&fixture.file, &listing);
    let file = tree.file(&fixture.file).unwrap();
    let class = file
        .children
        .iter()
        .find(|node| node.name == "TestModel")
        .unwrap();
    let mut functions = class
        .children
        .iter()
        .filter(|node| node.name == "test_scale");
    let test = functions.next().unwrap();
    assert!(functions.next().is_none());
    assert_eq!(
        test.children
            .iter()
            .map(|node| node.name.as_str())
            .collect::<Vec<_>>(),
        ["[1-2]", "[2-4]", "[3-7]"]
    );
    assert_eq!(
        tree.failed(),
        [(
            fixture.file.clone(),
            chain(&["TestModel", "test_scale", "[3-7]"])
        )]
    );
}

#[test]
fn a_failure_carries_its_message_and_line() {
    let fixture = Fixture::new();
    let events = fixture.run(Scope::All);
    let (report, _) = completed(&events);
    let failed = report.files[0]
        .tests
        .iter()
        .find(|test| test.status == Status::Failed)
        .unwrap();
    let line = SAMPLE
        .lines()
        .position(|line| line.trim_start().starts_with("def test_scale"))
        .unwrap() as u32
        + 1;
    assert_eq!(failed.line, Some(line));
    assert_eq!(failed.duration_ms, Some(12));
    assert_eq!(failed.failures[0].message, "unexpected result: 6 != 7");
    assert_eq!(failed.failures[0].location.as_ref().unwrap().line, line);
}

#[test]
fn python_is_resolved_on_the_request_path() {
    let fixture = Fixture::new();
    let chosen = fixture.bin.join("python3");
    fs::rename(fixture.bin.join("python"), &chosen).unwrap();
    fixture.run(Scope::All);
    let args: Vec<String> =
        serde_json::from_slice(&fs::read(fixture.root.join("pytest-argv.json")).unwrap()).unwrap();
    assert_eq!(Path::new(&args[0]), chosen);
}

#[test]
fn an_untrusted_project_is_refused() {
    let fixture = Fixture::new();
    let anonymous = TrustStore::load(fixture.root.join("untrusted-store"));
    assert!(matches!(
        run(&fixture.request(Scope::All), &anonymous),
        Err(TestError::Untrusted)
    ));
    assert!(!fixture.root.join("pytest-argv.json").exists());
}

#[test]
fn coverage_is_refused_for_pytest() {
    let fixture = Fixture::new();
    let mut request = fixture.request(Scope::All);
    request.coverage = true;
    assert!(matches!(
        run(&request, &fixture.trust),
        Err(TestError::CoverageUnavailable(RunnerKind::Pytest))
    ));
    assert!(!fixture.root.join("pytest-argv.json").exists());
}

#[test]
fn results_map_when_rootdir_is_a_parent() {
    let fixture = Fixture::new();
    fs::write(
        fixture.root.parent().unwrap().join("pytest.ini"),
        "[pytest]\n",
    )
    .unwrap();
    let events = fixture.run(Scope::File(fixture.file.clone()));
    assert_eq!(completed(&events).0.files[0].path, fixture.file);
}

#[test]
fn results_map_under_a_symlinked_root() {
    let fixture = Fixture::new();
    let alias = fixture.root.with_file_name("project link");
    symlink(&fixture.root, &alias).unwrap();
    let mut request = fixture.request(Scope::File(alias.join("tests/test_models.py")));
    request.project_root = &alias;
    request.package_dir = &alias;
    let events = collect(run(&request, &fixture.trust).unwrap());
    assert_eq!(completed(&events).0.files[0].path, fixture.file);
    assert!(events.iter().all(|event| match event {
        TestEvent::Started { file, .. } | TestEvent::Finished { file, .. } => file == &fixture.file,
        _ => true,
    }));
}

#[test]
fn the_jest_path_is_unchanged() {
    let fixture = Fixture::new();
    fs::write(
        fixture.root.join("package.json"),
        r#"{"devDependencies":{"jest":"30.5.2"}}"#,
    )
    .unwrap();
    let node_bin = fixture.root.join("node_modules/.bin");
    fs::create_dir_all(&node_bin).unwrap();
    symlink("/usr/bin/true", fixture.bin.join("node")).unwrap();
    executable(
        &node_bin.join("jest"),
        b"#!/bin/sh\nprintf 'jest from node_modules\\n'\n",
    );
    let mut request = fixture.request(Scope::All);
    request.runner = None;
    let events = collect(run(&request, &fixture.trust).unwrap());
    assert!(events.iter().any(|event| matches!(event, TestEvent::Output { bytes, .. } if bytes == b"jest from node_modules\n")));
    assert!(matches!(
        events.last(),
        Some(TestEvent::Completed { code: Some(0), .. })
    ));
}

#[test]
fn sigterm_reaps_the_pytest_process_group() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("sleep-pytest"), "").unwrap();
    let started = run(&fixture.request(Scope::All), &fixture.trust).unwrap();
    let leader = pid_from_file(&fixture.root.join("test.leader"));
    let child = pid_from_file(&fixture.root.join("test.child"));
    assert_eq!(unsafe { libc::getpgid(child) }, leader);
    assert_eq!(unsafe { libc::killpg(leader, libc::SIGTERM) }, 0);
    let events = collect(started);
    assert!(matches!(
        events.last(),
        Some(TestEvent::Completed {
            code: Some(143),
            ..
        })
    ));
    for pid in [leader, child, -leader] {
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            -1,
            "process or group {pid} survived"
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}

fn pid_from_file(path: &Path) -> i32 {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(pid) = fs::read_to_string(path)
            .ok()
            .and_then(|text| text.trim().parse().ok())
        {
            return pid;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "missing {}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "Run fixtures/python-live/prepare.sh first"]
fn real_pytest_reruns_each_special_character_parameter_id_exactly() {
    let python =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/python-live/.venv/bin/python");
    assert!(
        python.is_file(),
        "Run fixtures/python-live/prepare.sh first"
    );
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let stage = root.join("staged");
    fs::create_dir(&stage).unwrap();
    fs::write(root.join("pytest.ini"), "[pytest]\n").unwrap();
    fs::write(stage.join("tempest_pytest_reporter.py"), REPORTER).unwrap();
    let file = root.join("test_ids.py");
    fs::write(
        &file,
        r#"import pytest

IDS = ["tiếng việt", "a[0]", "x/y::z", "dash-1", "tab\there", "back\\slash", "q'uote\"d"]

@pytest.mark.parametrize("value", range(len(IDS)), ids=IDS)
def test_module_level(value):
    assert value != 1

class TestNested:
    @pytest.mark.parametrize("value", range(len(IDS)), ids=IDS)
    def test_in_class(self, value):
        assert value != 2
"#,
    )
    .unwrap();
    let report_path = stage.join("report.json");
    let run = |selection: &[std::ffi::OsString]| {
        let result = Command::new(&python)
            .args(selection)
            .current_dir(&root)
            .env("PYTHONPATH", &stage)
            .env("PYTEST_DISABLE_PLUGIN_AUTOLOAD", "1")
            .env_remove("PYTEST_ADDOPTS")
            .env_remove("PYTEST_PLUGINS")
            .env(MARKER_ENV, MARKER)
            .env(REPORT_ENV, &report_path)
            .output()
            .unwrap();
        let report = parse_report(&fs::read(&report_path).unwrap()).unwrap();
        fs::remove_file(&report_path).unwrap();
        (result, report)
    };
    let all = arguments(
        RunnerKind::Pytest,
        &Scope::All,
        Path::new("reporter"),
        Path::new("output"),
        None,
    )
    .remove(0);
    let (result, report) = run(&all);
    assert_eq!(result.status.code(), Some(1));
    let cases: Vec<_> = report.files[0]
        .tests
        .iter()
        .map(|test| (test.names.clone(), test.status))
        .collect();
    assert_eq!(cases.len(), 14, "{cases:?}");
    for (names, status) in cases {
        assert!(names.last().unwrap().starts_with('['), "{names:?}");
        let selection = arguments(
            RunnerKind::Pytest,
            &Scope::Test {
                file: file.clone(),
                names: names.clone(),
            },
            Path::new("reporter"),
            Path::new("output"),
            None,
        )
        .remove(0);
        let (result, report) = run(&selection);
        let rerun: Vec<_> = report
            .files
            .iter()
            .flat_map(|file| &file.tests)
            .map(|test| (test.names.clone(), test.status))
            .collect();
        assert_eq!(
            rerun,
            [(names.clone(), status)],
            "rerunning {names:?} with {selection:?}\n{}",
            String::from_utf8_lossy(&result.stdout)
        );
    }
}
