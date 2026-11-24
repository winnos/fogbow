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
    let [args] = invocations(kind, scope).try_into().expect("one invocation");
    args
}

fn invocations(kind: RunnerKind, scope: &Scope) -> Vec<Vec<OsString>> {
    arguments(
        kind,
        scope,
        Path::new("/tmp/reporter"),
        Path::new("/tmp/result.json"),
        None,
    )
}

fn names(chain: &[&str]) -> Vec<String> {
    chain.iter().map(|name| (*name).into()).collect()
}

#[test]
fn karma_always_starts_the_temp_config_with_one_invocation() {
    let file = "/p/math.test.js".into();
    for scope in [
        Scope::All,
        Scope::File(file),
        Scope::Test {
            file: "/p/math.test.js".into(),
            names: names(&["math", "passed"]),
        },
        Scope::Failed(vec![
            ("/p/math.test.js".into(), names(&["math", "failed"])),
            ("/p/other.test.js".into(), names(&["other", "failed"])),
        ]),
    ] {
        assert_eq!(
            args(RunnerKind::Karma, &scope),
            [
                "start",
                "/tmp/karma.conf.cjs",
                "--single-run",
                "--no-auto-watch"
            ]
        );
    }
    assert_eq!(
        name_filter(RunnerKind::Karma, &[names(&["math", "passed"])]),
        "^math passed$"
    );
}

#[test]
fn cypress_runs_headlessly_and_selects_files_without_a_name_filter() {
    let base = ["run", "--e2e", "--reporter", "/tmp/reporter"];
    let selected = [
        "run",
        "--e2e",
        "--reporter",
        "/tmp/reporter",
        "--spec",
        "/p/page.cy.js",
    ];
    assert_eq!(args(RunnerKind::Cypress, &Scope::All), base);
    assert_eq!(
        args(RunnerKind::Cypress, &Scope::File("/p/page.cy.js".into())),
        selected
    );
    assert_eq!(
        args(
            RunnerKind::Cypress,
            &Scope::Test {
                file: "/p/page.cy.js".into(),
                names: names(&["page", "first"]),
            }
        ),
        selected
    );
    let failed = invocations(
        RunnerKind::Cypress,
        &Scope::Failed(vec![
            ("/p/page.cy.js".into(), names(&["page", "first"])),
            ("/p/other.cy.js".into(), names(&["other"])),
            ("/p/page.cy.js".into(), names(&["page", "second"])),
        ]),
    );
    assert_eq!(failed.len(), 2);
    assert_eq!(failed[0], selected);
    assert_eq!(
        failed[1],
        [
            "run",
            "--e2e",
            "--reporter",
            "/tmp/reporter",
            "--spec",
            "/p/other.cy.js"
        ]
    );
    assert_eq!(
        name_filter(RunnerKind::Cypress, &[names(&["page", "first"])]),
        "^page first$"
    );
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
fn failed_groups_and_alternates_names_per_file() {
    let scope = Scope::Failed(vec![
        ("/p/b.test.js".into(), names(&["math", "first"])),
        ("/p/a.test.js".into(), names(&["math", "first"])),
        ("/p/b.test.js".into(), names(&["math", "second"])),
    ]);
    let [b, a] = invocations(RunnerKind::Jest, &scope)
        .try_into()
        .expect("two invocations");
    assert_eq!(
        &b[JEST.len()..],
        [
            "--runTestsByPath",
            "/p/b.test.js",
            "-t",
            "^(math first|math second)$"
        ]
    );
    assert_eq!(
        &a[JEST.len()..],
        ["--runTestsByPath", "/p/a.test.js", "-t", "^math first$"]
    );

    let [b, a] = invocations(RunnerKind::Vitest, &scope)
        .try_into()
        .expect("two invocations");
    assert_eq!(
        &b[VITEST.len()..],
        ["/p/b.test.js", "-t", "^(math > first|math > second)$"]
    );
    assert_eq!(&a[VITEST.len()..], ["/p/a.test.js", "-t", "^math > first$"]);
}

#[test]
fn failed_omits_the_name_filter_only_for_whole_file_failures() {
    let scope = Scope::Failed(vec![
        ("/p/broken.test.js".into(), Vec::new()),
        ("/p/math.test.js".into(), names(&["math", "second"])),
    ]);
    let [broken, math] = invocations(RunnerKind::Jest, &scope)
        .try_into()
        .expect("two invocations");
    assert_eq!(
        &broken[JEST.len()..],
        ["--runTestsByPath", "/p/broken.test.js"]
    );
    assert_eq!(
        &math[JEST.len()..],
        ["--runTestsByPath", "/p/math.test.js", "-t", "^math second$"]
    );

    let [broken, math] = invocations(RunnerKind::Vitest, &scope)
        .try_into()
        .expect("two invocations");
    assert_eq!(&broken[VITEST.len()..], ["/p/broken.test.js"]);
    assert_eq!(
        &math[VITEST.len()..],
        ["/p/math.test.js", "-t", "^math > second$"]
    );
}

#[test]
fn a_path_with_spaces_stays_one_argument() {
    let scope = Scope::File("/p/a b.test.js".into());
    let [args] = arguments(
        RunnerKind::Jest,
        &scope,
        Path::new("/tmp/a b.cjs"),
        Path::new("/tmp/a b.json"),
        None,
    )
    .try_into()
    .expect("one invocation");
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

#[test]
fn mocha_arguments_use_the_custom_reporter_and_anchored_title() {
    let kind = RunnerKind::Mocha;
    let file = "/p/example.test.js";
    let selected = names(&["math", "passes (exactly)"]);
    assert_eq!(args(kind, &Scope::All), ["--reporter", "/tmp/reporter"]);
    assert_eq!(
        args(kind, &Scope::File(file.into())),
        ["--reporter", "/tmp/reporter", file]
    );
    assert_eq!(
        args(
            kind,
            &Scope::Test {
                file: file.into(),
                names: selected.clone()
            }
        ),
        [
            "--reporter",
            "/tmp/reporter",
            file,
            "--grep",
            r"^math passes \(exactly\)$"
        ]
    );
    let failed = Scope::Failed(vec![
        (file.into(), selected),
        (file.into(), names(&["another"])),
        ("/p/other.js".into(), Vec::new()),
    ]);
    let [first, second] = invocations(kind, &failed).try_into().expect("two files");
    assert_eq!(
        first,
        [
            "--reporter",
            "/tmp/reporter",
            file,
            "--grep",
            r"^(math passes \(exactly\)|another)$"
        ]
    );
    assert_eq!(second, ["--reporter", "/tmp/reporter", "/p/other.js"]);
}

#[test]
fn playwright_arguments_use_a_test_list_only_for_scoped_runs() {
    let kind = RunnerKind::Playwright;
    let all = ["test", "--reporter=/tmp/reporter"];
    let scoped = [
        "test",
        "--reporter=/tmp/reporter",
        "--test-list=/tmp/result.test-list",
    ];
    let file = "/p/tests/example.spec.ts";
    assert_eq!(args(kind, &Scope::All), all);
    assert_eq!(args(kind, &Scope::File(file.into())), scoped);
    assert_eq!(
        args(
            kind,
            &Scope::Test {
                file: file.into(),
                names: names(&["suite", "some test"])
            }
        ),
        scoped
    );
    assert_eq!(
        invocations(
            kind,
            &Scope::Failed(vec![
                (file.into(), names(&["one"])),
                ("/p/other.spec.ts".into(), Vec::new()),
            ])
        ),
        [scoped, scoped]
    );
}

#[test]
fn coverage_arguments_append_only_the_selected_runners_flags() {
    let parameters = |kind| {
        arguments(
            kind,
            &Scope::All,
            Path::new("/tmp/reporter"),
            Path::new("/tmp/result.json"),
            Some(Path::new("/tmp/coverage dir")),
        )
        .remove(0)
    };
    assert_eq!(
        parameters(RunnerKind::Jest),
        [
            JEST.as_slice(),
            &[
                "--coverage",
                "--coverageReporters=json",
                "--coverageDirectory=/tmp/coverage dir"
            ]
        ]
        .concat()
    );
    assert_eq!(
        parameters(RunnerKind::Vitest),
        [
            VITEST.as_slice(),
            &[
                "--coverage.enabled=true",
                "--coverage.reporter=json",
                "--coverage.reportsDirectory=/tmp/coverage dir",
                "--coverage.reportOnFailure=true"
            ]
        ]
        .concat()
    );
}
