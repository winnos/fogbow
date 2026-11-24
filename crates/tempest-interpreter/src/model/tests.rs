use super::*;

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
        let interpreter = Interpreter::Container {
            endpoint: Endpoint::Unix("/tmp/docker.sock".into()),
            container: "web".into(),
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
        let interpreter = Interpreter::Image {
            endpoint: Endpoint::Unix("/tmp/docker.sock".into()),
            image: "node:22".into(),
            remote_root: root.into(),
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
    // All four builders use this same validation before wrapping a command.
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
    let endpoint = Endpoint::Unix("/tmp/docker.sock".into());
    let container = |name: &str, root: &str, node: &str| Interpreter::Container {
        endpoint: endpoint.clone(),
        container: name.into(),
        remote_root: root.into(),
        node: node.into(),
    };
    let image = |name: &str, root: &str| Interpreter::Image {
        endpoint: endpoint.clone(),
        image: name.into(),
        remote_root: root.into(),
    };
    let ssh = |destination| Interpreter::Ssh {
        destination,
        remote_root: "/app".into(),
        node: "node".into(),
    };
    let invalid = [
        container("-web", "/app", "node"),
        container("", "/app", "node"),
        container("web", "/app", ""),
        container("web", "/app", "-e"),
        container("web", "/app", "x=node"),
        container("web", "relative", "node"),
        image("-x", "/app"),
        image("image", "/a\"pp"),
        image("image", "/a\npp"),
        image("image", "/a\rpp"),
        ssh(endpoint.clone()),
        ssh(Endpoint::Ssh {
            user: None,
            host: "-oProxyCommand=x".into(),
            port: None,
        }),
        Interpreter::Compose {
            endpoint,
            project: "project".into(),
            service: "bad/name".into(),
            remote_root: "/app".into(),
            node: "node".into(),
        },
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
