use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::{Value, json};
use tempest_interpreter::{Interpreter, Remote};
use tempest_test::{
    Location, MARKER_ENV, REPORT_ENV, RemoteTestError, Report, RunnerKind, Scope, TestEvent,
    TestRequest, TestRun, run, run_on,
};

use crate::support::{
    cli::{quote, quoted},
    remote::{ALL, FakeRemote, Kind, REMOTE_ROOT, WAIT, wait_until},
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
