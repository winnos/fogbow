use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use std::{env, thread};

use tempest_docker::{
    DiscoveryEnv, Docker, DockerEnv, DockerError, Endpoint, ExecRequest, LogEvent, ProgressEvent,
    RemoveOptions, Tail, default_endpoint,
};
use tempest_process::{ExitStatus, Limits, Spec, Termination, collect, find_executable, pty};
use tempest_project::TrustStore;

use crate::support::cli::{Cli, quote};

const LOCAL_IMAGE: &str = "alpine:latest";
const WAIT: Duration = Duration::from_secs(20);
const FORCE: RemoveOptions = RemoveOptions {
    force: true,
    volumes: false,
};

struct Live {
    docker: Option<Docker>,
    endpoint: Endpoint,
    cli: Cli,
    path: OsString,
    config: PathBuf,
}

impl Live {
    fn start() -> Option<Self> {
        if env::var("TEMPEST_DOCKER_LIVE").as_deref() != Ok("1") {
            eprintln!("Set TEMPEST_DOCKER_LIVE=1 to exercise a real Docker daemon.");
            return None;
        }
        let home = PathBuf::from(env::var_os("HOME").expect("HOME for Docker configuration"));
        let config = env::var_os("DOCKER_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".docker"));
        let path = env::var_os("PATH").unwrap_or_default();
        let real = find_executable(OsStr::new("docker"), &path).expect("Docker CLI on PATH");
        let cli = Cli::new(true);
        cli.install("docker", &format!("exec {} \"$@\"", quote(&real)));
        let path = env::join_paths(
            std::iter::once(PathBuf::from(cli.env().path_env)).chain(env::split_paths(&path)),
        )
        .unwrap();
        let docker_env = DockerEnv {
            path_env: &path,
            config_dir: &config,
            ..cli.env()
        };
        let host = env::var("DOCKER_HOST").ok();
        let context = env::var("DOCKER_CONTEXT").ok();
        let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let discovery = DiscoveryEnv {
            docker_host: host.as_deref(),
            docker_context: context.as_deref(),
            xdg_runtime_dir: runtime.as_deref(),
            ..DiscoveryEnv::new(&home)
        };
        let endpoint =
            default_endpoint(&discovery, &docker_env).expect("discover a Docker endpoint");
        let docker = Docker::connect(&endpoint, &docker_env)
            .expect("connect to the configured Docker daemon");
        Some(Self {
            docker: Some(docker),
            endpoint,
            cli,
            path,
            config,
        })
    }

    fn docker(&self) -> &Docker {
        self.docker.as_ref().unwrap()
    }

    fn container(&self, command: &[&str]) -> ContainerGuard<'_> {
        let suffix = self.cli.path().file_name().unwrap().to_string_lossy();
        let name = format!("tempest-live-{suffix}");
        let container = ContainerGuard {
            live: self,
            name,
            removed: false,
        };
        let mut args = create_flags(&self.endpoint);
        args.extend(
            [
                "create",
                "--pull=never",
                "--name",
                &container.name,
                LOCAL_IMAGE,
            ]
            .map(OsString::from),
        );
        args.extend(command.iter().map(OsString::from));

        let env = self.cli.env();
        let cwd = env.project_root.canonicalize().unwrap();
        let program =
            find_executable(OsStr::new("docker"), &self.path).expect("instrumented Docker CLI");
        let spec = Spec {
            program,
            args,
            cwd,
            env: vec![
                ("PATH".into(), self.path.clone()),
                ("DOCKER_CONFIG".into(), self.config.as_os_str().to_owned()),
            ],
            env_remove: [
                "DOCKER_HOST",
                "DOCKER_CONTEXT",
                "DOCKER_TLS_VERIFY",
                "DOCKER_CERT_PATH",
                "DOCKER_API_VERSION",
            ]
            .map(OsString::from)
            .into(),
        };
        assert!(TrustStore::load(env.trust.directory()).is_trusted(&spec.cwd));
        let result = collect(
            &spec,
            b"",
            WAIT,
            Limits {
                stdout: 64 * 1024,
                stderr: 64 * 1024,
            },
            Termination::Immediate,
        )
        .unwrap();
        assert_eq!(
            result.code,
            Some(0),
            "create a disposable container with the local alpine:latest image"
        );
        container
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        drop(self.docker.take());
        if !thread::panicking() {
            self.cli.children.assert_gone();
        }
    }
}

struct ContainerGuard<'a> {
    live: &'a Live,
    name: String,
    removed: bool,
}

impl ContainerGuard<'_> {
    fn remove(mut self) {
        self.live.docker().remove(&self.name, FORCE).unwrap();
        self.removed = true;
    }
}

impl Drop for ContainerGuard<'_> {
    fn drop(&mut self) {
        if !self.removed {
            let result = self.live.docker().remove(&self.name, FORCE);
            if !thread::panicking() {
                assert!(
                    matches!(result, Ok(()) | Err(DockerError::NotFound(_))),
                    "remove disposable container: {result:?}"
                );
            }
        }
    }
}

fn create_flags(endpoint: &Endpoint) -> Vec<OsString> {
    fn bracket(host: &str) -> String {
        if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_owned()
        }
    }
    match endpoint {
        Endpoint::Unix(socket) => {
            let mut url = OsString::from("unix://");
            url.push(socket);
            vec!["-H".into(), url]
        }
        Endpoint::Tcp { host, port, tls } => {
            let mut flags = vec![
                "-H".into(),
                format!("tcp://{}:{port}", bracket(host)).into(),
            ];
            if let Some(tls) = tls {
                flags.extend([
                    "--tlsverify".into(),
                    "--tlscacert".into(),
                    tls.ca.as_os_str().to_owned(),
                    "--tlscert".into(),
                    tls.cert.as_os_str().to_owned(),
                    "--tlskey".into(),
                    tls.key.as_os_str().to_owned(),
                ]);
            }
            flags
        }
        Endpoint::Ssh { user, host, port } => {
            let user = user
                .as_ref()
                .map_or_else(String::new, |user| format!("{user}@"));
            let port = port.map_or_else(String::new, |port| format!(":{port}"));
            vec![
                "-H".into(),
                format!("ssh://{user}{}{port}", bracket(host)).into(),
            ]
        }
        Endpoint::Context(name) => vec!["--context".into(), name.into()],
    }
}

#[test]
#[ignore = "requires TEMPEST_DOCKER_LIVE=1 and a real daemon"]
fn live_lists_everything() {
    let Some(live) = Live::start() else { return };
    let docker = live.docker();
    docker.containers().unwrap();
    docker.images().unwrap();
    docker.networks().unwrap();
    docker.volumes().unwrap();
    docker.compose_projects().unwrap();
}

#[test]
#[ignore = "requires TEMPEST_DOCKER_LIVE=1 and a real daemon"]
fn live_runs_the_container_lifecycle() {
    let Some(live) = Live::start() else { return };
    let container = live.container(&["sleep", "120"]);
    let docker = live.docker();
    docker.start(&container.name).unwrap();
    docker.stop(&container.name, Some(1)).unwrap();
    docker.restart(&container.name, Some(1)).unwrap();
    container.remove();
}

#[test]
#[ignore = "requires TEMPEST_DOCKER_LIVE=1 and a real daemon"]
fn live_streams_logs() {
    let Some(live) = Live::start() else { return };
    let container = live.container(&["printf", "tempest-live-log\n"]);
    live.docker().start(&container.name).unwrap();
    let logs = live.docker().logs(&container.name, Tail::Last(10)).unwrap();
    let deadline = Instant::now() + WAIT;
    let mut output = Vec::new();
    loop {
        match logs
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            LogEvent::Stdout(bytes) => output.extend(bytes),
            LogEvent::Ended => break,
            event => panic!("unexpected log event: {event:?}"),
        }
    }
    assert!(String::from_utf8_lossy(&output).contains("tempest-live-log"));
}

#[test]
#[ignore = "requires TEMPEST_DOCKER_LIVE=1 and a real daemon"]
fn live_execs_echo() {
    let Some(live) = Live::start() else { return };
    let container = live.container(&["sleep", "120"]);
    live.docker().start(&container.name).unwrap();
    let session = live
        .docker()
        .exec(&ExecRequest {
            container: &container.name,
            argv: &["echo".into(), "tempest-live-exec".into()],
            term: Some("xterm"),
            size: pty::Size { rows: 24, cols: 80 },
        })
        .unwrap();
    let deadline = Instant::now() + WAIT;
    let mut output = Vec::new();
    loop {
        match session
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            pty::Event::Output(bytes) => output.extend(bytes),
            pty::Event::Exited(status) => {
                assert_eq!(status, ExitStatus::Code(0));
                break;
            }
        }
    }
    assert!(String::from_utf8_lossy(&output).contains("tempest-live-exec"));
}

#[test]
#[ignore = "requires TEMPEST_DOCKER_LIVE=1, a real daemon and registry access"]
fn live_pulls_a_public_image() {
    let Some(live) = Live::start() else { return };
    let progress = live.docker().pull(LOCAL_IMAGE).unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        match progress
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            ProgressEvent::Status { .. } => continue,
            ProgressEvent::Finished => break,
            ProgressEvent::Failed(error) => panic!("public image pull failed: {error}"),
        }
    }
}
