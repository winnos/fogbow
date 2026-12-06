use std::{
    env,
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tempest_project::TrustStore;
use tempest_test::{
    Coverage, NodeKind, PlaywrightFailureGroup, RunnerKind, RunnerOptions, Scope, Status,
    TestError, TestEvent, TestNode, TestRequest, TestRun, TestTree, playwright_projects, run,
};

const TIMEOUT: Duration = Duration::from_secs(8);

const RUNNER: &str = r#"#!/bin/sh
set -eu
scratch=$(cd "$(dirname "$0")/../../../.." && pwd -P)
for arg do
    if [ "$arg" = --list ]; then
        printf 'list\n' >> "$scratch/preflights"
        if [ -f "$scratch/preflight-wait" ]; then
            while [ ! -f "$scratch/gate" ]; do /bin/sleep 0.02; done
        fi
        test -f "$scratch/playwright-root" || exit 2
        printf '%s%s\n' "$TEMPEST_TEST_MARKER" "$(cat "$scratch/playwright-root")"
        if [ -f "$scratch/playwright-projects" ]; then
            printf '%s%s\n' "$TEMPEST_TEST_MARKER" "$(cat "$scratch/playwright-projects")"
        fi
        if [ -p "$scratch/preflight-started" ]; then
            printf '%s\n' "$$" > "$scratch/preflight-started"
            kill -STOP "$$"
        fi
        exit 0
    fi
done
printf '%s\n' "$@" > "$scratch/args"
pwd -P > "$scratch/cwd"
printf '%s' "$PATH" > "$scratch/path"
output=${TEMPEST_TEST_REPORT:-}
for arg do
    case "$arg" in
        --outputFile=*|--outputFile.json=*) output=${arg#*=} ;;
        --reporters=*|--reporter=*.mjs) test -f "${arg#*=}" ;;
        --test-list=*) cat "${arg#*=}" > "$scratch/test-list" ;;
    esac
done
if [ -f "$scratch/records" ]; then
    while IFS= read -r record; do
        printf '%s%s\n' "$TEMPEST_TEST_MARKER" "$record"
    done < "$scratch/records"
fi
if [ -f "$scratch/body" ]; then
    . "$scratch/body"
fi
if [ -f "$scratch/report" ]; then
    cat "$scratch/report" > "$output"
fi
exit 0
"#;

const WAIT_FOR_GATE: &str = "while [ ! -f \"$scratch/gate\" ]; do /bin/sleep 0.02; done\n";

const KARMA_RUNNER: &str = r#"set -eu
scratch=$(cd "$(dirname "$0")/../../../.." && pwd -P)
echo "$$" > "$scratch/karma.pid"
printf '%s\n' "$TEMPEST_KARMA_CONFIG" >> "$scratch/karma.config"
printf '%s' "${TEMPEST_KARMA_GREP:-}" > "$scratch/karma.grep"
test "$1" = start && test -f "$2" && test -f "${2%/*}/karma-reporter.cjs"
if [ -n "${TEMPEST_KARMA_COVERAGE:-}" ]; then
    test -d "$TEMPEST_KARMA_COVERAGE"
    printf '%s' "$TEMPEST_KARMA_COVERAGE" > "$scratch/karma.coverage"
    printf '%s' "$2" > "$scratch/karma.wrapper"
fi
if [ -f "$scratch/records" ]; then
    while IFS= read -r record; do
        printf '%s%s\n' "$TEMPEST_TEST_MARKER" "$record"
    done < "$scratch/records"
fi
if [ -f "$scratch/body" ]; then
    . "$scratch/body"
fi
"#;

const CYPRESS_RUNNER: &str = r#"set -eu
scratch=$(cd "$(dirname "$0")/../../../.." && pwd -P)
test "$1" = run && test "$3" = --reporter && test -f "$4"
test "${4##*/}" = cypress-reporter.cjs
case "$#" in
    4) ;;
    6) test "$5" = --spec ;;
    *) exit 1 ;;
esac
printf '%s\n' "$2" "${6:-}" >> "$scratch/cypress.args"
echo "$$" >> "$scratch/cypress.pids"
if [ -f "$scratch/records" ]; then
    while IFS= read -r record; do
        printf '%s%s\n' "$TEMPEST_TEST_MARKER" "$record"
    done < "$scratch/records"
fi
if [ -f "$scratch/body" ]; then
    . "$scratch/body"
fi
if [ -f "$scratch/report" ]; then
    cat "$scratch/report" > "$TEMPEST_TEST_REPORT"
else
    printf '{"testResults":[]}' > "$TEMPEST_TEST_REPORT"
fi
"#;

pub(super) struct Fixture {
    _temporary: tempfile::TempDir,
    pub(super) scratch: PathBuf,
    project: PathBuf,
    pub(super) package: PathBuf,
    pub(super) file: PathBuf,
    bin: PathBuf,
    path: OsString,
    trust: TrustStore,
}

impl Fixture {
    pub(super) fn cypress() -> Self {
        let mut fixture = Self::new();
        fixture.approve();
        fs::write(
            fixture.package.join("package.json"),
            r#"{"devDependencies":{"cypress":"14.5.4"}}"#,
        )
        .unwrap();
        let shims = fixture.bin.parent().unwrap();
        fs::write(shims.join("tool.sh"), CYPRESS_RUNNER).unwrap();
        symlink(tool_wrapper(), shims.join("cypress")).unwrap();
        fixture
    }

    pub(super) fn karma() -> Self {
        let mut fixture = Self::new();
        fixture.approve();
        fs::write(
            fixture.package.join("package.json"),
            r#"{"devDependencies":{"karma":"6.4.4"}}"#,
        )
        .unwrap();
        let shims = fixture.bin.parent().unwrap();
        fs::write(shims.join("tool.sh"), KARMA_RUNNER).unwrap();
        symlink(tool_wrapper(), shims.join("karma")).unwrap();
        fixture
    }

    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let scratch = temporary.path().canonicalize().unwrap();
        let project = scratch.join("project");
        let package = project.join("member");
        let file = package.join("math.test.js");
        let shims = package.join("node_modules/.bin");
        let tools = scratch.join("bin");
        fs::create_dir_all(&shims).unwrap();
        fs::create_dir(&tools).unwrap();
        fs::write(
            package.join("package.json"),
            r#"{"devDependencies":{"jest":"30"}}"#,
        )
        .unwrap();
        fs::write(&file, "test('selected', () => {});").unwrap();
        let bin = shims.join("jest");
        executable(&bin, RUNNER);
        executable(&tools.join("node"), "#!/bin/sh\nexit 0\n");
        let path =
            env::join_paths([tools.as_path(), Path::new("/bin"), Path::new("/usr/bin")]).unwrap();
        let trust = TrustStore::load(scratch.join("support"));
        Self {
            _temporary: temporary,
            scratch,
            project,
            package,
            file,
            bin,
            path,
            trust,
        }
    }

    fn approve(&mut self) {
        self.trust.trust(&self.project).unwrap();
    }

    fn request(&self, scope: Scope) -> TestRequest<'_> {
        TestRequest {
            project_root: &self.project,
            package_dir: &self.package,
            scope,
            runner: None,
            coverage: false,
            options: Default::default(),
            invocation_events: false,
            path_env: &self.path,
        }
    }

    pub(super) fn start(&self, scope: Scope) -> TestRun {
        self.run(scope).unwrap()
    }

    pub(super) fn run(&self, scope: Scope) -> Result<TestRun, TestError> {
        run(&self.request(scope), &self.trust)
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        fs::write(self.scratch.join(name), text).unwrap();
    }

    pub(super) fn read(&self, name: &str) -> String {
        fs::read_to_string(self.scratch.join(name)).unwrap()
    }

    pub(super) fn records(&self, records: &[Value]) {
        let mut lines = String::new();
        for record in records {
            lines.push_str(&record.to_string());
            lines.push('\n');
        }
        self.write("records", lines);
    }

    fn report(&self, files: &[Value]) {
        self.write("report", json!({ "testResults": files }).to_string());
    }

    pub(super) fn assert_karma_exited(&self) {
        let pid = self.read("karma.pid").trim().parse().unwrap();
        assert!(!pid_exists(pid), "Karma process {pid} survived");
    }

    pub(super) fn assert_cypress_exited(&self) {
        for pid in self.read("cypress.pids").lines() {
            assert!(
                !pid_exists(pid.parse().unwrap()),
                "Cypress process {pid} survived"
            );
        }
    }
}

fn tool_wrapper() -> PathBuf {
    static WRAPPER_DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let dir = WRAPPER_DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("tool");
        executable(
            &wrapper,
            "#!/bin/sh\nexec /bin/sh \"$(/usr/bin/dirname \"$0\")/tool.sh\" \"$@\"\n",
        );
        fs::write(dir.path().join("tool.sh"), "exit 0\n").unwrap();
        assert!(Command::new(wrapper).status().unwrap().success());
        dir
    });
    dir.path().join("tool")
}

fn executable(path: &Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn report_file(path: &Path, status: &str, tests: &[(&str, &str)]) -> Value {
    let tests: Vec<_> = tests
        .iter()
        .map(|(title, status)| {
            json!({
                "title": title, "status": status, "location": { "line": 4, "column": 1 },
            })
        })
        .collect();
    json!({ "name": path, "status": status, "assertionResults": tests })
}

fn result_record(path: &Path, name: &str) -> Value {
    json!({ "event": "result", "file": path, "names": [name], "status": "passed", "line": 4, "messages": [] })
}

pub(super) fn until_completed(run: &TestRun) -> Vec<TestEvent> {
    let mut events = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let event = run
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|error| panic!("Expected Completed: {error}. Events: {events:?}"));
        let completed = matches!(event, TestEvent::Completed { .. });
        events.push(event);
        if completed {
            return events;
        }
    }
}

#[test]
fn refuses_an_untrusted_project() {
    let fixture = Fixture::new();
    let result = run(&fixture.request(Scope::All), &fixture.trust);
    if let Ok(running) = &result {
        until_completed(running);
    }
    assert!(!fixture.scratch.join("args").exists());
    assert!(matches!(result, Err(TestError::Untrusted)));
}

#[test]
fn refuses_after_revocation_while_a_stale_store_still_approves() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(fixture.trust.directory().join("trust.json"), "[]").unwrap();
    assert!(fixture.trust.is_trusted(&fixture.project));
    let result = run(&fixture.request(Scope::All), &fixture.trust);
    if let Ok(running) = &result {
        until_completed(running);
    }
    assert!(!fixture.scratch.join("args").exists());
    assert!(matches!(result, Err(TestError::Untrusted)));
}

#[test]
fn reports_a_project_without_a_runner() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::remove_file(fixture.package.join("package.json")).unwrap();
    fs::remove_file(&fixture.bin).unwrap();
    assert!(matches!(
        run(&fixture.request(Scope::All), &fixture.trust),
        Err(TestError::NoRunner)
    ));
}

#[test]
fn reports_a_declared_runner_that_is_not_installed() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::remove_file(&fixture.bin).unwrap();
    assert!(matches!(
        run(&fixture.request(Scope::All), &fixture.trust),
        Err(TestError::RunnerNotInstalled(RunnerKind::Jest))
    ));
}

#[test]
fn run_can_select_each_declared_runner() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(
        fixture.package.join("package.json"),
        r#"{"devDependencies":{"jest":"30","vitest":"5"}}"#,
    )
    .unwrap();
    executable(&fixture.bin.with_file_name("vitest"), RUNNER);
    for (runner, first_arg) in [(RunnerKind::Jest, "--json"), (RunnerKind::Vitest, "run")] {
        let request = TestRequest {
            runner: Some(runner),
            ..fixture.request(Scope::All)
        };
        let running = run(&request, &fixture.trust).unwrap();
        assert!(matches!(
            until_completed(&running).last(),
            Some(TestEvent::Completed { code: Some(0), .. })
        ));
        assert_eq!(fixture.read("args").lines().next(), Some(first_arg));
    }
}

#[test]
fn run_rejects_a_runner_the_package_does_not_offer() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let request = TestRequest {
        runner: Some(RunnerKind::Vitest),
        ..fixture.request(Scope::All)
    };
    assert!(matches!(
        run(&request, &fixture.trust),
        Err(TestError::NoRunner)
    ));
    assert!(!fixture.scratch.join("args").exists());
}

#[test]
fn playwright_selection_writes_file_and_test_lists_and_uses_an_exact_fallback() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(
        fixture.package.join("package.json"),
        r#"{"devDependencies":{"@playwright/test":"1.65.0","vitest":"5"}}"#,
    )
    .unwrap();
    executable(&fixture.bin.with_file_name("playwright"), RUNNER);
    fixture.write(
        "playwright-root",
        json!({"event": "root", "path": fixture.package}).to_string(),
    );
    let file = fixture.file.clone();
    let run_selected = |scope| {
        let request = TestRequest {
            runner: Some(RunnerKind::Playwright),
            ..fixture.request(scope)
        };
        let run = run(&request, &fixture.trust).unwrap();
        until_completed(&run)
    };
    let check = |scope, contents| {
        let events = run_selected(scope);
        assert!(matches!(
            events.last(),
            Some(TestEvent::Completed { code: Some(0), .. })
        ));
        assert!(fixture.read("args").starts_with("test\n"));
        assert_eq!(fixture.read("test-list"), contents);
    };
    check(Scope::File(file.clone()), "math.test.js\n");
    check(
        Scope::Test {
            file: file.clone(),
            names: vec!["suite".into(), "exact".into()],
        },
        "math.test.js › suite › exact\n",
    );
    check(
        Scope::Failed(vec![
            (file.clone(), vec!["one".into()]),
            (file.clone(), vec!["two > three".into()]),
        ]),
        "math.test.js › one\nmath.test.js › two > three\n",
    );
    for name in ["literal › delimiter", "line\nbreak", " trailing "] {
        check(
            Scope::Test {
                file: file.clone(),
                names: vec![name.into()],
            },
            "math.test.js\n",
        );
    }
    fixture.write(
        "playwright-root",
        json!({"event": "root", "path": fixture.project}).to_string(),
    );
    check(Scope::File(file.clone()), "member/math.test.js\n");
    assert_eq!(fixture.read("preflights").lines().count(), 7);
    fs::remove_file(fixture.scratch.join("playwright-root")).unwrap();
    fixture.records(&[
        result_record(&file, "selected"),
        result_record(&file, "other"),
    ]);
    let events = run_selected(Scope::Test {
        file: file.clone(),
        names: vec!["selected".into()],
    });
    let args = fixture.read("args");
    assert!(!args.contains("--test-list=") && !args.contains("--grep"));
    assert!(
        args.lines()
            .last()
            .unwrap()
            .ends_with(r"/math\.test\.js$(?![\s\S])/")
    );
    let results: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TestEvent::Finished { test, .. } => Some(test.names.as_slice()),
            _ => None,
        })
        .collect();
    assert_eq!(results, [vec!["selected".to_owned()]]);
    let other = fixture.project.join("different-root");
    fs::create_dir(&other).unwrap();
    fixture.write(
        "playwright-root",
        json!({"event": "root", "path": other}).to_string(),
    );
    run_selected(Scope::File(file));
    let outside_args = fixture.read("args");
    assert!(!outside_args.contains("--test-list=") && !outside_args.contains("--grep"));
    assert_eq!(outside_args.lines().last(), args.lines().last());

    let preflights = fixture.read("preflights");
    run_selected(Scope::All);
    assert_eq!(fixture.read("preflights"), preflights);
    assert_eq!(fixture.read("args").lines().count(), 2);
}

#[test]
fn cancelling_playwright_preflight_prevents_the_test_process() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(
        fixture.package.join("package.json"),
        r#"{"devDependencies":{"@playwright/test":"1.65.0"}}"#,
    )
    .unwrap();
    executable(&fixture.bin.with_file_name("playwright"), RUNNER);
    fixture.write("preflight-wait", "");
    let running = fixture.start(Scope::File(fixture.file.clone()));
    let deadline = Instant::now() + TIMEOUT;
    while !fixture.scratch.join("preflights").exists() {
        assert!(Instant::now() < deadline, "preflight did not start");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(running.killer().kill());
    let events = until_completed(&running);
    assert!(matches!(
        events.last(),
        Some(TestEvent::Completed {
            report: None,
            code: None,
            signal: Some(_),
        })
    ));
    assert!(!fixture.scratch.join("args").exists());
}

fn playwright_stub_fixture() -> Fixture {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(
        fixture.package.join("package.json"),
        r#"{"devDependencies":{"@playwright/test":"1.65.0"}}"#,
    )
    .unwrap();
    executable(&fixture.bin.with_file_name("playwright"), RUNNER);
    fixture.write(
        "playwright-root",
        json!({"event": "root", "path": fixture.package}).to_string(),
    );
    fixture
}

fn assert_playwright_failed_file_fallback(list_exit: i32, project: &str) {
    let fixture = playwright_stub_fixture();
    let runner = RUNNER
        .replace(
            r#"test -f "$scratch/playwright-root" || exit 2"#,
            &format!("exit {list_exit}"),
        )
        .replace(
            r#"printf '%s\n' "$@" > "$scratch/args""#,
            r#"printf '%s\n' "$@" >> "$scratch/args""#,
        );
    executable(&fixture.bin.with_file_name("playwright"), &runner);
    let events =
        until_completed(
            &fixture.start(Scope::PlaywrightFailed(vec![PlaywrightFailureGroup {
                projects: vec![project.into()],
                tests: vec![(fixture.file.clone(), vec!["selected".into()])],
            }])),
        );
    assert!(
        matches!(
            events.last(),
            Some(TestEvent::Completed { code: Some(0), .. })
        ),
        "{events:?}"
    );
    let args = fixture.read("args");
    assert_eq!(
        args.lines().filter(|arg| *arg == "test").count(),
        1,
        "{args}"
    );
    let projects: Vec<_> = args
        .lines()
        .filter(|arg| arg.starts_with("--project="))
        .collect();
    assert_eq!(
        projects,
        if project.is_empty() {
            vec![]
        } else {
            vec![format!("--project={project}")]
        }
    );
    assert_eq!(fixture.read("preflights"), "list\n");
    assert!(
        args.lines().any(|arg| arg.starts_with("/^")
            && arg.ends_with(&format!(
                "{}$(?![\\s\\S])/",
                fixture
                    .file
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .replace('.', "\\.")
            ))),
        "{args}"
    );
    assert!(!args.contains("--test-list="), "{args}");
}

#[test]
fn failed_playwright_listing_reruns_the_file_in_its_failing_project() {
    assert_playwright_failed_file_fallback(1, "firefox");
}

#[test]
fn config_free_playwright_reruns_the_unnamed_project_without_a_flag() {
    assert_playwright_failed_file_fallback(0, "");
}

#[test]
fn a_playwright_run_reports_projects_and_attachments() {
    let fixture = playwright_stub_fixture();
    let attachment = fixture.package.join("trace.zip");
    fs::write(&attachment, "").unwrap();
    let attachments =
        json!([{"name": "trace", "contentType": "application/zip", "path": "trace.zip"}]);
    let projects = json!({"event": "projects", "names": ["chromium", "webkit"]});
    let chromium = json!({
        "event": "result", "file": fixture.file, "names": ["selected"], "status": "failed", "line": 1,
        "messages": ["[chromium] failed"], "project": "chromium", "duration": 12, "attachments": attachments,
    });
    let webkit = json!({
        "event": "result", "file": fixture.file, "names": ["selected"], "status": "passed",
        "messages": [], "project": "webkit", "duration": 4,
    });
    fixture.records(&[projects, chromium, webkit]);
    fixture.report(&[json!({
        "name": fixture.file, "status": "failed", "assertionResults": [
            {"title": "selected", "status": "failed", "project": "chromium", "duration": 12, "failureMessages": ["[chromium] failed"], "attachments": attachments},
            {"title": "selected", "status": "passed", "project": "webkit", "duration": 4},
        ],
    })]);
    let run = fixture.start(Scope::All);
    let events = until_completed(&run);
    assert_eq!(
        events[0],
        TestEvent::Projects(vec!["chromium".into(), "webkit".into()])
    );
    let TestEvent::Finished { test, .. } = &events[1] else {
        panic!("expected a streamed result: {events:?}");
    };
    assert_eq!(test.projects[0].attachments[0].path, attachment);
    let Some(TestEvent::Completed {
        report: Some(report),
        ..
    }) = events.last()
    else {
        panic!("expected a completed report: {events:?}");
    };
    let [test] = report.files[0].tests.as_slice() else {
        panic!("expected one test key: {report:?}");
    };
    assert_eq!(test.projects.len(), 2);
    assert_eq!(test.projects[0].attachments[0].path, attachment);
    assert_eq!(test.projects[0].failures[0].message, "failed");
    assert_eq!(test.status, Status::Failed);
    assert_eq!(test.duration_ms, Some(16));
}

#[test]
fn an_attachment_outside_the_project_is_dropped() {
    let fixture = playwright_stub_fixture();
    let outside = fixture.scratch.join("outside.png");
    fs::write(&outside, "").unwrap();
    symlink(&outside, fixture.package.join("aliased.png")).unwrap();
    let attachments = json!([
        {"name": "absolute", "contentType": "image/png", "path": outside},
        {"name": "symlink", "contentType": "image/png", "path": "aliased.png"},
    ]);
    fixture.records(&[json!({
        "event": "result", "file": fixture.file, "names": ["selected"], "status": "passed",
        "messages": [], "project": "chromium", "attachments": attachments,
    })]);
    fixture.report(&[json!({
        "name": fixture.file, "status": "passed", "assertionResults": [
            {"title": "selected", "status": "passed", "project": "chromium", "attachments": attachments},
        ],
    })]);
    let events = until_completed(&fixture.start(Scope::All));
    let [
        TestEvent::Finished { test, .. },
        TestEvent::Completed {
            report: Some(report),
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected a streamed and final result: {events:?}");
    };
    assert!(test.projects[0].attachments.is_empty());
    assert!(report.files[0].tests[0].projects[0].attachments.is_empty());
}

#[test]
fn playwright_options_add_headed_and_project_flags() {
    let fixture = playwright_stub_fixture();
    let request = TestRequest {
        options: RunnerOptions {
            headed: true,
            projects: vec!["Desktop Chrome".into(), "webkit".into()],
            ..Default::default()
        },
        ..fixture.request(Scope::File(fixture.file.clone()))
    };
    until_completed(&run(&request, &fixture.trust).unwrap());
    let args = fixture.read("args");
    let flags: Vec<_> = args
        .lines()
        .filter(|arg| *arg == "--headed" || arg.starts_with("--project="))
        .collect();
    assert_eq!(
        flags,
        ["--headed", "--project=Desktop Chrome", "--project=webkit"]
    );
}

#[test]
fn default_options_add_no_flags() {
    let fixture = playwright_stub_fixture();
    until_completed(&fixture.start(Scope::All));
    let args = fixture.read("args");
    assert!(
        !args
            .lines()
            .any(|arg| arg == "--headed" || arg.starts_with("--project="))
    );
}

#[test]
fn the_list_preflight_returns_project_names() {
    let fixture = playwright_stub_fixture();
    fixture.write(
        "playwright-projects",
        json!({"event": "projects", "names": ["Desktop Chrome", "webkit"]}).to_string(),
    );
    let result = playwright_projects(
        &fixture.request(Scope::All),
        &fixture.trust,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(result, ["Desktop Chrome", "webkit"]);
    assert_eq!(fixture.read("preflights"), "list\n");
    assert!(!fixture.scratch.join("args").exists());
}

#[test]
fn the_list_preflight_does_not_start_in_an_untrusted_project() {
    let fixture = playwright_stub_fixture();
    let untrusted = TrustStore::load(fixture.scratch.join("untrusted"));
    assert!(matches!(
        playwright_projects(
            &fixture.request(Scope::All),
            &untrusted,
            &AtomicBool::new(false)
        ),
        Err(TestError::Untrusted)
    ));
    assert!(!fixture.scratch.join("preflights").exists());
}

#[test]
fn the_list_preflight_is_cancellable() {
    let fixture = playwright_stub_fixture();
    let fifo_path = fixture.scratch.join("preflight-started");
    assert!(
        Command::new("/usr/bin/mkfifo")
            .arg(&fifo_path)
            .status()
            .unwrap()
            .success()
    );
    let mut fifo = fs::File::options()
        .read(true)
        .write(true)
        .open(fifo_path)
        .unwrap();
    let mut reader = BufReader::new(fifo.try_clone().unwrap());
    let (ready, started) = mpsc::channel();
    let cancelled = AtomicBool::new(false);
    thread::scope(|threads| {
        threads.spawn(move || {
            let mut pid = String::new();
            reader.read_line(&mut pid).unwrap();
            let _ = ready.send(pid);
        });
        let list = threads.spawn(|| {
            playwright_projects(&fixture.request(Scope::All), &fixture.trust, &cancelled)
        });
        let pid = started.recv_timeout(TIMEOUT);
        cancelled.store(true, Ordering::Release);
        if pid.is_err() {
            // Let the readiness reader exit even when the stub fails to start.
            writeln!(fifo).unwrap();
        }
        let result = list.join().unwrap();
        let pid = pid
            .expect("the Playwright list process did not start")
            .trim()
            .parse()
            .unwrap();
        assert!(
            matches!(result, Err(TestError::Process(tempest_process::ProcessError::Io(ref error))) if error.kind() == std::io::ErrorKind::Interrupted),
            "{result:?}"
        );
        assert!(
            !pid_exists(pid),
            "Playwright list process {pid} survived cancellation"
        );
        assert!(!fixture.scratch.join("args").exists());
    });
}

#[test]
fn missing_coverage_is_incomplete_and_keeps_the_test_report() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.report(&[report_file(
        &fixture.file,
        "passed",
        &[("selected", "passed")],
    )]);
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::All)
    };
    let run = run(&request, &fixture.trust).unwrap();
    let events = until_completed(&run);
    assert!(matches!(
        events.as_slice(),
        [TestEvent::Coverage(Coverage { files, complete: false }), TestEvent::Completed { report: Some(report), code: Some(0), .. }]
            if files.is_empty() && report.files.len() == 1
    ));
}

#[test]
fn cancelling_a_run_suppresses_the_coverage_event() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.records(&[result_record(&fixture.file, "early")]);
    fixture.write("body", WAIT_FOR_GATE);
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::All)
    };
    let run = run(&request, &fixture.trust).unwrap();
    assert!(matches!(
        run.events().recv_timeout(TIMEOUT).unwrap(),
        TestEvent::Finished { .. }
    ));
    assert!(run.killer().kill());
    let events = until_completed(&run);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TestEvent::Coverage(_)))
    );
    assert!(matches!(
        events.last(),
        Some(TestEvent::Completed {
            signal: Some(_),
            ..
        })
    ));
}

#[test]
fn vitest_coverage_requires_a_provider_inside_the_project() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(
        fixture.package.join("package.json"),
        r#"{"devDependencies":{"vitest":"5"}}"#,
    )
    .unwrap();
    executable(&fixture.bin.with_file_name("vitest"), RUNNER);
    fs::create_dir_all(fixture.scratch.join("node_modules/@vitest/coverage-v8")).unwrap();
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::All)
    };
    assert!(matches!(
        run(&request, &fixture.trust),
        Err(TestError::CoverageUnavailable(RunnerKind::Vitest))
    ));
    assert!(!fixture.scratch.join("args").exists());
}

#[test]
fn mocha_coverage_prefers_c8_and_falls_back_to_executable_nyc() {
    let _slot = super::real::other_runner_slot();
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(
        fixture.package.join("package.json"),
        r#"{"devDependencies":{"mocha":"12"}}"#,
    )
    .unwrap();
    let mocha = fixture.bin.with_file_name("mocha");
    executable(&mocha, RUNNER);
    let hoisted = fixture.project.join("node_modules/.bin");
    fs::create_dir_all(&hoisted).unwrap();
    let c8 = hoisted.join("c8");
    let nyc = fixture.bin.with_file_name("nyc");
    let wrapper = |name: &str| {
        format!(
            r#"#!/bin/sh
set -eu
scratch=$(cd ../.. && pwd -P)
printf '%s\n' '{name}' "$@" > "$scratch/wrapper"
shift 3
exec "$@"
"#
        )
    };
    executable(&c8, &wrapper("c8"));
    executable(&nyc, &wrapper("nyc"));
    // Pay macOS's first-exec cost before waiting on the timed runs.
    assert!(
        Command::new(&mocha)
            .current_dir(&fixture.package)
            .status()
            .unwrap()
            .success()
    );
    for stub in [&c8, &nyc] {
        assert!(
            Command::new(stub)
                .args(["warm-up", "warm-up", "warm-up", "/usr/bin/true"])
                .current_dir(&fixture.package)
                .status()
                .unwrap()
                .success()
        );
    }
    fs::remove_file(fixture.scratch.join("wrapper")).unwrap();
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::All)
    };
    for (name, flag) in [("c8", "--temp-directory="), ("nyc", "--temp-dir=")] {
        let run = run(&request, &fixture.trust).unwrap();
        let events = until_completed(&run);
        assert!(matches!(
            events.last(),
            Some(TestEvent::Completed { code: Some(0), .. })
        ));
        let invocation = fixture.read("wrapper");
        let [
            tool,
            reporter,
            directory,
            raw,
            program,
            child_flag,
            child_reporter,
        ] = invocation.lines().collect::<Vec<_>>().try_into().unwrap();
        assert_eq!(tool, name);
        assert_eq!(reporter, "--reporter=json");
        let dir = directory.strip_prefix("--report-dir=").unwrap();
        assert!(dir.ends_with("/coverage-0"));
        assert!(!Path::new(dir).starts_with(&fixture.project));
        assert_eq!(raw, format!("{flag}{dir}/raw"));
        assert_eq!(Path::new(program), mocha);
        assert_eq!(child_flag, "--reporter");
        assert!(child_reporter.ends_with("/mocha-reporter.cjs"));
        fs::set_permissions(&c8, fs::Permissions::from_mode(0o644)).unwrap();
    }
}

#[test]
fn mocha_coverage_ignores_tools_above_the_project_root() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(
        fixture.package.join("package.json"),
        r#"{"devDependencies":{"mocha":"12"}}"#,
    )
    .unwrap();
    executable(&fixture.bin.with_file_name("mocha"), RUNNER);
    let outside = fixture.scratch.join("node_modules/.bin");
    fs::create_dir_all(&outside).unwrap();
    executable(&outside.join("c8"), "#!/bin/sh\nexit 42\n");
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::All)
    };
    assert!(matches!(
        run(&request, &fixture.trust),
        Err(TestError::CoverageUnavailable(RunnerKind::Mocha))
    ));
    assert!(!fixture.scratch.join("args").exists());
}

#[test]
fn playwright_coverage_is_unavailable_without_starting_preflight_or_tests() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(
        fixture.package.join("package.json"),
        r#"{"devDependencies":{"@playwright/test":"1.65.0"}}"#,
    )
    .unwrap();
    executable(&fixture.bin.with_file_name("playwright"), RUNNER);
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::File(fixture.file.clone()))
    };
    assert!(matches!(
        run(&request, &fixture.trust),
        Err(TestError::CoverageUnavailable(RunnerKind::Playwright))
    ));
    assert!(!fixture.scratch.join("preflights").exists());
    assert!(!fixture.scratch.join("args").exists());
}

#[test]
fn reports_node_missing_from_the_supplied_path() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let empty = fixture.scratch.join("empty");
    let request = TestRequest {
        path_env: empty.as_os_str(),
        ..fixture.request(Scope::All)
    };
    assert!(matches!(
        run(&request, &fixture.trust),
        Err(TestError::NodeNotFound)
    ));
}

#[test]
fn refuses_a_test_file_outside_the_project() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let outside = fixture.scratch.join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, fixture.package.join("outside-link")).unwrap();
    symlink(outside.join("missing"), fixture.package.join("dangling")).unwrap();
    for path in [
        outside.join("absent.test.js"),
        "outside-link/absent.test.js".into(),
        "dangling".into(),
    ] {
        let result = run(&fixture.request(Scope::File(path)), &fixture.trust);
        assert!(matches!(result, Err(TestError::OutsideProject)));
    }
    assert!(!fixture.scratch.join("args").exists());
}

#[test]
fn streams_marker_records_before_the_process_exits() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.records(&[result_record(&fixture.file, "early")]);
    fixture.write("body", WAIT_FOR_GATE);
    let running = fixture.start(Scope::All);
    let first = running.events().recv_timeout(TIMEOUT).unwrap();
    assert!(
        matches!(first, TestEvent::Finished { file, test } if file == fixture.file && test.names == ["early"])
    );
    fixture.write("gate", "");
    assert!(matches!(
        until_completed(&running).last(),
        Some(TestEvent::Completed { code: Some(0), .. })
    ));
}

#[test]
fn passes_other_stdout_and_stderr_through_as_output() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.write("body", "printf 'out\\ntrailing'\nprintf 'err\\n' >&2\n");
    let events = until_completed(&fixture.start(Scope::All));
    let collect = |from_stderr| -> Vec<u8> {
        events
            .iter()
            .filter_map(|event| match event {
                TestEvent::Output { stderr, bytes } if *stderr == from_stderr => {
                    Some(bytes.as_slice())
                }
                _ => None,
            })
            .flatten()
            .copied()
            .collect()
    };
    assert_eq!(collect(false), b"out\ntrailing");
    assert_eq!(collect(true), b"err\n");
}

#[test]
fn invocation_events_bracket_output_from_each_sequential_jest_process() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let other = fixture.package.join("other.test.js");
    fs::write(&other, "").unwrap();
    fixture.write(
        "body",
        r#"for arg do
    case "$arg" in /*.test.js) file=$arg ;; esac
done
printf 'out %s\n' "${file##*/}"
printf 'err %s\n' "${file##*/}" >&2
printf 'trailing %s' "${file##*/}"
"#,
    );
    let request = TestRequest {
        invocation_events: true,
        ..fixture.request(Scope::Failed(vec![
            (fixture.file.clone(), vec!["selected".into()]),
            (other.clone(), vec!["selected".into()]),
        ]))
    };
    let events = until_completed(&run(&request, &fixture.trust).unwrap());
    let mut events = events.split(|event| matches!(event, TestEvent::InvocationEnded));
    for file in [&fixture.file, &other] {
        let (start, output) = events.next().unwrap().split_first().unwrap();
        assert_eq!(
            start,
            &TestEvent::InvocationStarted {
                files: vec![file.clone()]
            }
        );
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        for event in output {
            match event {
                TestEvent::Output {
                    stderr: false,
                    bytes,
                } => stdout.extend_from_slice(bytes),
                TestEvent::Output {
                    stderr: true,
                    bytes,
                } => stderr.extend_from_slice(bytes),
                _ => panic!("unexpected invocation event: {event:?}"),
            }
        }
        let name = file.file_name().unwrap().to_str().unwrap();
        assert_eq!(stdout, format!("out {name}\ntrailing {name}").as_bytes());
        assert_eq!(stderr, format!("err {name}\n").as_bytes());
    }
    assert!(matches!(
        events.next().unwrap(),
        [TestEvent::Completed { .. }]
    ));
    assert!(events.next().is_none());
}

#[test]
fn completes_with_the_parsed_report_and_the_exit_code() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.report(&[report_file(
        &fixture.file,
        "failed",
        &[("selected", "failed")],
    )]);
    fixture.write("body", "cat \"$scratch/report\" > \"$output\"\nexit 1\n");
    let events = until_completed(&fixture.start(Scope::All));
    let Some(TestEvent::Completed {
        code: Some(1),
        signal: None,
        report: Some(report),
    }) = events.last()
    else {
        panic!("Expected a failed run with a report: {events:?}");
    };
    assert!(!report.partial);
    assert_eq!(report.files[0].path, fixture.file);
    assert!(report.files[0].failed);
    assert_eq!(report.files[0].tests[0].status, Status::Failed);
}

#[test]
fn completes_without_a_report_when_the_runner_wrote_none() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let events = until_completed(&fixture.start(Scope::All));
    assert!(matches!(
        events.as_slice(),
        [TestEvent::Completed {
            code: Some(0),
            signal: None,
            report: None
        }]
    ));
}

#[test]
fn the_reporter_and_output_paths_are_outside_the_project_and_removed_afterwards() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.write("body", format!("echo ready\n{WAIT_FOR_GATE}"));
    fixture.report(&[report_file(&fixture.file, "passed", &[])]);
    let running = fixture.start(Scope::All);
    assert!(matches!(
        running.events().recv_timeout(TIMEOUT),
        Ok(TestEvent::Output { .. })
    ));
    let args = fixture.read("args");
    let reporter = Path::new(
        args.lines()
            .find_map(|arg| arg.strip_prefix("--reporters="))
            .unwrap(),
    );
    let output = Path::new(
        args.lines()
            .find_map(|arg| arg.strip_prefix("--outputFile="))
            .unwrap(),
    );
    assert_eq!(reporter.file_name().unwrap(), "jest-reporter.cjs");
    assert_eq!(output.file_name().unwrap(), "result.json");
    let directory = reporter.parent().unwrap();
    assert!(directory.is_absolute());
    assert!(!directory.starts_with(&fixture.project));
    assert_eq!(output.parent(), Some(directory));
    assert_eq!(
        fs::metadata(directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(reporter.is_file());
    fixture.write("gate", "");
    until_completed(&running);
    assert_eq!(
        running.events().recv_timeout(TIMEOUT),
        Err(RecvTimeoutError::Disconnected)
    );
    assert!(!directory.exists());
}

#[test]
fn the_runner_starts_in_the_package_directory_with_the_supplied_path() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let events = until_completed(&fixture.start(Scope::File("math.test.js".into())));
    assert!(matches!(
        events.last(),
        Some(TestEvent::Completed { code: Some(0), .. })
    ));
    assert_eq!(Path::new(fixture.read("cwd").trim_end()), fixture.package);
    assert_eq!(
        fixture.read("path").as_bytes(),
        fixture.path.as_encoded_bytes()
    );
    assert_eq!(
        Path::new(fixture.read("args").lines().last().unwrap()),
        fixture.file
    );
}

#[test]
fn a_single_test_run_drops_events_and_report_entries_for_other_tests() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let other_file = fixture.package.join("other.test.js");
    fixture.records(&[
        json!({ "event": "start", "file": fixture.file, "names": ["ignored"] }),
        result_record(&fixture.file, "ignored"),
        result_record(&fixture.file, "selected"),
        json!({ "event": "file", "file": other_file, "failed": false, "message": null }),
    ]);
    fixture.report(&[
        report_file(&other_file, "passed", &[("selected", "passed")]),
        report_file(
            &fixture.file,
            "passed",
            &[("ignored", "pending"), ("selected", "passed")],
        ),
    ]);
    let running = fixture.start(Scope::Test {
        file: fixture.file.clone(),
        names: vec!["selected".into()],
    });
    let events = until_completed(&running);
    let [
        TestEvent::Finished { file, test },
        TestEvent::Completed {
            report: Some(report),
            ..
        },
    ] = events.as_slice()
    else {
        panic!("Expected only the selected test and the report: {events:?}");
    };
    assert_eq!(file, &fixture.file);
    assert_eq!(test.names, ["selected"]);
    assert!(report.partial);
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].tests.len(), 1);
    assert_eq!(report.files[0].tests[0].names, ["selected"]);
}

const LOG_FAILED_INVOCATION: &str = r#"
file=
filter=
while [ "$#" -gt 0 ]; do
    case "$1" in
        *.test.js) file=$1 ;;
        -t) shift; filter=$1 ;;
    esac
    shift
done
printf '%s|%s\n' "$file" "$filter" >> "$scratch/invocations"
"#;

#[test]
fn a_failed_rerun_keeps_whole_file_selections() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let broken = fixture.package.join("broken.test.js");
    fixture.write("body", LOG_FAILED_INVOCATION);
    fixture.records(&[
        result_record(&fixture.file, "selected"),
        result_record(&fixture.file, "ignored"),
    ]);
    fixture.report(&[
        report_file(&broken, "failed", &[]),
        report_file(
            &fixture.file,
            "passed",
            &[("ignored", "passed"), ("selected", "passed")],
        ),
    ]);
    let events = until_completed(&fixture.start(Scope::Failed(vec![
        (broken.clone(), Vec::new()),
        (fixture.file.clone(), vec!["selected".into()]),
    ])));
    let [
        TestEvent::Finished { test, .. },
        TestEvent::Completed {
            report: Some(report),
            ..
        },
    ] = events.as_slice()
    else {
        panic!("Expected a selected result and a partial report: {events:?}");
    };
    assert_eq!(test.names, ["selected"]);
    assert!(report.partial);
    assert_eq!(report.files.len(), 2);
    assert_eq!(report.files[0].path, broken);
    assert!(report.files[0].tests.is_empty());
    assert!(report.files[0].failed);
    assert_eq!(report.files[1].tests.len(), 1);
    assert_eq!(report.files[1].tests[0].names, ["selected"]);
    let commands = fixture.read("invocations");
    let paths: Vec<_> = commands.lines().collect();
    assert_eq!(
        paths,
        [
            format!("{}|", broken.display()),
            format!("{}|^selected$", fixture.file.display()),
        ]
    );
}

#[test]
fn a_symlinked_project_root_yields_one_file_node() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let alias = fixture.scratch.join("alias");
    symlink(&fixture.project, &alias).unwrap();
    let aliased_package = alias.join("member");
    let aliased_file = aliased_package.join("math.test.js");
    fixture.records(&[
        json!({ "event": "start", "file": aliased_file, "names": ["selected"] }),
        result_record(&aliased_file, "selected"),
        json!({ "event": "file", "file": aliased_file, "failed": false, "message": null }),
    ]);
    fixture.report(&[report_file(
        &aliased_file,
        "passed",
        &[("selected", "passed")],
    )]);
    let request = TestRequest {
        project_root: &alias,
        package_dir: &aliased_package,
        ..fixture.request(Scope::Test {
            file: aliased_file.clone(),
            names: vec!["selected".into()],
        })
    };
    let running = run(&request, &fixture.trust).unwrap();
    let mut tree = TestTree::new();
    tree.set_listed(
        &fixture.file,
        &[TestNode {
            kind: NodeKind::Test,
            name: Some("selected".into()),
            dynamic: false,
            modifier: None,
            line: 1,
            children: Vec::new(),
        }],
    );
    let events = until_completed(&running);
    assert!(matches!(events.as_slice(), [
        TestEvent::Started { file: started, .. },
        TestEvent::Finished { file: finished, .. },
        TestEvent::FileFinished { file, .. },
        TestEvent::Completed { report: Some(report), .. },
    ] if started == &fixture.file && finished == &fixture.file && file == &fixture.file
        && report.files[0].path == fixture.file));
    for event in &events {
        tree.apply(event);
        assert_eq!(tree.files.len(), 1);
    }
    assert_eq!(tree.files[0].children[0].status, Status::Passed);
    assert!(tree.complete);
}

#[test]
fn killing_the_run_completes_with_a_signal() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.write(
        "body",
        "echo \"$$\" > \"$scratch/pid\"\necho ready\nexec /bin/sleep 30\n",
    );
    let running = fixture.start(Scope::All);
    assert!(matches!(
        running.events().recv_timeout(TIMEOUT),
        Ok(TestEvent::Output { .. })
    ));
    let killer = running.killer();
    assert_eq!(
        killer.pid(),
        Some(fixture.read("pid").trim().parse().unwrap())
    );
    assert!(killer.kill());
    assert!(matches!(
        until_completed(&running).last(),
        Some(TestEvent::Completed {
            code: None,
            signal: Some(_),
            ..
        })
    ));
    assert_eq!(killer.pid(), None);
}

fn pid_exists(pid: u32) -> bool {
    Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[test]
fn cypress_runs_e2e_scopes_and_filters_streamed_and_final_results() {
    let fixture = Fixture::cypress();
    let first = fixture.package.join("first.cy.js");
    let second = fixture.package.join("second.cy.js");
    fixture.records(&[
        result_record(&first, "wanted"),
        result_record(&first, "extra"),
        result_record(&second, "other"),
    ]);
    fixture.report(&[
        report_file(
            &first,
            "passed",
            &[("wanted", "passed"), ("extra", "passed")],
        ),
        report_file(&second, "passed", &[("other", "passed")]),
    ]);
    for (scope, paths, expected) in [
        (
            Scope::All,
            vec![""],
            vec![(&first, "wanted"), (&first, "extra"), (&second, "other")],
        ),
        (
            Scope::File(first.clone()),
            vec![first.to_str().unwrap()],
            vec![(&first, "wanted"), (&first, "extra")],
        ),
        (
            Scope::Test {
                file: first.clone(),
                names: vec!["wanted".into()],
            },
            vec![first.to_str().unwrap()],
            vec![(&first, "wanted")],
        ),
        (
            Scope::Failed(vec![
                (second.clone(), vec!["other".into()]),
                (first.clone(), vec!["wanted".into()]),
            ]),
            vec![second.to_str().unwrap(), first.to_str().unwrap()],
            vec![(&second, "other"), (&first, "wanted")],
        ),
    ] {
        let partial = matches!(scope, Scope::Test { .. } | Scope::Failed(_));
        let all = matches!(scope, Scope::All);
        let running = fixture.start(scope);
        let events = until_completed(&running);
        let argv = fixture.read("cypress.args");
        assert_eq!(
            argv.lines().collect::<Vec<_>>(),
            paths
                .into_iter()
                .flat_map(|path| ["--e2e", path])
                .collect::<Vec<_>>()
        );
        let seen: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                TestEvent::Finished { file, test } => Some((file, test.names[0].as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(seen, expected);
        let Some(TestEvent::Completed {
            report: Some(report),
            code: Some(0),
            signal: None,
        }) = events.last()
        else {
            panic!("Cypress did not produce a completed report: {events:?}");
        };
        assert_eq!(report.partial, partial);
        assert_eq!(report.all_files, all);
        assert_eq!(
            report
                .files
                .iter()
                .flat_map(|file| file
                    .tests
                    .iter()
                    .map(|test| (&file.path, test.names[0].as_str())))
                .collect::<Vec<_>>(),
            expected
        );
        fixture.assert_cypress_exited();
        fs::remove_file(fixture.scratch.join("cypress.args")).unwrap();
        fs::remove_file(fixture.scratch.join("cypress.pids")).unwrap();
    }
}

#[test]
fn cypress_rejects_coverage_and_ambiguous_spec_paths_before_spawning() {
    let fixture = Fixture::cypress();
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::All)
    };
    assert!(matches!(
        run(&request, &fixture.trust),
        Err(TestError::CoverageUnavailable(RunnerKind::Cypress))
    ));
    for name in ["page*.cy.js", "one,two.cy.js", "page\\.cy.js"] {
        let file = fixture.package.join(name);
        for scope in [
            Scope::File(file.clone()),
            Scope::Test {
                file: file.clone(),
                names: vec!["selected".into()],
            },
            Scope::Failed(vec![
                (fixture.file.clone(), vec!["selected".into()]),
                (file.clone(), Vec::new()),
            ]),
        ] {
            assert!(matches!(
                run(&fixture.request(scope), &fixture.trust),
                Err(TestError::UnselectablePath(path)) if path == file
            ));
        }
    }
    assert!(!fixture.scratch.join("cypress.args").exists());
}

pub(super) struct CypressSleeper(PathBuf);

impl CypressSleeper {
    pub(super) fn new(fixture: &Fixture) -> Self {
        fixture.write(
            "body",
            "/bin/sleep 30 &\necho $! > \"$scratch/cypress-child.pid\"\nwait\n",
        );
        Self(fixture.scratch.join("cypress-child.pid"))
    }

    fn pid(&self) -> Option<u32> {
        fs::read_to_string(&self.0)
            .ok()?
            .trim()
            .parse()
            .ok()
            .filter(|&pid| pid > 0)
    }

    pub(super) fn wait_for_pid(&self) -> u32 {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(pid) = self.pid() {
                assert!(pid_exists(pid), "Cypress child {pid} did not start");
                return pid;
            }
            assert!(
                Instant::now() < deadline,
                "Cypress did not publish its child's PID"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub(super) fn assert_gone(self, pid: u32) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while pid_exists(pid) {
            assert!(Instant::now() < deadline, "Cypress child {pid} survived");
            thread::sleep(Duration::from_millis(20));
        }
        fs::remove_file(&self.0).unwrap();
    }
}

impl Drop for CypressSleeper {
    fn drop(&mut self) {
        if let Some(pid) = self.pid() {
            let _ = Command::new("/bin/kill")
                .args(["-KILL", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

#[test]
fn cypress_cancellation_and_drop_kill_descendants_and_stop_later_files() {
    for explicit in [true, false] {
        let fixture = Fixture::cypress();
        let first = fixture.package.join("first.cy.js");
        let second = fixture.package.join("second.cy.js");
        let sleeper = CypressSleeper::new(&fixture);
        let running = fixture.start(Scope::Failed(vec![
            (first.clone(), Vec::new()),
            (second, Vec::new()),
        ]));
        let pid = sleeper.wait_for_pid();
        if explicit {
            assert!(running.killer().kill());
            let events = until_completed(&running);
            assert!(
                matches!(
                    events.last(),
                    Some(TestEvent::Completed {
                        code: None,
                        signal: Some(_),
                        ..
                    })
                ),
                "{events:?}"
            );
        }
        drop(running);
        sleeper.assert_gone(pid);
        assert_eq!(
            fixture.read("cypress.args"),
            format!("--e2e\n{}\n", first.display())
        );
        if explicit {
            fixture.assert_cypress_exited();
        } else {
            let leader = fixture.read("cypress.pids").trim().parse().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while pid_exists(leader) {
                assert!(
                    Instant::now() < deadline,
                    "Cypress process {leader} survived"
                );
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

#[test]
fn karma_passes_the_config_and_grep_for_each_scope() {
    let fixture = Fixture::karma();
    let config = fixture.package.join(".config/karma.conf.cjs");
    fs::create_dir(config.parent().unwrap()).unwrap();
    fs::write(&config, "module.exports = () => {};").unwrap();
    fs::write(
        &fixture.file,
        "describe('math', () => { it('passes', () => {}); it('fails (deliberate)', () => {}); });",
    )
    .unwrap();
    let other = fixture.package.join("other.test.js");
    fs::write(&other, "it(`dynamic ${name}`, () => {});").unwrap();
    let selected = vec!["math".into(), "fails (deliberate)".into()];
    let cases = [
        (Scope::All, ""),
        (
            Scope::Test {
                file: fixture.file.clone(),
                names: selected.clone(),
            },
            r"^math fails \(deliberate\)$",
        ),
        (
            Scope::File(fixture.file.clone()),
            r"^(math passes|math fails \(deliberate\))$",
        ),
        (Scope::File(other.clone()), ""),
        (
            Scope::Failed(vec![
                (fixture.file.clone(), selected),
                (other, vec!["dynamic row".into()]),
            ]),
            r"^(math fails \(deliberate\)|dynamic row)$",
        ),
    ];
    for (index, (scope, grep)) in cases.into_iter().enumerate() {
        let run = fixture.start(scope);
        assert!(matches!(
            until_completed(&run).last(),
            Some(TestEvent::Completed { code: Some(0), .. })
        ));
        fixture.assert_karma_exited();
        let launches = fixture.read("karma.config");
        assert_eq!(
            launches.lines().collect::<Vec<_>>(),
            vec![config.to_str().unwrap(); index + 1]
        );
        assert_eq!(fixture.read("karma.grep"), grep);
    }
}

#[test]
fn karma_file_scope_attributes_duplicate_and_dynamic_titles_to_the_selected_file() {
    let fixture = Fixture::karma();
    fs::write(
        fixture.package.join("karma.conf.js"),
        "module.exports = () => {};",
    )
    .unwrap();
    let other = fixture.package.join("other.test.js");
    fs::write(
        &fixture.file,
        "it('works', () => {}); it(`dynamic ${name}`, () => {});",
    )
    .unwrap();
    fs::write(&other, "it('works', () => {});").unwrap();
    fixture.records(&[
        json!({ "event": "files", "paths": [&fixture.file, &other], "frameworks": ["jasmine"] }),
        json!({ "event": "result", "names": ["works"], "status": "passed", "messages": [] }),
        json!({ "event": "result", "names": ["dynamic title"], "status": "passed", "messages": [] }),
    ]);
    let events = until_completed(&fixture.start(Scope::File(fixture.file.clone())));
    fixture.assert_karma_exited();
    assert!(
        matches!(events.as_slice(), [
            TestEvent::Finished { file: first, test: first_test },
            TestEvent::Finished { file: second, test: second_test },
            TestEvent::FileFinished { file, failed: false, .. },
            TestEvent::Completed { code: Some(0), report: Some(report), .. },
        ] if first == &fixture.file && second == first && file == first
            && first_test.names == ["works"] && second_test.names == ["dynamic title"]
            && report.files.len() == 1 && report.files[0].tests.len() == 2),
        "{events:?}"
    );
}

#[test]
fn karma_file_scope_cannot_pass_after_discarding_every_result() {
    let fixture = Fixture::karma();
    fs::write(
        fixture.package.join("karma.conf.js"),
        "module.exports = () => {};",
    )
    .unwrap();
    let other = fixture.package.join("other.test.js");
    fs::write(&other, "it('different', () => {});").unwrap();
    fixture.records(&[
        json!({ "event": "files", "paths": [&fixture.file, &other], "frameworks": ["jasmine"] }),
        json!({ "event": "result", "names": ["different"], "status": "passed", "messages": [] }),
    ]);
    let events = until_completed(&fixture.start(Scope::File(fixture.file.clone())));
    fixture.assert_karma_exited();
    assert!(
        matches!(
            events.last(),
            Some(TestEvent::Completed {
                code: Some(1),
                report: None,
                ..
            })
        ),
        "{events:?}"
    );
}

fn oversized_karma_fixture() -> Fixture {
    let fixture = Fixture::karma();
    fs::write(
        fixture.package.join("karma.conf.js"),
        "module.exports = () => {};",
    )
    .unwrap();
    fs::write(
        &fixture.file,
        format!(
            "it('selected', () => {{}}); /*{}*/",
            " ".repeat(1024 * 1024)
        ),
    )
    .unwrap();
    fixture
}

#[test]
fn karma_oversized_served_source_falls_back_to_the_config_file() {
    let fixture = oversized_karma_fixture();
    let config = fixture.package.join("karma.conf.js");
    fixture.records(&[
        json!({ "event": "files", "paths": [&fixture.file], "frameworks": ["jasmine"] }),
        json!({ "event": "result", "names": ["selected"], "status": "passed", "messages": [] }),
    ]);
    let events = until_completed(&fixture.start(Scope::All));
    fixture.assert_karma_exited();
    assert!(
        matches!(events.first(), Some(TestEvent::Finished { file, .. }) if file == &config),
        "{events:?}"
    );
}

#[test]
fn karma_oversized_file_selection_runs_without_grep() {
    let fixture = oversized_karma_fixture();
    until_completed(&fixture.start(Scope::File(fixture.file.clone())));
    fixture.assert_karma_exited();
    assert_eq!(fixture.read("karma.grep"), "");
}

#[test]
fn karma_requires_a_config_and_trust_before_spawning() {
    let fixture = Fixture::karma();
    assert!(matches!(
        run(&fixture.request(Scope::All), &fixture.trust),
        Err(TestError::ConfigNotFound(RunnerKind::Karma))
    ));
    assert!(!fixture.scratch.join("karma.config").exists());

    fs::write(
        fixture.package.join("karma.conf.js"),
        "module.exports = () => {};",
    )
    .unwrap();
    fs::write(fixture.trust.directory().join("trust.json"), "[]").unwrap();
    assert!(matches!(
        run(&fixture.request(Scope::All), &fixture.trust),
        Err(TestError::Untrusted)
    ));
    assert!(!fixture.scratch.join("karma.config").exists());
}

#[test]
fn karma_coverage_is_unavailable_without_an_in_project_plugin() {
    let fixture = Fixture::karma();
    fs::write(
        fixture.package.join("karma.conf.js"),
        "module.exports = () => {};",
    )
    .unwrap();
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::All)
    };
    assert!(matches!(
        run(&request, &fixture.trust),
        Err(TestError::CoverageUnavailable(RunnerKind::Karma))
    ));
    assert!(!fixture.scratch.join("karma.config").exists());

    fs::create_dir_all(fixture.scratch.join("node_modules/karma-coverage")).unwrap();
    assert!(matches!(
        run(&request, &fixture.trust),
        Err(TestError::CoverageUnavailable(RunnerKind::Karma))
    ));
    assert!(!fixture.scratch.join("karma.config").exists());
}

#[test]
fn karma_coverage_uses_its_run_directory_and_keeps_results_when_json_is_missing() {
    let fixture = Fixture::karma();
    fs::write(
        fixture.package.join("karma.conf.js"),
        "module.exports = () => {};",
    )
    .unwrap();
    fs::create_dir_all(fixture.project.join("node_modules/karma-coverage")).unwrap();
    fixture.records(&[
        json!({ "event": "files", "paths": [&fixture.file], "frameworks": ["jasmine"] }),
        json!({ "event": "result", "names": ["selected"], "status": "passed", "messages": [] }),
    ]);
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::All)
    };
    let run = run(&request, &fixture.trust).unwrap();
    let events = until_completed(&run);
    fixture.assert_karma_exited();
    let directory = PathBuf::from(fixture.read("karma.coverage"));
    let wrapper = PathBuf::from(fixture.read("karma.wrapper"));
    assert_eq!(directory, wrapper.with_file_name("coverage-0"));
    assert!(directory.starts_with(env::temp_dir().canonicalize().unwrap()));
    assert!(!directory.starts_with(&fixture.project));
    assert!(
        matches!(events.as_slice(), [
        TestEvent::Finished { file, test },
        TestEvent::FileFinished { .. },
        TestEvent::Coverage(Coverage { files, complete: false }),
        TestEvent::Completed { report: Some(report), code: Some(0), .. },
    ] if file == &fixture.file && test.names == ["selected"] && test.status == Status::Passed
        && files.is_empty() && report.files.len() == 1 && report.files[0].tests == [test.clone()]),
        "{events:?}"
    );
}

const KARMA_SLEEP: &str = "/bin/sleep 30 &\necho $! > \"$scratch/karma-child.pid\"\nwait\n";

struct KarmaSleeper(Option<PathBuf>);

impl KarmaSleeper {
    fn new(fixture: &Fixture) -> Self {
        fixture.write("body", KARMA_SLEEP);
        Self(Some(fixture.scratch.join("karma-child.pid")))
    }

    fn pid(&self) -> Option<u32> {
        fs::read_to_string(self.0.as_ref()?)
            .ok()?
            .trim()
            .parse()
            .ok()
            .filter(|&pid| pid > 0)
    }

    fn wait_for_pid(&self) -> u32 {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(pid) = self.pid() {
                assert!(pid_exists(pid), "Karma child {pid} did not start");
                return pid;
            }
            assert!(
                Instant::now() < deadline,
                "Karma did not publish its child's PID"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn assert_gone(mut self, pid: u32) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while pid_exists(pid) {
            assert!(Instant::now() < deadline, "Karma child {pid} survived");
            thread::sleep(Duration::from_millis(20));
        }
        self.0 = None;
    }
}

impl Drop for KarmaSleeper {
    fn drop(&mut self) {
        if let Some(pid) = self.pid() {
            let _ = Command::new("/bin/kill")
                .args(["-KILL", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

#[test]
fn killing_karma_removes_its_descendant() {
    let fixture = Fixture::karma();
    fs::write(
        fixture.package.join("karma.conf.js"),
        "module.exports = () => {};",
    )
    .unwrap();
    let sleeper = KarmaSleeper::new(&fixture);
    let run = fixture.start(Scope::All);
    let pid = sleeper.wait_for_pid();
    assert!(run.killer().kill());
    assert!(matches!(
        until_completed(&run).last(),
        Some(TestEvent::Completed {
            code: None,
            signal: Some(_),
            ..
        })
    ));
    sleeper.assert_gone(pid);
    fixture.assert_karma_exited();
}

#[test]
fn dropping_karma_removes_its_descendant() {
    let fixture = Fixture::karma();
    fs::write(
        fixture.package.join("karma.conf.js"),
        "module.exports = () => {};",
    )
    .unwrap();
    let sleeper = KarmaSleeper::new(&fixture);
    let run = fixture.start(Scope::All);
    let pid = sleeper.wait_for_pid();
    drop(run);
    sleeper.assert_gone(pid);
    let deadline = Instant::now() + Duration::from_secs(3);
    let leader = fixture.read("karma.pid").trim().parse().unwrap();
    while pid_exists(leader) {
        assert!(
            Instant::now() < deadline,
            "Karma process {leader} survived TestRun drop"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn cancelling_karma_coverage_omits_coverage_and_removes_its_descendant() {
    let fixture = Fixture::karma();
    fs::write(
        fixture.package.join("karma.conf.js"),
        "module.exports = () => {};",
    )
    .unwrap();
    fs::create_dir_all(fixture.package.join("node_modules/karma-coverage")).unwrap();
    let sleeper = KarmaSleeper::new(&fixture);
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::All)
    };
    let run = run(&request, &fixture.trust).unwrap();
    let pid = sleeper.wait_for_pid();
    assert!(run.killer().kill());
    let events = until_completed(&run);
    sleeper.assert_gone(pid);
    fixture.assert_karma_exited();
    assert!(fixture.scratch.join("karma.coverage").is_file());
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TestEvent::Coverage(_)))
    );
    assert!(matches!(
        events.last(),
        Some(TestEvent::Completed {
            code: None,
            signal: Some(_),
            ..
        })
    ));
}

#[test]
fn dropping_the_run_kills_the_runner() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.write(
        "body",
        "echo \"$$\" > \"$scratch/pid\"\necho ready\nexec /bin/sleep 30\n",
    );
    let running = fixture.start(Scope::All);
    assert_eq!(
        running.events().recv_timeout(TIMEOUT).unwrap(),
        TestEvent::Output {
            stderr: false,
            bytes: b"ready\n".to_vec(),
        }
    );
    let pid = fixture.read("pid").trim().parse().unwrap();
    assert!(pid_exists(pid));
    drop(running);
    let deadline = Instant::now() + Duration::from_secs(3);
    while pid_exists(pid) {
        assert!(
            Instant::now() < deadline,
            "runner process {pid} survived TestRun drop"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_named_run_keeps_the_selected_files_load_failure() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let mut failure = report_file(&fixture.file, "failed", &[]);
    failure["message"] = json!("could not load test file");
    fixture.report(&[
        failure,
        report_file(&fixture.package.join("unselected.test.js"), "failed", &[]),
    ]);
    let events = until_completed(&fixture.start(Scope::Test {
        file: fixture.file.clone(),
        names: vec!["selected".into()],
    }));
    let Some(TestEvent::Completed {
        report: Some(report),
        ..
    }) = events.last()
    else {
        panic!("Expected a report: {events:?}");
    };
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].path, fixture.file);
    assert!(report.files[0].failed);
    assert_eq!(
        report.files[0].message.as_deref(),
        Some("could not load test file")
    );
}

#[test]
fn a_single_file_vitest_run_drops_neighbouring_files() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(
        fixture.package.join("package.json"),
        r#"{"devDependencies":{"vitest":"5"}}"#,
    )
    .unwrap();
    fs::rename(&fixture.bin, fixture.bin.with_file_name("vitest")).unwrap();
    let neighbour = fixture.package.join("math.test.js-neighbour.test.js");
    fixture.records(&[
        result_record(&neighbour, "unselected"),
        json!({"event": "file", "file": neighbour, "failed": true, "message": "ignore"}),
        result_record(&fixture.file, "selected"),
    ]);
    fixture.report(&[
        report_file(&neighbour, "failed", &[("unselected", "failed")]),
        report_file(&fixture.file, "passed", &[("selected", "passed")]),
    ]);
    let events = until_completed(&fixture.start(Scope::File(fixture.file.clone())));
    let [
        TestEvent::Finished { file, .. },
        TestEvent::Completed {
            report: Some(report),
            ..
        },
    ] = events.as_slice()
    else {
        panic!("Expected only the selected file and its report: {events:?}");
    };
    assert_eq!(file, &fixture.file);
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].path, fixture.file);
    assert!(!report.partial);
    assert!(!report.all_files);
}

#[test]
fn a_failed_rerun_pairs_each_files_names_with_that_file() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let other = fixture.package.join("other.test.js");
    fixture.write(
        "body",
        format!(
            r#"{LOG_FAILED_INVOCATION}
case "$file" in
    */math.test.js) cat "$scratch/report" > "$output"; exit 7 ;;
esac
"#
        ),
    );
    fixture.records(&[
        result_record(&fixture.file, "first"),
        result_record(&fixture.file, "second"),
        result_record(&other, "first"),
        result_record(&other, "second"),
    ]);
    fixture.report(&[
        report_file(
            &fixture.file,
            "passed",
            &[("first", "passed"), ("second", "passed")],
        ),
        report_file(
            &other,
            "passed",
            &[("first", "passed"), ("second", "passed")],
        ),
    ]);
    let run = fixture.start(Scope::Failed(vec![
        (fixture.file.clone(), vec!["first".into()]),
        (other.clone(), vec!["second".into()]),
    ]));
    let events = until_completed(&run);
    assert_eq!(
        fixture.read("invocations").lines().collect::<Vec<_>>(),
        [
            format!("{}|^first$", fixture.file.display()),
            format!("{}|^second$", other.display())
        ]
    );
    let [
        TestEvent::Finished {
            file: first_file,
            test: first_test,
        },
        TestEvent::Finished {
            file: second_file,
            test: second_test,
        },
        TestEvent::Completed {
            report: Some(report),
            code: Some(7),
            signal: None,
        },
    ] = events.as_slice()
    else {
        panic!("Expected two selected results and one aggregated completion: {events:?}");
    };
    assert_eq!(first_file, &fixture.file);
    assert_eq!(first_test.names, ["first"]);
    assert_eq!(second_file, &other);
    assert_eq!(second_test.names, ["second"]);
    assert!(report.partial);
    assert_eq!(report.files.len(), 2);
    assert_eq!(report.files[0].path, fixture.file);
    assert_eq!(report.files[0].tests, std::slice::from_ref(first_test));
    assert_eq!(report.files[1].path, other);
    assert_eq!(report.files[1].tests, std::slice::from_ref(second_test));
    assert_eq!(
        run.events().recv_timeout(TIMEOUT),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn an_empty_failed_rerun_does_not_spawn_a_runner() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let result = run(&fixture.request(Scope::Failed(Vec::new())), &fixture.trust);
    if let Ok(running) = &result {
        until_completed(running);
    }
    assert!(
        !fixture.scratch.join("args").exists(),
        "empty selection started the runner"
    );
    assert!(matches!(result, Err(TestError::EmptyFailedSelection)));
}

#[test]
fn cancelling_a_failed_rerun_prevents_later_invocations() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fixture.write(
        "body",
        format!("{LOG_FAILED_INVOCATION}\necho ready\nexec /bin/sleep 30\n"),
    );
    let other = fixture.package.join("other.test.js");
    let run = fixture.start(Scope::Failed(vec![
        (fixture.file.clone(), vec!["first".into()]),
        (other, vec!["second".into()]),
    ]));
    assert_eq!(
        run.events().recv_timeout(TIMEOUT).unwrap(),
        TestEvent::Output {
            stderr: false,
            bytes: b"ready\n".to_vec(),
        }
    );
    assert!(run.killer().kill());
    assert!(!run.killer().kill());
    assert!(matches!(
        until_completed(&run).last(),
        Some(TestEvent::Completed {
            report: None,
            code: None,
            signal: Some(_),
        })
    ));
    assert_eq!(
        fixture.read("invocations"),
        format!("{}|^first$\n", fixture.file.display())
    );
    assert_eq!(
        run.events().recv_timeout(TIMEOUT),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn vitest_coverage_selects_istanbul_when_v8_is_absent() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(
        fixture.package.join("package.json"),
        r#"{"devDependencies":{"vitest":"5"}}"#,
    )
    .unwrap();
    executable(&fixture.bin.with_file_name("vitest"), RUNNER);
    let providers = fixture.project.join("node_modules/@vitest");
    fs::create_dir_all(providers.join("coverage-istanbul")).unwrap();
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::All)
    };
    let run_tests = || {
        until_completed(&run(&request, &fixture.trust).unwrap());
        fixture.read("args")
    };
    assert!(
        run_tests()
            .lines()
            .any(|arg| arg == "--coverage.provider=istanbul")
    );
    fs::create_dir_all(providers.join("coverage-v8")).unwrap();
    assert!(
        !run_tests()
            .lines()
            .any(|arg| arg.starts_with("--coverage.provider="))
    );
}

const WRITE_COVERAGE: &str = r#"for arg do
    case "$arg" in
        --coverageDirectory=*) coverage_json="${arg#*=}/coverage-final.json" ;;
    esac
done
"#;

fn coverage_events(fixture: &Fixture, body: &str) -> Vec<TestEvent> {
    fixture.report(&[report_file(
        &fixture.file,
        "passed",
        &[("selected", "passed")],
    )]);
    fixture.write("body", format!("{WRITE_COVERAGE}{body}"));
    let request = TestRequest {
        coverage: true,
        ..fixture.request(Scope::All)
    };
    until_completed(&run(&request, &fixture.trust).unwrap())
}

#[test]
fn an_empty_coverage_report_is_complete_with_no_files() {
    let mut fixture = Fixture::new();
    fixture.approve();
    let events = coverage_events(&fixture, "printf '{}' > \"$coverage_json\"\n");
    assert!(
        matches!(
            events.as_slice(),
            [TestEvent::Coverage(Coverage { files, complete: true }), TestEvent::Completed { report: Some(report), code: Some(0), .. }]
                if files.is_empty() && report.files.len() == 1
        ),
        "{events:?}"
    );
}

#[test]
fn an_oversized_coverage_report_is_incomplete_and_keeps_the_test_report() {
    let mut fixture = Fixture::new();
    fixture.approve();
    // Valid JSON (an empty report plus 64 MiB of spaces), just over the coverage limit.
    let events = coverage_events(
        &fixture,
        "{ printf '{}'; head -c 67108864 /dev/zero | tr '\\0' ' '; } > \"$coverage_json\"\n",
    );
    assert!(
        matches!(
            events.as_slice(),
            [TestEvent::Coverage(Coverage { files, complete: false }), TestEvent::Completed { report: Some(report), code: Some(0), .. }]
                if files.is_empty() && report.files.len() == 1
        ),
        "{events:?}"
    );
}

#[test]
fn a_mocha_run_with_no_tests_completes_with_an_empty_report() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(
        fixture.package.join("package.json"),
        r#"{"devDependencies":{"mocha":"12"}}"#,
    )
    .unwrap();
    executable(&fixture.bin.with_file_name("mocha"), RUNNER);
    fixture.report(&[]);
    let events = until_completed(&fixture.start(Scope::All));
    assert!(
        matches!(
            events.as_slice(),
            [TestEvent::Completed { code: Some(0), signal: None, report: Some(report) }]
                if report.files.is_empty() && !report.partial
        ),
        "{events:?}"
    );
}

#[test]
fn an_attachment_through_a_symlinked_project_root_keeps_its_real_path() {
    let fixture = playwright_stub_fixture();
    let alias = fixture.scratch.join("alias");
    symlink(&fixture.project, &alias).unwrap();
    let aliased_package = alias.join("member");
    let attachment = fixture.package.join("trace.zip");
    fs::write(&attachment, "").unwrap();
    let attachments =
        json!([{"name": "trace", "contentType": "application/zip", "path": "trace.zip"}]);
    fixture.records(&[json!({
        "event": "result", "file": fixture.file, "names": ["selected"], "status": "passed",
        "messages": [], "project": "chromium", "attachments": attachments,
    })]);
    fixture.report(&[json!({
        "name": fixture.file, "status": "passed", "assertionResults": [
            {"title": "selected", "status": "passed", "project": "chromium", "attachments": attachments},
        ],
    })]);
    let request = TestRequest {
        project_root: &alias,
        package_dir: &aliased_package,
        ..fixture.request(Scope::All)
    };
    let events = until_completed(&run(&request, &fixture.trust).unwrap());
    let [
        TestEvent::Finished { test, .. },
        TestEvent::Completed {
            report: Some(report),
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected a streamed and final result: {events:?}");
    };
    assert_eq!(test.projects[0].attachments[0].path, attachment);
    assert_eq!(
        report.files[0].tests[0].projects[0].attachments[0].path,
        attachment
    );
}

#[test]
fn cargo_coverage_is_refused_before_spawning() {
    let mut fixture = Fixture::new();
    fixture.approve();
    fs::write(fixture.package.join("Cargo.toml"), "[package]").unwrap();
    let cargo = fixture.scratch.join("bin/cargo");
    executable(&cargo, "#!/bin/sh\n: > \"$0.ran\"\nexit 1\n");
    let mut request = fixture.request(Scope::All);
    request.runner = Some(RunnerKind::Cargo);
    request.coverage = true;
    assert!(matches!(
        run(&request, &fixture.trust),
        Err(TestError::CoverageUnavailable(RunnerKind::Cargo))
    ));
    assert!(!fixture.scratch.join("args").exists());
    assert!(!cargo.with_extension("ran").exists());
    assert!(tempest_test::reporter_source(RunnerKind::Cargo).is_none());
    assert!(
        tempest_test::arguments(RunnerKind::Cargo, &Scope::All, &cargo, &cargo, None).is_empty()
    );
}

const CARGO: &str = r#"#!/bin/sh
set -eu
scratch="$(cd "$(/usr/bin/dirname "$0")/.." && pwd -P)"
printf 'cwd=%s\n' "$PWD" >> "$scratch/cargo-args"
printf '%s\n' "$@" >> "$scratch/cargo-args"
printf 'end\n' >> "$scratch/cargo-args"
printf '%s\n' "$PATH" > "$scratch/cargo-path"
test "$RUSTUP_AUTO_INSTALL" = 0
case "$1" in
    locate-project) /bin/cat "$scratch/workspace-manifest"; exit 0 ;;
    test) ;;
    *) exit 99 ;;
esac
for arg do
    if [ "$arg" = --no-run ]; then
        /bin/cat "$scratch/artifacts"
        exit 0
    fi
done
if [ -f "$scratch/cargo-body" ]; then
    . "$scratch/cargo-body"
fi
if [ -f "$scratch/cargo-output" ]; then
    while IFS= read -r line; do
        case "$line" in
            *Running*|*Doc-tests*) printf '%s\n' "$line" >&2 ;;
            *) printf '%s\n' "$line" ;;
        esac
    done < "$scratch/cargo-output"
fi
exit "$(/bin/cat "$scratch/cargo-exit")"
"#;

fn cargo_fixture() -> Fixture {
    let mut fixture = Fixture::new();
    fixture.approve();
    executable(&fixture.scratch.join("bin/cargo"), CARGO);
    fs::remove_file(fixture.scratch.join("bin/node")).unwrap();
    fixture.path = fixture.scratch.join("bin").into_os_string();
    fixture.write("cargo-exit", "0");
    cargo_file(
        &fixture.project,
        "Cargo.toml",
        "[package]\nname = 'sample-app'\n",
    );
    fixture
}

fn cargo_file(root: &Path, path: &str, content: &str) -> PathBuf {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, content).unwrap();
    file
}

fn cargo_request(fixture: &Fixture, scope: Scope) -> TestRequest<'_> {
    TestRequest {
        runner: Some(RunnerKind::Cargo),
        package_dir: &fixture.project,
        ..fixture.request(scope)
    }
}

fn cargo_args(cwd: &Path, args: &[&str]) -> String {
    format!("cwd={}\n{}\nend\n", cwd.display(), args.join("\n"))
}

#[test]
fn cargo_run_streams_and_attributes_duplicate_workspace_headers() {
    let fixture = cargo_fixture();
    let root = &fixture.project;
    cargo_file(
        root,
        "Cargo.toml",
        "[workspace]\nmembers = ['crates/alpha', 'crates/beta']",
    );
    let alpha = root.join("crates/alpha");
    let beta = root.join("crates/beta");
    for (member, name) in [(&alpha, "alpha"), (&beta, "beta")] {
        cargo_file(member, "Cargo.toml", &format!("[package]\nname = '{name}'"));
        cargo_file(member, "src/lib.rs", "");
        cargo_file(member, "tests/it.rs", "");
    }
    cargo_file(&alpha, "tests/unharnessed.rs", "");
    cargo_file(&beta, "src/lib.rs", "#[test] fn unreported() {}");
    fixture.write(
        "workspace-manifest",
        root.join("Cargo.toml").to_str().unwrap(),
    );
    let output = include_str!("fixtures/cargo-test-workspace.txt")
        .replace(
            "running 2 tests\ntest before_abort",
            "running 3 tests\ntest before_abort",
        )
        .replace(
            "target/debug/build/alpha/ddc6c04ed04a5f47/out/it-ddc6c04ed04a5f47",
            "opaque/red/same",
        )
        .replace(
            "target/debug/build/beta/3359f629402722b5/out/it-3359f629402722b5",
            "opaque/blue/same",
        );
    let executables = output
        .lines()
        .filter(|line| line.trim_start().starts_with("Running "))
        .map(|line| line.rsplit_once(" (").unwrap().1.trim_end_matches(')'));
    let artifacts = executables
        .zip([&alpha, &alpha, &alpha, &beta, &beta])
        .map(|(executable, member)| {
            json!({
                "reason": "compiler-artifact",
                "executable": root.join(executable),
                "manifest_path": member.join("Cargo.toml"),
            })
            .to_string()
        })
        .collect::<Vec<_>>();
    assert_eq!(artifacts.len(), 5);
    fixture.write("artifacts", artifacts.join("\n") + "\n");
    fixture.write("cargo-output", output);
    fixture.write("cargo-exit", "101");
    let alias = fixture.scratch.join("alias");
    symlink(root, &alias).unwrap();
    let member = alias.join("crates/alpha");
    let request = TestRequest {
        project_root: &alias,
        package_dir: &member,
        options: RunnerOptions {
            cargo_features: vec!["serde".into(), "trace".into()],
            ..Default::default()
        },
        ..cargo_request(&fixture, Scope::All)
    };
    let events = until_completed(&run(&request, &fixture.trust).unwrap());
    for (package, directory) in [("alpha", &alpha), ("beta", &beta)] {
        let path = directory.join("tests/it.rs");
        let name = format!("{package} · test it");
        assert!(events.iter().any(|event| matches!(event,
            TestEvent::CargoTarget { file, source, label: Some(label) }
                if file == &path && source == &path && label == &name)));
    }
    let results = events
        .iter()
        .filter_map(|event| match event {
            TestEvent::Finished { file, test } => {
                Some((file.clone(), test.names.join("::"), test.status))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    use Status::{Failed, Passed, Skipped};
    assert_eq!(
        results,
        [
            (
                alpha.join("src/lib.rs"),
                "tests::captured_stdout".into(),
                Failed
            ),
            (
                alpha.join("src/lib.rs"),
                "tests::expected_panic".into(),
                Passed
            ),
            (alpha.join("src/lib.rs"), "tests::r#type".into(), Passed),
            (alpha.join("src/lib.rs"), "tests::skipped".into(), Skipped),
            (
                alpha.join("src/lib.rs"),
                "tests::skipped_with_reason".into(),
                Skipped
            ),
            (alpha.join("tests/it.rs"), "ordinary_pass".into(), Passed),
            (beta.join("src/lib.rs"), "before_abort".into(), Passed),
            (beta.join("src/lib.rs"), "crash".into(), Failed),
            (beta.join("src/lib.rs"), "unreported".into(), Failed),
            (beta.join("tests/it.rs"), "ordinary_pass".into(), Passed),
            (alpha.join("src/lib.rs"), "Wrapper (line 5)".into(), Passed),
            (alpha.join("src/lib.rs"), "Wrapper (line 1)".into(), Passed),
        ]
    );
    assert!(events.iter().any(|event| matches!(event,
        TestEvent::TestOutput { file, text, .. }
            if file == &alpha.join("src/lib.rs") && text.contains("first line\nsecond line"))));
    assert!(events.iter().any(|event| matches!(event, TestEvent::FileFinished { file, failed: true, message: Some(message) }
        if file == &beta.join("src/lib.rs") && message.contains("SIGABRT"))));
    let Some(TestEvent::Completed {
        report: Some(report),
        code: Some(101),
        signal: None,
    }) = events.last()
    else {
        panic!("expected failed Cargo completion: {events:?}");
    };
    let failure = report
        .files
        .iter()
        .find(|file| file.path == alpha.join("src/lib.rs"))
        .unwrap();
    assert!(failure.failed);
    let location = failure.tests[0].failures[0].location.as_ref().unwrap();
    assert_eq!(
        (location.file.as_path(), location.line, location.column),
        (alpha.join("src/lib.rs").as_path(), 17, Some(9))
    );
    let prefix = [
        "test",
        "--no-fail-fast",
        "--color",
        "never",
        "--workspace",
        "--features",
        "serde,trace",
    ];
    assert_eq!(
        fixture.read("cargo-args"),
        [
            cargo_args(
                &alpha,
                &["locate-project", "--workspace", "--message-format", "plain"]
            ),
            cargo_args(
                root,
                &[prefix.as_slice(), &["--no-run", "--message-format=json"]].concat()
            ),
            cargo_args(
                root,
                &[prefix.as_slice(), &["--", "--color", "never"]].concat()
            ),
        ]
        .concat()
    );
    assert_eq!(
        fixture.read("cargo-path").trim(),
        fixture.scratch.join("bin").to_str().unwrap()
    );
    fixture.write("cargo-args", "");
    fixture.write("cargo-output", "");
    fixture.write("cargo-exit", "0");
    let failed = results
        .into_iter()
        .filter(|(_, name, _)| matches!(name.as_str(), "tests::captured_stdout" | "crash"))
        .map(|(file, name, _)| (file, name.split("::").map(str::to_owned).collect()))
        .collect();
    let rerun = TestRequest {
        scope: Scope::Failed(failed),
        options: RunnerOptions {
            cargo_workspace_root: Some(alias.clone()),
            ..Default::default()
        },
        ..request
    };
    let events = until_completed(&run(&rerun, &fixture.trust).unwrap());
    assert!(matches!(
        events.last(),
        Some(TestEvent::Completed { code: Some(0), .. })
    ));
    assert_eq!(
        fixture.read("cargo-args"),
        [
            cargo_args(
                &alpha,
                &[
                    "test",
                    "--no-fail-fast",
                    "--color",
                    "never",
                    "-p",
                    "alpha",
                    "--lib",
                    "--",
                    "--color",
                    "never",
                    "--exact",
                    "tests::captured_stdout"
                ]
            ),
            cargo_args(
                &beta,
                &[
                    "test",
                    "--no-fail-fast",
                    "--color",
                    "never",
                    "-p",
                    "beta",
                    "--lib",
                    "--",
                    "--color",
                    "never",
                    "--exact",
                    "crash"
                ]
            ),
        ]
        .concat()
    );
}

#[test]
fn cargo_run_selects_conventional_targets_modules_and_grouped_failures() {
    let fixture = cargo_fixture();
    let root = &fixture.project;
    let lib = cargo_file(
        root,
        "src/lib.rs",
        "mod shared;\n#[path = \"different.rs\"] mod only_lib;\n",
    );
    cargo_file(root, "src/main.rs", "mod shared;\nfn main() {}");
    let shared = cargo_file(root, "src/shared.rs", "#[test] fn shared_case() {}");
    let only_lib = cargo_file(
        root,
        "src/different.rs",
        "mod inner { #[test] fn fast() {} #[test] fn slower() {} }",
    );
    let integration = cargo_file(root, "tests/it.rs", "#[test] fn exact() {}");
    let check = |scope, expected: &[&[&str]]| {
        fixture.write("cargo-args", "");
        let mut request = cargo_request(&fixture, scope);
        request.options.cargo_features.push("all".into());
        let events = until_completed(&run(&request, &fixture.trust).unwrap());
        assert!(
            matches!(
                events.last(),
                Some(TestEvent::Completed { code: Some(0), .. })
            ),
            "{events:?}"
        );
        let prefix = [
            "test",
            "--no-fail-fast",
            "--color",
            "never",
            "-p",
            "sample-app",
        ];
        assert_eq!(
            fixture.read("cargo-args"),
            expected
                .iter()
                .map(|selection| {
                    let split = selection.iter().position(|arg| *arg == "--").unwrap();
                    cargo_args(
                        root,
                        &[
                            prefix.as_slice(),
                            &selection[..split],
                            &["--all-features", "--", "--color", "never"],
                            &selection[split + 1..],
                        ]
                        .concat(),
                    )
                })
                .collect::<String>()
        );
    };
    check(
        Scope::File(shared.clone()),
        &[
            &["--lib", "--", "shared::"],
            &["--bin", "sample-app", "--", "shared::"],
        ],
    );
    check(
        Scope::Test {
            file: only_lib.clone(),
            names: vec!["inner".into()],
        },
        &[&["--lib", "--", "only_lib::inner::"]],
    );
    check(
        Scope::Test {
            file: integration.clone(),
            names: vec!["exact".into()],
        },
        &[&["--test", "it", "--", "--exact", "exact"]],
    );
    check(
        Scope::Test {
            file: lib,
            names: vec!["Greeting (line 7)".into()],
        },
        &[&["--doc", "--", "--exact", "src/lib.rs - Greeting (line 7)"]],
    );
    check(
        Scope::Failed(vec![
            (only_lib.clone(), vec!["inner".into(), "fast".into()]),
            (only_lib, vec!["inner".into(), "slower".into()]),
            (integration, vec!["exact".into()]),
        ]),
        &[
            &[
                "--lib",
                "--",
                "--exact",
                "only_lib::inner::fast",
                "only_lib::inner::slower",
            ],
            &["--test", "it", "--", "--exact", "exact"],
        ],
    );
}

#[test]
fn cargo_run_reloads_trust_between_failed_targets() {
    let fixture = cargo_fixture();
    let lib = cargo_file(&fixture.project, "src/lib.rs", "#[test] fn test_lib() {}");
    let it = cargo_file(&fixture.project, "tests/it.rs", "#[test] fn test_it() {}");
    fixture.write("cargo-body", "/bin/rm \"$scratch/support/trust.json\"\n");
    let request = cargo_request(
        &fixture,
        Scope::Failed(vec![
            (lib, vec!["test_lib".into()]),
            (it, vec!["test_it".into()]),
        ]),
    );
    let events = until_completed(&run(&request, &fixture.trust).unwrap());
    assert!(events.iter().any(
        |event| matches!(event, TestEvent::Output { stderr: true, bytes }
        if bytes == b"Project is not trusted\n")
    ));
    assert_eq!(fixture.read("cargo-args").matches("cwd=").count(), 1);
    assert!(matches!(
        run(&request, &fixture.trust),
        Err(TestError::Untrusted)
    ));
    assert_eq!(fixture.read("cargo-args").matches("cwd=").count(), 1);
}

#[test]
fn cargo_run_streams_before_exit_and_stop_reaps_the_process_group() {
    let fixture = cargo_fixture();
    cargo_file(&fixture.project, "src/lib.rs", "#[test] fn finished() {}");
    fixture.write(
        "cargo-body",
        r#"
/bin/sleep 60 &
child=$!
trap 'wait "$child" || :; trap - TERM; kill -TERM "$$"' TERM
printf '%s %s\n' "$$" "$child" > "$scratch/cargo-pids"
printf 'Running unittests src/lib.rs (opaque/test)\n' >&2
printf '\nrunning 1 test\ntest finished ... ok\n'
wait "$child"
"#,
    );
    let request = cargo_request(&fixture, Scope::All);
    let run = run(&request, &fixture.trust).unwrap();
    let finished = loop {
        match run.events().recv_timeout(TIMEOUT).unwrap() {
            TestEvent::Finished { test, .. } => break test,
            TestEvent::Completed { .. } => panic!("Cargo exited before streaming a test result"),
            _ => {}
        }
    };
    assert_eq!(finished.names, ["finished"]);
    let pids = fixture
        .read("cargo-pids")
        .split_whitespace()
        .map(|pid| pid.parse::<i32>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(pids.len(), 2);
    assert_eq!(unsafe { libc::getpgid(pids[1]) }, pids[0]);
    assert!(run.killer().kill());
    assert!(matches!(
        until_completed(&run).last(),
        Some(TestEvent::Completed {
            report: None,
            code: None,
            signal: Some(libc::SIGTERM),
        })
    ));
    for pid in pids {
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            -1,
            "Cargo descendant {pid} survived"
        );
    }
}
