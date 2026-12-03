use std::path::Path;

use tempest_test::{Location, Status, parse_report};

const JEST: &str = r#"{"numTotalTests":3,"success":false,"testResults":[
 {"name":"/p/src/math.test.js","status":"failed","message":"  ● math › add › fails on purpose\n","assertionResults":[
  {"ancestorTitles":["math","add"],"title":"adds two numbers","fullName":"math add adds two numbers","status":"passed","location":{"column":5,"line":3},"failureMessages":[]},
  {"ancestorTitles":["math","add"],"title":"fails on purpose","fullName":"math add fails on purpose","status":"failed","location":{"column":5,"line":6},"failureMessages":["Error: expect(received).toBe(expected) // Object.is equality\n\nExpected: 3\nReceived: 2\n    at Object.toBe (/p/src/math.test.js:7:21)\n    at Promise.finally.completed (/p/node_modules/jest-circus/build/jestAdapterInit.js:1557:28)"]},
  {"ancestorTitles":["math"],"title":"is skipped","fullName":"math is skipped","status":"pending","location":{"column":6,"line":10},"failureMessages":[]},
  {"ancestorTitles":["math"],"title":"is planned","fullName":"math is planned","status":"todo","location":{"column":6,"line":11},"failureMessages":[]}]},
 {"name":"/p/src/broken.test.js","status":"failed","message":"  ● Test suite failed to run\n\n    Jest encountered an unexpected token\n","assertionResults":[]}]}"#;
const VITEST: &str = r#"{"numTotalTests":3,"success":false,"testResults":[
 {"name":"/p/src/math.test.js","status":"failed","message":"","startTime":"1795479099063","assertionResults":[
  {"ancestorTitles":["math","add"],"title":"adds two numbers","fullName":"math add adds two numbers","status":"passed","duration":0.9,"failureMessages":[],"location":{"line":4,"column":5},"meta":{},"tags":[]},
  {"ancestorTitles":["math","add"],"title":"fails on purpose","fullName":"math add fails on purpose","status":"failed","failureMessages":["AssertionError: expected 2 to be 3 // Object.is equality\n    at /p/src/math.test.js:8:21\n    at file:///p/node_modules/vitest/dist/chunks/run.CjdgFZiW.js:1632:35"],"location":{"line":7,"column":5},"meta":{},"tags":[]},
  {"ancestorTitles":["math"],"title":"is skipped","fullName":"math is skipped","status":"skipped","failureMessages":[],"location":{"line":11,"column":6}},
  {"ancestorTitles":["math"],"title":"is planned","fullName":"math is planned","status":"todo","failureMessages":[],"location":{"line":12,"column":6}}]},
 {"name":"/p/src/broken.test.js","status":"failed","message":"Failed to parse source for import analysis because the content contains invalid JS syntax.","assertionResults":[]}]}"#;

#[test]
fn parses_the_jest_shape() {
    let report = parse_report(JEST.as_bytes()).unwrap();
    assert!(!report.partial);
    assert_eq!(report.files.len(), 2);
    let math = &report.files[0];
    assert_eq!(math.path, Path::new("/p/src/math.test.js"));
    assert!(math.failed);
    assert_eq!(math.tests.len(), 4);
    let test = &math.tests[0];
    assert_eq!(test.names, ["math", "add", "adds two numbers"]);
    assert_eq!(test.line, Some(3));
    assert_eq!(test.status, Status::Passed);
    assert!(test.failures.is_empty());
    assert_eq!(math.tests[3].status, Status::Todo);
}

#[test]
fn parses_the_vitest_shape() {
    let report = parse_report(VITEST.as_bytes()).unwrap();
    assert!(!report.partial);
    assert_eq!(report.files.len(), 2);
    let math = &report.files[0];
    assert_eq!(math.path, Path::new("/p/src/math.test.js"));
    assert!(math.failed);
    assert_eq!(math.message, None);
    let test = &math.tests[0];
    assert_eq!(test.names, ["math", "add", "adds two numbers"]);
    assert_eq!(test.status, Status::Passed);
    assert_eq!(test.line, Some(4));
    assert_eq!(math.tests[3].status, Status::Todo);
}

#[test]
fn parse_report_reads_assertion_durations() {
    let jest = JEST.replacen(
        r#""status":"passed","location""#,
        r#""status":"passed","duration":0,"location""#,
        1,
    );
    for (source, duration) in [(&*jest, 0), (VITEST, 1)] {
        let report = parse_report(source.as_bytes()).unwrap();
        assert_eq!(report.files[0].tests[0].duration_ms, Some(duration));
        assert_eq!(report.files[0].tests[1].duration_ms, None);
    }
}

#[test]
fn maps_pending_and_skipped_to_skipped() {
    for source in [JEST, VITEST] {
        let report = parse_report(source.as_bytes()).unwrap();
        assert_eq!(report.files[0].tests[2].status, Status::Skipped);
    }
}

fn check_failure_location(source: &str, line: u32, column: Option<u32>) {
    let report = parse_report(source.as_bytes()).unwrap();
    let file = &report.files[0];
    let test = &file.tests[1];
    assert_eq!(test.status, Status::Failed);
    assert_eq!(test.failures.len(), 1);
    assert_eq!(
        test.failures[0].location,
        Some(Location {
            file: file.path.clone(),
            line,
            column,
        })
    );
}

#[test]
fn a_jest_failure_location_comes_from_the_parenthesised_frame() {
    check_failure_location(JEST, 7, Some(21));
}

#[test]
fn a_vitest_failure_location_comes_from_the_bare_frame() {
    check_failure_location(VITEST, 8, Some(21));
}

#[test]
fn a_file_url_frame_is_accepted() {
    let source = VITEST.replace(
        "at /p/src/math.test.js:8:21",
        "at file:///p/src/math.test.js:8:21",
    );
    check_failure_location(&source, 8, Some(21));
}

#[test]
fn a_failure_without_a_matching_frame_falls_back_to_the_test_line() {
    let source = JEST.replace("/p/src/math.test.js:7:21", "/elsewhere/math.test.js:7:21");
    check_failure_location(&source, 6, None);
}

#[test]
fn the_failure_message_stops_before_the_stack() {
    let report = parse_report(JEST.as_bytes()).unwrap();
    assert_eq!(
        report.files[0].tests[1].failures[0].message,
        "Error: expect(received).toBe(expected) // Object.is equality\n\nExpected: 3\nReceived: 2"
    );
}

#[test]
fn a_file_that_failed_to_parse_has_a_message_and_no_tests() {
    for source in [JEST, VITEST] {
        let report = parse_report(source.as_bytes()).unwrap();
        let file = &report.files[1];
        assert_eq!(file.path, Path::new("/p/src/broken.test.js"));
        assert!(file.failed);
        assert!(file.message.as_ref().is_some_and(|text| !text.is_empty()));
        assert!(file.tests.is_empty());
    }
}

#[test]
fn rejects_json_without_test_results() {
    assert!(
        parse_report(br#"{"success":true}"#)
            .unwrap_err()
            .contains("testResults")
    );
}

#[test]
fn a_failure_keeps_every_stack_frame_in_order() {
    for (source, frames) in [
        (
            JEST,
            [
                "at Object.toBe (/p/src/math.test.js:7:21)",
                "at Promise.finally.completed (/p/node_modules/jest-circus/build/jestAdapterInit.js:1557:28)",
            ],
        ),
        (
            VITEST,
            [
                "at /p/src/math.test.js:8:21",
                "at file:///p/node_modules/vitest/dist/chunks/run.CjdgFZiW.js:1632:35",
            ],
        ),
    ] {
        let report = parse_report(source.as_bytes()).unwrap();
        let failure = &report.files[0].tests[1].failures[0];
        assert_eq!(
            failure
                .stack
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>(),
            frames
        );
    }
}

fn failure_with(text: &str) -> tempest_test::Failure {
    let source = serde_json::json!({"testResults":[{
        "name":"/p/test.js","status":"failed","assertionResults":[{
            "title":"test","status":"failed","location":{"line":2},"failureMessages":[text]
        }]
    }]});
    parse_report(source.to_string().as_bytes())
        .unwrap()
        .files
        .remove(0)
        .tests
        .remove(0)
        .failures
        .remove(0)
}

#[test]
fn a_frame_outside_the_test_file_keeps_its_own_location() {
    let failure = failure_with(
        "failed\n    at async file:///p/src/other.js:11:12\n    at Array.map (<anonymous>)",
    );
    assert_eq!(
        failure.stack[0].location,
        Some(Location {
            file: "/p/src/other.js".into(),
            line: 11,
            column: Some(12),
        })
    );
    assert_eq!(failure.stack[1].location, None);
    assert_eq!(failure.stack[1].text, "at Array.map (<anonymous>)");
}

#[test]
fn the_stack_is_capped_at_64_frames() {
    let mut trace = "failed".to_owned();
    for line in 1..=70 {
        trace.push_str(&format!("\n    at /p/src/other.js:{line}:1"));
    }
    trace.push_str("\n    at /p/test.js:16:9");
    let failure = failure_with(&trace);
    assert_eq!(failure.stack.len(), 64);
    assert_eq!(failure.stack[63].location.as_ref().unwrap().line, 64);
    assert_eq!(failure.location.as_ref().unwrap().line, 16);
}

#[test]
fn the_first_frame_in_the_test_file_is_still_the_failure_location() {
    let failure =
        failure_with("failed\n    at /p/lib.js:5:2\n    at /p/test.js:7:3\n    at /p/test.js:8:6");
    assert_eq!(failure.location, failure.stack[1].location);
    assert_eq!(failure.location.unwrap().line, 7);
}

#[test]
fn a_message_without_frames_has_an_empty_stack() {
    let text = "Assertion failed\nExpected 2";
    let failure = failure_with(text);
    assert_eq!(failure.message, text);
    assert!(failure.stack.is_empty());
    assert_eq!(failure.location.unwrap().line, 2);
}
