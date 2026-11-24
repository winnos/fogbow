use std::{ffi::OsString, path::Path};

use tempest_test::{RunnerKind, Scope, arguments, name_filter};

const JEST: [&str; 4] = [
    "--json",
    "--outputFile=/tmp/result.json",
    "--testLocationInResults",
    "--reporters=/tmp/reporter",
];
const VITEST: [&str; 5] = [
    "run",
    "--reporter=/tmp/reporter",
    "--reporter=json",
    "--outputFile.json=/tmp/result.json",
    "--includeTaskLocation",
];

fn args(kind: RunnerKind, scope: &Scope) -> Vec<OsString> {
    arguments(
        kind,
        scope,
        Path::new("/tmp/reporter"),
        Path::new("/tmp/result.json"),
    )
}

fn names(chain: &[&str]) -> Vec<String> {
    chain.iter().map(|name| (*name).into()).collect()
}

#[test]
fn jest_runs_everything_with_json_location_and_reporter_flags() {
    assert_eq!(args(RunnerKind::Jest, &Scope::All), JEST);
}

#[test]
fn jest_runs_one_file_by_path() {
    let scope = Scope::File("/p/example.test.js".into());
    assert_eq!(
        args(RunnerKind::Jest, &scope),
        [JEST.as_slice(), &["--runTestsByPath", "/p/example.test.js"]].concat()
    );
}

#[test]
fn jest_single_test_joins_names_with_spaces() {
    let scope = Scope::Test {
        file: "/p/example.test.js".into(),
        names: names(&["math", "add", "works"]),
    };
    assert_eq!(
        args(RunnerKind::Jest, &scope),
        [
            JEST.as_slice(),
            &[
                "--runTestsByPath",
                "/p/example.test.js",
                "-t",
                "^math add works$"
            ]
        ]
        .concat()
    );
}

#[test]
fn vitest_single_test_joins_names_with_angle_separators() {
    let scope = Scope::Test {
        file: "/p/example.test.js".into(),
        names: names(&["math", "add", "works"]),
    };
    assert_eq!(
        args(RunnerKind::Vitest, &scope),
        [
            VITEST.as_slice(),
            &["/p/example.test.js", "-t", "^math > add > works$"]
        ]
        .concat()
    );
}

#[test]
fn vitest_runs_one_file_with_json_reporter_and_task_location() {
    let scope = Scope::File("/p/example.test.js".into());
    assert_eq!(
        args(RunnerKind::Vitest, &scope),
        [VITEST.as_slice(), &["/p/example.test.js"]].concat()
    );
}

#[test]
fn name_filter_escapes_regex_characters() {
    assert_eq!(
        name_filter(RunnerKind::Jest, &[names(&["top level (parens) passes"])]),
        r"^top level \(parens\) passes$"
    );
    assert_eq!(
        name_filter(RunnerKind::Vitest, &[names(&[r"\^$.|?*+()[]{}"])]),
        r"^\\\^\$\.\|\?\*\+\(\)\[\]\{\}$"
    );
}

#[test]
fn failed_groups_files_once_and_alternates_names() {
    let scope = Scope::Failed(vec![
        ("/p/b.test.js".into(), names(&["math", "first"])),
        ("/p/a.test.js".into(), names(&["math", "first"])),
        ("/p/b.test.js".into(), names(&["math", "second"])),
    ]);
    assert_eq!(
        &args(RunnerKind::Jest, &scope)[JEST.len()..],
        [
            "--runTestsByPath",
            "/p/b.test.js",
            "/p/a.test.js",
            "-t",
            "^(math first|math second)$"
        ]
    );
    assert_eq!(
        &args(RunnerKind::Vitest, &scope)[VITEST.len()..],
        [
            "/p/b.test.js",
            "/p/a.test.js",
            "-t",
            "^(math > first|math > second)$"
        ]
    );
}

#[test]
fn failed_with_a_whole_file_failure_omits_the_name_filter() {
    let scope = Scope::Failed(vec![
        ("/p/broken.test.js".into(), Vec::new()),
        ("/p/math.test.js".into(), names(&["math", "second"])),
    ]);
    assert_eq!(
        &args(RunnerKind::Jest, &scope)[JEST.len()..],
        ["--runTestsByPath", "/p/broken.test.js", "/p/math.test.js"]
    );
    assert_eq!(
        &args(RunnerKind::Vitest, &scope)[VITEST.len()..],
        ["/p/broken.test.js", "/p/math.test.js"]
    );
}

#[test]
fn a_path_with_spaces_stays_one_argument() {
    let scope = Scope::File("/p/a b.test.js".into());
    let args = arguments(
        RunnerKind::Jest,
        &scope,
        Path::new("/tmp/a b.cjs"),
        Path::new("/tmp/a b.json"),
    );
    assert_eq!(
        args,
        [
            "--json",
            "--outputFile=/tmp/a b.json",
            "--testLocationInResults",
            "--reporters=/tmp/a b.cjs",
            "--runTestsByPath",
            "/p/a b.test.js",
        ]
    );
}
