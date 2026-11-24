use std::os::unix::net::UnixListener;
use std::{fs, path::PathBuf};

use tempest_docker::{DiscoveryEnv, DockerError, Endpoint, existing_sockets};

#[test]
fn parses_unix_tcp_and_ssh_hosts() {
    assert_eq!(
        Endpoint::parse("unix:///tmp/docker.sock").unwrap(),
        Endpoint::Unix(PathBuf::from("/tmp/docker.sock"))
    );
    assert_eq!(
        Endpoint::parse("tcp://[::1]:1234").unwrap(),
        Endpoint::Tcp {
            host: "::1".into(),
            port: 1234,
            tls: None
        }
    );
    assert_eq!(
        Endpoint::parse("ssh://dev@engine.example.invalid:2222").unwrap(),
        Endpoint::Ssh {
            user: Some("dev".into()),
            host: "engine.example.invalid".into(),
            port: Some(2222)
        }
    );
}

#[test]
fn defaults_the_tcp_port_to_2375() {
    assert!(matches!(
        Endpoint::parse("tcp://localhost"),
        Ok(Endpoint::Tcp { port: 2375, .. })
    ));
}

#[test]
fn refuses_unknown_schemes_and_empty_hosts() {
    for input in [
        "http://localhost",
        "tcp://",
        "ssh://",
        "unix://relative",
        "tcp://localhost/path",
    ] {
        assert!(
            matches!(Endpoint::parse(input), Err(DockerError::Invalid(_))),
            "{input}"
        );
    }
}

#[test]
fn refuses_ssh_users_and_hosts_that_start_with_a_dash() {
    for input in [
        "ssh://-dev@host",
        "ssh://-host",
        "ssh://@host",
        "ssh://dev@",
        "ssh://%2Ddev@host",
    ] {
        assert!(
            matches!(Endpoint::parse(input), Err(DockerError::Invalid(_))),
            "{input}"
        );
    }
}

#[test]
fn refuses_context_names_outside_the_docker_grammar() {
    assert_eq!(
        Endpoint::context("dev+east_1.a-b").unwrap(),
        Endpoint::Context("dev+east_1.a-b".into())
    );
    for name in [
        "",
        "-remote",
        ".remote",
        "east/west",
        "east west",
        "east\nwest",
    ] {
        assert!(
            matches!(Endpoint::context(name), Err(DockerError::Invalid(_))),
            "{name}"
        );
    }
}

#[test]
fn lists_existing_sockets_in_documented_order() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let system_socket = home.join("system.sock");
    let runtime = home.join("run");
    let expected = [
        home.join(".docker/run/docker.sock"),
        system_socket.clone(),
        home.join(".colima/default/docker.sock"),
        home.join(".orbstack/run/docker.sock"),
        runtime.join("docker.sock"),
    ];
    let listeners: Vec<_> = expected
        .iter()
        .rev()
        .map(|path| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            UnixListener::bind(path).unwrap()
        })
        .collect();
    let env = DiscoveryEnv {
        system_socket: &system_socket,
        xdg_runtime_dir: Some(&runtime),
        ..DiscoveryEnv::new(home)
    };
    assert_eq!(existing_sockets(&env), expected);
    drop(listeners);
    fs::remove_file(&system_socket).unwrap();
    fs::write(&system_socket, "regular file").unwrap();
    assert_eq!(
        existing_sockets(&env),
        [
            expected[0].clone(),
            expected[2].clone(),
            expected[3].clone(),
            expected[4].clone()
        ]
    );
}
