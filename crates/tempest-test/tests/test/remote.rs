use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use serde_json::{Value, json};
use tempest_interpreter::{Interpreter, Remote};
use tempest_test::{
    Location, MARKER_ENV, REPORT_ENV, RemoteTestError, Report, RunnerKind, Scope, TestError,
    TestEvent, TestRequest, TestRun, run, run_on,
};

use crate::support::{
    cli::{quote, quoted},
    remote::{ALL, Call, FakeRemote, Kind, REMOTE_ROOT, WAIT, gone, wait_until},
};

const TIMEOUT: Duration = Duration::from_secs(15);
const GATE: &str = r#"
    : > "$scratch/ready"
    while [ ! -e "$scratch/gate" ]; do /bin/sleep 0.02; done
"#;

struct Fixture {
    fake: FakeRemote,
    package: PathBuf,
    file: PathBuf,
    runner: RunnerKind,
}

impl Fixture {
    fn new(runner: RunnerKind) -> Self {
        let fake = FakeRemote::new(true);
        let package = fake
            .env()
            .project_root
            .join("member")
            .canonicalize()
            .unwrap();
        let file = package.join("math.test.js");
        let name = match runner {
            RunnerKind::Jest => "jest",
            RunnerKind::Vitest => "vitest",
            RunnerKind::Mocha => "mocha",
            _ => unreachable!(),
        };
        fs::write(&file, "test('selected', () => {});").unwrap();
        fs::write(
            package.join("package.json"),
            json!({"devDependencies": {name: "1"}}).to_string(),
        )
        .unwrap();
        let shims = package.join("node_modules/.bin");
        fs::create_dir_all(&shims).unwrap();
        fs::hard_link(
            Path::new(fake.env().path_env).join("node"),
            shims.join(name),
        )
        .unwrap();
        Self {
            fake,
            package,
            file,
            runner,
        }
    }

    fn request(&self, scope: Scope) -> TestRequest<'_> {
        TestRequest {
            project_root: self.fake.env().project_root,
            package_dir: &self.package,
            scope,
            runner: Some(self.runner),
            coverage: false,
            options: Default::default(),
            invocation_events: false,
            path_env: OsStr::new("/nonexistent-tempest-node-path"),
        }
    }

    fn connect(&self, kind: Kind) -> Remote {
        Remote::connect(&self.fake.interpreter(kind), &self.fake.env()).unwrap()
    }

    fn start(&self, kind: Kind, scope: Scope) -> TestRun {
        self.fake.cli.children.expect_spawns(1);
        run_on(
            &self.request(scope),
            &self.connect(kind),
            self.fake.env().trust,
        )
        .unwrap()
    }

    fn workload(&self, before_report: &str) {
        let scratch = quote(self.fake.cli.path());
        let project = quote(self.package.parent().unwrap());
        let remote_root = quoted(REMOTE_ROOT);
        self.fake.workload(&format!(
            r#"set -eu
            scratch={scratch}
            project={project}
            remote_root={remote_root}
            output=${{TEMPEST_TEST_REPORT:-}}
            reporter=
            for arg do
                case "$arg" in
                    --outputFile=*|--outputFile.json=*) output=${{arg#*=}} ;;
                    --reporters=*|--reporter=*.mjs) reporter=${{arg#*=}} ;;
                    *.cjs) reporter=$arg ;;
                esac
            done
            test -f "$project${{reporter#"$remote_root"}}" || test -f "$reporter"
            case "$output" in
                "$remote_root"/*) output="$project${{output#"$remote_root"}}" ;;
            esac
            {before_report}
            while IFS= read -r record; do
                printf '%s%s\n' "$TEMPEST_TEST_MARKER" "$record"
            done < "$scratch/records"
            /bin/cat "$scratch/report" > "$output"
            "#
        ));
    }

    fn records(&self, files: &[(&str, &[&str])]) {
        let mut records = Vec::new();
        let mut report = Vec::new();
        for &(file, names) in files {
            let failures = [
                format!("plain stack\n    at {file}:7:3"),
                format!("URL stack\n    at fn (file://{file}:7:3)"),
            ];
            let mut tests = Vec::new();
            for &name in names {
                records.extend([
                    json!({"event": "start", "file": file, "names": [name]}),
                    json!({"event": "result", "file": file, "names": [name],
                           "status": "failed", "messages": failures}),
                ]);
                tests.push(json!({
                    "title": name, "status": "failed", "failureMessages": failures,
                }));
            }
            records.push(json!({"event": "file", "file": file, "failed": true}));
            report.push(json!({"name": file, "status": "failed", "assertionResults": tests}));
        }
        let lines = records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(self.fake.cli.path().join("records"), format!("{lines}\n")).unwrap();
        fs::write(
            self.fake.cli.path().join("report"),
            json!({"testResults": report}).to_string(),
        )
        .unwrap();
    }

    fn results(&self, run: &TestRun) -> Vec<TestEvent> {
        let events = collect(run);
        self.assert_no_children();
        assert!(self.staging().is_empty());
        events
    }

    fn assert_no_children(&self) {
        self.fake.cli.children.assert_gone();
        self.fake.assert_remote_gone(WAIT);
    }

    fn staging(&self) -> Vec<PathBuf> {
        fs::read_dir(self.fake.env().project_root)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".tempest-"))
            .map(|entry| entry.path())
            .collect()
    }
}

fn collect(run: &TestRun) -> Vec<TestEvent> {
    let mut events = Vec::new();
    loop {
        let event = run.events().recv_timeout(TIMEOUT).unwrap();
        let completed = matches!(event, TestEvent::Completed { .. });
        events.push(event);
        if completed {
            return events;
        }
    }
}

fn report(events: &[TestEvent]) -> &Report {
    match events.last().unwrap() {
        TestEvent::Completed {
            report: Some(report),
            code: Some(0),
            signal: None,
        } => report,
        event => panic!("expected a successful report, got {event:?} in {events:?}"),
    }
}

fn event_file(event: &TestEvent) -> Option<&Path> {
    match event {
        TestEvent::Started { file, .. }
        | TestEvent::Finished { file, .. }
        | TestEvent::FileFinished { file, .. } => Some(file),
        _ => None,
    }
}

fn stderr(events: &[TestEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            TestEvent::Output {
                stderr: true,
                bytes,
            } => Some(String::from_utf8_lossy(bytes)),
            _ => None,
        })
        .collect()
}

fn assert_locations(fixture: &Fixture, kind: Kind) {
    let remote_file = format!("{REMOTE_ROOT}/member/math.test.js");
    fixture.records(&[(&remote_file, &["selected"])]);
    fixture.workload("");
    let events = fixture.results(&fixture.start(kind, Scope::All));
    let paths: Vec<_> = events.iter().filter_map(event_file).collect();
    assert_eq!(paths, [&fixture.file; 3]);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TestEvent::Started { .. }))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TestEvent::FileFinished { .. }))
    );
    let streamed = events
        .iter()
        .find_map(|event| match event {
            TestEvent::Finished { test, .. } => Some(test),
            _ => None,
        })
        .unwrap();
    let files = &report(&events).files;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, fixture.file);
    assert!(paths.iter().all(|path| !path.starts_with(REMOTE_ROOT)));
    assert!(files.iter().all(|file| !file.path.starts_with(REMOTE_ROOT)));
    for test in [streamed, &files[0].tests[0]] {
        let exact = Location {
            file: fixture.file.clone(),
            line: 7,
            column: Some(3),
        };
        assert_eq!(
            test.failures
                .iter()
                .map(|failure| failure.location.as_ref())
                .collect::<Vec<_>>(),
            [Some(&exact), Some(&exact)]
        );
    }
}

#[test]
fn jest_results_from_each_remote_interpreter_come_back_with_local_paths() {
    for kind in ALL {
        assert_locations(&Fixture::new(RunnerKind::Jest), kind);
    }
}

#[test]
fn vitest_and_mocha_results_come_back_with_local_paths() {
    assert_locations(&Fixture::new(RunnerKind::Vitest), Kind::Container);
    let mocha = Fixture::new(RunnerKind::Mocha);
    assert_locations(&mocha, Kind::Container);
    let calls = mocha.fake.launch_calls();
    let output = &calls[0].environment[REPORT_ENV];
    assert!(output.starts_with(&format!("{REMOTE_ROOT}/.tempest-")));
    assert!(output.ends_with("/result.json"));
}

#[test]
fn remote_argv_uses_remote_paths_for_runner_reporter_output_and_scope() {
    let fixture = Fixture::new(RunnerKind::Jest);
    let file = format!("{REMOTE_ROOT}/member/math.test.js");
    fixture.records(&[(&file, &["selected"])]);
    fixture.workload("");
    fixture.results(&fixture.start(Kind::Container, Scope::File(fixture.file.clone())));
    let calls = fixture.fake.launch_calls();
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call.cwd, Path::new(REMOTE_ROOT).join("member"));
    assert_eq!(
        call.program,
        format!("{REMOTE_ROOT}/member/node_modules/.bin/jest")
    );
    let [json, output, location, reporter, run_by_path, scope] = call.args.as_slice() else {
        panic!("unexpected args: {:?}", call.args);
    };
    assert_eq!(json, "--json");
    assert!(output.starts_with(&format!("--outputFile={REMOTE_ROOT}/.tempest-")));
    assert!(output.ends_with("/result.json"));
    assert_eq!(location, "--testLocationInResults");
    assert!(reporter.starts_with(&format!("--reporters={REMOTE_ROOT}/.tempest-")));
    assert!(reporter.ends_with("/jest-reporter.cjs"));
    assert_eq!(run_by_path, "--runTestsByPath");
    assert_eq!(scope, &file);
    let marker = &call.environment[MARKER_ENV];
    assert!(call.argv.windows(2).any(|args| args == ["-e", MARKER_ENV]));
    assert!(call.argv.iter().all(|arg| !arg.contains(marker)));
}

#[test]
fn scoped_and_failed_reruns_filter_with_local_paths() {
    let fixture = Fixture::new(RunnerKind::Jest);
    let file = format!("{REMOTE_ROOT}/member/math.test.js");
    let other = fixture.package.join("other.test.js");
    let remote_other = format!("{REMOTE_ROOT}/member/other.test.js");
    fs::write(&other, "").unwrap();
    fixture.records(&[
        (&file, &["selected", "excluded"]),
        (&remote_other, &["other"]),
    ]);
    fixture.workload("");
    let events = fixture.results(&fixture.start(
        Kind::Container,
        Scope::Test {
            file: fixture.file.clone(),
            names: vec!["selected".into()],
        },
    ));
    assert!(
        events
            .iter()
            .filter_map(event_file)
            .all(|file| file == fixture.file)
    );
    let names = events
        .iter()
        .filter_map(|event| match event {
            TestEvent::Started { names, .. } => Some(names.as_slice()),
            TestEvent::Finished { test, .. } => Some(test.names.as_slice()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(names, [&["selected"]; 2]);
    assert_eq!(report(&events).files[0].tests.len(), 1);
    assert_eq!(report(&events).files[0].tests[0].names, ["selected"]);

    let events = fixture.results(&fixture.start(
        Kind::Container,
        Scope::Failed(vec![
            (fixture.file.clone(), vec!["selected".into()]),
            (other.clone(), vec!["other".into()]),
        ]),
    ));
    assert_eq!(fixture.fake.launch_calls().len(), 3);
    assert_eq!(
        report(&events)
            .files
            .iter()
            .map(|file| &file.path)
            .collect::<Vec<_>>(),
        [&fixture.file, &other]
    );
}

#[test]
fn starts_without_node_on_the_host_path() {
    let fixture = Fixture::new(RunnerKind::Jest);
    assert_eq!(
        fixture.request(Scope::All).path_env,
        OsStr::new("/nonexistent-tempest-node-path"),
    );
    fixture.records(&[(&format!("{REMOTE_ROOT}/member/math.test.js"), &["selected"])]);
    fixture.workload("");
    assert_eq!(
        report(&fixture.results(&fixture.start(Kind::Container, Scope::All)))
            .files
            .len(),
        1
    );
}

#[test]
fn a_missing_remote_runner_surfaces_as_exit_code_and_stderr() {
    let fixture = Fixture::new(RunnerKind::Jest);
    fixture
        .fake
        .workload("printf 'executable file not found\\n' >&2; exit 127");
    let events = fixture.results(&fixture.start(Kind::Container, Scope::All));
    assert!(matches!(
        events.last(),
        Some(TestEvent::Completed {
            report: None,
            code: Some(127),
            signal: None
        })
    ));
    assert_eq!(stderr(&events), "executable file not found\n");
}

#[test]
fn results_outside_the_mapped_root_are_dropped_with_a_note() {
    let fixture = Fixture::new(RunnerKind::Jest);
    let outside = "/usr/lib/node_modules/x.test.js";
    fixture.records(&[
        (outside, &["outside"]),
        (&format!("{REMOTE_ROOT}/member/math.test.js"), &["selected"]),
    ]);
    fixture.workload("");
    let events = fixture.results(&fixture.start(Kind::Container, Scope::All));
    assert_eq!(
        events.iter().filter_map(event_file).collect::<Vec<_>>(),
        [&fixture.file; 3]
    );
    assert_eq!(report(&events).files.len(), 1);
    assert_eq!(report(&events).files[0].path, fixture.file);
    assert_eq!(
        stderr(&events),
        format!("Test result outside the mapped root: {outside}\n")
    );
}

#[test]
fn results_through_a_symlink_outside_the_mapped_root_are_dropped_with_a_note() {
    let fixture = Fixture::new(RunnerKind::Jest);
    let sibling = fixture.fake.cli.path().join("sibling");
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("escape.test.js"), "").unwrap();
    symlink(&sibling, fixture.package.join("linked")).unwrap();
    let outside = format!("{REMOTE_ROOT}/member/linked/escape.test.js");
    fixture.records(&[
        (&outside, &["outside"]),
        (&format!("{REMOTE_ROOT}/member/math.test.js"), &["selected"]),
    ]);
    fixture.workload("");
    let events = fixture.results(&fixture.start(Kind::Container, Scope::All));
    assert_eq!(
        events.iter().filter_map(event_file).collect::<Vec<_>>(),
        [&fixture.file; 3]
    );
    assert_eq!(report(&events).files.len(), 1);
    assert_eq!(report(&events).files[0].path, fixture.file);
    assert_eq!(
        stderr(&events),
        format!("Test result outside the mapped root: {outside}\n")
    );
}

#[test]
fn staging_directory_is_private_self_ignored_and_removed() {
    let fixture = Fixture::new(RunnerKind::Jest);
    fixture.records(&[]);
    fixture.workload(GATE);
    let run = fixture.start(Kind::Container, Scope::All);
    wait_until(WAIT, || fixture.fake.cli.path().join("ready").exists());
    let staging = fixture.staging();
    assert_eq!(staging.len(), 1);
    assert_eq!(
        fs::metadata(&staging[0]).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::read_to_string(staging[0].join(".gitignore")).unwrap(),
        "*\n"
    );
    fs::write(fixture.fake.cli.path().join("gate"), []).unwrap();
    report(&fixture.results(&run));
}

#[test]
fn coverage_and_unsupported_runners_are_refused_before_any_spawn() {
    let fixture = Fixture::new(RunnerKind::Jest);
    let remote = fixture.connect(Kind::Container);
    let mut request = fixture.request(Scope::All);
    let before = fixture.fake.cli.children.pids();
    request.coverage = true;
    let trust = fixture.fake.env().trust;
    assert!(matches!(
        run_on(&request, &remote, trust),
        Err(RemoteTestError::CoverageUnsupported)
    ));
    request.coverage = false;
    for kind in [
        RunnerKind::Karma,
        RunnerKind::Playwright,
        RunnerKind::Cypress,
    ] {
        request.runner = Some(kind);
        assert!(matches!(
            run_on(&request, &remote, trust),
            Err(RemoteTestError::RunnerUnsupported(rejected)) if rejected == kind
        ));
    }
    assert_eq!(fixture.fake.cli.children.pids(), before);
    assert!(fixture.staging().is_empty());
    fixture.assert_no_children();
}

#[test]
fn local_interpreter_uses_the_existing_local_run() {
    let fixture = Fixture::new(RunnerKind::Jest);
    let env = fixture.fake.env();
    let local = Remote::connect(&Interpreter::Local, &env).unwrap();
    fixture.records(&[(fixture.file.to_str().unwrap(), &["selected"])]);
    fixture.workload("");
    let path = Path::new(env.path_env);
    fixture.fake.cli.install(
        "jest",
        &fs::read_to_string(fixture.fake.cli.path().join("workload")).unwrap(),
    );
    let shim = fixture.package.join("node_modules/.bin/jest");
    fs::remove_file(&shim).unwrap();
    symlink(path.join("jest"), &shim).unwrap();
    symlink(path.join("jest.body"), shim.with_extension("body")).unwrap();
    let mut request = fixture.request(Scope::All);
    request.path_env = env.path_env;
    fixture.fake.cli.children.expect_spawns(2);
    let events = collect(&run(&request, env.trust).unwrap());
    let on = fixture.results(&run_on(&request, &local, env.trust).unwrap());
    report(&events);
    assert_eq!(events, on);
}

fn held_runner(
    fixture: &Fixture,
    kind: Kind,
    scope: Scope,
    on_term: &str,
) -> (TestRun, Call, libc::pid_t) {
    fixture.records(&[]);
    // The client can close the pipe before the shell reports its interrupted sleep.
    fixture.workload(&format!(
        "exec 2>\"$scratch/runner-stderr\"\ntrap {} TERM\n{GATE}",
        quoted(on_term)
    ));
    let run = fixture.start(kind, scope);
    wait_until(WAIT, || {
        fixture.fake.cli.path().join("ready").exists() && !fixture.fake.remote_pids().is_empty()
    });
    let launch = fixture.fake.launch_calls().pop().unwrap();
    let pid = fixture.fake.remote_pids()[0];
    assert!(!gone(launch.pid) && !gone(-launch.pid));
    assert_ne!(launch.pid, pid);
    assert!(!gone(pid) && !gone(-pid));
    (run, launch, pid)
}

fn assert_cancel_argv(fixture: &Fixture, kind: Kind, launch: &Call) {
    let kills = fixture.fake.kill_calls();
    let [kill] = kills.as_slice() else {
        panic!("expected one kill for {kind:?}, got {kills:?}");
    };
    assert_eq!(kill.token, launch.token);
    match kind {
        Kind::Image => assert_eq!(
            kill.argv,
            ["-H", &launch.argv[1], "rm", "-f", &launch.token]
        ),
        Kind::Container | Kind::Compose => {
            assert_eq!(
                kill.argv,
                [
                    "-H",
                    &launch.argv[1],
                    "exec",
                    &launch.target,
                    "node",
                    "-e",
                    include_str!("../../../tempest-interpreter/src/remote/killer.js"),
                    "--",
                    &launch.token
                ]
            );
        }
        Kind::Ssh => {
            assert_eq!(kill.target, launch.target);
            assert_eq!(
                kill.argv[..kill.argv.len() - 1],
                launch.argv[..launch.argv.len() - 1]
            );
            assert!(
                kill.argv
                    .last()
                    .unwrap()
                    .ends_with(&format!("'--' '{}'", launch.token))
            );
        }
    }
}

fn assert_signal(events: &[TestEvent]) {
    assert!(
        matches!(
            events.last(),
            Some(TestEvent::Completed {
                code: None,
                signal: Some(libc::SIGTERM),
                ..
            })
        ),
        "{events:?}"
    );
}

fn failed_scope(fixture: &Fixture) -> Scope {
    let other = fixture.package.join("other.test.js");
    fs::write(&other, "").unwrap();
    Scope::Failed(vec![
        (fixture.file.clone(), vec!["first".into()]),
        (other, vec!["second".into()]),
    ])
}

#[test]
fn local_only_kill_leaves_the_remote_runner_alive() {
    for kind in ALL {
        let fixture = Fixture::new(RunnerKind::Jest);
        fixture.fake.ignore_kills();
        let (run, launch, pid) = held_runner(&fixture, kind, Scope::All, "exit 143");
        assert!(run.killer().kill());
        assert_signal(&collect(&run));
        fixture
            .fake
            .cli
            .children
            .assert_pid_gone_within(launch.pid, WAIT);
        assert!(!gone(pid) && !gone(-pid), "{kind:?}");
        assert_cancel_argv(&fixture, kind, &launch);
        fixture.fake.kill_remote_for_cleanup();
        assert!(gone(pid) && gone(-pid));
        fixture.assert_no_children();
        assert!(fixture.staging().is_empty());
    }
}

#[test]
fn kill_stops_the_remote_runner_and_the_local_client() {
    for kind in ALL {
        let fixture = Fixture::new(RunnerKind::Jest);
        let (run, launch, pid) = held_runner(&fixture, kind, Scope::All, "exit 143");
        let killer = run.killer();
        assert!(killer.kill());
        assert_signal(&fixture.results(&run));
        assert!(!killer.kill());
        fixture
            .fake
            .cli
            .children
            .assert_pid_gone_within(launch.pid, WAIT);
        assert!(gone(pid) && gone(-pid));
        assert_cancel_argv(&fixture, kind, &launch);
    }
}

#[test]
fn drop_stops_the_remote_runner_and_the_local_client() {
    for kind in ALL {
        let fixture = Fixture::new(RunnerKind::Jest);
        let (run, launch, pid) = held_runner(&fixture, kind, Scope::All, "exit 143");
        let killer = run.killer();
        drop(run);
        wait_until(WAIT, || fixture.staging().is_empty());
        assert!(!killer.kill());
        fixture
            .fake
            .cli
            .children
            .assert_pid_gone_within(launch.pid, WAIT);
        fixture.assert_no_children();
        assert!(gone(pid) && gone(-pid));
        assert_cancel_argv(&fixture, kind, &launch);
    }
}

#[test]
fn cancel_between_failed_rerun_jobs_starts_no_further_remote_process() {
    let fixture = Fixture::new(RunnerKind::Jest);
    let (run, _, _) = held_runner(
        &fixture,
        Kind::Container,
        failed_scope(&fixture),
        "exit 143",
    );
    assert!(run.killer().kill());
    assert_signal(&fixture.results(&run));
    assert_eq!(fixture.fake.launch_calls().len(), 1);
}

#[test]
fn refuses_an_untrusted_root_without_spawning_for_every_interpreter() {
    for kind in ALL {
        let fixture = Fixture::new(RunnerKind::Jest);
        let remote = fixture.connect(kind);
        let trust = fixture.fake.env().trust;
        let pids = fixture.fake.cli.children.pids();
        let request_count = fixture.fake.engine_requests().len();
        fs::remove_file(trust.directory().join("trust.json")).unwrap();
        let result = run_on(&fixture.request(Scope::All), &remote, trust);
        assert!(matches!(
            result,
            Err(RemoteTestError::Test(TestError::Untrusted))
        ));
        assert_eq!(pids, fixture.fake.cli.children.pids());
        assert_eq!(request_count, fixture.fake.engine_requests().len());
        assert!(fixture.staging().is_empty());
        fixture.assert_no_children();
    }
}

#[test]
fn trust_revoked_between_jobs_stops_the_run_without_another_spawn() {
    let fixture = Fixture::new(RunnerKind::Jest);
    let (run, _, _) = held_runner(
        &fixture,
        Kind::Container,
        failed_scope(&fixture),
        "exit 143",
    );
    fs::remove_file(fixture.fake.env().trust.directory().join("trust.json")).unwrap();
    fs::write(fixture.fake.cli.path().join("gate"), []).unwrap();
    let events = fixture.results(&run);
    assert!(matches!(
        events.last(),
        Some(TestEvent::Completed {
            report: None,
            code: None,
            signal: None
        })
    ));
    assert_eq!(stderr(&events), "Project is not trusted\n");
    assert_eq!(fixture.fake.launch_calls().len(), 1);
    assert!(fixture.fake.kill_calls().is_empty());
}

#[test]
fn a_finished_remote_run_records_no_kill_argv() {
    for kind in ALL {
        let fixture = Fixture::new(RunnerKind::Jest);
        fixture.records(&[]);
        fixture.workload("");
        let run = fixture.start(kind, Scope::All);
        report(&fixture.results(&run));
        assert!(!run.killer().kill());
        drop(run);
        assert!(fixture.fake.kill_calls().is_empty(), "{kind:?}");
    }
}

#[test]
fn late_remote_report_write_after_cancel_leaves_no_staging_directory() {
    let fixture = Fixture::new(RunnerKind::Jest);
    let (run, launch, _) = held_runner(
        &fixture,
        Kind::Container,
        Scope::All,
        r#"
        trap '' TERM
        /bin/sleep 0.3
        /bin/mkdir -p "${output%/*}"
        /bin/cat "$scratch/report" > "$output"
        : > "$scratch/late-write"
        exit 143
        "#,
    );
    assert!(run.killer().kill());
    let events = collect(&run);
    assert_signal(&events);
    thread::sleep(Duration::from_secs(1));
    assert!(
        fixture.fake.cli.path().join("late-write").is_file(),
        "{events:?}, {:?}",
        fs::read_to_string(fixture.fake.cli.path().join("runner-stderr"))
    );
    assert!(fixture.staging().is_empty(), "{:?}", fixture.staging());
    assert_cancel_argv(&fixture, Kind::Container, &launch);
    fixture.assert_no_children();
}

#[test]
fn a_failed_remote_kill_is_reported_and_still_removes_the_staging_directory() {
    let fixture = Fixture::new(RunnerKind::Jest);
    fixture.fake.rm_misses(1);
    fixture.fake.fail_rm();
    let (run, launch, pid) = held_runner(&fixture, Kind::Image, Scope::All, "exit 143");
    assert!(run.killer().kill());
    let events = collect(&run);
    assert_signal(&events);
    assert_eq!(stderr(&events), "remote process may still be running\n");
    assert!(fixture.staging().is_empty(), "{:?}", fixture.staging());
    fixture
        .fake
        .cli
        .children
        .assert_pid_gone_within(launch.pid, WAIT);
    assert!(!gone(pid) && !gone(-pid));
    let kills = fixture.fake.kill_calls();
    assert!(kills.len() > 1, "{kills:?}");
    for kill in &kills {
        assert_eq!(
            kill.argv,
            ["-H", &launch.argv[1], "rm", "-f", &launch.token]
        );
    }
    fixture.fake.kill_remote_for_cleanup();
    fixture.assert_no_children();
}

#[test]
fn a_remote_staging_removal_error_is_reported_once() {
    let fixture = Fixture::new(RunnerKind::Jest);
    let (run, _, _) = held_runner(&fixture, Kind::Container, Scope::All, "exit 143");
    let staging = fixture.staging().pop().unwrap().canonicalize().unwrap();
    fs::remove_dir_all(&staging).unwrap();
    fs::write(&staging, []).unwrap();
    assert!(run.killer().kill());
    let events = collect(&run);
    fs::remove_file(&staging).unwrap();
    fixture.assert_no_children();
    assert_signal(&events);
    let stderr = stderr(&events);
    let lines: Vec<_> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "{stderr:?}");
    assert!(
        lines[0].starts_with(&format!(
            "Could not remove remote test staging directory {}: ",
            staging.display()
        )),
        "{stderr:?}"
    );
}

#[test]
fn a_spawn_failure_after_staging_removes_the_staging_directory() {
    let fixture = Fixture::new(RunnerKind::Jest);
    let remote = fixture.connect(Kind::Container);
    fs::remove_file(Path::new(fixture.fake.env().path_env).join("docker")).unwrap();
    let pids = fixture.fake.cli.children.pids();
    let result = run_on(
        &fixture.request(Scope::All),
        &remote,
        fixture.fake.env().trust,
    );
    assert!(
        matches!(result, Err(RemoteTestError::Interpreter(_))),
        "{:?}",
        result.err()
    );
    assert_eq!(fixture.fake.cli.children.pids(), pids);
    assert!(fixture.fake.launch_calls().is_empty());
    assert!(fixture.staging().is_empty(), "{:?}", fixture.staging());
    fixture.assert_no_children();
}
