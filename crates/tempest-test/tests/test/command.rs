use std::{ffi::OsString, path::Path};

use tempest_test::{
    DEBUG_TEST_TIMEOUT_MS, Runner, RunnerKind, Scope, arguments, debug_command, name_filter,
};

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

fn debug_fixture(kind: RunnerKind) -> (tempfile::TempDir, Runner, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("math.test.js");
    std::fs::write(&file, "").unwrap();
    let runner = Runner {
        kind,
        package_dir: root.path().to_owned(),
        bin: None,
    };
    (root, runner, file.canonicalize().unwrap())
}

fn install_debug_bin(dir: &Path, kind: RunnerKind, manifest: &str) -> std::path::PathBuf {
    let package = dir.join("node_modules").join(kind.name());
    std::fs::create_dir_all(package.join("bin")).unwrap();
    std::fs::write(package.join("package.json"), manifest).unwrap();
    let entry = package.join("bin/cli.js");
    std::fs::write(&entry, "").unwrap();
    entry.canonicalize().unwrap()
}

#[test]
fn vitest_debug_command_uses_the_bin_entry_and_disables_the_timeout() {
    let (root, runner, file) = debug_fixture(RunnerKind::Vitest);
    let entry = install_debug_bin(root.path(), runner.kind, r#"{"bin":"bin/cli.js"}"#);
    let (actual, args) = debug_command(
        root.path(),
        &runner,
        &file,
        None,
        &[names(&["math › add", "a (b|c)"])],
        &tempest_test::RunnerOptions::default(),
    )
    .unwrap();
    assert_eq!(actual, entry);
    assert_eq!(
        args,
        [
            "run",
            file.to_str().unwrap(),
            "-t",
            r"^math › add > a \(b\|c\)$",
            "--testTimeout=0"
        ]
    );
}

#[test]
fn jest_debug_command_runs_in_band_by_path_with_a_long_timeout() {
    let (root, runner, file) = debug_fixture(RunnerKind::Jest);
    let entry = install_debug_bin(
        root.path(),
        runner.kind,
        r#"{"bin":{"jest":"./bin/cli.js"}}"#,
    );
    let (actual, args) = debug_command(
        root.path(),
        &runner,
        &file,
        Some(1),
        &[names(&["math", "a (b|c)"]), names(&["math", "adds"])],
        &tempest_test::RunnerOptions::default(),
    )
    .unwrap();
    assert_eq!(actual, entry);
    assert_eq!(
        args,
        [
            "--runTestsByPath",
            file.to_str().unwrap(),
            "-t",
            r"^(math a \(b\|c\)|math adds)$",
            "-i",
            "--testTimeout=86400000"
        ]
    );
    assert_eq!(DEBUG_TEST_TIMEOUT_MS, 86_400_000);
}

#[test]
fn debug_command_reads_string_and_map_bin_fields() {
    let (root, runner, file) = debug_fixture(RunnerKind::Jest);
    for manifest in [
        r#"{"bin":"bin/cli.js"}"#,
        r#"{"bin":{"jest":"bin/cli.js"}}"#,
    ] {
        let entry = install_debug_bin(root.path(), runner.kind, manifest);
        assert_eq!(
            debug_command(
                root.path(),
                &runner,
                &file,
                None,
                &[],
                &tempest_test::RunnerOptions::default()
            )
            .unwrap()
            .0,
            entry
        );
    }
}

#[test]
fn debug_command_finds_a_hoisted_package() {
    let (root, mut runner, file) = debug_fixture(RunnerKind::Jest);
    let project = root.path().join("workspace");
    runner.package_dir = project.join("packages/app");
    std::fs::create_dir_all(&runner.package_dir).unwrap();
    let local_file = runner.package_dir.join(file.file_name().unwrap());
    std::fs::write(&local_file, "").unwrap();
    let manifest = r#"{"bin":{"jest":"bin/cli.js"}}"#;
    install_debug_bin(root.path(), runner.kind, manifest);
    assert!(
        debug_command(
            &project,
            &runner,
            &local_file,
            None,
            &[],
            &tempest_test::RunnerOptions::default()
        )
        .is_none()
    );
    let entry = install_debug_bin(&project, runner.kind, manifest);
    assert_eq!(
        debug_command(
            &project,
            &runner,
            &local_file,
            None,
            &[],
            &tempest_test::RunnerOptions::default()
        )
        .unwrap()
        .0,
        entry
    );
}

#[test]
fn debug_command_rejects_an_entry_symlink_outside_the_project() {
    let (root, runner, file) = debug_fixture(RunnerKind::Jest);
    let outside = tempfile::tempdir().unwrap();
    let outside_entry = outside.path().join("runner.js");
    std::fs::write(&outside_entry, "").unwrap();
    let entry = install_debug_bin(root.path(), runner.kind, r#"{"bin":"bin/cli.js"}"#);
    std::fs::remove_file(&entry).unwrap();
    std::os::unix::fs::symlink(outside_entry, entry).unwrap();
    assert!(
        debug_command(
            root.path(),
            &runner,
            &file,
            None,
            &[],
            &tempest_test::RunnerOptions::default()
        )
        .is_none()
    );
}

#[test]
fn debug_command_is_none_without_a_package_entry() {
    let (root, runner, file) = debug_fixture(RunnerKind::Vitest);
    assert!(
        debug_command(
            root.path(),
            &runner,
            &file,
            None,
            &[],
            &tempest_test::RunnerOptions::default()
        )
        .is_none()
    );
    install_debug_bin(
        root.path(),
        runner.kind,
        r#"{"bin":{"other":"bin/cli.js"}}"#,
    );
    assert!(
        debug_command(
            root.path(),
            &runner,
            &file,
            None,
            &[],
            &tempest_test::RunnerOptions::default()
        )
        .is_none()
    );
}

#[test]
fn debug_command_rejects_an_oversized_runner_manifest() {
    let (root, runner, file) = debug_fixture(RunnerKind::Jest);
    let manifest = format!(
        r#"{{"bin":"bin/cli.js","padding":"{}"}}"#,
        "x".repeat(1024 * 1024)
    );
    install_debug_bin(root.path(), runner.kind, &manifest);
    assert!(
        debug_command(
            root.path(),
            &runner,
            &file,
            None,
            &[],
            &tempest_test::RunnerOptions::default()
        )
        .is_none()
    );
}

#[test]
fn karma_and_cypress_have_no_debug_command() {
    for kind in [RunnerKind::Karma, RunnerKind::Cypress] {
        let (root, runner, file) = debug_fixture(kind);
        install_debug_bin(root.path(), runner.kind, r#"{"bin":"bin/cli.js"}"#);
        assert!(
            debug_command(
                root.path(),
                &runner,
                &file,
                None,
                &[],
                &tempest_test::RunnerOptions::default()
            )
            .is_none()
        );
    }
}

#[test]
fn mocha_debug_runs_its_bin_with_grep_and_no_timeout() {
    let (root, runner, file) = debug_fixture(RunnerKind::Mocha);
    let entry = install_debug_bin(
        root.path(),
        runner.kind,
        r#"{"bin":{"mocha":"bin/cli.js"}}"#,
    );
    let (actual, args) = debug_command(
        root.path(),
        &runner,
        &file,
        None,
        &[names(&["math", "adds"])],
        &tempest_test::RunnerOptions::default(),
    )
    .unwrap();
    assert_eq!(actual, entry);
    assert_eq!(
        args,
        [
            file.to_str().unwrap(),
            "--grep",
            "^math adds$",
            "--timeout",
            "0"
        ]
    );
}

fn playwright_debug_fixture() -> (
    tempfile::TempDir,
    Runner,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let (root, runner, file) = debug_fixture(RunnerKind::Playwright);
    let package = root.path().join("node_modules/@playwright/test");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("package.json"),
        r#"{"bin":{"playwright":"cli.js"}}"#,
    )
    .unwrap();
    let entry = package.join("cli.js");
    std::fs::write(&entry, "").unwrap();
    (root, runner, file, entry.canonicalize().unwrap())
}

#[test]
fn playwright_debug_runs_cli_test_with_one_worker_and_no_timeout() {
    let (root, runner, file, entry) = playwright_debug_fixture();
    let (actual, args) = debug_command(
        root.path(),
        &runner,
        &file,
        None,
        &[],
        &tempest_test::RunnerOptions::default(),
    )
    .unwrap();
    assert_eq!(actual, entry);
    assert_eq!(args[0], "test");
    assert_eq!(args[2..], ["--workers=1", "--timeout=0"]);
}

#[test]
fn playwright_debug_adds_the_selected_projects_and_headed() {
    let (root, runner, file, _) = playwright_debug_fixture();
    let options = tempest_test::RunnerOptions {
        headed: true,
        projects: names(&["Desktop Chrome", "webkit"]),
        ..Default::default()
    };
    let (_, args) = debug_command(root.path(), &runner, &file, None, &[], &options).unwrap();
    assert_eq!(
        args[2..],
        [
            "--workers=1",
            "--timeout=0",
            "--headed",
            "--project=Desktop Chrome",
            "--project=webkit"
        ]
    );
}

#[test]
fn playwright_debug_filters_by_a_space_joined_title() {
    let (root, runner, file, _) = playwright_debug_fixture();
    let chains = [
        names(&["auth", "login"]),
        names(&["auth", "logs out (admin)"]),
    ];
    let (_, args) = debug_command(
        root.path(),
        &runner,
        &file,
        None,
        &chains,
        &tempest_test::RunnerOptions::default(),
    )
    .unwrap();
    assert_eq!(
        args[2..4],
        ["-g", r"(^| )(auth login|auth logs out \(admin\))( @\S+)*$"]
    );
}

#[test]
fn playwright_debug_selects_the_test_call_instead_of_matching_title_suffixes() {
    let (root, runner, file, _) = playwright_debug_fixture();
    let selected = file.with_file_name("auth [draft].spec.ts");
    let source = "test.describe('group', () => {
  test('case', () => {});
});
test.describe('outer', () => {
  test.describe('group', () => {
    test('case', () => {});
  });
});
";
    std::fs::write(&selected, source).unwrap();
    let (_, args) = debug_command(
        root.path(),
        &runner,
        &selected,
        Some(2),
        &[names(&["group", "case"])],
        &tempest_test::RunnerOptions::default(),
    )
    .unwrap();
    assert_eq!(source.lines().nth(1), Some("  test('case', () => {});"));
    assert!(
        args[1]
            .to_str()
            .unwrap()
            .ends_with(r"/auth \[draft\]\.spec\.ts:2"),
        "{args:?}"
    );
    assert_eq!(args[2..4], ["-g", r"(^| )(group case)( @\S+)*$"]);
}

#[test]
fn playwright_debug_uses_the_selected_parameter_title_at_a_shared_line() {
    let (root, runner, file, _) = playwright_debug_fixture();
    std::fs::write(
        &file,
        "for (const n of [1, 2]) test(`case ${n}`, () => {});\n",
    )
    .unwrap();
    let (_, args) = debug_command(
        root.path(),
        &runner,
        &file,
        Some(1),
        &[names(&["case 2"])],
        &tempest_test::RunnerOptions::default(),
    )
    .unwrap();
    assert!(args[1].to_str().unwrap().ends_with(":1"));
    assert_eq!(args[2..4], ["-g", r"(^| )(case 2)( @\S+)*$"]);
}

#[test]
fn playwright_debug_keeps_the_selected_title_when_the_line_is_stale() {
    let (root, runner, file, _) = playwright_debug_fixture();
    std::fs::write(
        &file,
        "test('replacement', () => {});\ntest('selected', () => {});\n",
    )
    .unwrap();
    let (_, args) = debug_command(
        root.path(),
        &runner,
        &file,
        Some(1),
        &[names(&["selected"])],
        &tempest_test::RunnerOptions::default(),
    )
    .unwrap();
    assert!(args[1].to_str().unwrap().ends_with(":1"));
    assert_eq!(args[2..4], ["-g", r"(^| )(selected)( @\S+)*$"]);
}

#[test]
fn a_playwright_file_path_is_regex_escaped() {
    let (root, runner, file, _) = playwright_debug_fixture();
    let selected = file.with_file_name("auth [draft].spec.ts");
    std::fs::rename(file, &selected).unwrap();
    let (_, args) = debug_command(
        root.path(),
        &runner,
        &selected,
        None,
        &[],
        &tempest_test::RunnerOptions::default(),
    )
    .unwrap();
    assert!(
        args[1]
            .to_str()
            .unwrap()
            .ends_with(r"/auth \[draft\]\.spec\.ts")
    );
}

#[test]
fn empty_chains_debug_the_whole_file() {
    let (root, runner, file) = debug_fixture(RunnerKind::Jest);
    install_debug_bin(root.path(), runner.kind, r#"{"bin":"bin/cli.js"}"#);
    let (_, args) = debug_command(
        root.path(),
        &runner,
        &file,
        None,
        &[],
        &tempest_test::RunnerOptions::default(),
    )
    .unwrap();
    assert_eq!(
        args,
        [
            "--runTestsByPath",
            file.to_str().unwrap(),
            "-i",
            "--testTimeout=86400000"
        ]
    );
}
