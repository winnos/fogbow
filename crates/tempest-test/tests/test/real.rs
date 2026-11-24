use std::{
    collections::BTreeSet,
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::{Duration, Instant},
};

use tempest_process::find_executable_in;
use tempest_project::TrustStore;
use tempest_test::{
    Coverage, LineState, Modifier, NodeKind, Report, RunnerKind, Scope, Status, TestEvent,
    TestNode, TestRequest, TestRun, TestTree, TreeNode, detect, list_tests, list_tests_for,
    parse_istanbul, parse_lcov, run,
};

const TIMEOUT: Duration = Duration::from_secs(120);
const EXTRA_TEST: &str = "top level (parens) passes";
const PASS: &[&str] = &["math", "add", "adds two numbers"];
const FAIL: &[&str] = &["math", "add", "fails on purpose"];

static JEST_LOCK: Mutex<()> = Mutex::new(());
static VITEST_LOCK: Mutex<()> = Mutex::new(());
static MOCHA_LOCK: Mutex<()> = Mutex::new(());
static PLAYWRIGHT_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy)]
struct Sample {
    name: &'static str,
    kind: RunnerKind,
    line_offset: u32,
    lock: &'static Mutex<()>,
}

const JEST: Sample = Sample {
    name: "jest-sample",
    kind: RunnerKind::Jest,
    line_offset: 0,
    lock: &JEST_LOCK,
};
const VITEST: Sample = Sample {
    name: "vitest-sample",
    kind: RunnerKind::Vitest,
    line_offset: 1,
    lock: &VITEST_LOCK,
};
const MOCHA: Sample = Sample {
    name: "mocha-sample",
    kind: RunnerKind::Mocha,
    line_offset: 0,
    lock: &MOCHA_LOCK,
};
const PLAYWRIGHT: Sample = Sample {
    name: "playwright-sample",
    kind: RunnerKind::Playwright,
    line_offset: 0,
    lock: &PLAYWRIGHT_LOCK,
};

struct Prepared {
    root: PathBuf,
    path: OsString,
    trust: TrustStore,
    _support: tempfile::TempDir,
}

impl Prepared {
    fn math(&self) -> PathBuf {
        self.root.join("src/math.test.js")
    }

    fn clean(&self) -> PathBuf {
        self.root.join("src/clean.test.js")
    }

    fn run(&self, scope: Scope, tree: &mut TestTree) -> Vec<TestEvent> {
        self.run_in(&self.root, scope, tree)
    }

    fn run_in(&self, package_dir: &Path, scope: Scope, tree: &mut TestTree) -> Vec<TestEvent> {
        self.run_request(package_dir, scope, tree, false)
    }

    fn run_request(
        &self,
        package_dir: &Path,
        scope: Scope,
        tree: &mut TestTree,
        coverage: bool,
    ) -> Vec<TestEvent> {
        let run = run(
            &TestRequest {
                project_root: &self.root,
                package_dir,
                scope,
                runner: None,
                coverage,
                path_env: &self.path,
            },
            &self.trust,
        )
        .unwrap();
        drain(&run, tree, TIMEOUT)
    }
}

fn prepared(test: &str, fixture: &Path, runner: &str, mut output: impl Write) -> Option<Prepared> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(fixture)
        .canonicalize()
        .unwrap();
    let path = env::var_os("PATH").unwrap_or_default();
    if find_executable_in(OsStr::new("node"), &path, &root).is_none() {
        writeln!(output, "skipped: {test}: node is not on PATH").unwrap();
        return None;
    }
    if !root.join("node_modules/.bin").join(runner).is_file() {
        writeln!(
            output,
            "skipped: {test}: {runner} is not installed; run fixtures/{}/prepare.sh",
            fixture.display()
        )
        .unwrap();
        return None;
    }
    let support = tempfile::tempdir().unwrap();
    let mut trust = TrustStore::load(support.path());
    trust.trust(&root).unwrap();
    Some(Prepared {
        root,
        path,
        trust,
        _support: support,
    })
}

fn with_fixture(sample: Sample, test: &str, check: fn(&Prepared, Sample)) {
    let _guard = sample
        .lock
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(fixture) = prepared(
        test,
        Path::new(sample.name),
        sample.kind.name(),
        io::stderr().lock(),
    ) {
        check(&fixture, sample);
    }
}

fn drain(run: &TestRun, tree: &mut TestTree, timeout: Duration) -> Vec<TestEvent> {
    let mut events = Vec::new();
    let mut output = Vec::new();
    let deadline = Instant::now() + timeout;
    loop {
        let event = run
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|error| {
                panic!(
                    "No Completed event: {error}\n{}",
                    String::from_utf8_lossy(&output)
                )
            });
        if let TestEvent::Output { bytes, .. } = &event {
            output.extend(bytes);
        }
        let completed = matches!(event, TestEvent::Completed { .. });
        tree.apply(&event);
        events.push(event);
        if completed {
            return events;
        }
    }
}

fn report(events: &[TestEvent], expected_code: i32) -> &Report {
    let Some(TestEvent::Completed {
        report: Some(report),
        code: Some(code),
        signal: None,
    }) = events.last()
    else {
        panic!("Expected Completed with a report. Events: {events:?}");
    };
    assert_eq!(
        *code, expected_code,
        "Unexpected runner exit code. Events: {events:?}"
    );
    report
}

fn names(chain: &[&str]) -> Vec<String> {
    chain.iter().map(|part| (*part).to_owned()).collect()
}

fn node<'a>(tree: &'a TestTree, file: &Path, chain: &[&str]) -> &'a TreeNode {
    let mut siblings = &tree
        .file(file)
        .unwrap_or_else(|| panic!("Missing tree file {file:?}"))
        .children;
    let mut found = None;
    for name in chain {
        let node = siblings
            .iter()
            .find(|node| node.name == *name)
            .unwrap_or_else(|| panic!("Missing node {chain:?} in {file:?}"));
        found = Some(node);
        siblings = &node.children;
    }
    found.expect("nonempty test name chain")
}

fn listed(fixture: &Prepared) -> Vec<TestNode> {
    let math = fixture.math();
    list_tests(&math, &fs::read_to_string(&math).unwrap())
}

fn check_detection_and_listing(fixture: &Prepared, sample: Sample) {
    let runner = detect(&fixture.root, &fixture.root).unwrap().unwrap();
    assert_eq!(runner.kind, sample.kind);
    assert_eq!(
        runner.bin,
        Some(
            fixture
                .root
                .join("node_modules/.bin")
                .join(sample.kind.name())
        )
    );
    let nodes = listed(fixture);
    let check = |node: &TestNode, name, line, kind, modifier, dynamic| {
        assert_eq!(node.name.as_deref(), Some(name));
        assert_eq!(node.line, line + sample.line_offset);
        assert_eq!(node.kind, kind);
        assert_eq!(node.modifier, modifier);
        assert_eq!(node.dynamic, dynamic);
    };
    assert_eq!(nodes.len(), 2);
    let math = &nodes[0];
    check(math, "math", 1, NodeKind::Suite, None, false);
    assert_eq!(math.children.len(), 4);
    let add = &math.children[0];
    check(add, "add", 2, NodeKind::Suite, None, false);
    assert_eq!(add.children.len(), 2);
    check(
        &add.children[0],
        "adds two numbers",
        3,
        NodeKind::Test,
        None,
        false,
    );
    check(
        &add.children[1],
        "fails on purpose",
        6,
        NodeKind::Test,
        None,
        false,
    );
    check(
        &math.children[1],
        "is skipped",
        10,
        NodeKind::Test,
        Some(Modifier::Skip),
        false,
    );
    check(
        &math.children[2],
        "is planned",
        11,
        NodeKind::Test,
        Some(Modifier::Todo),
        false,
    );
    check(
        &math.children[3],
        "echoes %i",
        12,
        NodeKind::Test,
        None,
        true,
    );
    check(&nodes[1], EXTRA_TEST, 16, NodeKind::Test, None, false);
}

fn check_run_all(fixture: &Prepared, sample: Sample) {
    let mut tree = TestTree::new();
    let math = fixture.math();
    tree.set_listed(&math, &listed(fixture));
    let events = fixture.run(Scope::All, &mut tree);
    assert!(!report(&events, 1).partial);
    assert!(
        events[..events.len() - 1]
            .iter()
            .any(|event| matches!(event, TestEvent::Finished { .. }))
    );
    assert!(tree.complete);
    assert_eq!(tree.files.len(), 2);
    assert_eq!(tree.file(&fixture.clean()).unwrap().status, Status::Passed);
    assert_eq!(tree.file(&math).unwrap().status, Status::Failed);
    assert_eq!(node(&tree, &math, &["math"]).status, Status::Failed);
    let passed = node(&tree, &math, PASS);
    assert_eq!(passed.status, Status::Passed);
    assert_eq!(passed.line, Some(3 + sample.line_offset));
    let failure = node(&tree, &math, FAIL);
    assert_eq!(failure.status, Status::Failed);
    assert_eq!(failure.failures.len(), 1);
    assert!(failure.failures[0].message.contains('3'), "{failure:?}");
    let location = failure.failures[0]
        .location
        .as_ref()
        .expect("failure location");
    assert_eq!(location.file, math);
    assert_eq!(location.line, 7 + sample.line_offset);
    assert!(location.column.is_some(), "{location:?}");
    for (chain, status) in [
        (&["math", "is skipped"][..], Status::Skipped),
        (&["math", "is planned"][..], Status::Todo),
        (&["math", "echoes 1"][..], Status::Passed),
        (&["math", "echoes 2"][..], Status::Passed),
        (&[EXTRA_TEST][..], Status::Passed),
    ] {
        assert_eq!(node(&tree, &math, chain).status, status, "{chain:?}");
    }
    if sample.kind == RunnerKind::Jest {
        let stderr: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                TestEvent::Output {
                    stderr: true,
                    bytes,
                } => Some(bytes.as_slice()),
                _ => None,
            })
            .flatten()
            .copied()
            .collect();
        assert!(String::from_utf8_lossy(&stderr).contains("hello from test"));
    }
}

fn check_run_file(fixture: &Prepared, _: Sample) {
    let mut tree = TestTree::new();
    let clean = fixture.clean();
    let events = fixture.run(Scope::File(clean.clone()), &mut tree);
    let result = report(&events, 0);
    assert!(!result.partial);
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].path, clean);
    assert!(!result.files[0].failed);
    assert_eq!(tree.files.len(), 1);
    assert_eq!(tree.file(&clean).unwrap().status, Status::Passed);
}

fn finished(events: &[TestEvent]) -> Vec<(&Path, &[String], Status)> {
    events
        .iter()
        .filter_map(|event| match event {
            TestEvent::Finished { file, test } => {
                Some((file.as_path(), test.names.as_slice(), test.status))
            }
            _ => None,
        })
        .collect()
}

fn check_run_test(fixture: &Prepared, _: Sample) {
    let mut tree = TestTree::new();
    report(&fixture.run(Scope::All, &mut tree), 1);
    let math = fixture.math();
    for chain in [&[EXTRA_TEST][..], PASS] {
        let selected = names(chain);
        let events = fixture.run(
            Scope::Test {
                file: math.clone(),
                names: selected.clone(),
            },
            &mut tree,
        );
        assert!(report(&events, 0).partial);
        assert_eq!(
            finished(&events),
            [(math.as_path(), selected.as_slice(), Status::Passed)]
        );
        assert_eq!(node(&tree, &math, FAIL).status, Status::Failed);
        assert_eq!(node(&tree, &math, PASS).status, Status::Passed);
    }
}

fn leaf_states(nodes: &[TreeNode]) -> Vec<(&str, Status)> {
    let mut states = Vec::new();
    for node in nodes {
        match node.kind {
            NodeKind::Suite => states.extend(leaf_states(&node.children)),
            NodeKind::Test => states.push((node.name.as_str(), node.status)),
        }
    }
    states
}

fn check_rerun_failed(fixture: &Prepared, _: Sample) {
    let mut tree = TestTree::new();
    report(&fixture.run(Scope::All, &mut tree), 1);
    let math = fixture.math();
    let clean = fixture.clean();
    let previous = tree.clone();
    let failed = tree.failed();
    let chain = names(FAIL);
    assert_eq!(failed, [(math.clone(), chain.clone())]);
    let events = fixture.run(Scope::Failed(failed), &mut tree);
    let result = report(&events, 1);
    assert!(result.partial);
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].path, math);
    assert_eq!(
        finished(&events),
        [(math.as_path(), chain.as_slice(), Status::Failed)]
    );
    assert!(!events.iter().any(|event| match event {
        TestEvent::Started { file, .. }
        | TestEvent::Finished { file, .. }
        | TestEvent::FileFinished { file, .. } => *file == clean,
        _ => false,
    }));
    assert_eq!(tree.failed(), [(math.clone(), chain)]);
    assert_eq!(tree.file(&clean), previous.file(&clean));
    assert_eq!(
        leaf_states(&tree.file(&math).unwrap().children),
        leaf_states(&previous.file(&math).unwrap().children)
    );
}

fn paths_under(root: &Path) -> BTreeSet<PathBuf> {
    paths_under_ignoring(root, None)
}

fn paths_under_ignoring(root: &Path, extra: Option<&Path>) -> BTreeSet<PathBuf> {
    let mut result = BTreeSet::new();
    let mut directories = vec![PathBuf::new()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(root.join(&directory)).unwrap() {
            let entry = entry.unwrap();
            let relative = directory.join(entry.file_name());
            if relative == Path::new("node_modules") || extra == Some(relative.as_path()) {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                directories.push(relative.clone());
            }
            result.insert(relative);
        }
    }
    result
}

fn check_project_tree(fixture: &Prepared, _: Sample) {
    let before = paths_under(&fixture.root);
    let mut tree = TestTree::new();
    report(&fixture.run(Scope::All, &mut tree), 1);
    assert_eq!(paths_under(&fixture.root), before);
}

#[test]
fn a_missing_runner_is_reported_as_a_skip_reason() {
    let fixture = tempfile::tempdir().unwrap();
    let mut message = Vec::new();
    assert!(prepared("missing_runner_probe", fixture.path(), "jest", &mut message).is_none());
    let message = String::from_utf8(message).unwrap();
    assert!(message.starts_with("skipped: missing_runner_probe: "));
    let path = env::var_os("PATH").unwrap_or_default();
    if find_executable_in(OsStr::new("node"), &path, fixture.path()).is_some() {
        assert!(
            message.contains("jest is not installed; run fixtures/"),
            "{message}"
        );
    } else {
        assert_eq!(
            message,
            "skipped: missing_runner_probe: node is not on PATH\n"
        );
    }
}

#[test]
fn jest_detects_the_runner_and_lists_the_fixture_tests() {
    with_fixture(
        JEST,
        "jest_detects_the_runner_and_lists_the_fixture_tests",
        check_detection_and_listing,
    );
}

#[test]
fn vitest_detects_the_runner_and_lists_the_fixture_tests() {
    with_fixture(
        VITEST,
        "vitest_detects_the_runner_and_lists_the_fixture_tests",
        check_detection_and_listing,
    );
}

#[test]
fn jest_run_all_fills_the_tree() {
    with_fixture(JEST, "jest_run_all_fills_the_tree", check_run_all);
}

#[test]
fn vitest_run_all_fills_the_tree() {
    with_fixture(VITEST, "vitest_run_all_fills_the_tree", check_run_all);
}

#[test]
fn jest_run_one_file_reports_only_that_file() {
    with_fixture(
        JEST,
        "jest_run_one_file_reports_only_that_file",
        check_run_file,
    );
}

#[test]
fn vitest_run_one_file_reports_only_that_file() {
    with_fixture(
        VITEST,
        "vitest_run_one_file_reports_only_that_file",
        check_run_file,
    );
}

#[test]
fn jest_run_one_test_selects_by_name_chain() {
    with_fixture(
        JEST,
        "jest_run_one_test_selects_by_name_chain",
        check_run_test,
    );
}

#[test]
fn vitest_run_one_test_selects_by_name_chain() {
    with_fixture(
        VITEST,
        "vitest_run_one_test_selects_by_name_chain",
        check_run_test,
    );
}

#[test]
fn jest_rerun_failed_runs_only_the_failed_tests() {
    with_fixture(
        JEST,
        "jest_rerun_failed_runs_only_the_failed_tests",
        check_rerun_failed,
    );
}

#[test]
fn vitest_rerun_failed_runs_only_the_failed_tests() {
    with_fixture(
        VITEST,
        "vitest_rerun_failed_runs_only_the_failed_tests",
        check_rerun_failed,
    );
}

#[test]
fn jest_project_tree_is_not_modified_by_a_run() {
    with_fixture(
        JEST,
        "jest_project_tree_is_not_modified_by_a_run",
        check_project_tree,
    );
}

#[test]
fn vitest_project_tree_is_not_modified_by_a_run() {
    with_fixture(
        VITEST,
        "vitest_project_tree_is_not_modified_by_a_run",
        check_project_tree,
    );
}

#[test]
fn mocha_run_all_streams_results_and_fills_the_tree() {
    with_fixture(
        MOCHA,
        "mocha_run_all_streams_results_and_fills_the_tree",
        |fixture, _| {
            let math = fixture.math();
            let mut tree = TestTree::new();
            let events = fixture.run(Scope::All, &mut tree);
            let result = report(&events, 1);
            assert!(tree.complete);
            assert_eq!(result.files.len(), 2);
            assert_eq!(tree.file(&fixture.clean()).unwrap().status, Status::Passed);
            assert!(events.iter().any(|event| matches!(event, TestEvent::Started { file, names: chain } if *file == math && *chain == names(PASS))));
            assert!(finished(&events).contains(&(
                math.as_path(),
                names(PASS).as_slice(),
                Status::Passed
            )));
            let passed = node(&tree, &math, PASS);
            assert_eq!(passed.status, Status::Passed);
            assert_eq!(passed.line, None);
            let failure = node(&tree, &math, FAIL);
            assert_eq!(failure.status, Status::Failed);
            assert!(failure.failures[0].message.contains("3"));
            let location = failure.failures[0]
                .location
                .as_ref()
                .expect("Mocha stack frame");
            assert_eq!(location.file, math);
            let source = fs::read_to_string(&math).unwrap();
            let failing_line = source
                .lines()
                .position(|line| line.contains("assert.equal(1 + 2, 4)"))
                .unwrap() as u32
                + 1;
            assert_eq!(location.line, failing_line);
            assert!(location.column.is_some());
            for (chain, status) in [
                (&["math", "add", "is skipped"][..], Status::Skipped),
                (&["math", "add", "is planned"][..], Status::Skipped),
                (&["math", "echoes 1"][..], Status::Passed),
                (&["math", "echoes 2"][..], Status::Passed),
                (
                    &["multiplication", "multiplies two numbers"][..],
                    Status::Passed,
                ),
                (&[EXTRA_TEST][..], Status::Passed),
            ] {
                assert_eq!(node(&tree, &math, chain).status, status, "{chain:?}");
            }
        },
    );
}

#[test]
fn mocha_file_scope_keeps_only_the_selected_file_despite_configured_specs() {
    with_fixture(
        MOCHA,
        "mocha_file_scope_keeps_only_the_selected_file_despite_configured_specs",
        |fixture, _| {
            let mut tree = TestTree::new();
            let clean = fixture.clean();
            let events = fixture.run(Scope::File(clean.clone()), &mut tree);
            let result = report(&events, 1);
            assert!(!result.partial);
            assert_eq!(result.files.len(), 1);
            assert_eq!(result.files[0].path, clean);
            assert_eq!(tree.files.len(), 1);
            assert_eq!(tree.file(&clean).unwrap().status, Status::Passed);
            assert_eq!(
                finished(&events),
                [(
                    clean.as_path(),
                    names(&["stays green"]).as_slice(),
                    Status::Passed
                )]
            );
        },
    );
}

#[test]
fn mocha_selects_one_exact_title_chain() {
    with_fixture(MOCHA, "mocha_selects_one_exact_title_chain", check_run_test);
}

#[test]
fn mocha_reruns_just_the_failed_chain() {
    with_fixture(
        MOCHA,
        "mocha_reruns_just_the_failed_chain",
        check_rerun_failed,
    );
}

#[test]
fn mocha_project_tree_is_not_modified_by_a_run() {
    with_fixture(
        MOCHA,
        "mocha_project_tree_is_not_modified_by_a_run",
        check_project_tree,
    );
}

#[test]
fn mocha_source_listing_reconciles_declared_lines_and_dynamic_results() {
    with_fixture(
        MOCHA,
        "mocha_source_listing_reconciles_declared_lines_and_dynamic_results",
        |fixture, _| {
            let math = fixture.math();
            let source = fs::read_to_string(&math).unwrap();
            let listed = list_tests_for(RunnerKind::Mocha, &math, &source);
            let mut tree = TestTree::new();
            tree.set_listed(&math, &listed);
            let dynamic = node(&tree, &math, &["math", "<dynamic>"]);
            assert!(dynamic.dynamic);
            assert_eq!(dynamic.status, Status::Unknown);
            let events = fixture.run(Scope::All, &mut tree);
            report(&events, 1);
            let expected_line = source
                .lines()
                .position(|line| line.contains("it('adds two numbers'"))
                .unwrap() as u32
                + 1;
            assert_eq!(node(&tree, &math, PASS).line, Some(expected_line));
            for title in ["echoes 1", "echoes 2"] {
                let result = node(&tree, &math, &["math", title]);
                assert_eq!(result.status, Status::Passed);
                assert_eq!(result.line, None);
            }
            tree.set_listed(&math, &listed);
            assert!(node(&tree, &math, &["math", "<dynamic>"]).dynamic);
            for title in ["echoes 1", "echoes 2"] {
                assert_eq!(node(&tree, &math, &["math", title]).status, Status::Passed);
            }
        },
    );
}

#[test]
fn mocha_uses_the_selected_subpackages_tdd_interface() {
    with_fixture(
        MOCHA,
        "mocha_uses_the_selected_subpackages_tdd_interface",
        |fixture, _| {
            let package = fixture.root.join("tdd");
            let file = package.join("src/math.test.js");
            let mut tree = TestTree::new();
            let events = fixture.run_in(&package, Scope::All, &mut tree);
            assert_eq!(report(&events, 1).files.len(), 1);
            assert_eq!(
                node(&tree, &file, &["math", "adds two numbers"]).status,
                Status::Passed
            );
            assert_eq!(
                node(&tree, &file, &["math", "fails on purpose"]).status,
                Status::Failed
            );
        },
    );
}

fn check_streams_before_exit(fixture: &Prepared, sample: Sample) {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    fs::copy(fixture.root.join("package.json"), root.join("package.json")).unwrap();
    std::os::unix::fs::symlink(fixture.root.join("node_modules"), root.join("node_modules"))
        .unwrap();
    fs::create_dir(root.join("src")).unwrap();
    let gate = root.join("gate");
    let call = if sample.kind == RunnerKind::Mocha {
        fs::write(
            root.join(".mocharc.json"),
            r#"{"spec":["src/**/*.test.js"], "timeout":300000}"#,
        )
        .unwrap();
        "it"
    } else {
        "test"
    };
    let wait = format!(
        "{call}('waits for the gate', async () => {{\n  while (!fs.existsSync({:?})) await new Promise(r => setTimeout(r, 20));\n}}, 300000);\n",
        gate.to_str().unwrap()
    );
    let header = match sample.kind {
        RunnerKind::Jest | RunnerKind::Mocha => "const fs = require('fs');\n",
        RunnerKind::Vitest => "import fs from 'node:fs';\nimport { test } from 'vitest';\n",
        RunnerKind::Playwright => {
            fs::write(
                root.join("playwright.config.ts"),
                "export default { testDir: './src', timeout: 300000 };",
            )
            .unwrap();
            "import fs from 'node:fs';\nimport { test } from '@playwright/test';\n"
        }
    };
    let file = root.join("src/gate.test.js");
    fs::write(
        &file,
        format!("{header}{call}('first', () => {{}});\n{wait}"),
    )
    .unwrap();
    let support = tempfile::tempdir().unwrap();
    let mut trust = TrustStore::load(support.path());
    trust.trust(&root).unwrap();

    let running = run(
        &TestRequest {
            project_root: &root,
            package_dir: &root,
            scope: Scope::All,
            runner: None,
            coverage: false,
            path_env: &fixture.path,
        },
        &trust,
    )
    .unwrap();
    let mut tree = TestTree::new();
    let mut seen = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let event = running
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|error| panic!("no streamed result before exit: {error}; {seen:?}"));
        assert!(
            !matches!(event, TestEvent::Completed { .. }),
            "the run ended before the gate opened: {seen:?}"
        );
        tree.apply(&event);
        let first = matches!(&event, TestEvent::Finished { file: path, test }
            if *path == file && test.names == ["first"] && test.status == Status::Passed);
        seen.push(event);
        if first {
            break;
        }
    }
    assert!(!gate.exists());
    fs::write(&gate, "").unwrap();
    let events = drain(&running, &mut tree, TIMEOUT);
    assert!(!report(&events, 0).partial);
    assert_eq!(
        node(&tree, &file, &["waits for the gate"]).status,
        Status::Passed
    );
}

#[test]
fn jest_streams_a_result_while_the_run_is_still_going() {
    with_fixture(
        JEST,
        "jest_streams_a_result_while_the_run_is_still_going",
        check_streams_before_exit,
    );
}

#[test]
fn vitest_streams_a_result_while_the_run_is_still_going() {
    with_fixture(
        VITEST,
        "vitest_streams_a_result_while_the_run_is_still_going",
        check_streams_before_exit,
    );
}

#[test]
fn mocha_streams_a_result_while_the_run_is_still_going() {
    with_fixture(
        MOCHA,
        "mocha_streams_a_result_while_the_run_is_still_going",
        check_streams_before_exit,
    );
}

#[test]
fn mocha_parallel_hooks_report_the_test_or_file_they_failed() {
    with_fixture(
        MOCHA,
        "mocha_parallel_hooks_report_the_test_or_file_they_failed",
        |fixture, _| {
            let temporary = tempfile::tempdir().unwrap();
            let root = temporary.path().canonicalize().unwrap();
            std::os::unix::fs::symlink(
                fixture.root.join("node_modules"),
                root.join("node_modules"),
            )
            .unwrap();
            fs::write(
                root.join(".mocharc.json"),
                r#"{"spec":["*.test.js"],"parallel":true,"jobs":2}"#,
            )
            .unwrap();
            let each = root.join("each.test.js");
            let all = root.join("all.test.js");
            fs::write(&each, "describe('math', () => { beforeEach(() => { throw Error('each failure'); }); it('one', () => {}); });").unwrap();
            fs::write(
                &all,
                "before(() => { throw Error('all failure'); }); it('two', () => {});",
            )
            .unwrap();
            let support = tempfile::tempdir().unwrap();
            let mut trust = TrustStore::load(support.path());
            trust.trust(&root).unwrap();
            let running = run(
                &TestRequest {
                    project_root: &root,
                    package_dir: &root,
                    scope: Scope::All,
                    runner: None,
                    coverage: false,
                    path_env: &fixture.path,
                },
                &trust,
            )
            .unwrap();
            let mut tree = TestTree::new();
            let events = drain(&running, &mut tree, TIMEOUT);
            assert_eq!(report(&events, 2).files.len(), 2);
            let test = node(&tree, &each, &["math", "one"]);
            assert_eq!(test.status, Status::Failed);
            assert!(test.failures[0].message.contains("each failure"));
            let file = tree.file(&all).unwrap();
            assert!(file.failed);
            assert!(file.message.as_deref().unwrap().contains("all failure"));
            assert!(file.children.is_empty());
        },
    );
}

#[test]
fn playwright_runs_all_and_exact_scopes_without_a_browser() {
    with_fixture(
        PLAYWRIGHT,
        "playwright_runs_all_and_exact_scopes_without_a_browser",
        |fixture, _| {
            let math = fixture.root.join("tests/math.spec.ts");
            let clean = fixture.root.join("tests/clean.spec.ts");
            let request = fixture.root.join("tests/request.spec.ts");
            let path_set = || paths_under_ignoring(&fixture.root, Some(Path::new("test-results")));
            let before = path_set();
            let mut tree = TestTree::new();
            let events = fixture.run(Scope::All, &mut tree);
            assert_eq!(report(&events, 1).files.len(), 3);
            assert!(tree.complete);
            assert!(events.iter().any(|event| matches!(event, TestEvent::Started { file, names: chain } if *file == math && *chain == names(PASS))));
            assert!(finished(&events).contains(&(
                math.as_path(),
                names(FAIL).as_slice(),
                Status::Failed
            )));
            let source = fs::read_to_string(&math).unwrap();
            let source_line = |marker| {
                source
                    .lines()
                    .position(|line| line.contains(marker))
                    .unwrap() as u32
                    + 1
            };
            assert_eq!(
                node(&tree, &math, PASS).line,
                Some(source_line("test('adds two numbers'"))
            );
            let failure = node(&tree, &math, FAIL);
            assert_eq!(failure.status, Status::Failed);
            assert!(failure.failures[0].message.contains("[node]"));
            assert!(failure.failures[0].message.contains("Expected: 4"));
            let location = failure.failures[0].location.as_ref().unwrap();
            assert_eq!(location.file, math);
            assert_eq!(location.line, source_line("expect(1 + 2).toBe(4)"));
            for title in ["is skipped", "is planned"] {
                assert_eq!(
                    node(&tree, &math, &["math", "add", title]).status,
                    Status::Skipped
                );
            }
            assert_eq!(
                node(
                    &tree,
                    &request,
                    &["requests a local server without a browser"]
                )
                .status,
                Status::Passed
            );
            assert_eq!(tree.file(&clean).unwrap().status, Status::Passed);

            let failed = tree.failed();
            assert_eq!(failed, [(math.clone(), names(FAIL))]);
            let events = fixture.run(Scope::Failed(failed), &mut tree);
            assert!(report(&events, 1).partial);
            assert_eq!(
                finished(&events),
                [(math.as_path(), names(FAIL).as_slice(), Status::Failed)]
            );

            let mut tree = TestTree::new();
            let events = fixture.run(Scope::File(clean.clone()), &mut tree);
            assert_eq!(report(&events, 0).files.len(), 1);
            assert_eq!(
                finished(&events),
                [(
                    clean.as_path(),
                    names(&["stays green"]).as_slice(),
                    Status::Passed
                )]
            );
            let selected = names(&[EXTRA_TEST]);
            let events = fixture.run(
                Scope::Test {
                    file: math.clone(),
                    names: selected.clone(),
                },
                &mut tree,
            );
            assert!(report(&events, 0).partial);
            assert_eq!(
                finished(&events),
                [(math.as_path(), selected.as_slice(), Status::Passed)]
            );
            assert_eq!(path_set(), before);
            assert_no_browser_directories(&fixture.root);
        },
    );
}

fn assert_no_browser_directories(root: &Path) {
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if !entry.file_type().unwrap().is_dir() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let browser = ["chromium-", "firefox-", "webkit-"].iter().any(|prefix| {
                name.strip_prefix(prefix)
                    .is_some_and(|suffix| suffix.starts_with(|c: char| c.is_ascii_digit()))
            });
            assert!(
                name != ".local-browsers"
                    && !name.starts_with("ms-playwright")
                    && !name.starts_with("chromium_headless_shell-")
                    && !browser,
                "unexpected browser directory {:?}",
                entry.path()
            );
            dirs.push(entry.path());
        }
    }
}

#[test]
fn playwright_streams_a_result_while_the_run_is_still_going() {
    with_fixture(
        PLAYWRIGHT,
        "playwright_streams_a_result_while_the_run_is_still_going",
        check_streams_before_exit,
    );
}

#[test]
fn playwright_source_listing_matches_every_reported_test() {
    with_fixture(
        PLAYWRIGHT,
        "playwright_source_listing_matches_every_reported_test",
        |fixture, _| {
            let mut tree = TestTree::new();
            let mut listings = Vec::new();
            for name in ["math", "clean", "request"] {
                let path = fixture.root.join(format!("tests/{name}.spec.ts"));
                let source = fs::read_to_string(&path).unwrap();
                let listed = list_tests_for(RunnerKind::Playwright, &path, &source);
                tree.set_listed(&path, &listed);
                listings.push((path, listed));
            }
            let events = fixture.run(Scope::All, &mut tree);
            assert_eq!(report(&events, 1).files.len(), listings.len());
            assert!(tree.complete);
            fn compare(listed: &[TestNode], results: &[TreeNode]) {
                assert_eq!(listed.len(), results.len());
                for expected in listed {
                    let name = expected.name.as_deref().unwrap();
                    let actual = results.iter().find(|node| node.name == name).unwrap();
                    assert_eq!(actual.kind, expected.kind);
                    assert_eq!(actual.line, Some(expected.line));
                    if expected.kind == NodeKind::Test {
                        assert!(matches!(
                            actual.status,
                            Status::Passed | Status::Failed | Status::Skipped
                        ));
                    }
                    compare(&expected.children, &actual.children);
                }
            }
            for (path, listed) in &listings {
                compare(listed, &tree.file(path).unwrap().children);
            }
        },
    );
}

fn generate_jest_coverage(fixture: &Prepared, reporter: &str) -> tempfile::TempDir {
    let output = tempfile::tempdir().unwrap();
    let mut directory = OsString::from("--coverageDirectory=");
    directory.push(output.path());
    let run = Command::new(fixture.root.join("node_modules/.bin/jest"))
        .current_dir(&fixture.root)
        .env("PATH", &fixture.path)
        .args(["--runInBand", "--coverage"])
        .arg(format!("--coverageReporters={reporter}"))
        .arg(directory)
        .arg("--runTestsByPath")
        .arg(fixture.clean())
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{:?}\n{}",
        run.status,
        String::from_utf8_lossy(&run.stderr)
    );
    output
}

const SHAPE_STATES: [Option<LineState>; 3] = [
    Some(LineState::Covered),
    Some(LineState::Partial),
    Some(LineState::Uncovered),
];

fn shape_states(coverage: &Coverage, root: &Path, covered_marker: &str) -> [Option<LineState>; 3] {
    let path = root.join("src/shape.js");
    let file = coverage
        .files
        .iter()
        .find(|file| file.path == path)
        .unwrap_or_else(|| panic!("Missing {path:?} in {coverage:?}"));
    let source = fs::read_to_string(path).unwrap();
    [covered_marker, "return n < 0 ?", "return 'unused'"].map(|marker| {
        let line = source
            .lines()
            .position(|line| line.contains(marker))
            .unwrap() as u32
            + 1;
        file.line_state(line)
    })
}

#[test]
fn jest_generated_istanbul_coverage_has_all_three_line_states() {
    with_fixture(
        JEST,
        "jest_generated_istanbul_coverage_has_all_three_line_states",
        |fixture, _| {
            let output = generate_jest_coverage(fixture, "json");
            let json = fs::read(output.path().join("coverage-final.json")).unwrap();
            let coverage = parse_istanbul(&json, &fixture.root, &fixture.root).unwrap();
            assert!(coverage.complete);
            assert_eq!(
                shape_states(&coverage, &fixture.root, "module.exports"),
                SHAPE_STATES
            );
        },
    );
}

#[test]
fn jest_generated_lcov_coverage_matches_istanbul_line_states() {
    with_fixture(
        JEST,
        "jest_generated_lcov_coverage_matches_istanbul_line_states",
        |fixture, _| {
            let json = generate_jest_coverage(fixture, "json");
            let lcov = generate_jest_coverage(fixture, "lcov");
            let json = parse_istanbul(
                &fs::read(json.path().join("coverage-final.json")).unwrap(),
                &fixture.root,
                &fixture.root,
            )
            .unwrap();
            let lcov = parse_lcov(
                &fs::read(lcov.path().join("lcov.info")).unwrap(),
                &fixture.root,
                &fixture.root,
            );
            assert!(json.complete && lcov.complete);
            assert_eq!(
                shape_states(&lcov, &fixture.root, "module.exports"),
                SHAPE_STATES
            );
            let shape = fixture.root.join("src/shape.js");
            let json = json.files.iter().find(|file| file.path == shape).unwrap();
            let lcov = lcov.files.iter().find(|file| file.path == shape).unwrap();
            let lines = fs::read_to_string(shape).unwrap().lines().count() as u32;
            for line in 1..=lines {
                assert_eq!(lcov.line_state(line), json.line_state(line), "line {line}");
            }
        },
    );
}

fn run_coverage(events: &[TestEvent]) -> &Coverage {
    let [
        ..,
        TestEvent::Coverage(coverage),
        TestEvent::Completed { .. },
    ] = events
    else {
        panic!("Expected Coverage immediately before Completed: {events:?}");
    };
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, TestEvent::Coverage(_)))
            .count(),
        1,
    );
    coverage
}

fn check_coverage_run(fixture: &Prepared, sample: Sample) {
    let before = paths_under(&fixture.root);
    let mut regular = TestTree::new();
    report(&fixture.run(Scope::All, &mut regular), 1);
    let mut covered = TestTree::new();
    let events = fixture.run_request(&fixture.root, Scope::All, &mut covered, true);
    report(&events, 1);
    let coverage = run_coverage(&events);
    assert!(coverage.complete, "{events:?}");
    assert!(
        events[..events.len() - 2]
            .iter()
            .any(|event| matches!(event, TestEvent::Finished { .. }))
    );
    let covered_marker = if sample.kind == RunnerKind::Vitest {
        "const positive"
    } else {
        "module.exports"
    };
    assert_eq!(
        shape_states(coverage, &fixture.root, covered_marker),
        SHAPE_STATES
    );
    assert!(
        coverage
            .files
            .iter()
            .all(|file| file.path.starts_with(&fixture.root))
    );
    regular.files.sort_by(|a, b| a.path.cmp(&b.path));
    covered.files.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(covered, regular);
    assert_eq!(paths_under(&fixture.root), before);

    if matches!(sample.kind, RunnerKind::Jest | RunnerKind::Vitest) {
        let rerun = fixture.run_request(
            &fixture.root,
            Scope::Failed(covered.failed()),
            &mut covered,
            true,
        );
        assert!(report(&rerun, 1).partial);
        assert!(run_coverage(&rerun).complete, "{rerun:?}");
        assert_eq!(paths_under(&fixture.root), before);
    }
}

#[test]
fn jest_runs_with_coverage_and_preserves_the_result_tree() {
    with_fixture(
        JEST,
        "jest_runs_with_coverage_and_preserves_the_result_tree",
        check_coverage_run,
    );
}

#[test]
fn vitest_runs_with_coverage_and_preserves_the_result_tree() {
    with_fixture(
        VITEST,
        "vitest_runs_with_coverage_and_preserves_the_result_tree",
        check_coverage_run,
    );
}

#[test]
fn mocha_runs_with_c8_coverage_and_preserves_the_result_tree() {
    with_fixture(
        MOCHA,
        "mocha_runs_with_c8_coverage_and_preserves_the_result_tree",
        check_coverage_run,
    );
}

#[test]
fn jest_coverage_sums_hits_from_separate_failed_file_invocations() {
    with_fixture(
        JEST,
        "jest_coverage_sums_hits_from_separate_failed_file_invocations",
        |fixture, _| {
            let temporary = tempfile::tempdir().unwrap();
            let root = temporary.path().canonicalize().unwrap();
            std::os::unix::fs::symlink(
                fixture.root.join("node_modules"),
                root.join("node_modules"),
            )
            .unwrap();
            fs::copy(fixture.root.join("package.json"), root.join("package.json")).unwrap();
            fs::create_dir(root.join("src")).unwrap();
            fs::copy(fixture.root.join("src/shape.js"), root.join("src/shape.js")).unwrap();
            for n in [1, 2] {
                fs::write(root.join(format!("src/part-{n}.test.js")), format!(
                "const {{sign}} = require('./shape');\ntest('checks {n}', () => expect(sign({n})).toBe('negative'));\n"
            )).unwrap();
            }
            let support = tempfile::tempdir().unwrap();
            let mut trust = TrustStore::load(support.path());
            trust.trust(&root).unwrap();
            let mut tree = TestTree::new();
            let request = TestRequest {
                project_root: &root,
                package_dir: &root,
                runner: None,
                scope: Scope::All,
                coverage: false,
                path_env: &fixture.path,
            };
            let baseline = run(&request, &trust).unwrap();
            report(&drain(&baseline, &mut tree, TIMEOUT), 1);
            assert_eq!(tree.failed().len(), 2);
            let request = TestRequest {
                scope: Scope::Failed(tree.failed()),
                coverage: true,
                ..request
            };
            let rerun = run(&request, &trust).unwrap();
            let events = drain(&rerun, &mut tree, TIMEOUT);
            assert_eq!(report(&events, 1).files.len(), 2);
            let coverage = run_coverage(&events);
            assert!(coverage.complete);
            assert_eq!(
                shape_states(coverage, &root, "module.exports"),
                SHAPE_STATES
            );
            let shape = coverage
                .files
                .iter()
                .find(|file| file.path == root.join("src/shape.js"))
                .unwrap();
            assert!(shape.branches.iter().any(|branch| branch.hits == Some(2)));
            assert!(shape.lines.iter().any(|line| line.hits == 2));
        },
    );
}

#[test]
fn playwright_scoped_runs_resolve_files_under_a_nested_test_dir_with_shared_titles() {
    with_fixture(
        PLAYWRIGHT,
        "playwright_scoped_runs_resolve_files_under_a_nested_test_dir_with_shared_titles",
        |fixture, _| {
            let temporary = tempfile::tempdir().unwrap();
            let root = temporary.path().canonicalize().unwrap();
            std::os::unix::fs::symlink(
                fixture.root.join("node_modules"),
                root.join("node_modules"),
            )
            .unwrap();
            fs::copy(fixture.root.join("package.json"), root.join("package.json")).unwrap();
            fs::write(
                root.join("playwright.config.ts"),
                "import { defineConfig } from '@playwright/test';\nexport default defineConfig({ testDir: './e2e/specs', projects: [{ name: 'node' }], retries: 0 });\n",
            )
            .unwrap();
            let specs = root.join("e2e/specs");
            fs::create_dir_all(specs.join("nested")).unwrap();
            let top = specs.join("top.spec.ts");
            let nested = specs.join("nested/shared.spec.ts");
            fs::write(
                &top,
                "import { expect, test } from '@playwright/test';\ntest('shared title', () => { expect(1).toBe(2); });\ntest('only on top', () => {});\n",
            )
            .unwrap();
            fs::write(
                &nested,
                "import { test } from '@playwright/test';\ntest('shared title', () => {});\n",
            )
            .unwrap();
            let support = tempfile::tempdir().unwrap();
            let mut trust = TrustStore::load(support.path());
            trust.trust(&root).unwrap();
            let start = |scope| {
                let mut tree = TestTree::new();
                let request = TestRequest {
                    project_root: &root,
                    package_dir: &root,
                    runner: None,
                    scope,
                    coverage: false,
                    path_env: &fixture.path,
                };
                let events = drain(&run(&request, &trust).unwrap(), &mut tree, TIMEOUT);
                (events, tree)
            };
            let shared = names(&["shared title"]);

            let (events, tree) = start(Scope::Test {
                file: nested.clone(),
                names: shared.clone(),
            });
            assert!(report(&events, 0).partial);
            assert_eq!(
                finished(&events),
                [(nested.as_path(), shared.as_slice(), Status::Passed)]
            );
            assert!(tree.file(&top).is_none());

            let (events, _) = start(Scope::Test {
                file: top.clone(),
                names: shared.clone(),
            });
            report(&events, 1);
            assert_eq!(
                finished(&events),
                [(top.as_path(), shared.as_slice(), Status::Failed)]
            );

            let (events, tree) = start(Scope::File(nested.clone()));
            assert_eq!(report(&events, 0).files.len(), 1);
            assert_eq!(tree.files.len(), 1);
            assert_eq!(
                finished(&events),
                [(nested.as_path(), shared.as_slice(), Status::Passed)]
            );

            let (events, mut tree) = start(Scope::All);
            assert_eq!(report(&events, 1).files.len(), 2);
            let failed = tree.failed();
            assert_eq!(failed, [(top.clone(), shared.clone())]);
            let rerun = run(
                &TestRequest {
                    project_root: &root,
                    package_dir: &root,
                    runner: None,
                    scope: Scope::Failed(failed),
                    coverage: false,
                    path_env: &fixture.path,
                },
                &trust,
            )
            .unwrap();
            let events = drain(&rerun, &mut tree, TIMEOUT);
            assert_eq!(
                finished(&events),
                [(top.as_path(), shared.as_slice(), Status::Failed)]
            );
            assert_eq!(
                node(&tree, &nested, &["shared title"]).status,
                Status::Passed
            );
            assert_no_browser_directories(&root);
        },
    );
}

fn playwright_scratch(fixture: &Prepared, config: &str) -> Prepared {
    let support = tempfile::tempdir().unwrap();
    let root = support.path().join("project");
    fs::create_dir_all(root.join("tests")).unwrap();
    let root = root.canonicalize().unwrap();
    std::os::unix::fs::symlink(fixture.root.join("node_modules"), root.join("node_modules"))
        .unwrap();
    fs::copy(fixture.root.join("package.json"), root.join("package.json")).unwrap();
    fs::write(root.join("playwright.config.ts"), config).unwrap();
    let mut trust = TrustStore::load(support.path());
    trust.trust(&root).unwrap();
    Prepared {
        root,
        path: fixture.path.clone(),
        trust,
        _support: support,
    }
}

const PLAYWRIGHT_SCRATCH_CONFIG: &str = "export default { testDir: './tests', workers: 1 };";

#[test]
fn playwright_reports_expected_failures_and_unexpected_passes() {
    with_fixture(
        PLAYWRIGHT,
        "playwright_reports_expected_failures_and_unexpected_passes",
        |fixture, _| {
            let fixture = playwright_scratch(fixture, PLAYWRIGHT_SCRATCH_CONFIG);
            let file = fixture.root.join("tests/expectations.spec.ts");
            fs::write(
                &file,
                "
            import { expect, test } from '@playwright/test';
            test.fail('expected failure', () => { expect(1).toBe(2); });
            test.fail('unexpected pass', () => {});
        ",
            )
            .unwrap();
            let mut tree = TestTree::new();
            let events = fixture.run(Scope::All, &mut tree);
            let report = report(&events, 1);
            let mut cases = finished(&events)
                .iter()
                .map(|(_, names, status)| (names[0].clone(), *status))
                .collect::<Vec<_>>();
            cases.sort_by(|left, right| left.0.cmp(&right.0));
            assert_eq!(
                cases,
                [
                    ("expected failure".into(), Status::Passed),
                    ("unexpected pass".into(), Status::Failed)
                ]
            );
            assert_eq!(report.files.len(), 1);
            assert_eq!(
                node(&tree, &file, &["expected failure"]).status,
                Status::Passed
            );
            assert_eq!(
                node(&tree, &file, &["unexpected pass"]).status,
                Status::Failed
            );
        },
    );
}

#[test]
fn playwright_load_errors_leave_the_tree_incomplete() {
    with_fixture(
        PLAYWRIGHT,
        "playwright_load_errors_leave_the_tree_incomplete",
        |fixture, _| {
            let fixture = playwright_scratch(fixture, PLAYWRIGHT_SCRATCH_CONFIG);
            fs::write(
                fixture.root.join("tests/broken.spec.ts"),
                "export const broken = ;",
            )
            .unwrap();
            let mut tree = TestTree::new();
            let events = fixture.run(Scope::All, &mut tree);
            assert!(
                matches!(
                    events.last(),
                    Some(TestEvent::Completed {
                        report: None,
                        code: Some(1),
                        ..
                    })
                ),
                "{events:?}"
            );
            assert!(!tree.complete);
            assert!(events.iter().any(|event| matches!(event, TestEvent::Output { stderr: true, bytes } if String::from_utf8_lossy(bytes).contains("broken.spec.ts"))));
        },
    );
}

#[test]
fn playwright_preflight_timeout_runs_the_whole_file_with_exact_filtering() {
    with_fixture(
        PLAYWRIGHT,
        "playwright_preflight_timeout_runs_the_whole_file_with_exact_filtering",
        |fixture, _| {
            let fixture = playwright_scratch(
                fixture,
                "
            import { writeFileSync } from 'node:fs';
            if (process.argv.includes('--list')) {
                writeFileSync('preflight-started', '');
                Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0);
            }
            export default { testDir: './tests', workers: 1 };
        ",
            );
            let file = fixture.root.join("tests/scoped.spec.ts");
            fs::write(
                &file,
                "
            import { writeFileSync } from 'node:fs';
            import { test } from '@playwright/test';
            test('selected', () => {});
            test('whole file ran', () => { writeFileSync('whole-file-ran', ''); });
        ",
            )
            .unwrap();
            let names = names(&["selected"]);
            let run = run(
                &TestRequest {
                    project_root: &fixture.root,
                    package_dir: &fixture.root,
                    scope: Scope::Test {
                        file: file.clone(),
                        names: names.clone(),
                    },
                    runner: None,
                    coverage: false,
                    path_env: &fixture.path,
                },
                &fixture.trust,
            )
            .unwrap();
            let mut tree = TestTree::new();
            let events = drain(&run, &mut tree, Duration::from_secs(75));
            assert!(fixture.root.join("preflight-started").is_file());
            assert!(fixture.root.join("whole-file-ran").is_file());
            assert!(report(&events, 0).partial);
            assert_eq!(
                finished(&events),
                [(file.as_path(), names.as_slice(), Status::Passed)]
            );
        },
    );
}
