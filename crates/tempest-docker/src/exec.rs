use std::ffi::{OsStr, OsString};

use tempest_process::pty::{self, Session, Size};

use crate::cli::connection_flags;
use crate::lifecycle::validate_container;
use crate::{Docker, DockerError, Endpoint};

pub struct ExecRequest<'a> {
    pub container: &'a str,
    pub argv: &'a [OsString],
    pub term: Option<&'a str>,
    pub size: Size,
}

impl Docker {
    /// Runs the requested command through a Docker CLI session with a controlling PTY.
    pub fn exec(&self, request: &ExecRequest<'_>) -> Result<Session, DockerError> {
        let args = exec_args(&self.endpoint, request)?;
        let cli = &self.connector.cli;
        let spec = cli.make_spec(OsStr::new("docker"), args)?;
        cli.check_trust(&spec.cwd)?;
        pty::spawn(&spec, request.size).map_err(DockerError::Process)
    }
}

fn exec_args(endpoint: &Endpoint, request: &ExecRequest<'_>) -> Result<Vec<OsString>, DockerError> {
    validate_container(request.container)?;
    if request
        .argv
        .first()
        .is_none_or(|command| command.is_empty())
    {
        return Err(DockerError::Invalid(
            "Docker exec requires a command".into(),
        ));
    }
    let mut args = connection_flags(endpoint)?;
    args.extend(["exec", "-it"].map(OsString::from));
    if let Some(term) = request.term {
        args.push("-e".into());
        args.push(format!("TERM={term}").into());
    }
    args.push(request.container.into());
    args.extend_from_slice(request.argv);
    Ok(args)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use tempest_process::Spec;
    use tempest_project::TrustStore;

    use crate::DockerEnv;
    use crate::cli::CliEnv;

    use super::*;

    fn spec(endpoint: &Endpoint, term: Option<&str>) -> Spec {
        let root = Path::new("/example/project");
        let trust = TrustStore::load("/example/trust");
        let cli = CliEnv::from(&DockerEnv {
            project_root: root,
            trust: &trust,
            path_env: OsStr::new("/example/bin"),
            config_dir: Path::new("/example/config"),
        });
        let args = exec_args(
            endpoint,
            &ExecRequest {
                container: "demo",
                argv: &["echo".into(), "hello world".into()],
                term,
                size: Size { rows: 25, cols: 80 },
            },
        )
        .unwrap();
        cli.spec("/example/bin/docker".into(), root.into(), args)
    }

    #[test]
    fn builds_the_exec_command_for_every_connection_kind() {
        let cases: [(Endpoint, &[&str]); 4] = [
            (
                Endpoint::parse("unix:///example/docker.sock").unwrap(),
                &["-H", "unix:///example/docker.sock"],
            ),
            (
                Endpoint::parse("tcp://localhost:2375").unwrap(),
                &["-H", "tcp://localhost:2375"],
            ),
            (
                Endpoint::parse("ssh://dev@engine.example.invalid").unwrap(),
                &["-H", "ssh://dev@engine.example.invalid"],
            ),
            (Endpoint::context("desk").unwrap(), &["--context", "desk"]),
        ];
        for (endpoint, flags) in cases {
            let spec = spec(&endpoint, Some("xterm-256color"));
            let expected = [
                flags,
                &[
                    "exec",
                    "-it",
                    "-e",
                    "TERM=xterm-256color",
                    "demo",
                    "echo",
                    "hello world",
                ],
            ]
            .concat();
            assert_eq!(spec.args, expected);
            assert_eq!(spec.program, Path::new("/example/bin/docker"));
        }
    }

    #[test]
    fn removes_docker_environment_overrides() {
        let spec = spec(&Endpoint::context("desk").unwrap(), None);
        assert_eq!(
            spec.env_remove,
            [
                "DOCKER_HOST",
                "DOCKER_CONTEXT",
                "DOCKER_TLS_VERIFY",
                "DOCKER_CERT_PATH",
                "DOCKER_API_VERSION"
            ]
        );
        assert_eq!(
            spec.env,
            [
                ("PATH".into(), "/example/bin".into()),
                ("DOCKER_CONFIG".into(), "/example/config".into())
            ]
        );
        assert_eq!(spec.cwd, Path::new("/example/project"));
        assert_eq!(
            &spec.args[2..],
            ["exec", "-it", "demo", "echo", "hello world"]
        );
    }
}
