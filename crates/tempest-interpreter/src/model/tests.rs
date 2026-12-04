use super::*;

fn destination() -> Endpoint {
    Endpoint::parse("ssh://example.invalid").unwrap()
}

fn command() -> RemoteCommand {
    RemoteCommand {
        program: "npm".into(),
        args: vec!["run".into(), "check".into()],
        cwd: "/app".into(),
        env: Vec::new(),
    }
}

#[test]
fn remote_node_must_be_absolute_or_a_bare_command() {
    for (node, accepted) in [
        ("node", true),
        ("/usr/bin/node", true),
        ("./tools/node", false),
        ("tools/node", false),
    ] {
        let interpreter = Interpreter::Ssh {
            destination: destination(),
            remote_root: "/app".into(),
            node: node.into(),
        };
        let result = interpreter.validate();
        if accepted {
            assert!(result.is_ok(), "{node}: {result:?}");
        } else {
            assert!(
                matches!(&result, Err(InterpreterError::Invalid(message))
                    if message == "invalid remote Node executable"),
                "{node}: {result:?}"
            );
        }
    }
}

#[test]
fn remote_interpreter_refuses_a_filesystem_root() {
    for root in ["/", "/app/.."] {
        let interpreter = Interpreter::Ssh {
            destination: destination(),
            remote_root: root.into(),
            node: "node".into(),
        };
        assert!(
            matches!(interpreter.validate(), Err(InterpreterError::Invalid(_))),
            "{root}"
        );
    }
    let mut command = command();
    command.cwd = "/".into();
    assert!(command.validate().is_ok());
}

#[test]
fn never_forwards_path_or_docker_variables() {
    for name in [
        "PATH",
        "DOCKER_HOST",
        "DOCKER_CONFIG",
        "TMPDIR",
        "TMP",
        "TEMP",
    ] {
        let mut command = command();
        command.env.push((name.into(), "somewhere else".into()));
        assert!(
            matches!(command.validate(), Err(InterpreterError::Invalid(_))),
            "{name}"
        );
    }
    let mut command = command();
    command
        .env
        .push(("_VALID_1".into(), "quoted ' value".into()));
    assert!(command.validate().is_ok());
}

#[test]
fn refuses_invalid_fields() {
    let ssh = |destination, root: &str, node: &str| Interpreter::Ssh {
        destination,
        remote_root: root.into(),
        node: node.into(),
    };
    let invalid = [
        ssh(destination(), "/app", ""),
        ssh(destination(), "/app", "-e"),
        ssh(destination(), "/app", "x=node"),
        ssh(destination(), "relative", "node"),
        ssh(
            Endpoint {
                user: None,
                host: "-oProxyCommand=x".into(),
                port: None,
            },
            "/app",
            "node",
        ),
    ];
    for interpreter in invalid {
        assert!(
            matches!(interpreter.validate(), Err(InterpreterError::Invalid(_))),
            "{interpreter:?}"
        );
    }
    for command in [
        RemoteCommand {
            program: "".into(),
            ..command()
        },
        RemoteCommand {
            program: "-flag".into(),
            ..command()
        },
        RemoteCommand {
            args: vec!["nul\0".into()],
            ..command()
        },
        RemoteCommand {
            env: vec![("A=B".into(), "value".into())],
            ..command()
        },
        RemoteCommand {
            env: vec![("GOOD".into(), "nul\0".into())],
            ..command()
        },
    ] {
        assert!(matches!(
            command.validate(),
            Err(InterpreterError::Invalid(_))
        ));
    }
}

#[test]
fn refuses_invalid_ssh_urls() {
    for url in [
        "http://localhost",
        "ssh://",
        "ssh://-dev@host",
        "ssh://-host",
        "ssh://@host",
        "ssh://dev@",
        "ssh://%2Ddev@host",
        "ssh://dev:password@host",
        "ssh://host/path",
        "ssh://host?query",
        "ssh://host#fragment",
        "ssh://host:0",
        "ssh://ho\nst",
    ] {
        assert!(
            matches!(Endpoint::parse(url), Err(InterpreterError::Invalid(_))),
            "{url:?}"
        );
    }
    assert_eq!(
        Endpoint::parse("ssh://dev@[::1]:2222/").unwrap(),
        Endpoint {
            user: Some("dev".into()),
            host: "::1".into(),
            port: Some(2222)
        },
    );
}

#[test]
fn refuses_urls_that_are_not_ssh() {
    for url in [
        "tcp://localhost",
        "tcp://localhost:2375",
        "unix:///var/run/docker.sock",
        "http://host",
        "SSH://host",
        "ssh:host",
        "ssh:/host",
        "host",
        "",
    ] {
        assert!(
            matches!(Endpoint::parse(url), Err(InterpreterError::Invalid(_))),
            "{url:?}"
        );
    }
}

#[test]
fn refuses_ssh_urls_with_bad_user_host_port_or_suffix() {
    for url in [
        "ssh://de!v@host",
        "ssh://.dev@host",
        "ssh://_host",
        "ssh://ho!st",
        "ssh://::1",
        "ssh://[::1",
        "ssh://host:65536",
        "ssh://host?",
        "ssh://host#",
        "ssh://host//",
        "ssh://ho\tst",
        "ssh://ho\u{7f}st",
        "ssh://host\0",
        "ssh://dev\r@host",
    ] {
        assert!(
            matches!(Endpoint::parse(url), Err(InterpreterError::Invalid(_))),
            "{url:?}"
        );
    }
}

#[test]
fn accepts_ssh_urls_with_and_without_user_and_port() {
    let endpoint = |user: Option<&str>, host: &str, port| Endpoint {
        user: user.map(Into::into),
        host: host.into(),
        port,
    };
    for (url, expected) in [
        ("ssh://host", endpoint(None, "host", None)),
        ("ssh://host/", endpoint(None, "host", None)),
        ("ssh://9@host", endpoint(Some("9"), "host", None)),
        (
            "ssh://_dev.x-1@h_o.st-1:22",
            endpoint(Some("_dev.x-1"), "h_o.st-1", Some(22)),
        ),
        (
            "ssh://127.0.0.1:65535",
            endpoint(None, "127.0.0.1", Some(65535)),
        ),
        ("ssh://[::1]", endpoint(None, "::1", None)),
    ] {
        assert_eq!(Endpoint::parse(url).unwrap(), expected, "{url:?}");
    }
}
