use serde_json::json;
use tempest_test::{
    Failure, Location, RunnerKind, Status, StreamSplitter, TestEvent, TestReport, reporter_source,
};

use super::run::Fixture;

const MARKER: &str = "@@tempest:1234@@";
const START: &str = r#"{"event":"start","file":"/p/test.js","names":["math","test"]}"#;

#[test]
fn a_projects_record_becomes_a_projects_event() {
    let names = vec!["chromium".into(), "webkit".into()];
    let line = record(&json!({"event": "projects", "names": names}).to_string());
    assert_eq!(
        StreamSplitter::new(MARKER).push(&line),
        [TestEvent::Projects(names)]
    );
}

#[test]
fn a_result_record_carries_its_project_duration_and_attachments() {
    let line = record(&json!({
        "event": "result", "file": "/p/test.js", "names": ["logs in"], "line": 4,
        "project": "chromium", "status": "failed", "duration": 19,
        "messages": ["[chromium] expected URL\n    at /p/test.js:5:18"],
        "attachments": [{"name": "trace", "contentType": "application/zip", "path": "/p/trace.zip"}],
    }).to_string());
    let events = StreamSplitter::new(MARKER).push(&line);
    let [TestEvent::Finished { test, .. }] = events.as_slice() else {
        panic!("expected a result: {events:?}");
    };
    let [project] = test.projects.as_slice() else {
        panic!("expected a project result: {test:?}");
    };
    assert_eq!(project.name, "chromium");
    assert_eq!(project.status, Status::Failed);
    assert_eq!(project.duration_ms, Some(19));
    assert_eq!(project.failures[0].message, "expected URL");
    assert_eq!(
        project.failures[0].stack[0].location.as_ref().unwrap().line,
        5
    );
    assert_eq!(
        project.attachments,
        [tempest_test::Attachment {
            name: "trace".into(),
            content_type: "application/zip".into(),
            path: "/p/trace.zip".into(),
        }]
    );
    assert_eq!(test.failures[0].message, "[chromium] expected URL");
}

#[test]
fn cypress_reporter_appends_each_spec_without_reading_earlier_results() {
    use std::{env, ffi::OsStr, fs, process::Command};

    let path = env::var_os("PATH").unwrap_or_default();
    let Some(node) = tempest_process::find_executable(OsStr::new("node"), &path) else {
        eprintln!("node unavailable; skipping embedded Cypress reporter exercise");
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let (filename, source) = reporter_source(RunnerKind::Cypress).unwrap();
    let reporter = directory.path().join(filename);
    let report = directory.path().join("report.json");
    fs::write(&reporter, source).unwrap();
    let output = Command::new(node)
        .args([
            "-e",
            r#"
const fs = require('node:fs');
const { EventEmitter } = require('node:events');
const Reporter = require(process.argv[1]);
const read = fs.readFileSync;
fs.readFileSync = (file, ...args) => {
  if (file === process.env.TEMPEST_TEST_REPORT) throw Error('reporter re-read a prior spec');
  return read(file, ...args);
};
for (const file of ['/sample/first.cy.js', '/sample/second.cy.js']) {
  const runner = new EventEmitter();
  runner.suite = { file };
  new Reporter(runner);
  runner.emit('pass', { titlePath: () => ['works'] });
  runner.emit('end');
}
"#,
        ])
        .arg(reporter)
        .env_remove("TEMPEST_TEST_MARKER")
        .env("TEMPEST_TEST_REPORT", &report)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let files: Vec<_> = fs::read_to_string(report)
        .unwrap()
        .lines()
        .flat_map(|line| tempest_test::parse_report(line.as_bytes()).unwrap().files)
        .map(|file| file.path)
        .collect();
    assert_eq!(
        files,
        ["/sample/first.cy.js", "/sample/second.cy.js"].map(std::path::PathBuf::from)
    );
}

fn record(json: &str) -> Vec<u8> {
    format!("{MARKER}{json}\n").into_bytes()
}

fn start() -> TestEvent {
    TestEvent::Started {
        file: "/p/test.js".into(),
        names: vec!["math".into(), "test".into()],
    }
}

fn stdout(bytes: impl AsRef<[u8]>) -> TestEvent {
    TestEvent::Output {
        stderr: false,
        bytes: bytes.as_ref().to_vec(),
    }
}

#[test]
fn a_record_split_across_chunks_is_reassembled() {
    let line = record(START);
    let mut splitter = StreamSplitter::new(MARKER);
    for byte in &line[..line.len() - 1] {
        assert!(splitter.push(std::slice::from_ref(byte)).is_empty());
    }
    assert_eq!(splitter.push(b"\n"), [start()]);
    assert!(splitter.finish().is_empty());
}

#[test]
fn two_records_in_one_chunk_yield_two_events() {
    let lines = [record(START), record(START)].concat();
    assert_eq!(StreamSplitter::new(MARKER).push(&lines), [start(), start()]);
}

#[test]
fn non_marker_lines_pass_through_as_output_in_order() {
    let mut lines = b"hello\n".to_vec();
    lines.extend(record(START));
    lines.extend(b"\xff\nlast\n");
    assert_eq!(
        StreamSplitter::new(MARKER).push(&lines),
        [
            stdout(b"hello\n"),
            start(),
            stdout(b"\xff\n"),
            stdout(b"last\n"),
        ]
    );
}

#[test]
fn a_marker_line_with_invalid_json_is_output() {
    let line = record("{invalid");
    assert_eq!(StreamSplitter::new(MARKER).push(&line), [stdout(line)]);
}

#[test]
fn a_line_with_the_wrong_marker_is_output() {
    let line = format!("@@tempest:4321@@{START}\n").into_bytes();
    assert_eq!(StreamSplitter::new(MARKER).push(&line), [stdout(line)]);
}

#[test]
fn result_records_carry_status_line_and_failures() {
    let line = record(
        r#"{"event":"result","file":"/p/test.js","names":["math","test"],"status":"failed","line":4,"messages":["expected 3\n    at /p/test.js:5:18"]}"#,
    );
    assert_eq!(
        StreamSplitter::new(MARKER).push(&line),
        [TestEvent::Finished {
            file: "/p/test.js".into(),
            test: TestReport {
                projects: Vec::new(),
                names: vec!["math".into(), "test".into()],
                status: Status::Failed,
                line: Some(4),
                duration_ms: None,
                failures: vec![Failure {
                    message: "expected 3".into(),
                    stack: vec![tempest_test::StackLine {
                        text: "at /p/test.js:5:18".into(),
                        location: Some(Location {
                            file: "/p/test.js".into(),
                            line: 5,
                            column: Some(18),
                        }),
                    }],
                    location: Some(Location {
                        file: "/p/test.js".into(),
                        line: 5,
                        column: Some(18)
                    }),
                }],
            },
        }]
    );
}

#[test]
fn a_result_record_carries_its_duration() {
    let line = record(
        r#"{"event":"result","file":"/p/test.js","names":["test"],"status":"passed","duration":13.8,"messages":[]}"#,
    );
    let events = StreamSplitter::new(MARKER).push(&line);
    let [TestEvent::Finished { test, .. }] = events.as_slice() else {
        panic!("expected a finished test, got {events:?}");
    };
    assert_eq!(test.duration_ms, Some(14));
}

#[test]
fn a_result_record_without_a_duration_reads_none() {
    for line in [
        r#"{"event":"result","file":"/p/test.js","names":["test"],"status":"skipped","messages":[]}"#,
        r#"{"event":"result","file":"/p/test.js","names":["test"],"status":"skipped","duration":null,"messages":[]}"#,
    ] {
        let events = StreamSplitter::new(MARKER).push(&record(line));
        let [TestEvent::Finished { test, .. }] = events.as_slice() else {
            panic!("expected a finished test, got {events:?}");
        };
        assert_eq!(test.duration_ms, None);
    }
}

#[test]
fn a_console_record_becomes_a_test_output_event() {
    let line = record(
        r#"{"event":"console","file":"/p/test.js","names":["math","test"],"stderr":true,"text":"oops\n"}"#,
    );
    assert_eq!(
        StreamSplitter::new(MARKER).push(&line),
        [TestEvent::TestOutput {
            file: "/p/test.js".into(),
            names: vec!["math".into(), "test".into()],
            stderr: true,
            text: "oops\n".into(),
        }]
    );
}

#[test]
fn file_records_carry_the_failure_message() {
    let line =
        record(r#"{"event":"file","file":"/p/test.js","failed":true,"message":"parse error"}"#);
    assert_eq!(
        StreamSplitter::new(MARKER).push(&line),
        [TestEvent::FileFinished {
            file: "/p/test.js".into(),
            failed: true,
            message: Some("parse error".into()),
        }]
    );
}

#[test]
fn an_oversized_line_is_flushed_as_output() {
    let mut splitter = StreamSplitter::new(MARKER);
    let bytes = vec![b'x'; 1024 * 1024 + 1];
    let tail = record(START);
    assert_eq!(splitter.push(&bytes), [stdout(bytes)]);
    assert_eq!(splitter.push(&tail), [stdout(tail.clone())]);
    assert_eq!(splitter.push(&tail), [start()]);
}

#[test]
fn finish_flushes_a_partial_line() {
    let mut splitter = StreamSplitter::new(MARKER);
    let mut bytes = record(START);
    bytes.pop();
    assert!(splitter.push(&bytes).is_empty());
    assert_eq!(splitter.finish(), [stdout(bytes)]);
    assert!(splitter.finish().is_empty());
}

#[test]
fn reporter_sources_are_named_for_their_module_system() {
    let (file, code) = reporter_source(RunnerKind::Jest).unwrap();
    assert_eq!(file, "jest-reporter.cjs");
    assert!(code.contains("module.exports"));
    let (file, code) = reporter_source(RunnerKind::Playwright).unwrap();
    assert_eq!(file, "playwright-reporter.mjs");
    assert!(code.contains("export default"));
    let (file, code) = reporter_source(RunnerKind::Vitest).unwrap();
    assert_eq!(file, "vitest-reporter.mjs");
    assert!(code.contains("export default"));
    let (file, code) = reporter_source(RunnerKind::Mocha).unwrap();
    assert_eq!(file, "mocha-reporter.cjs");
    assert!(code.contains("module.exports"));
}

#[test]
fn a_reporter_record_can_follow_partial_stdout() {
    let mut splitter = StreamSplitter::new(MARKER);
    assert!(splitter.push(b"ordinary \xff").is_empty());
    assert_eq!(
        splitter.push(&record(START)),
        [stdout(b"ordinary \xff"), start()]
    );
}

#[test]
fn karma_attributes_fileless_results_and_omits_started_events() {
    let fixture = Fixture::karma();
    let config = fixture.package.join("karma.conf.js");
    let second = fixture.package.join("clean.test.js");
    let external = fixture.scratch.join("external.js");
    let dependency = fixture.package.join("node_modules/dependency.js");
    let aliased_dependency = fixture.package.join("aliased-dependency.js");
    for (path, source) in [
        (
            &fixture.file,
            "fit('focused', () => {}); it('duplicate', () => {});",
        ),
        (&second, "it('clean', () => {}); it('duplicate', () => {});"),
        (&external, "it('external', () => {});"),
        (&dependency, "it('dependency', () => {});"),
    ] {
        std::fs::write(path, source).unwrap();
    }
    std::os::unix::fs::symlink(&dependency, &aliased_dependency).unwrap();
    std::fs::write(&config, "module.exports = () => {};").unwrap();
    let paths = [
        &fixture.file,
        &second,
        &external,
        &dependency,
        &aliased_dependency,
    ];
    let chains = [
        "focused",
        "clean",
        "duplicate",
        "unknown",
        "external",
        "dependency",
    ];
    let mut records =
        vec![json!({ "event": "files", "paths": paths, "frameworks": ["jasmine", "mocha"] })];
    records.extend(chains.iter().map(|name| {
        json!({
            "event": "result", "names": [name], "status": "passed", "messages": [],
        })
    }));
    records.push(
        json!({ "event": "file", "file": config, "failed": true, "message": "browser error" }),
    );
    fixture.records(&records);
    let run = fixture.start(tempest_test::Scope::All);
    let events = super::run::until_completed(&run);
    fixture.assert_karma_exited();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TestEvent::Started { .. }))
    );
    let results: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TestEvent::Finished { file, test } => Some((test.names[0].as_str(), file)),
            _ => None,
        })
        .collect();
    assert_eq!(
        results,
        [
            ("focused", &fixture.file),
            ("clean", &second),
            ("duplicate", &config),
            ("unknown", &config),
            ("external", &config),
            ("dependency", &config),
        ]
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, TestEvent::FileFinished { .. }))
            .count(),
        3
    );
    assert!(events.iter().any(|event| matches!(event,
        TestEvent::FileFinished { file, failed: true, message: Some(message) }
        if file == &config && message == "browser error"
    )));
}

#[test]
fn a_streamed_result_carries_its_stack() {
    let bytes = record(
        r#"{"event":"result","file":"/p/test.js","names":["mocha test"],"status":"failed","line":4,"messages":["AssertionError: Expected 1\n    at Context.<anonymous> (/p/test.js:5:18)\n    at run (/p/node_modules/mocha/lib/runner.js:642:10)\n    at process.processImmediate (node:internal/timers:504:21)"]}"#,
    );
    let events = StreamSplitter::new(MARKER).push(&bytes);
    let [TestEvent::Finished { test, .. }] = events.as_slice() else {
        panic!("expected one finished test, got {events:?}");
    };
    let stack = &test.failures[0].stack;
    assert_eq!(stack.len(), 3);
    assert_eq!(stack[0].location, test.failures[0].location);
    assert_eq!(
        stack[1].location.as_ref().unwrap().file,
        std::path::Path::new("/p/node_modules/mocha/lib/runner.js")
    );
    assert!(stack[2].location.is_none());
}

fn run_embedded_reporter(
    kind: RunnerKind,
    module: bool,
    driver: &str,
    args: &[&str],
) -> Option<(Vec<TestEvent>, Option<tempest_test::Report>)> {
    use std::{env, ffi::OsStr, fs, process::Command};

    let path = env::var_os("PATH").unwrap_or_default();
    let Some(node) = tempest_process::find_executable(OsStr::new("node"), &path) else {
        eprintln!("node unavailable; skipping embedded {kind:?} reporter exercise");
        return None;
    };
    let directory = tempfile::tempdir().unwrap();
    let (filename, source) = reporter_source(kind).unwrap();
    let reporter = directory.path().join(filename);
    let report = directory.path().join("report.json");
    fs::write(&reporter, source).unwrap();
    let mut command = Command::new(node);
    if module {
        command.arg("--input-type=module");
    }
    let output = command
        .args(["-e", driver])
        .arg(&reporter)
        .args(args)
        .env("TEMPEST_TEST_MARKER", MARKER)
        .env("TEMPEST_TEST_REPORT", &report)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut splitter = StreamSplitter::new(MARKER);
    let mut events = splitter.push(&output.stdout);
    events.extend(splitter.finish());
    let report = fs::read(&report)
        .ok()
        .map(|bytes| tempest_test::parse_report(&bytes).unwrap());
    Some((events, report))
}

// Drives the shipped Playwright reporter with Playwright-shaped objects: a config without
// `projects` gets one project named "", as Playwright gives it.
const PLAYWRIGHT_DRIVER: &str = r#"
import { pathToFileURL } from 'node:url';
const [, reporterPath, scenario] = process.argv;
const { default: Reporter } = await import(pathToFileURL(reporterPath).href);
const scenarios = {
  unnamed: [['', 'passed']],
  one: [['chromium', 'failed']],
  many: [['chromium', 'passed'], ['firefox', 'passed'], ['webkit', 'failed']],
};
const runs = scenarios[scenario];
const reporter = new Reporter();
reporter.onBegin({
  configFile: '/p/playwright.config.ts',
  rootDir: '/p/tests',
  projects: runs.map(([name]) => ({ name })),
});
runs.forEach(([project, status], index) => {
  const test = {
    id: `t${index}`,
    expectedStatus: 'passed',
    location: { file: '/p/tests/login.spec.ts', line: 3 },
    titlePath: () => ['', project, 'login.spec.ts', 'login', 'works'],
  };
  reporter.onTestBegin(test);
  reporter.onTestEnd(test, {
    status,
    duration: 5,
    errors: status === 'failed' ? [{ message: 'boom' }] : [],
    attachments: [
      { name: 'screenshot', contentType: 'image/png', path: `/p/test-results/${project || 'default'}.png` },
      { name: 'stdout', contentType: 'text/plain', body: 'kept in memory' },
    ],
  });
});
reporter.onEnd({ status: 'passed' });
"#;

fn playwright_scenario(scenario: &str) -> Option<(Vec<TestEvent>, tempest_test::Report)> {
    let (events, report) =
        run_embedded_reporter(RunnerKind::Playwright, true, PLAYWRIGHT_DRIVER, &[scenario])?;
    Some((events, report.expect("the reporter wrote its report")))
}

fn finished_projects(events: &[TestEvent]) -> Vec<(String, Status, usize)> {
    events
        .iter()
        .filter_map(|event| match event {
            TestEvent::Finished { test, .. } => Some(test),
            _ => None,
        })
        .flat_map(|test| &test.projects)
        .map(|project| {
            (
                project.name.clone(),
                project.status,
                project.attachments.len(),
            )
        })
        .collect()
}

#[test]
fn the_playwright_reporter_reports_a_config_without_projects_as_one_unnamed_outcome() {
    let Some((events, report)) = playwright_scenario("unnamed") else {
        return;
    };
    let projects: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TestEvent::Projects(names) => Some(names.clone()),
            _ => None,
        })
        .collect();
    let [names] = projects.as_slice() else {
        panic!("expected one projects event: {events:?}");
    };
    assert!(
        names.iter().all(String::is_empty),
        "no named project exists: {names:?}"
    );
    assert_eq!(
        finished_projects(&events),
        [(String::new(), Status::Passed, 1)]
    );
    let [test] = report.files[0].tests.as_slice() else {
        panic!("expected one test: {report:?}");
    };
    assert_eq!(test.names, ["login", "works"]);
    assert_eq!(test.status, Status::Passed);
    assert_eq!(test.projects.len(), 1);
}

#[test]
fn the_playwright_reporter_reports_one_project_with_its_failure_and_path_attachments() {
    let Some((events, report)) = playwright_scenario("one") else {
        return;
    };
    assert!(events.contains(&TestEvent::Projects(vec!["chromium".into()])));
    assert_eq!(
        finished_projects(&events),
        [("chromium".into(), Status::Failed, 1)]
    );
    let [test] = report.files[0].tests.as_slice() else {
        panic!("expected one test: {report:?}");
    };
    assert_eq!(test.status, Status::Failed);
    assert_eq!(test.failures[0].message, "[chromium] boom");
    let [project] = test.projects.as_slice() else {
        panic!("expected one project: {test:?}");
    };
    assert_eq!(project.failures[0].message, "boom");
    assert_eq!(
        project.attachments,
        [tempest_test::Attachment {
            name: "screenshot".into(),
            content_type: "image/png".into(),
            path: "/p/test-results/chromium.png".into(),
        }]
    );
}

#[test]
fn the_playwright_reporter_merges_many_projects_into_one_test_with_the_worst_status() {
    let Some((events, report)) = playwright_scenario("many") else {
        return;
    };
    assert!(events.contains(&TestEvent::Projects(vec![
        "chromium".into(),
        "firefox".into(),
        "webkit".into()
    ])));
    assert_eq!(
        finished_projects(&events),
        [
            ("chromium".into(), Status::Passed, 1),
            ("firefox".into(), Status::Passed, 1),
            ("webkit".into(), Status::Failed, 1),
        ]
    );
    let [test] = report.files[0].tests.as_slice() else {
        panic!("expected the three projects merged into one test: {report:?}");
    };
    assert_eq!(test.status, Status::Failed);
    assert_eq!(
        test.projects
            .iter()
            .map(|project| (project.name.as_str(), project.status))
            .collect::<Vec<_>>(),
        [
            ("chromium", Status::Passed),
            ("firefox", Status::Passed),
            ("webkit", Status::Failed),
        ]
    );
    assert_eq!(test.duration_ms, Some(15));
}

#[test]
fn the_mocha_reporter_writes_an_empty_report_when_no_tests_ran() {
    let Some((events, report)) = run_embedded_reporter(
        RunnerKind::Mocha,
        false,
        r#"
const { EventEmitter } = require('node:events');
const Reporter = require(process.argv[1]);
const runner = new EventEmitter();
new Reporter(runner);
runner.emit('end');
"#,
        &[],
    ) else {
        return;
    };
    assert!(events.is_empty(), "{events:?}");
    let report = report.expect("an empty run still writes its report");
    assert!(report.files.is_empty());
    assert!(!report.partial);
}
