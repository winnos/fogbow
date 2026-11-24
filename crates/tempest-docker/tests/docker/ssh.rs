use tempest_docker::{Docker, DockerError, Endpoint};

use crate::support::cli::{Cli, dial_stdio, dial_stdio_cases, quoted};

pub(crate) const PING: &str = "HTTP/1.1 200 OK\r\nAPI-Version: 1.47\r\nContent-Length: 2\r\n\r\nOK";
const CONTAINERS: &str = include_str!("../../../../fixtures/docker/containers.json");

fn ssh() -> Endpoint {
    Endpoint::parse("ssh://dev@build.example.invalid:2222").unwrap()
}

#[test]
fn tunnels_an_ssh_endpoint_through_dial_stdio() {
    let cli = Cli::new(true);
    let listing = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{CONTAINERS}",
        CONTAINERS.len()
    );
    cli.install(
        "docker",
        &dial_stdio(&[
            ("GET /_ping HTTP/1.1", PING),
            ("GET /v1.47/containers/json?all=1 HTTP/1.1", &listing),
        ]),
    );
    cli.children.expect_spawns(1);
    let docker = Docker::connect(&ssh(), &cli.env()).unwrap();
    assert_eq!(docker.containers().unwrap()[0].names, ["/example-web"]);
    let [pid] = cli.children.pids().try_into().unwrap();
    assert_eq!(
        cli.args(pid),
        [
            "-H",
            "ssh://dev@build.example.invalid:2222",
            "system",
            "dial-stdio"
        ]
    );
    drop(docker);
    cli.children.assert_gone();
}

#[test]
fn redials_an_ssh_context_through_the_resolved_host() {
    let cli = Cli::new(true);
    let context = r#"[{"Name":"remote","Endpoints":{"docker":{"Host":"ssh://dev@build.example.invalid:2222","SkipTLSVerify":false}}}]"#;
    let ping = PING.replace("\r\n\r\n", "\r\nConnection: close\r\n\r\n");
    let listing = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]";
    let script = format!(
        "if [ \"$1\" = context ]; then\n  printf '%s' {}\n  exit 0\nfi\n{}",
        quoted(context),
        dial_stdio_cases(&[
            &[("GET /_ping HTTP/1.1", &ping)],
            &[("GET /v1.47/containers/json?all=1 HTTP/1.1", listing)],
        ])
    );
    cli.install("docker", &script);
    cli.children.expect_spawns(2);
    let docker = Docker::connect(&Endpoint::context("remote").unwrap(), &cli.env()).unwrap();
    cli.children.expect_spawns(3);
    assert!(docker.containers().unwrap().is_empty());
    let [inspect, tunnel, redial] = cli.children.pids().try_into().unwrap();
    assert_eq!(cli.args(inspect), ["context", "inspect", "remote"]);
    for pid in [tunnel, redial] {
        assert_eq!(
            cli.args(pid),
            [
                "-H",
                "ssh://dev@build.example.invalid:2222",
                "system",
                "dial-stdio"
            ]
        );
    }
    drop(docker);
    cli.children.assert_gone();
}

#[test]
fn refuses_to_tunnel_for_an_untrusted_root() {
    let cli = Cli::new(false);
    cli.install("docker", "exit 99");
    assert!(matches!(
        Docker::connect(&ssh(), &cli.env()),
        Err(DockerError::Untrusted)
    ));
    assert!(cli.children.pids().is_empty());
    cli.children.assert_gone();
}

#[test]
fn reports_a_tunnel_that_exits_before_answering() {
    let cli = Cli::new(true);
    cli.install("docker", "printf 'example tunnel refused\\n' >&2\nexit 25");
    cli.children.expect_spawns(1);
    let result = Docker::connect(&ssh(), &cli.env());
    assert!(
        matches!(result, Err(DockerError::Cli { stderr, .. }) if stderr == "example tunnel refused\n")
    );
    assert_eq!(cli.children.pids().len(), 1);
    cli.children.assert_gone();
}

#[test]
fn includes_tunnel_stderr_on_timeout() {
    let cli = Cli::new(true);
    cli.install(
        "docker",
        "printf 'example tunnel waiting\\n' >&2\nexec /bin/sleep 60",
    );
    cli.children.expect_spawns(1);
    let result = Docker::connect(&ssh(), &cli.env());
    assert!(
        matches!(result, Err(DockerError::TunnelTimeout { stderr }) if stderr == "example tunnel waiting\n")
    );
    assert_eq!(cli.children.pids().len(), 1);
    cli.children.assert_gone();
}

#[test]
fn kills_and_reaps_the_tunnel_when_the_client_drops() {
    let cli = Cli::new(true);
    cli.install("docker", &dial_stdio(&[("GET /_ping HTTP/1.1", PING)]));
    cli.children.expect_spawns(1);
    let docker = Docker::connect(&ssh(), &cli.env()).unwrap();
    let [pid] = cli.children.pids().try_into().unwrap();
    // The tunnel must still be running while the connected client owns it.
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
    drop(docker);
    cli.children.assert_gone();
}
