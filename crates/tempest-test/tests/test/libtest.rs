use std::path::{Path, PathBuf};

use tempest_test::{
    Location, Status,
    libtest::{Event, Outcome, Parser, ResolvedTest, Target, resolve_test},
};

const PASS: &str = include_str!("fixtures/cargo-test-pass.txt");
const DEPS: &str = include_str!("fixtures/cargo-test-deps.txt");
const WORKSPACE: &str = include_str!("fixtures/cargo-test-workspace.txt");
const COMPILE_ERROR: &str = include_str!("fixtures/cargo-test-compile-error.txt");

fn parse(output: &str) -> Vec<Event> {
    let mut parser = Parser::default();
    let mut events: Vec<_> = output
        .lines()
        .flat_map(|line| parser.push_line(line))
        .collect();
    events.extend(parser.finish());
    events
}

fn finished(name: &str, status: Status, reason: Option<&str>) -> Event {
    Event::TestFinished {
        name: name.to_owned(),
        status,
        ignore_reason: reason.map(str::to_owned),
    }
}

fn targets(events: &[Event]) -> Vec<&Target> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::TargetStarted(target) => Some(target),
            _ => None,
        })
        .collect()
}

#[test]
fn streams_both_header_forms_and_passes_across_three_targets_and_doctests() {
    for output in [PASS, DEPS] {
        let events = parse(output);
        let expected = [
            ("src/lib.rs", &["tests::blank_name_uses_the_default"][..]),
            (
                "src/main.rs",
                &[
                    "tests::greets_rust_by_default",
                    "tests::greets_the_given_name",
                ],
            ),
            ("tests/it.rs", &["trims_and_repeats_the_greeting"]),
        ];
        let mut events = events.iter();
        for (source, names) in expected {
            let Some(Event::TargetStarted(Target::Executable {
                source: actual,
                executable,
            })) = events.next()
            else {
                panic!("missing target for {source}");
            };
            assert_eq!(actual, Path::new(source));
            if output == DEPS {
                assert_eq!(executable.parent(), Some(Path::new("target/debug/deps")));
            }
            for name in names {
                assert_eq!(events.next(), Some(&finished(name, Status::Passed, None)));
            }
            assert_eq!(events.next(), Some(&Event::TargetFinished(Outcome::Passed)));
        }
        assert_eq!(
            events.cloned().collect::<Vec<_>>(),
            [
                Event::TargetStarted(Target::DocTests {
                    crate_name: "rust_sample".into()
                }),
                finished("src/lib.rs - Greeting (line 7)", Status::Passed, None),
                Event::TargetFinished(Outcome::Passed),
            ]
        );
    }
}

#[test]
fn uses_the_source_key_with_an_opaque_executable() {
    let mut parser = Parser::default();
    assert_eq!(
        parser.push_line(
            "     Running unittests src with spaces/bin.rs (/build (old)/arbitrary name)"
        ),
        [Event::TargetStarted(Target::Executable {
            source: "src with spaces/bin.rs".into(),
            executable: "/build (old)/arbitrary name".into(),
        })]
    );
    assert!(parser.push_line("test premature ... ok").is_empty());
    assert!(parser.push_line("running 1 test").is_empty());
    assert!(
        parser
            .push_line("test almost_a_result ... ok extra")
            .is_empty()
    );
    assert_eq!(
        parser.push_line("test exact ... ok"),
        [finished("exact", Status::Passed, None)]
    );
}

#[test]
fn buffers_failure_stdout_and_preserves_panic_text_and_skipped_reasons() {
    let events = parse(WORKSPACE);
    assert_eq!(
        events[1..6],
        [
            finished("tests::captured_stdout", Status::Failed, None),
            finished("tests::expected_panic", Status::Passed, None),
            finished("tests::r#type", Status::Passed, None),
            finished("tests::skipped", Status::Skipped, None),
            finished(
                "tests::skipped_with_reason",
                Status::Skipped,
                Some("needs a display")
            ),
        ]
    );
    let Event::FailureOutput {
        name,
        text,
        location,
    } = &events[6]
    else {
        panic!("missing captured stdout");
    };
    assert_eq!(name, "tests::captured_stdout");
    assert!(text.starts_with("captured output\ntest spoofed ... ok\ntest result:"));
    assert!(text.contains("first line\nsecond line"));
    assert_eq!(
        location,
        &Some(Location {
            file: "crates/alpha/src/lib.rs".into(),
            line: 17,
            column: Some(9),
        })
    );
    assert_eq!(events[7], Event::TargetFinished(Outcome::Failed));
}

#[test]
fn distinguishes_same_source_paths_by_their_full_artifact_paths() {
    let events = parse(WORKSPACE);
    let integration_targets: Vec<_> = targets(&events)
        .into_iter()
        .filter_map(|target| match target {
            Target::Executable { source, executable } if source == Path::new("tests/it.rs") => {
                Some(executable)
            }
            _ => None,
        })
        .collect();
    let [alpha, beta] = integration_targets.as_slice() else {
        panic!("expected both workspace integration targets");
    };
    assert_ne!(alpha, beta);
    assert_eq!(
        events
            .iter()
            .filter(|event| **event == finished("ordinary_pass", Status::Passed, None))
            .count(),
        2
    );
}

#[test]
fn closes_the_custom_harness_and_aborted_test_before_the_following_targets() {
    let events = parse(WORKSPACE);
    let custom = events
        .iter()
        .position(|event| {
            matches!(event, Event::TargetStarted(Target::Executable { source, .. })
            if source == Path::new("tests/unharnessed.rs"))
        })
        .unwrap();
    assert_eq!(
        events[custom + 1],
        Event::TargetFinished(Outcome::Incomplete { message: None })
    );
    assert!(matches!(events[custom + 2], Event::TargetStarted(_)));
    assert_eq!(
        events[custom + 3],
        finished("before_abort", Status::Passed, None)
    );
    assert_eq!(events[custom + 4], finished("crash", Status::Failed, None));
    assert!(
        matches!(&events[custom + 5], Event::TargetFinished(Outcome::Incomplete { message: Some(message) })
        if message.starts_with("process didn't exit successfully:") && message.contains("SIGABRT"))
    );
    assert!(matches!(events[custom + 6], Event::TargetStarted(_)));
    assert_eq!(
        events.last(),
        Some(&Event::RunFailed("error: 2 targets failed:".into()))
    );
}

#[test]
fn closes_an_incomplete_target_at_eof_once() {
    let mut parser = Parser::default();
    for line in [
        "Running tests/it.rs (build/it)",
        "running 2 tests",
        "test unfinished ... ",
    ] {
        parser.push_line(line);
    }
    assert_eq!(
        parser.finish(),
        [
            finished("unfinished", Status::Failed, None),
            Event::TargetFinished(Outcome::Incomplete { message: None }),
        ]
    );
    assert!(parser.finish().is_empty());
}

#[test]
fn reports_compile_errors_without_a_libtest_header() {
    let events = parse(COMPILE_ERROR);
    assert!(!events.is_empty());
    assert!(
        events
            .iter()
            .all(|event| matches!(event, Event::RunFailed(message)
        if message.starts_with("error: could not compile `broken`")))
    );
}

#[test]
fn keeps_rustdocs_multiple_harnesses_under_one_target_and_maps_workspace_lines() {
    let events = parse(WORKSPACE);
    let alpha = events
        .iter()
        .position(|event| {
            matches!(event,
                Event::TargetStarted(Target::DocTests { crate_name }) if crate_name == "alpha"
            )
        })
        .unwrap();
    let Event::TargetStarted(target) = &events[alpha] else {
        unreachable!()
    };
    let root = Path::new("/workspace");
    for (index, line) in [(1, 5), (2, 1)] {
        let name = format!("crates/alpha/src/lib.rs - Wrapper (line {line})");
        assert_eq!(events[alpha + index], finished(&name, Status::Passed, None));
        assert_eq!(
            resolve_test(
                target,
                &name,
                root,
                Path::new("crates/alpha/src/lib.rs"),
                &[]
            ),
            ResolvedTest {
                file: root.join("crates/alpha/src/lib.rs"),
                names: vec![format!("Wrapper (line {line})")],
                line: Some(line),
            }
        );
    }
    assert_eq!(events[alpha + 3], Event::TargetFinished(Outcome::Passed));
    assert_eq!(
        events[alpha + 4..alpha + 6],
        [
            Event::TargetStarted(Target::DocTests {
                crate_name: "beta".into()
            }),
            Event::TargetFinished(Outcome::Passed),
        ]
    );
}

#[test]
fn uses_the_longest_module_prefix_for_flat_files_and_mod_rs() {
    let target = Target::Executable {
        source: "src/lib.rs".into(),
        executable: "out/lib".into(),
    };
    let root = Path::new("/workspace");
    let target_root = Path::new("crate/src/lib.rs");
    let files = [
        "crate/src/a/b/mod.rs",
        "crate/src/lib.rs",
        "crate/src/a.rs",
        "crate/src/a/b/other.rs",
        "other/src/a/b/c.rs",
    ]
    .map(PathBuf::from);
    for (name, file, names) in [
        (
            "a::b::inline::test",
            "crate/src/a/b/mod.rs",
            &["inline", "test"][..],
        ),
        ("a::b::other::test", "crate/src/a/b/other.rs", &["test"]),
        ("a::b", "crate/src/a.rs", &["b"]),
        ("lib::test", "crate/src/lib.rs", &["lib", "test"]),
        ("inline::test", "crate/src/lib.rs", &["inline", "test"]),
        (
            "r#a::Case::<fn() -> inner::Type>::r#match",
            "crate/src/a.rs",
            &["Case::<fn() -> inner::Type>", "r#match"],
        ),
    ] {
        let resolved = resolve_test(&target, name, root, target_root, &files);
        assert_eq!(resolved.file, root.join(file), "{name}");
        assert_eq!(resolved.names, names, "{name}");
        assert_eq!(resolved.line, None, "{name}");
    }
}
