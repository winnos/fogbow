use std::path::Path;

use tempest_test::{
    Coverage, Failure, FileReport, NodeKind, ProjectOutcome, Report, Status, TestEvent, TestNode,
    TestReport, TestTree,
};

const FILE: &str = "/p/src/test.js";

fn project_result(project: &str, status: Status) -> TestReport {
    let mut test = result(&["suite", "first"], status, Some(2));
    test.projects.push(ProjectOutcome {
        name: project.into(),
        status,
        duration_ms: Some(8),
        failures: test.failures.clone(),
        attachments: Vec::new(),
    });
    test.duration_ms = Some(8);
    for failure in &mut test.failures {
        failure.message = format!("[{project}] {}", failure.message);
    }
    test
}

#[test]
fn two_projects_merge_into_one_leaf_with_the_worst_status() {
    let mut tree = listed();
    for (project, status) in [("chromium", Status::Failed), ("webkit", Status::Passed)] {
        started(&mut tree, &["suite", "first"]);
        tree.apply(&TestEvent::Finished {
            file: FILE.into(),
            test: project_result(project, status),
        });
    }
    let children = &file(&tree).children[0].children;
    assert_eq!(children.len(), 2);
    let leaf = &children[0];
    assert_eq!(leaf.name, "first");
    assert_eq!(leaf.status, Status::Failed);
    assert_eq!(leaf.duration_ms, Some(16));
    assert_eq!(
        leaf.projects
            .iter()
            .map(|project| project.name.as_str())
            .collect::<Vec<_>>(),
        ["chromium", "webkit"]
    );
    assert_eq!(tree.failed(), [(FILE.into(), names(&["suite", "first"]))]);
}

#[test]
fn a_single_project_run_keeps_one_outcome() {
    let mut tree = listed();
    let chromium = project_result("chromium", Status::Failed);
    let webkit = project_result("webkit", Status::Passed);
    for test in [chromium, webkit.clone()] {
        tree.apply(&TestEvent::Finished {
            file: FILE.into(),
            test,
        });
    }
    completed(&mut tree, None);
    let next = project_result("webkit", Status::Skipped);
    tree.apply(&TestEvent::Finished {
        file: FILE.into(),
        test: next.clone(),
    });
    let leaf = &file(&tree).children[0].children[0];
    assert_eq!(leaf.projects, next.projects);
    assert_eq!(leaf.status, Status::Skipped);
    assert!(tree.failed().is_empty());
}

#[test]
fn a_playwright_retry_replaces_its_project_outcome() {
    let mut tree = listed();
    for (project, status) in [
        ("chromium", Status::Failed),
        ("webkit", Status::Skipped),
        ("chromium", Status::Passed),
    ] {
        tree.apply(&TestEvent::Finished {
            file: FILE.into(),
            test: project_result(project, status),
        });
    }
    let leaf = &file(&tree).children[0].children[0];
    assert_eq!(leaf.projects.len(), 2);
    assert_eq!(leaf.projects[0].status, Status::Passed);
    assert_eq!(leaf.projects[1].status, Status::Skipped);
    assert_eq!(leaf.status, Status::Passed);
    assert!(leaf.failures.is_empty());
}

#[test]
fn coverage_events_leave_the_test_tree_unchanged() {
    let mut tree = listed();
    let before = tree.clone();
    tree.apply(&TestEvent::Coverage(Coverage {
        files: Vec::new(),
        complete: true,
    }));
    assert_eq!(tree, before);
}

fn names(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

fn test(name: &str, line: u32) -> TestNode {
    TestNode {
        kind: NodeKind::Test,
        name: Some(name.into()),
        dynamic: false,
        modifier: None,
        line,
        children: Vec::new(),
    }
}

fn finished_with_duration(tree: &mut TestTree, chain: &[&str], duration_ms: u64) {
    tree.apply(&TestEvent::Finished {
        file: FILE.into(),
        test: TestReport {
            projects: Vec::new(),
            duration_ms: Some(duration_ms),
            ..result(chain, Status::Passed, None)
        },
    });
}

fn output(tree: &mut TestTree, chain: &[&str], text: &str) {
    tree.apply(&TestEvent::TestOutput {
        file: FILE.into(),
        names: names(chain),
        stderr: false,
        text: text.into(),
    });
}

#[test]
fn finished_stores_the_duration_on_the_node() {
    let mut tree = listed();
    let chain = &["suite", "first"];
    finished_with_duration(&mut tree, chain, 42);
    finished(&mut tree, chain, Status::Passed);
    assert_eq!(file(&tree).children[0].children[0].duration_ms, Some(42));
}

#[test]
fn relisting_keeps_durations() {
    let mut tree = TestTree::new();
    finished_with_duration(&mut tree, &["first"], 7);
    output(&mut tree, &["first"], "hello");
    tree.set_listed(Path::new(FILE), &[test("first", 12)]);
    let first = &file(&tree).children[0];
    assert_eq!(first.line, Some(12));
    assert_eq!(first.duration_ms, Some(7));
    assert_eq!(first.output, ["hello"]);
}

#[test]
fn test_output_lands_on_its_test_node() {
    let mut tree = listed();
    output(&mut tree, &["suite", "second"], "one");
    output(&mut tree, &["suite", "second"], "two");
    let suite = &file(&tree).children[0];
    assert!(suite.output.is_empty());
    assert!(suite.children[0].output.is_empty());
    assert_eq!(suite.children[1].output, ["one", "two"]);
}

#[test]
fn a_new_start_clears_that_tests_output() {
    let mut tree = listed();
    let chain = &["suite", "first"];
    output(&mut tree, chain, "old");
    output(&mut tree, &["suite", "second"], "other");
    started(&mut tree, chain);
    let tests = &file(&tree).children[0].children;
    assert!(tests[0].output.is_empty());
    assert_eq!(tests[1].output, ["other"]);
}

#[test]
fn a_completed_report_keeps_streamed_output_and_durations() {
    let mut tree = listed();
    let first = &["suite", "first"];
    let second = &["suite", "second"];
    finished_with_duration(&mut tree, first, 13);
    finished_with_duration(&mut tree, second, 17);
    output(&mut tree, first, "hello");
    completed(
        &mut tree,
        Some(report(
            vec![
                result(first, Status::Passed, None),
                TestReport {
                    duration_ms: Some(22),
                    ..result(second, Status::Passed, None)
                },
            ],
            false,
        )),
    );
    assert!(tree.complete);
    let tests = &file(&tree).children[0].children;
    assert_eq!(tests[0].duration_ms, Some(13));
    assert_eq!(tests[0].output, ["hello"]);
    assert_eq!(tests[1].duration_ms, Some(22));
}

fn listed() -> TestTree {
    let mut tree = TestTree::new();
    tree.set_listed(
        Path::new(FILE),
        &[TestNode {
            kind: NodeKind::Suite,
            children: vec![test("first", 2), test("second", 3)],
            ..test("suite", 1)
        }],
    );
    tree
}

fn file(tree: &TestTree) -> &tempest_test::FileNode {
    tree.file(Path::new(FILE)).unwrap()
}

fn result(parts: &[&str], status: Status, line: Option<u32>) -> TestReport {
    let failures = if status == Status::Failed {
        vec![Failure {
            stack: Vec::new(),
            message: "failed on purpose".into(),
            location: None,
        }]
    } else {
        Vec::new()
    };
    TestReport {
        projects: Vec::new(),
        names: names(parts),
        status,
        line,
        duration_ms: None,
        failures,
    }
}

fn finished(tree: &mut TestTree, parts: &[&str], status: Status) {
    tree.apply(&TestEvent::Finished {
        file: FILE.into(),
        test: result(parts, status, None),
    });
}

fn started(tree: &mut TestTree, parts: &[&str]) {
    tree.apply(&TestEvent::Started {
        file: FILE.into(),
        names: names(parts),
    });
}

fn completed(tree: &mut TestTree, report: Option<Report>) {
    tree.apply(&TestEvent::Completed {
        report,
        code: Some(0),
        signal: None,
    });
}

fn report(tests: Vec<TestReport>, partial: bool) -> Report {
    Report {
        partial,
        all_files: !partial,
        files: vec![FileReport {
            path: FILE.into(),
            failed: false,
            message: None,
            tests,
        }],
    }
}

#[test]
fn listed_tests_start_unknown() {
    let tree = listed();
    let suite = &file(&tree).children[0];
    assert_eq!(suite.line, Some(1));
    assert_eq!(suite.children[0].line, Some(2));
    assert_eq!(suite.status, Status::Unknown);
    assert!(
        suite
            .children
            .iter()
            .all(|test| test.status == Status::Unknown)
    );
}

#[test]
fn started_then_finished_updates_one_test() {
    let mut tree = listed();
    started(&mut tree, &["suite", "second"]);
    assert_eq!(file(&tree).children[0].children[1].status, Status::Running);
    finished(&mut tree, &["suite", "second"], Status::Failed);
    let tests = &file(&tree).children[0].children;
    assert_eq!(tests[0].status, Status::Unknown);
    assert_eq!(tests[1].status, Status::Failed);
    assert_eq!(tests[1].failures[0].message, "failed on purpose");
}

#[test]
fn a_result_for_an_unlisted_test_adds_a_node() {
    let mut tree = TestTree::new();
    tree.apply(&TestEvent::Finished {
        file: FILE.into(),
        test: result(
            &["unlisted suite", "unlisted test"],
            Status::Passed,
            Some(4),
        ),
    });
    let suite = &file(&tree).children[0];
    assert_eq!(suite.kind, NodeKind::Suite);
    assert_eq!(suite.name, "unlisted suite");
    let test = &suite.children[0];
    assert_eq!(test.kind, NodeKind::Test);
    assert_eq!(test.name, "unlisted test");
    assert_eq!(test.line, Some(4));
}

#[test]
fn suite_and_file_status_are_derived_from_children() {
    let mut tree = listed();
    let first = &["suite", "first"];
    let second = &["suite", "second"];
    for (next, expected) in [
        (Status::Unknown, Status::Unknown),
        (Status::Todo, Status::Skipped),
        (Status::Passed, Status::Passed),
        (Status::Running, Status::Running),
        (Status::Failed, Status::Failed),
    ] {
        finished(&mut tree, first, Status::Skipped);
        finished(&mut tree, second, next);
        assert_eq!(file(&tree).children[0].status, expected);
        assert_eq!(file(&tree).status, expected);
    }
    started(&mut tree, first);
    assert_eq!(file(&tree).status, Status::Failed);
}

#[test]
fn a_file_failure_without_tests_marks_the_file_failed() {
    let mut tree = TestTree::new();
    tree.apply(&TestEvent::FileFinished {
        file: FILE.into(),
        failed: true,
        message: Some("parse error".into()),
    });
    assert!(file(&tree).failed);
    assert_eq!(file(&tree).status, Status::Failed);
    assert_eq!(file(&tree).message.as_deref(), Some("parse error"));
    assert!(file(&tree).children.is_empty());
}

#[test]
fn a_complete_report_replaces_the_file_children() {
    let mut tree = listed();
    let other = Path::new("/p/src/other.js");
    tree.set_listed(other, &[test("other", 1)]);
    completed(
        &mut tree,
        Some(report(
            vec![
                result(&["new"], Status::Todo, None),
                result(&["suite", "second"], Status::Passed, Some(8)),
            ],
            false,
        )),
    );
    let children = &file(&tree).children;
    assert_eq!(children.len(), 2);
    assert_eq!(children[0].name, "new");
    assert_eq!(children[1].name, "suite");
    assert_eq!(children[1].children.len(), 1);
    assert_eq!(children[1].children[0].line, Some(8));
    assert_eq!(tree.file(other).unwrap().children[0].name, "other");
    assert!(tree.complete);
}

#[test]
fn a_partial_report_only_touches_the_tests_it_names() {
    let mut tree = listed();
    finished(&mut tree, &["suite", "first"], Status::Failed);
    completed(
        &mut tree,
        Some(report(
            vec![result(&["suite", "second"], Status::Passed, Some(8))],
            true,
        )),
    );
    let tests = &file(&tree).children[0].children;
    assert_eq!(tests[0].status, Status::Failed);
    assert_eq!(tests[1].status, Status::Passed);
    assert_eq!(tests[1].line, Some(3));
    assert!(tree.complete);
}

#[test]
fn completion_without_a_report_leaves_the_streamed_tree_marked_incomplete() {
    let mut tree = listed();
    completed(&mut tree, Some(report(Vec::new(), true)));
    started(&mut tree, &["suite", "first"]);
    finished(&mut tree, &["suite", "second"], Status::Passed);
    completed(&mut tree, None);
    let tests = &file(&tree).children[0].children;
    assert_eq!(tests[0].status, Status::Unknown);
    assert_eq!(tests[1].status, Status::Passed);
    assert_eq!(file(&tree).status, Status::Passed);
    assert!(!tree.complete);
}

#[test]
fn relisting_keeps_status_for_matching_chains_and_drops_removed_tests() {
    let mut tree = listed();
    finished(&mut tree, &["suite", "first"], Status::Failed);
    tree.set_listed(
        Path::new(FILE),
        &[TestNode {
            kind: NodeKind::Suite,
            children: vec![test("first", 5), test("new", 6)],
            ..test("suite", 4)
        }],
    );
    let tests = &file(&tree).children[0].children;
    assert_eq!(tests.len(), 2);
    assert_eq!(tests[0].status, Status::Failed);
    assert_eq!(tests[0].failures[0].message, "failed on purpose");
    assert_eq!(tests[0].line, Some(5));
    assert_eq!(tests[1].name, "new");
    assert_eq!(tests[1].status, Status::Unknown);
}

#[test]
fn relisting_keeps_result_rows_under_a_dynamic_sibling() {
    let mut tree = TestTree::new();
    finished(&mut tree, &["row 2"], Status::Passed);
    finished(&mut tree, &["row 1"], Status::Failed);
    tree.set_listed(
        Path::new(FILE),
        &[TestNode {
            name: None,
            ..test("", 1)
        }],
    );
    let tests = &file(&tree).children;
    assert_eq!(
        tests
            .iter()
            .map(|test| test.name.as_str())
            .collect::<Vec<_>>(),
        ["<dynamic>", "row 2", "row 1"]
    );
    assert!(tests[0].dynamic);
    assert_eq!(tests[2].status, Status::Failed);
}

#[test]
fn failed_lists_failed_tests_and_failed_files() {
    let mut tree = listed();
    finished(&mut tree, &["suite", "second"], Status::Failed);
    finished(&mut tree, &["suite", "first"], Status::Failed);
    tree.apply(&TestEvent::FileFinished {
        file: "/p/src/broken.js".into(),
        failed: true,
        message: None,
    });
    assert_eq!(
        tree.failed(),
        [
            (FILE.into(), names(&["suite", "first"])),
            (FILE.into(), names(&["suite", "second"])),
            ("/p/src/broken.js".into(), Vec::new()),
        ]
    );
}

#[test]
fn a_listed_line_survives_a_result_without_location() {
    let mut tree = listed();
    finished(&mut tree, &["suite", "first"], Status::Passed);
    assert_eq!(file(&tree).children[0].children[0].line, Some(2));
    completed(
        &mut tree,
        Some(report(
            vec![result(&["suite", "first"], Status::Passed, None)],
            false,
        )),
    );
    assert_eq!(file(&tree).children[0].children[0].line, Some(2));
}

#[test]
fn a_passing_rerun_clears_the_file_failure() {
    let mut tree = listed();
    finished(&mut tree, &["suite", "first"], Status::Failed);
    tree.apply(&TestEvent::FileFinished {
        file: FILE.into(),
        failed: true,
        message: Some("old failure".into()),
    });
    assert!(file(&tree).failed);
    completed(
        &mut tree,
        Some(report(
            vec![result(&["suite", "first"], Status::Passed, None)],
            true,
        )),
    );
    assert!(!file(&tree).failed);
    assert_eq!(file(&tree).message, None);
    assert_eq!(file(&tree).status, Status::Passed);
    assert!(tree.failed().is_empty());
}

#[test]
fn a_hook_failure_with_no_failed_leaf_reruns_the_whole_file() {
    let mut tree = listed();
    finished(&mut tree, &["suite", "first"], Status::Passed);
    tree.apply(&TestEvent::FileFinished {
        file: FILE.into(),
        failed: true,
        message: Some("afterAll failed".into()),
    });
    assert_eq!(tree.failed(), [(FILE.into(), Vec::new())]);
}

#[test]
fn a_full_run_clears_failures_for_files_absent_from_its_report() {
    let mut tree = listed();
    finished(&mut tree, &["suite", "first"], Status::Failed);
    tree.apply(&TestEvent::FileFinished {
        file: FILE.into(),
        failed: true,
        message: Some("old failure".into()),
    });
    let mut empty = report(Vec::new(), false);
    empty.files.clear();
    completed(&mut tree, Some(empty));
    let file = file(&tree);
    assert_eq!(file.status, Status::Unknown);
    assert!(!file.failed);
    assert_eq!(file.message, None);
    assert!(file.children[0].children[0].failures.is_empty());
    assert!(tree.failed().is_empty());
}
