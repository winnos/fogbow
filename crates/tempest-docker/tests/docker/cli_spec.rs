use std::{ffi::OsString, fs, time::Duration};

use hyper::Response;
use tempest_docker::{Docker, DockerError, Endpoint};
use tempest_process::{Event, ExitStatus, spawn};

use crate::support::{
    cli::Cli,
    engine::{Engine, body},
};

#[test]
fn cli_spec_prefixes_connection_flags_and_scrubs_docker_environment() {
    let cli = Cli::new(true);
    cli.install("docker", "exit 99");
    for engine in [
        Engine::unix(|_| Response::new(body("OK"))),
        Engine::tcp(None, |_| Response::new(body("OK"))),
    ] {
        let endpoint = engine.endpoint();
        let docker = Docker::connect(&endpoint, &cli.env()).unwrap();
        let spec = docker.cli_spec(vec!["exec".into(), "web".into()]).unwrap();
        let flag = match endpoint {
            Endpoint::Unix(path) => format!("unix://{}", path.display()),
            Endpoint::Tcp { host, port, .. } => format!("tcp://{host}:{port}"),
            _ => unreachable!(),
        };
        assert_eq!(spec.args, ["-H", &flag, "exec", "web"]);
        assert_eq!(spec.program, cli.path().join("bin/docker"));
        assert_eq!(spec.cwd, cli.env().project_root.canonicalize().unwrap());
        assert_eq!(
            spec.env,
            [
                ("PATH".into(), cli.env().path_env.into()),
                (
                    "DOCKER_CONFIG".into(),
                    cli.env().config_dir.as_os_str().into()
                ),
            ]
        );
        assert_eq!(
            spec.env_remove,
            [
                "DOCKER_HOST",
                "DOCKER_CONTEXT",
                "DOCKER_TLS_VERIFY",
                "DOCKER_CERT_PATH",
                "DOCKER_API_VERSION"
            ]
            .map(OsString::from)
        );
    }
    assert!(!cli.children.marker.exists());
}

#[test]
fn cli_spec_refuses_an_untrusted_root_without_spawning() {
    let cli = Cli::new(true);
    cli.install("docker", "exit 99");
    let engine = Engine::unix(|_| Response::new(body("OK")));
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    fs::remove_file(cli.env().trust.directory().join("trust.json")).unwrap();
    assert!(matches!(
        docker.cli_spec(vec!["ps".into()]),
        Err(DockerError::Untrusted)
    ));
    assert!(cli.children.pids().is_empty());
}

#[test]
fn cli_spec_reports_a_missing_cli() {
    let cli = Cli::new(true);
    let engine = Engine::unix(|_| Response::new(body("OK")));
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    assert!(matches!(
        docker.cli_spec(vec!["ps".into()]),
        Err(DockerError::CliNotFound)
    ));
    assert!(cli.children.pids().is_empty());
}

#[test]
fn cli_spec_command_streams_stdout_and_stderr_separately() {
    let cli = Cli::new(true);
    cli.install("docker", "printf out; printf err >&2; exit 7");
    let engine = Engine::unix(|_| Response::new(body("OK")));
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    cli.children.expect_spawns(1);
    let running = spawn(&docker.cli_spec(vec!["ps".into()]).unwrap()).unwrap();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    loop {
        match running
            .events()
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        {
            Event::Stdout(bytes) => stdout.extend(bytes),
            Event::Stderr(bytes) => stderr.extend(bytes),
            Event::Exited(status) => {
                assert_eq!(status, ExitStatus::Code(7));
                break;
            }
        }
    }
    assert_eq!(stdout, b"out");
    assert_eq!(stderr, b"err");
    cli.children.assert_gone();
}
