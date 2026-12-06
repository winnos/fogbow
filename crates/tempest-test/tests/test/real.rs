use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, RwLock, RwLockReadGuard},
    thread,
    time::{Duration, Instant},
};

use tempest_process::{Limits, Spec, Termination, collect, find_executable_in};
use tempest_project::TrustStore;
use tempest_test::{
    Coverage, LineState, Modifier, NodeKind, Report, RunnerKind, Scope, Status, TestEvent,
    TestNode, TestRequest, TestRun, TestTree, TreeNode, debug_command, detect, list_tests,
    list_tests_for, parse_istanbul, parse_lcov, run,
};

const TIMEOUT: Duration = Duration::from_secs(120);
const EXTRA_TEST: &str = "top level (parens) passes";
const PASS: &[&str] = &["math", "add", "adds two numbers"];
const FAIL: &[&str] = &["math", "add", "fails on purpose"];

static JEST_LOCK: Mutex<()> = Mutex::new(());
static VITEST_LOCK: Mutex<()> = Mutex::new(());
static KARMA_LOCK: Mutex<()> = Mutex::new(());
static MOCHA_LOCK: Mutex<()> = Mutex::new(());
static PLAYWRIGHT_LOCK: Mutex<()> = Mutex::new(());
static CYPRESS_LOCK: Mutex<()> = Mutex::new(());
static FIXTURE_RUNS: RwLock<()> = RwLock::new(());

pub(super) fn other_runner_slot() -> RwLockReadGuard<'static, ()> {
    FIXTURE_RUNS
        .read()
        .unwrap_or_else(|error| error.into_inner())
}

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
const KARMA: Sample = Sample {
    name: "karma-sample",
    kind: RunnerKind::Karma,
    line_offset: 0,
    lock: &KARMA_LOCK,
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
                options: Default::default(),
                invocation_events: false,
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
    let check_fixture = || {
        if let Some(fixture) = prepared(
            test,
            Path::new(sample.name),
            sample.kind.name(),
            io::stderr().lock(),
        ) {
            check(&fixture, sample);
        }
    };
    // Browser startup and process snapshots compete with cold runner execs.
    // Keep each Karma case exclusive while other runners retain their locks.
    if sample.kind == RunnerKind::Karma {
        let _slot = FIXTURE_RUNS
            .write()
            .unwrap_or_else(|error| error.into_inner());
        check_fixture();
    } else {
        let _slot = other_runner_slot();
        check_fixture();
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

struct Process {
    pid: u32,
    parent: u32,
    started: String,
    command: String,
}

fn processes() -> io::Result<Vec<Process>> {
    let output = Command::new("/bin/ps")
        .args(["-ww", "-axo", "pid=,ppid=,lstart=,command="])
        .env("LC_ALL", "C")
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&output.stderr)));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (pid, rest) = line.trim_start().split_once(char::is_whitespace)?;
            let (parent, rest) = rest.trim_start().split_once(char::is_whitespace)?;
            let started = rest.trim_start();
            let mut command = started;
            // lstart is five fields: weekday, month, day, time, year.
            for _ in 0..5 {
                command = command.split_once(char::is_whitespace)?.1.trim_start();
            }
            Some(Process {
                pid: pid.parse().ok()?,
                parent: parent.parse().ok()?,
                started: started[..started.len() - command.len()].trim_end().into(),
                command: command.into(),
            })
        })
        .collect())
}

struct FixtureProcesses<'a> {
    fixture: &'a Path,
    kind: RunnerKind,
    before: BTreeMap<u32, String>,
    tracked: BTreeMap<u32, String>,
    run_temp: Option<String>,
    checked: bool,
}

impl<'a> FixtureProcesses<'a> {
    fn snapshot(fixture: &'a Path, kind: RunnerKind) -> Self {
        Self {
            fixture,
            kind,
            before: processes()
                .unwrap()
                .into_iter()
                .map(|process| (process.pid, process.started))
                .collect(),
            tracked: BTreeMap::new(),
            run_temp: None,
            checked: false,
        }
    }

    fn remaining(&mut self) -> io::Result<Vec<Process>> {
        let temp_prefix = env::temp_dir().canonicalize()?.join("tempest-test-");
        Ok(self.run_processes(processes()?, temp_prefix.to_str().unwrap()))
    }

    fn run_processes(&mut self, mut processes: Vec<Process>, temp_prefix: &str) -> Vec<Process> {
        processes.retain(|process| self.before.get(&process.pid) != Some(&process.started));
        self.tracked.retain(|pid, started| {
            processes
                .iter()
                .any(|process| process.pid == *pid && process.started == *started)
        });
        let fixture = self.fixture.to_str().unwrap();
        for process in &processes {
            if !command_has_path(&process.command, fixture) {
                continue;
            }
            self.tracked.insert(process.pid, process.started.clone());
            if process.parent == std::process::id()
                && let Some((_, suffix)) = process.command.split_once(temp_prefix)
                && let Some((id, _)) = suffix.split_once('/')
                && !id.is_empty()
                && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
            {
                self.run_temp = Some(format!("{temp_prefix}{id}"));
            }
        }
        for process in &processes {
            if self
                .run_temp
                .as_ref()
                .is_some_and(|temp| command_has_path(&process.command, temp))
            {
                self.tracked.insert(process.pid, process.started.clone());
            }
        }
        loop {
            let known = self.tracked.len();
            for process in &processes {
                if self.tracked.contains_key(&process.parent) {
                    self.tracked.insert(process.pid, process.started.clone());
                }
            }
            if self.tracked.len() == known {
                break;
            }
        }
        processes.retain(|process| self.tracked.contains_key(&process.pid));
        processes
    }

    fn assert_exited(mut self) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let remaining = self.remaining().unwrap();
            if remaining.is_empty() {
                self.checked = true;
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{} left processes behind: {:?}",
                self.kind.name(),
                remaining
                    .iter()
                    .map(|process| process.pid)
                    .collect::<Vec<_>>()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
}

fn command_has_path(command: &str, path: &str) -> bool {
    command.match_indices(path).any(|(start, _)| {
        let boundary = |ch: char| ch.is_whitespace() || matches!(ch, '\'' | '"' | '=' | ':');
        command[..start].chars().next_back().is_none_or(boundary)
            && command[start + path.len()..]
                .chars()
                .next()
                .is_none_or(|ch| ch == '/' || boundary(ch))
    })
}

#[test]
fn browser_cleanup_tracks_only_this_runs_processes() {
    let mut tracker = FixtureProcesses {
        fixture: Path::new("/private/fixtures/owned"),
        kind: RunnerKind::Cypress,
        before: BTreeMap::from([(8, "first".into())]),
        tracked: BTreeMap::new(),
        run_temp: None,
        checked: true,
    };
    let process = |pid, parent, command: &str| Process {
        pid,
        parent,
        started: "first".into(),
        command: command.into(),
    };
    let owned = tracker.run_processes(
        vec![
            process(1, 0, "launchd"),
            process(2, 1, "/Applications/Cypress.app/Cypress"),
            process(3, 1, "Chrome --user-data-dir=/tmp/karma-personal"),
            process(4, std::process::id(), "node /private/fixtures/owned/.bin/cypress --reporter /tmp/tempest-test-owned/reporter.cjs"),
            process(5, 4, "Electron helper"),
            process(6, 1, "Chrome --flag=/tmp/tempest-test-owned/working"),
            process(7, 1, "GoogleUpdater --wake --system"),
            process(8, 1, "/private/fixtures/owned/already-running"),
            process(9, 2, "Other Cypress helper"),
            process(10, 1, "/private/fixtures/owned-other/.bin/cypress"),
        ],
        "/tmp/tempest-test-",
    );
    assert_eq!(
        owned
            .into_iter()
            .map(|process| process.pid)
            .collect::<Vec<_>>(),
        [4, 5, 6]
    );
    let reused = Process {
        started: "later".into(),
        ..process(4, 1, "unrelated process")
    };
    let remaining = tracker.run_processes(
        vec![
            reused,
            process(5, 1, "Electron helper"),
            process(11, 4, "unrelated child"),
        ],
        "/tmp/tempest-test-",
    );
    assert_eq!(
        remaining
            .into_iter()
            .map(|process| process.pid)
            .collect::<Vec<_>>(),
        [5]
    );
}

impl Drop for FixtureProcesses<'_> {
    fn drop(&mut self) {
        if !self.checked {
            for process in self.remaining().unwrap_or_default() {
                let _ = Command::new("/bin/kill")
                    .args(["-KILL", &process.pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KarmaRun {
    Tests,
    Coverage,
    CancelAfterFirstResult,
    CancelAfterBrowserReady,
}

const KARMA_BROWSER_READY: &str = "tempest: ChromeHeadless cancellation spec entered";

fn karma_run(fixture: &Prepared, package: &Path, scope: Scope, mode: KarmaRun) -> Vec<TestEvent> {
    let mut children = FixtureProcesses::snapshot(&fixture.root, RunnerKind::Karma);
    let run = run(
        &TestRequest {
            project_root: &fixture.root,
            package_dir: package,
            scope,
            runner: None,
            coverage: mode == KarmaRun::Coverage,
            options: Default::default(),
            invocation_events: false,
            path_env: &fixture.path,
        },
        &fixture.trust,
    )
    .unwrap();
    children.remaining().unwrap();
    let mut first_events = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    if matches!(
        mode,
        KarmaRun::CancelAfterFirstResult | KarmaRun::CancelAfterBrowserReady
    ) {
        let mut browser_output = Vec::new();
        loop {
            let event = run
                .events()
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|err| {
                    panic!("Karma did not reach the cancellation trigger: {err}; events: {first_events:?}")
                });
            let ready = match (&event, mode) {
                (TestEvent::Finished { .. }, KarmaRun::CancelAfterFirstResult) => true,
                (
                    TestEvent::Output {
                        stderr: false,
                        bytes,
                    },
                    KarmaRun::CancelAfterBrowserReady,
                ) => {
                    browser_output.extend_from_slice(bytes);
                    browser_output
                        .windows(KARMA_BROWSER_READY.len())
                        .any(|window| window == KARMA_BROWSER_READY.as_bytes())
                }
                _ => false,
            };
            assert!(
                !matches!(&event, TestEvent::Completed { .. }),
                "Karma exited before the cancellation trigger: {first_events:?}"
            );
            first_events.push(event);
            if ready {
                let running_children = children.remaining().unwrap();
                if mode == KarmaRun::CancelAfterBrowserReady {
                    let profile_base = fixture.root.join("browser-tmp");
                    assert!(
                        running_children.iter().any(|child| command_has_path(
                            &child.command,
                            profile_base.to_str().unwrap()
                        )),
                        "Karma did not have a browser running in the private profile directory"
                    );
                }
                assert!(
                    run.killer().kill(),
                    "Karma had already exited after: {first_events:?}"
                );
                break;
            }
        }
    }
    let mut tree = TestTree::new();
    first_events.extend(drain(
        &run,
        &mut tree,
        deadline.saturating_duration_since(Instant::now()),
    ));
    drop(run);
    children.assert_exited();
    first_events
}

fn listed_chain(nodes: &[TestNode], chain: &[String]) -> bool {
    let Some((name, rest)) = chain.split_first() else {
        return false;
    };
    nodes
        .iter()
        .filter(|node| node.name.as_ref() == Some(name))
        .any(|node| {
            if rest.is_empty() {
                node.kind == NodeKind::Test
            } else {
                listed_chain(&node.children, rest)
            }
        })
}

fn with_cypress(test: &str, check: impl FnOnce(&Prepared)) {
    let _guard = CYPRESS_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let _slot = other_runner_slot();
    let Some(fixture) = prepared(
        test,
        Path::new("cypress-sample"),
        "cypress",
        io::stderr().lock(),
    ) else {
        return;
    };
    let children = FixtureProcesses::snapshot(&fixture.root, RunnerKind::Cypress);
    let verified = collect(
        &Spec {
            program: fixture.root.join("node_modules/.bin/cypress"),
            args: vec!["verify".into()],
            cwd: fixture.root.clone(),
            env: vec![("PATH".into(), fixture.path.clone())],
            env_remove: Vec::new(),
        },
        b"",
        TIMEOUT,
        Limits {
            stdout: 1024 * 1024,
            stderr: 1024 * 1024,
        },
        Termination::Immediate,
    );
    children.assert_exited();
    if !matches!(&verified, Ok(output) if output.code == Some(0)) {
        eprintln!(
            "skipped: {test}: Cypress verification failed; from fixtures/cypress-sample run env -u CYPRESS_INSTALL_BINARY -u CYPRESS_CACHE_FOLDER node_modules/.bin/cypress install"
        );
        match verified {
            Ok(output) => eprintln!("{}", String::from_utf8_lossy(&output.stderr)),
            Err(error) => eprintln!("{error}"),
        }
        return;
    }
    check(&fixture);
}

fn cypress_fixture_contents(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    paths_under(root)
        .into_iter()
        .map(|relative| {
            let path = root.join(&relative);
            let bytes = path.is_file().then(|| fs::read(path).unwrap());
            (relative, bytes)
        })
        .collect()
}

fn copy_cypress_fixture(fixture: &Prepared) -> Prepared {
    let support = tempfile::tempdir().unwrap();
    let root = support.path().canonicalize().unwrap().join("project");
    fs::create_dir(&root).unwrap();
    for (path, bytes) in cypress_fixture_contents(&fixture.root) {
        if let Some(bytes) = bytes {
            fs::write(root.join(path), bytes).unwrap();
        } else {
            fs::create_dir(root.join(path)).unwrap();
        }
    }
    std::os::unix::fs::symlink(fixture.root.join("node_modules"), root.join("node_modules"))
        .unwrap();
    let mut trust = TrustStore::load(support.path().join("trust"));
    trust.trust(&root).unwrap();
    Prepared {
        root,
        path: fixture.path.clone(),
        trust,
        _support: support,
    }
}

fn cypress_run(
    fixture: &Prepared,
    scope: Scope,
    tree: &mut TestTree,
    cancel_while_serving: bool,
) -> Vec<TestEvent> {
    let before = cypress_fixture_contents(&fixture.root);
    let mut children = FixtureProcesses::snapshot(&fixture.root, RunnerKind::Cypress);
    let running = run(
        &TestRequest {
            project_root: &fixture.root,
            package_dir: &fixture.root,
            scope,
            runner: Some(RunnerKind::Cypress),
            coverage: false,
            options: Default::default(),
            invocation_events: false,
            path_env: &fixture.path,
        },
        &fixture.trust,
    )
    .unwrap();
    children.remaining().unwrap();
    let mut events = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    if cancel_while_serving {
        loop {
            let event = running
                .events()
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| {
                    panic!("Cypress did not start the cancellation case: {error}; {events:?}")
                });
            assert!(
                !matches!(event, TestEvent::Completed { .. }),
                "Cypress exited before the cancellation case: {events:?}"
            );
            let holding = matches!(&event, TestEvent::Started { file, names: chain }
                if file == &fixture.root.join("src/Button.cy.jsx")
                    && chain == &names(&["cancellation", "holds the browser open"]));
            tree.apply(&event);
            events.push(event);
            if holding {
                assert!(!children.remaining().unwrap().is_empty());
                assert!(running.killer().kill());
                break;
            }
        }
    }
    events.extend(drain(
        &running,
        tree,
        deadline.saturating_duration_since(Instant::now()),
    ));
    drop(running);
    children.assert_exited();
    assert_eq!(cypress_fixture_contents(&fixture.root), before);
    events
}

#[test]
#[ignore = "requires the pinned Cypress binary"]
fn cypress_e2e_streams_results_and_appends_each_specs_report() {
    with_cypress(
        "cypress_e2e_streams_results_and_appends_each_specs_report",
        |fixture| {
            let before = cypress_fixture_contents(&fixture.root);
            let copied = copy_cypress_fixture(fixture);
            fs::remove_file(copied.root.join("src/Button.cy.jsx")).unwrap();
            let extra = copied.root.join("cypress/e2e/second.cy.js");
            fs::write(
                &extra,
                "it('passes in a second spec', () => expect(true).to.equal(true));",
            )
            .unwrap();
            let page = copied.root.join("cypress/e2e/page.cy.js");
            let pass = &["sample page", "shows the heading"];
            let fail = &["sample page", "has a deliberately wrong title"];
            let mut tree = TestTree::new();
            let events = cypress_run(&copied, Scope::All, &mut tree, false);
            let final_report = report(&events, 1);
            assert!(final_report.all_files && !final_report.partial);
            assert_eq!(final_report.files.len(), 2);
            assert!(
                final_report
                    .files
                    .iter()
                    .any(|file| file.path == extra && !file.failed && file.tests.len() == 1)
            );
            let result = final_report
                .files
                .iter()
                .find(|file| file.path == page)
                .unwrap();
            assert!(result.failed);
            assert_eq!(result.tests.len(), 2);
            assert!(
                result
                    .tests
                    .iter()
                    .any(|test| test.names == names(pass) && test.status == Status::Passed)
            );
            assert!(result.tests.iter().any(|test| {
                test.names == names(fail)
                    && test.status == Status::Failed
                    && test
                        .failures
                        .iter()
                        .any(|failure| failure.message.contains("Wrong title"))
            }));
            assert!(events[..events.len() - 1].iter().any(|event| matches!(
            event, TestEvent::Finished { file, test } if file == &page && test.names == names(pass)
        )), "Cypress did not emit a marked result before completion");
            for file in &final_report.files {
                let listed = list_tests_for(
                    RunnerKind::Cypress,
                    &file.path,
                    &fs::read_to_string(&file.path).unwrap(),
                );
                for test in &file.tests {
                    assert!(listed_chain(&listed, &test.names), "{test:?}");
                }
            }
            assert_eq!(node(&tree, &page, pass).status, Status::Passed);
            assert_eq!(node(&tree, &page, fail).status, Status::Failed);
            assert_eq!(cypress_fixture_contents(&fixture.root), before);
        },
    );
}

#[test]
#[ignore = "requires the pinned Cypress binary"]
fn cypress_e2e_runs_file_and_exact_test_scopes() {
    with_cypress("cypress_e2e_runs_file_and_exact_test_scopes", |fixture| {
        let page = fixture.root.join("cypress/e2e/page.cy.js");
        let mut tree = TestTree::new();
        let events = cypress_run(fixture, Scope::File(page.clone()), &mut tree, false);
        let file = report(&events, 1);
        assert!(!file.all_files && !file.partial);
        assert_eq!(file.files.len(), 1);
        assert_eq!(file.files[0].path, page);
        assert_eq!(file.files[0].tests.len(), 2);

        let pass = names(&["sample page", "shows the heading"]);
        let mut tree = TestTree::new();
        let events = cypress_run(
            fixture,
            Scope::Test {
                file: page.clone(),
                names: pass.clone(),
            },
            &mut tree,
            false,
        );
        let exact = report(&events, 1);
        assert!(exact.partial && !exact.all_files);
        assert_eq!(exact.files.len(), 1);
        assert_eq!(exact.files[0].path, page);
        assert_eq!(exact.files[0].tests.len(), 1);
        assert_eq!(exact.files[0].tests[0].names, pass);
        assert_eq!(exact.files[0].tests[0].status, Status::Passed);
        let file_events: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                TestEvent::FileFinished { file, failed, .. } if file == &page => Some(*failed),
                _ => None,
            })
            .collect();
        assert_eq!(
            (
                exact.files[0].failed,
                file_events.as_slice(),
                tree.file(&page).unwrap().status,
                tree.failed()
            ),
            (false, &[false][..], Status::Passed, Vec::new()),
        );
        let finished: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                TestEvent::Finished { file, test } => Some((file, &test.names)),
                _ => None,
            })
            .collect();
        assert_eq!(finished, [(&page, &pass)]);
    });
}

#[test]
#[ignore = "requires the pinned Cypress binary"]
fn cypress_all_reports_both_modes_and_component_file_passes() {
    with_cypress(
        "cypress_all_reports_both_modes_and_component_file_passes",
        |fixture| {
            let page = fixture.root.join("cypress/e2e/page.cy.js");
            let button = fixture.root.join("src/Button.cy.jsx");
            let label = &["Button", "renders its label"];
            let mut tree = TestTree::new();
            let events = cypress_run(fixture, Scope::All, &mut tree, false);
            let both = report(&events, 1);
            assert!(both.all_files && !both.partial);
            assert_eq!(
                both.files.iter().map(|file| &file.path).collect::<Vec<_>>(),
                [&page, &button]
            );
            assert_eq!(
                node(
                    &tree,
                    &page,
                    &["sample page", "has a deliberately wrong title"]
                )
                .status,
                Status::Failed
            );
            assert_eq!(node(&tree, &button, label).status, Status::Passed);
            let finished: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    TestEvent::FileFinished { file, .. } => Some(file),
                    _ => None,
                })
                .collect();
            assert_eq!(finished, [&page, &button]);

            let events = cypress_run(fixture, Scope::File(button.clone()), &mut tree, false);
            let component = report(&events, 0);
            assert!(!component.all_files && !component.partial);
            let [file] = component.files.as_slice() else {
                panic!("Expected only the component spec: {component:?}");
            };
            assert_eq!(file.path, button);
            assert!(!file.failed);
            assert_eq!(file.tests.len(), 1);
            assert_eq!(file.tests[0].names, names(label));
            assert_eq!(file.tests[0].status, Status::Passed);
        },
    );
}

#[test]
#[ignore = "requires the pinned Cypress binary"]
fn cypress_component_cancels_while_vite_is_serving() {
    with_cypress(
        "cypress_component_cancels_while_vite_is_serving",
        |fixture| {
            let before = cypress_fixture_contents(&fixture.root);
            let copied = copy_cypress_fixture(fixture);
            let button = copied.root.join("src/Button.cy.jsx");
            let mut source = fs::read_to_string(&button).unwrap();
            source.push_str(
                "\ndescribe('cancellation', () => {\n  it('holds the browser open', () => cy.wait(20_000));\n});\n",
            );
            fs::write(&button, source).unwrap();
            let mut tree = TestTree::new();
            let events = cypress_run(&copied, Scope::File(button.clone()), &mut tree, true);
            assert_eq!(
                node(&tree, &button, &["Button", "renders its label"]).status,
                Status::Passed
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, TestEvent::Finished { test, .. }
                if test.names == names(&["cancellation", "holds the browser open"])))
            );
            assert!(
                matches!(
                    events.last(),
                    Some(TestEvent::Completed {
                        code: None,
                        signal: Some(_),
                        report: None
                    })
                ),
                "{events:?}"
            );
            assert_eq!(cypress_fixture_contents(&fixture.root), before);
        },
    );
}

#[test]
fn karma_jsdom_reports_the_test_tree_and_filters_all_scopes() {
    with_fixture(
        KARMA,
        "karma_jsdom_reports_the_test_tree_and_filters_all_scopes",
        |fixture, _| {
            let before = paths_under(&fixture.root);
            let math = fixture.math();
            let clean = fixture.clean();
            let runner = detect(&fixture.root, &fixture.root).unwrap().unwrap();
            assert_eq!(runner.kind, RunnerKind::Karma);
            let all = karma_run(fixture, &fixture.root, Scope::All, KarmaRun::Tests);
            let all_report = report(&all, 1);
            assert!(all_report.all_files);
            assert!(!all_report.partial);
            assert_eq!(all_report.files.len(), 2);
            assert!(
                !all.iter()
                    .any(|event| matches!(event, TestEvent::Started { .. }))
            );

            let mut tree = TestTree::new();
            for file in &all_report.files {
                let listing = list_tests_for(
                    RunnerKind::Karma,
                    &file.path,
                    &fs::read_to_string(&file.path).unwrap(),
                );
                assert!(!file.tests.is_empty());
                assert!(
                    file.tests
                        .iter()
                        .all(|test| listed_chain(&listing, &test.names)),
                    "{file:?}"
                );
                tree.set_listed(&file.path, &listing);
                assert_eq!(all.iter().filter(|event| matches!(event, TestEvent::FileFinished { file: path, .. } if path == &file.path)).count(), 1);
            }
            for event in &all {
                tree.apply(event);
            }
            assert!(tree.complete);
            assert_eq!(node(&tree, &math, PASS).status, Status::Passed);
            assert_eq!(node(&tree, &math, FAIL).status, Status::Failed);
            assert_eq!(
                node(&tree, &math, &["math", "add", "skipped alias"]).status,
                Status::Skipped
            );
            assert_eq!(
                node(&tree, &clean, &["clean", "passes"]).status,
                Status::Passed
            );

            for (scope, file, chain, code, partial) in [
                (
                    Scope::File(clean.clone()),
                    &clean,
                    &["clean", "passes"][..],
                    0,
                    false,
                ),
                (
                    Scope::Test {
                        file: math.clone(),
                        names: names(PASS),
                    },
                    &math,
                    PASS,
                    0,
                    true,
                ),
                (
                    Scope::Test {
                        file: math.clone(),
                        names: names(&["math", "add", "focused alias"]),
                    },
                    &math,
                    &["math", "add", "focused alias"],
                    0,
                    true,
                ),
                (Scope::Failed(tree.failed()), &math, FAIL, 1, true),
            ] {
                let events = karma_run(fixture, &fixture.root, scope, KarmaRun::Tests);
                let report = report(&events, code);
                assert_eq!(report.partial, partial);
                assert!(!report.all_files);
                assert_eq!(report.files.len(), 1);
                assert_eq!(&report.files[0].path, file);
                assert_eq!(report.files[0].tests.len(), 1);
                assert_eq!(report.files[0].tests[0].names, chain);
                let status = if code == 0 {
                    Status::Passed
                } else {
                    Status::Failed
                };
                assert_eq!(report.files[0].tests[0].status, status);
                assert_eq!(
                    events
                        .iter()
                        .filter(|event| matches!(event, TestEvent::Finished { .. }))
                        .count(),
                    1
                );
            }
            assert_eq!(paths_under(&fixture.root), before);
        },
    );
}

#[test]
fn karma_uses_the_mocha_dialect_from_the_evaluated_config() {
    with_fixture(
        KARMA,
        "karma_uses_the_mocha_dialect_from_the_evaluated_config",
        |fixture, _| {
            let before = paths_under(&fixture.root);
            let package = fixture.root.join("mocha");
            let file = package.join("math.test.js");
            let chain = names(&["math", "adds two numbers"]);
            let events = karma_run(
                fixture,
                &package,
                Scope::Test {
                    file: file.clone(),
                    names: chain.clone(),
                },
                KarmaRun::Tests,
            );
            let report = report(&events, 0);
            assert_eq!(report.files.len(), 1);
            assert_eq!(report.files[0].path, file);
            assert_eq!(report.files[0].tests.len(), 1);
            assert_eq!(report.files[0].tests[0].names, chain);
            assert_eq!(report.files[0].tests[0].status, Status::Passed);
            assert_eq!(paths_under(&fixture.root), before);
        },
    );
}

#[test]
fn karma_file_scope_runs_only_the_selected_explicit_spec_with_a_shared_title() {
    with_fixture(
        KARMA,
        "karma_file_scope_runs_only_the_selected_explicit_spec_with_a_shared_title",
        |fixture, _| {
            let fixture = copy_karma_package(
                fixture,
                &fixture.root,
                "src/clean.test.js",
                None,
                KarmaRun::Tests,
            );
            let selected = fixture.clean();
            let sibling = fixture.root.join("src/sibling.test.js");
            fs::write(&selected, "it('works', () => expect(true).toBe(true));").unwrap();
            fs::write(&sibling, "it('works', () => expect(false).toBe(true));").unwrap();
            fs::write(
                fixture.root.join("karma.conf.js"),
                "module.exports = config => config.set({ frameworks: ['jasmine'], browsers: ['jsdom'], hostname: '127.0.0.1', files: ['src/clean.test.js', { pattern: 'src/sibling.test.js' }] });",
            )
            .unwrap();
            let events = karma_run(
                &fixture,
                &fixture.root,
                Scope::File(selected.clone()),
                KarmaRun::Tests,
            );
            let report = report(&events, 0);
            let [file] = report.files.as_slice() else {
                panic!("Expected exactly the selected file: {report:?}");
            };
            assert_eq!(file.path, selected);
            assert_eq!(file.tests.len(), 1);
            assert_eq!(file.tests[0].names, ["works"]);
            assert_eq!(file.tests[0].status, Status::Passed);
        },
    );
}

fn copy_karma_package(
    fixture: &Prepared,
    package: &Path,
    spec: &str,
    chrome_bin: Option<&Path>,
    mode: KarmaRun,
) -> Prepared {
    // Give the real browser an in-flight spec to cancel without changing the fixture.
    let support = tempfile::tempdir().unwrap();
    let root = support.path().canonicalize().unwrap().join("project");
    fs::create_dir(&root).unwrap();
    std::os::unix::fs::symlink(fixture.root.join("node_modules"), root.join("node_modules"))
        .unwrap();
    fs::copy(package.join("package.json"), root.join("package.json")).unwrap();
    let mut config = fs::read_to_string(package.join("karma.conf.js")).unwrap();
    if let Some(chrome_bin) = chrome_bin {
        let chrome_bin = serde_json::to_string(chrome_bin).unwrap();
        let browser_temp = root.join("browser-tmp");
        fs::create_dir(&browser_temp).unwrap();
        let browser_temp = serde_json::to_string(&browser_temp).unwrap();
        config.push_str(&format!("\nprocess.env.CHROME_BIN = {chrome_bin};\nprocess.env.TMPDIR = {browser_temp};\nprocess.env.TMP = {browser_temp};\n"));
    }
    let holds = matches!(
        mode,
        KarmaRun::CancelAfterFirstResult | KarmaRun::CancelAfterBrowserReady
    );
    if holds {
        let transport = if mode == KarmaRun::CancelAfterBrowserReady {
            // Karma batches spec results on polling until suite completion.
            "transports: ['polling'], "
        } else {
            ""
        };
        config.push_str(&format!("\nconst configure = module.exports;\nmodule.exports = config => {{\n  configure(config);\n  config.set({{ {transport}client: {{ jasmine: {{ random: false }} }} }});\n}};\n"));
    }
    fs::write(root.join("karma.conf.js"), config).unwrap();
    let mut source = fs::read_to_string(package.join(spec)).unwrap();
    if holds {
        source.push_str("\nit('is still running when cancelled', done => {\n");
        if mode == KarmaRun::CancelAfterBrowserReady {
            source.push_str(&format!("  console.info('{KARMA_BROWSER_READY}');\n"));
        }
        source.push_str("  setTimeout(done, 20_000);\n}, 25_000);\n");
    }
    let spec_path = root.join(spec);
    fs::create_dir_all(spec_path.parent().unwrap()).unwrap();
    fs::write(spec_path, source).unwrap();
    let mut trust = TrustStore::load(support.path().join("trust"));
    trust.trust(&root).unwrap();
    Prepared {
        root,
        path: fixture.path.clone(),
        trust,
        _support: support,
    }
}

fn assert_karma_cancelled(events: &[TestEvent], path: &Path) {
    let finished: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TestEvent::Finished { file, test } => Some((file.as_path(), test.status)),
            _ => None,
        })
        .collect();
    assert_eq!(finished, [(path, Status::Passed)], "{events:?}");
    assert!(
        matches!(
            events.last(),
            Some(TestEvent::Completed { report: None, .. })
        ),
        "{events:?}"
    );
}

#[test]
fn karma_jsdom_cancels_after_streaming_a_result() {
    with_fixture(
        KARMA,
        "karma_jsdom_cancels_after_streaming_a_result",
        |fixture, _| {
            let fixture = copy_karma_package(
                fixture,
                &fixture.root,
                "src/clean.test.js",
                None,
                KarmaRun::CancelAfterFirstResult,
            );
            let events = karma_run(
                &fixture,
                &fixture.root,
                Scope::All,
                KarmaRun::CancelAfterFirstResult,
            );
            assert_karma_cancelled(&events, &fixture.clean());
        },
    );
}

#[test]
#[ignore = "requires a system Chrome or Chromium"]
fn karma_runs_in_chrome_headless() {
    with_fixture(KARMA, "karma_runs_in_chrome_headless", |fixture, _| {
        let chrome_bin = env::var_os("CHROME_BIN").map(PathBuf::from);
        let system_chrome = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/usr/bin/google-chrome",
            "/usr/bin/google-chrome-stable",
        ]
        .into_iter()
        .map(Path::new)
        .find(|path| path.is_file());
        let chromium = [
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/snap/bin/chromium",
        ]
        .into_iter()
        .map(Path::new)
        .find(|path| path.is_file());
        let Some(chrome_bin) = chrome_bin.as_deref().or(system_chrome).or(chromium) else {
            eprintln!(
                "skipped: karma_runs_in_chrome_headless: CHROME_BIN or a system Chrome/Chromium is required"
            );
            return;
        };
        let before = paths_under(&fixture.root);
        let headless = fixture.root.join("headless");
        let smoke = copy_karma_package(
            fixture,
            &headless,
            "smoke.test.js",
            Some(chrome_bin),
            KarmaRun::Tests,
        );
        let events = karma_run(&smoke, &smoke.root, Scope::All, KarmaRun::Tests);
        let report = report(&events, 0);
        assert_eq!(report.files.len(), 1);
        assert_eq!(report.files[0].path, smoke.root.join("smoke.test.js"));
        assert_eq!(report.files[0].tests.len(), 1);
        assert_eq!(report.files[0].tests[0].names, ["runs in ChromeHeadless"]);
        assert_eq!(report.files[0].tests[0].status, Status::Passed);

        let mode = KarmaRun::CancelAfterBrowserReady;
        let cancelled =
            copy_karma_package(fixture, &headless, "smoke.test.js", Some(chrome_bin), mode);
        let events = karma_run(&cancelled, &cancelled.root, Scope::All, mode);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TestEvent::Finished { test, .. }
                if test.names == ["is still running when cancelled"])),
            "{events:?}"
        );
        assert!(
            matches!(
                events.last(),
                Some(TestEvent::Completed { report: None, .. })
            ),
            "{events:?}"
        );
        assert_eq!(paths_under(&fixture.root), before);
    });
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

fn completed_console_case(fixture: &Prepared) -> (TestTree, Vec<TestEvent>) {
    let mut tree = TestTree::new();
    let file = fixture.math();
    let events = fixture.run(Scope::File(file.clone()), &mut tree);
    let test = report(&events, 1).files[0]
        .tests
        .iter()
        .find(|test| test.names == [EXTRA_TEST])
        .unwrap();
    assert!(test.duration_ms.is_some(), "{test:?}");
    assert!(events.iter().any(
        |event| matches!(event, TestEvent::Finished { file: path, test }
        if *path == file && test.names == [EXTRA_TEST] && test.duration_ms.is_some())
    ));
    let leaf = node(&tree, &file, &[EXTRA_TEST]);
    assert_eq!(leaf.status, Status::Passed);
    assert_eq!(leaf.duration_ms, test.duration_ms);
    (tree, events)
}

#[test]
fn vitest_reports_durations_and_per_test_console() {
    with_fixture(
        VITEST,
        "vitest_reports_durations_and_per_test_console",
        |fixture, _| {
            let (tree, events) = completed_console_case(fixture);
            let file = fixture.math();
            assert!(events.iter().any(|event| matches!(event, TestEvent::TestOutput { file: path, names, stderr: false, text }
                if *path == file && names == &[EXTRA_TEST] && text.contains("hello from test"))));
            assert!(
                node(&tree, &file, &[EXTRA_TEST])
                    .output
                    .iter()
                    .any(|text| text.contains("hello from test"))
            );
            assert!(node(&tree, &file, PASS).output.is_empty());
        },
    );
}

#[test]
fn jest_reports_durations_and_no_per_test_console() {
    with_fixture(
        JEST,
        "jest_reports_durations_and_no_per_test_console",
        |fixture, _| {
            let (tree, events) = completed_console_case(fixture);
            assert!(
                node(&tree, &fixture.math(), &[EXTRA_TEST])
                    .output
                    .is_empty()
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, TestEvent::TestOutput { .. }))
            );
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, TestEvent::Output { bytes, .. }
                if String::from_utf8_lossy(bytes).contains("hello from test")))
            );
        },
    );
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
        RunnerKind::Karma => unreachable!("Karma has a browser cancellation test"),
        RunnerKind::Cypress => unreachable!("Cypress has its own browser tests"),
        RunnerKind::Pytest => unreachable!("pytest has its own runner tests"),
        RunnerKind::Cargo => unreachable!("Cargo does not use JavaScript test fixtures"),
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
            options: Default::default(),
            invocation_events: false,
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
                    options: Default::default(),
                    invocation_events: false,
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

fn assert_karma_math_coverage(coverage: &Coverage, fixture: &Prepared) {
    assert!(coverage.complete, "{coverage:?}");
    let [math] = coverage.files.as_slice() else {
        panic!("expected coverage for math.js: {coverage:?}")
    };
    assert_eq!(math.path, fixture.root.join("src/math.js"));
    assert_eq!(math.line_state(2), Some(LineState::Partial));
    assert_eq!(math.line_state(3), Some(LineState::Uncovered));
    assert_eq!(math.line_state(5), Some(LineState::Covered));
}

#[test]
fn karma_coverage_collects_istanbul_json_outside_the_fixture() {
    with_fixture(
        KARMA,
        "karma_coverage_collects_istanbul_json_outside_the_fixture",
        |fixture, _| {
            let before = paths_under(&fixture.root);
            let events = karma_run(fixture, &fixture.root, Scope::All, KarmaRun::Coverage);
            assert!(
                report(&events, 1)
                    .files
                    .iter()
                    .any(|file| file.path == fixture.math() && file.failed)
            );
            assert_karma_math_coverage(run_coverage(&events), fixture);
            assert!(!fixture.root.join("coverage").exists());
            assert_eq!(paths_under(&fixture.root), before);
        },
    );
}

#[test]
fn karma_coverage_loads_the_plugin_with_an_explicit_plugin_list() {
    with_fixture(
        KARMA,
        "karma_coverage_loads_the_plugin_with_an_explicit_plugin_list",
        |fixture, _| {
            let before = paths_under(&fixture.root);
            let package = fixture.root.join("mocha");
            let file = package.join("math.test.js");
            let events = karma_run(
                fixture,
                &package,
                Scope::Test {
                    file: file.clone(),
                    names: names(&["math", "adds two numbers"]),
                },
                KarmaRun::Coverage,
            );
            let report = report(&events, 0);
            assert_eq!(report.files.len(), 1);
            assert_eq!(report.files[0].path, file);
            assert_eq!(report.files[0].tests[0].status, Status::Passed);
            assert_karma_math_coverage(run_coverage(&events), fixture);
            assert!(!package.join("coverage").exists());
            assert_eq!(paths_under(&fixture.root), before);
        },
    );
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
    assert_eq!(
        without_elapsed_times(covered.clone()),
        without_elapsed_times(regular)
    );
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

fn without_elapsed_times(mut tree: TestTree) -> TestTree {
    fn clear_durations(nodes: &mut [TreeNode]) {
        for node in nodes {
            node.duration_ms = None;
            clear_durations(&mut node.children);
        }
    }
    // Coverage and normal runs execute separately and record independent timings.
    tree.files.sort_by(|a, b| a.path.cmp(&b.path));
    for file in &mut tree.files {
        clear_durations(&mut file.children);
    }
    tree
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
                options: Default::default(),
                invocation_events: false,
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
                    options: Default::default(),
                    invocation_events: false,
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
                    options: Default::default(),
                    invocation_events: false,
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
fn playwright_debug_arguments_list_exactly_the_selected_test() {
    with_fixture(
        PLAYWRIGHT,
        "playwright_debug_arguments_list_exactly_the_selected_test",
        |fixture, _| {
            let specs = tempfile::Builder::new()
                .prefix("debug-list-")
                .tempdir_in(fixture.root.join("tests"))
                .unwrap();
            let file = specs.path().join("auth [draft].spec.ts");
            fs::write(
                &file,
                "
            import { test } from '@playwright/test';
            test.describe('auth', () => {
                test('login', { tag: '@smoke' }, () => {});
                test('login fails', () => {});
            });
        ",
            )
            .unwrap();
            let runner = detect(&fixture.root, &fixture.root).unwrap().unwrap();
            let (entry, mut args) = debug_command(
                &fixture.root,
                &runner,
                &file,
                None,
                &[names(&["auth", "login"])],
                &tempest_test::RunnerOptions::default(),
            )
            .unwrap();
            args.insert(0, entry.into_os_string());
            args.push("--list".into());
            let output = collect(
                &Spec {
                    program: find_executable_in(OsStr::new("node"), &fixture.path, &fixture.root)
                        .unwrap(),
                    args,
                    cwd: fixture.root.clone(),
                    env: vec![("PATH".into(), fixture.path.clone())],
                    env_remove: Vec::new(),
                },
                b"",
                TIMEOUT,
                Limits {
                    stdout: 1024 * 1024,
                    stderr: 1024 * 1024,
                },
                Termination::Immediate,
            )
            .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert_eq!(
                output.code,
                Some(0),
                "{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(stdout.contains("Total: 1 test in 1 file"), "{stdout}");
            assert!(stdout.contains("auth › login"), "{stdout}");
            assert!(!stdout.contains("login fails"), "{stdout}");
        },
    );
}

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
                    options: Default::default(),
                    invocation_events: false,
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
