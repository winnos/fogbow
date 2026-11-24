use tempest_test::{
    Failure, Location, RunnerKind, Status, StreamSplitter, TestEvent, TestReport, reporter_source,
};

const MARKER: &str = "@@tempest:1234@@";
const START: &str = r#"{"event":"start","file":"/p/test.js","names":["math","test"]}"#;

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
                names: vec!["math".into(), "test".into()],
                status: Status::Failed,
                line: Some(4),
                failures: vec![Failure {
                    message: "expected 3".into(),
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
    let (file, code) = reporter_source(RunnerKind::Jest);
    assert_eq!(file, "jest-reporter.cjs");
    assert!(code.contains("module.exports"));
    let (file, code) = reporter_source(RunnerKind::Playwright);
    assert_eq!(file, "playwright-reporter.mjs");
    assert!(code.contains("export default"));
    let (file, code) = reporter_source(RunnerKind::Vitest);
    assert_eq!(file, "vitest-reporter.mjs");
    assert!(code.contains("export default"));
    let (file, code) = reporter_source(RunnerKind::Mocha);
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
