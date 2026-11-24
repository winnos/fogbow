use std::fs;
use std::os::unix::net::UnixListener;

use hyper::Response;
use tempest_docker::{DiscoveryEnv, Docker, DockerError, Endpoint, contexts, default_endpoint};

use crate::support::{
    cli::{Cli, quoted},
    engine::{Engine, body, mutual_tls},
};

const LIST: &str = include_str!("../../../../fixtures/docker/context-ls.jsonl");
const INSPECT_UNIX: &str = include_str!("../../../../fixtures/docker/context-inspect-unix.json");
const INSPECT_TLS: &str = include_str!("../../../../fixtures/docker/context-inspect-tls.json");

#[test]
fn lists_contexts_and_marks_the_current_one() {
    let cli = Cli::new(true);
    cli.install("docker", &format!("printf '%s' {}", quoted(LIST)));
    let env = cli.env();
    let listed = contexts(&env).unwrap();
    assert_eq!(listed[0].name, "desk");
    assert_eq!(listed[0].description, "Example desktop");
    assert_eq!(listed[0].endpoint, "unix:///example/docker.sock");
    assert!(listed[0].current);
    assert!(!listed[1].current);
    let [pid] = cli.children.pids().try_into().unwrap();
    assert_eq!(cli.args(pid), ["context", "ls", "--format", "json"]);
    assert_eq!(
        cli.environment(pid),
        [
            env.project_root.canonicalize().unwrap().to_str().unwrap(),
            env.config_dir.to_str().unwrap(),
            env.path_env.to_str().unwrap(),
            "unset",
            "unset",
            "unset",
            "unset",
            "unset",
        ]
    );
    cli.children.assert_gone();
}

#[test]
fn connects_through_a_context_that_names_a_unix_socket() {
    let cli = Cli::new(true);
    let engine = Engine::unix(|_| Response::new(body("OK")));
    let Endpoint::Unix(path) = engine.endpoint() else {
        unreachable!()
    };
    let payload = INSPECT_UNIX.replace("/example/docker.sock", path.to_str().unwrap());
    cli.install("docker", &format!("printf '%s' {}", quoted(&payload)));
    let _docker = Docker::connect(&Endpoint::context("desk").unwrap(), &cli.env()).unwrap();
    let [pid] = cli.children.pids().try_into().unwrap();
    assert_eq!(cli.args(pid), ["context", "inspect", "desk"]);
    assert_eq!(engine.requests()[0].path, "/_ping");
    cli.children.assert_gone();
}

#[test]
fn connects_through_a_context_with_tls_material() {
    let cli = Cli::new(true);
    let tls = cli.path().join("tls");
    let (server, _) = mutual_tls(&tls.join("docker"));
    let engine = Engine::tcp(Some(server), |_| Response::new(body("OK")));
    let Endpoint::Tcp { port, .. } = engine.endpoint() else {
        unreachable!()
    };
    let payload = INSPECT_TLS
        .replace("127.0.0.1:2376", &format!("127.0.0.1:{port}"))
        .replace("/example/context-tls", tls.to_str().unwrap());
    cli.install("docker", &format!("printf '%s' {}", quoted(&payload)));
    let _docker = Docker::connect(&Endpoint::context("secure").unwrap(), &cli.env()).unwrap();
    assert_eq!(engine.requests()[0].path, "/_ping");
    assert_eq!(cli.children.pids().len(), 1);
    cli.children.assert_gone();
}

#[test]
fn refuses_a_context_that_skips_tls_verification() {
    let cli = Cli::new(true);
    let payload = INSPECT_TLS.replace("false", "true");
    cli.install("docker", &format!("printf '%s' {}", quoted(&payload)));
    let result = Docker::connect(&Endpoint::context("secure").unwrap(), &cli.env());
    assert!(
        matches!(result, Err(DockerError::Invalid(message)) if message.contains("verification"))
    );
    assert_eq!(cli.children.pids().len(), 1);
    cli.children.assert_gone();
}

#[test]
fn refuses_to_run_the_cli_for_an_untrusted_root() {
    let cli = Cli::new(false);
    cli.install("docker", "exit 99");
    assert!(matches!(contexts(&cli.env()), Err(DockerError::Untrusted)));
    assert!(matches!(
        Docker::connect(&Endpoint::context("desk").unwrap(), &cli.env()),
        Err(DockerError::Untrusted)
    ));
    assert!(cli.children.pids().is_empty());
    cli.children.assert_gone();
}

#[test]
fn reports_a_missing_cli() {
    let cli = Cli::new(true);
    assert!(matches!(
        contexts(&cli.env()),
        Err(DockerError::CliNotFound)
    ));
    assert!(cli.children.pids().is_empty());
    cli.children.assert_gone();
}

#[test]
fn reports_a_failed_inspect_with_its_stderr() {
    let cli = Cli::new(true);
    cli.install("docker", "printf 'unknown context\\n' >&2\nexit 12");
    let result = Docker::connect(&Endpoint::context("absent").unwrap(), &cli.env());
    assert!(
        matches!(result, Err(DockerError::Cli { code: Some(12), stderr }) if stderr == "unknown context\n")
    );
    assert_eq!(cli.children.pids().len(), 1);
    cli.children.assert_gone();
}

#[test]
fn prefers_docker_host_then_context_then_current_then_sockets() {
    let cli = Cli::new(true);
    let untrusted = Cli::new(false);
    let missing = Cli::new(true);
    let socket = cli.path().join("discovered");
    let _listener = UnixListener::bind(&socket).unwrap();
    let mut discovery = DiscoveryEnv {
        docker_host: Some("tcp://localhost:2375"),
        docker_context: Some("explicit"),
        system_socket: &socket,
        ..DiscoveryEnv::new(cli.path())
    };
    cli.install("docker", &format!("printf '%s' {}", quoted(INSPECT_UNIX)));
    untrusted.install("docker", "exit 99");
    assert_eq!(
        default_endpoint(&discovery, &cli.env()),
        Some(Endpoint::parse("tcp://localhost:2375").unwrap())
    );
    discovery.docker_host = None;
    assert_eq!(
        default_endpoint(&discovery, &cli.env()),
        Some(Endpoint::context("explicit").unwrap())
    );
    assert!(cli.children.pids().is_empty());
    discovery.docker_context = None;
    assert_eq!(
        default_endpoint(&discovery, &cli.env()),
        Some(Endpoint::context("desk").unwrap())
    );
    let [pid] = cli.children.pids().try_into().unwrap();
    assert_eq!(cli.args(pid), ["context", "inspect"]);
    assert_eq!(
        default_endpoint(&discovery, &untrusted.env()),
        Some(Endpoint::Unix(socket.clone()))
    );
    assert_eq!(
        default_endpoint(&discovery, &missing.env()),
        Some(Endpoint::Unix(socket.clone()))
    );
    assert!(untrusted.children.pids().is_empty());
    assert!(missing.children.pids().is_empty());
    cli.children.assert_gone();
    untrusted.children.assert_gone();
    missing.children.assert_gone();
    drop(_listener);
    fs::remove_file(&socket).unwrap();
}

#[test]
fn refuses_push_credentials_for_a_resolved_plain_remote_tcp_context() {
    let cli = Cli::new(true);
    // Connecting to the unspecified IPv4 address reaches the local fixture without DNS.
    // It is still ineligible for credentials because it is not a loopback address.
    let engine = Engine::tcp(None, |_| Response::new(body("OK")));
    let Endpoint::Tcp { port, .. } = engine.endpoint() else {
        unreachable!()
    };
    let payload = serde_json::json!([{
        "Name": "desk",
        "Endpoints": {"docker": {"Host": format!("tcp://0.0.0.0:{port}")}}
    }]);
    cli.install(
        "docker",
        &format!("printf '%s' {}", quoted(&payload.to_string())),
    );
    fs::write(
        cli.env().config_dir.join("config.json"),
        include_str!("../../../../fixtures/docker/config-auths.json"),
    )
    .unwrap();

    let docker = Docker::connect(&Endpoint::context("desk").unwrap(), &cli.env()).unwrap();
    assert!(
        matches!(docker.push("registry.example.invalid:5000/demo"), Err(DockerError::Invalid(message))
            if message.contains("unencrypted TCP"))
    );
    assert_eq!(engine.requests().len(), 1);
    assert_eq!(engine.requests()[0].path, "/_ping");
    assert_eq!(cli.children.pids().len(), 1);
    cli.children.assert_gone();
}
