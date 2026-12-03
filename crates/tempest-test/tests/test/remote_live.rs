use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use tempest_interpreter::{DockerEnv, Endpoint, Interpreter, Remote, TlsFiles};
use tempest_process::{
    Collected, Limits, ProcessError, Spec, Termination, collect, find_executable,
};
use tempest_project::TrustStore;
use tempest_test::{RunnerKind, Scope, Status, TestEvent, TestRequest, TestRun, run_on};

use crate::support::cli::{Cli, quote};

const IMAGE: &str = "node:22-alpine";
const WAIT: Duration = Duration::from_secs(10);
const RUN_WAIT: Duration = Duration::from_secs(30);
static FIXTURE: Mutex<()> = Mutex::new(());

struct LiveJest {
    cli: Cli,
    project: PathBuf,
    docker: PathBuf,
    host_path: OsString,
    cli_path: OsString,
    config: PathBuf,
    trust: TrustStore,
    endpoint: Endpoint,
    name: PathBuf,
}

impl LiveJest {
    fn start() -> Option<Self> {
        if env::var("TEMPEST_DOCKER_LIVE").as_deref() != Ok("1") {
            eprintln!("skipped: set TEMPEST_DOCKER_LIVE=1");
            return None;
        }
        let project = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/jest-sample")
            .canonicalize()
            .unwrap();
        if !project.join("node_modules").is_dir() {
            eprintln!("skipped: prepare fixtures/jest-sample/node_modules with prepare.sh");
            return None;
        }
        let host_path = env::var_os("PATH").unwrap_or_default();
        let Some(docker) = find_executable(OsStr::new("docker"), &host_path) else {
            eprintln!("skipped: Docker CLI is missing");
            return None;
        };
        let image = docker_call(&docker, &host_path, &["image", "inspect", IMAGE], WAIT);
        if !image.is_ok_and(|output| output.code == Some(0)) {
            eprintln!("skipped: {IMAGE} must be available on the selected daemon");
            return None;
        }

        let config = env::var_os("DOCKER_CONFIG").map_or_else(
            || {
                PathBuf::from(env::var_os("HOME").expect("Docker configuration home"))
                    .join(".docker")
            },
            PathBuf::from,
        );
        let endpoint = endpoint(&docker, &host_path, &config);
        let cli = Cli::new(false);
        let mut trust = TrustStore::load(cli.env().trust.directory());
        trust.trust(&project).unwrap();
        let name = cli.path().join("container-name");
        // Record the exact disposable name before Docker sees the request, and
        // suppress pulls even if the image goes away after the preflight.
        cli.install(
            "docker",
            &format!(
                r#"
                remaining=$#
                while [ "$remaining" -gt 0 ]; do
                    word=$1
                    shift
                    remaining=$((remaining - 1))
                    if [ "$word" = run ] && [ "${{1-}}" = --rm ] &&
                       [ "${{2-}}" = --init ] && [ "${{3-}}" = --name ]; then
                        printf '%s\n' "$4" > {name}.tmp &&
                            /bin/mv {name}.tmp {name} || exit 125
                        set -- "$@" run --pull=never
                    else
                        set -- "$@" "$word"
                    fi
                done
                exec {docker} "$@"
                "#,
                name = quote(&name),
                docker = quote(&docker),
            ),
        );
        let cli_path = env::join_paths(
            std::iter::once(PathBuf::from(cli.env().path_env)).chain(env::split_paths(&host_path)),
        )
        .unwrap();
        Some(Self {
            cli,
            project,
            docker,
            host_path,
            cli_path,
            config,
            trust,
            endpoint,
            name,
        })
    }

    fn run(&self, scope: Scope) -> LiveRun {
        let remote = Remote::connect(
            &Interpreter::Image {
                endpoint: self.endpoint.clone(),
                image: IMAGE.into(),
                remote_root: "/work".into(),
            },
            &DockerEnv {
                project_root: &self.project,
                trust: &self.trust,
                path_env: &self.cli_path,
                config_dir: &self.config,
            },
        )
        .unwrap();
        LiveRun(
            run_on(
                &TestRequest {
                    project_root: &self.project,
                    package_dir: &self.project,
                    scope,
                    runner: Some(RunnerKind::Jest),
                    coverage: false,
                    options: Default::default(),
                    invocation_events: false,
                    path_env: &self.host_path,
                },
                &remote,
                &self.trust,
            )
            .unwrap(),
        )
    }

    fn name(&self) -> Option<String> {
        let name = fs::read_to_string(&self.name).ok()?.trim().to_owned();
        let token = name.strip_prefix("tempest-")?;
        if token.len() != 32 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        Some(name)
    }

    fn assert_removed(&self, deadline: Instant) {
        let name = self.name().expect("Docker image launch was not recorded");
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "{name} survived the Docker run");
            let output = docker_call(
                &self.docker,
                &self.host_path,
                &["container", "ls", "--all", "--format", "{{.Names}}"],
                remaining,
            )
            .unwrap();
            assert_eq!(
                output.code,
                Some(0),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            if !String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line == name)
            {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        self.cli.children.assert_gone();
        assert!(fs::read_dir(&self.project).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".tempest-")
        }));
    }
}

impl Drop for LiveJest {
    fn drop(&mut self) {
        if let Some(name) = self.name() {
            let result = docker_call(&self.docker, &self.host_path, &["rm", "-f", &name], WAIT);
            if !thread::panicking() {
                let output = result.unwrap();
                assert!(
                    output.code == Some(0)
                        || String::from_utf8_lossy(&output.stderr).contains("No such container"),
                    "failed to clean up {name}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        }
    }
}

fn endpoint(docker: &Path, path: &OsStr, config: &Path) -> Endpoint {
    if let Ok(context) = env::var("DOCKER_CONTEXT")
        && !context.is_empty()
    {
        return Endpoint::context(&context).unwrap();
    }
    if let Ok(host) = env::var("DOCKER_HOST")
        && !host.is_empty()
    {
        let mut endpoint = Endpoint::parse(&host).unwrap();
        if let Endpoint::Tcp { tls, .. } = &mut endpoint
            && env::var_os("DOCKER_TLS_VERIFY").is_some_and(|value| !value.is_empty())
        {
            let certificates =
                env::var_os("DOCKER_CERT_PATH").map_or_else(|| config.to_owned(), PathBuf::from);
            *tls = Some(TlsFiles {
                ca: certificates.join("ca.pem"),
                cert: certificates.join("cert.pem"),
                key: certificates.join("key.pem"),
            });
        }
        return endpoint;
    }
    let output = docker_call(docker, path, &["context", "show"], WAIT).unwrap();
    assert_eq!(output.code, Some(0));
    Endpoint::context(std::str::from_utf8(&output.stdout).unwrap().trim()).unwrap()
}

fn docker_call(
    docker: &Path,
    path: &OsStr,
    args: &[&str],
    timeout: Duration,
) -> Result<Collected, ProcessError> {
    collect(
        &Spec {
            program: docker.to_owned(),
            args: args.iter().map(OsString::from).collect(),
            cwd: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            env: vec![("PATH".into(), path.into())],
            env_remove: Vec::new(),
        },
        b"",
        timeout,
        Limits {
            stdout: 1024 * 1024,
            stderr: 64 * 1024,
        },
        Termination::Immediate,
    )
}

struct LiveRun(TestRun);

impl LiveRun {
    fn next(&self, deadline: Instant) -> TestEvent {
        self.0
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
    }
}

impl Drop for LiveRun {
    fn drop(&mut self) {
        self.0.killer().kill();
        let deadline = Instant::now() + WAIT;
        while let Ok(event) = self
            .0
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            if matches!(event, TestEvent::Completed { .. }) {
                break;
            }
        }
    }
}

#[test]
#[ignore = "requires TEMPEST_DOCKER_LIVE=1, a local image and the prepared Jest fixture"]
fn live_jest_in_a_docker_image_reports_local_paths() {
    let _fixture = FIXTURE.lock().unwrap_or_else(|error| error.into_inner());
    let Some(live) = LiveJest::start() else {
        return;
    };
    let expected = live
        .project
        .join("src/math.test.js")
        .canonicalize()
        .unwrap();
    let run = live.run(Scope::File(expected.clone()));
    let deadline = Instant::now() + RUN_WAIT;
    let mut stderr = Vec::new();
    let report = loop {
        match run.next(deadline) {
            TestEvent::Output {
                stderr: true,
                bytes,
            } => stderr.extend(bytes),
            TestEvent::Completed {
                report,
                code,
                signal,
            } => {
                assert_eq!(
                    (code, signal),
                    (Some(1), None),
                    "{}",
                    String::from_utf8_lossy(&stderr)
                );
                break report.expect("Jest did not produce its JSON report");
            }
            _ => {}
        }
    };
    let failed = report
        .files
        .iter()
        .find(|file| file.path == expected)
        .unwrap()
        .tests
        .iter()
        .find(|test| {
            test.names
                .last()
                .is_some_and(|name| name == "fails on purpose")
        })
        .unwrap();
    assert_eq!(failed.status, Status::Failed);
    assert_eq!(failed.failures[0].location.as_ref().unwrap().file, expected);
    live.assert_removed(Instant::now() + WAIT);
}

#[test]
#[ignore = "requires TEMPEST_DOCKER_LIVE=1, a local image and the prepared Jest fixture"]
fn live_jest_cancel_removes_the_container() {
    let _fixture = FIXTURE.lock().unwrap_or_else(|error| error.into_inner());
    let Some(live) = LiveJest::start() else {
        return;
    };
    let mut test_file = tempfile::Builder::new()
        .prefix("tempest-live-")
        .suffix(".test.js")
        .tempfile_in(live.project.join("src"))
        .unwrap();
    writeln!(
        test_file,
        "test('wait for cancellation', () => new Promise(resolve => setTimeout(resolve, 60000)), 70000);"
    ).unwrap();
    fs::set_permissions(
        test_file.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o644),
    )
    .unwrap();
    let file = test_file.path().canonicalize().unwrap();
    let run = live.run(Scope::File(file.clone()));
    let startup = Instant::now() + RUN_WAIT;
    loop {
        match run.next(startup) {
            TestEvent::Started {
                file: started,
                names,
            } if started == file && names == ["wait for cancellation"] => break,
            TestEvent::Completed { code, signal, .. } => {
                panic!("Jest exited before the cancellation test started: {code:?}, {signal:?}");
            }
            _ => {}
        }
    }
    let deadline = Instant::now() + WAIT;
    assert!(run.0.killer().kill());
    while !matches!(run.next(deadline), TestEvent::Completed { .. }) {}
    live.assert_removed(deadline);
}
