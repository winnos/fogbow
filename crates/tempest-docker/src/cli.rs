use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use tempest_process::{Collected, Limits, Spec, Termination, collect, find_executable};
use tempest_project::TrustStore;

use crate::api::DEADLINE;
use crate::connection::{valid_host, valid_ssh_user};
use crate::{Docker, DockerEnv, DockerError, Endpoint};

#[derive(Clone)]
pub(crate) struct CliEnv {
    pub(crate) project_root: PathBuf,
    trust_directory: PathBuf,
    path: OsString,
    pub(crate) config_dir: PathBuf,
}

impl From<&DockerEnv<'_>> for CliEnv {
    fn from(env: &DockerEnv<'_>) -> Self {
        Self {
            project_root: env.project_root.to_owned(),
            trust_directory: env.trust.directory().to_owned(),
            path: env.path_env.to_owned(),
            config_dir: env.config_dir.to_owned(),
        }
    }
}

impl CliEnv {
    pub(crate) fn make_spec(&self, tool: &OsStr, args: Vec<OsString>) -> Result<Spec, DockerError> {
        let cwd = self
            .project_root
            .canonicalize()
            .map_err(|_| DockerError::Untrusted)?;
        self.check_trust(&cwd)?;
        let program = find_executable(tool, &self.path).ok_or(DockerError::CliNotFound)?;
        Ok(self.spec(program, cwd, args))
    }

    pub(crate) fn spec(&self, program: PathBuf, cwd: PathBuf, args: Vec<OsString>) -> Spec {
        Spec {
            program,
            args,
            cwd,
            env: vec![
                ("PATH".into(), self.path.clone()),
                (
                    "DOCKER_CONFIG".into(),
                    self.config_dir.as_os_str().to_owned(),
                ),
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
        }
    }

    pub(crate) fn check_trust(&self, cwd: &Path) -> Result<(), DockerError> {
        if TrustStore::load(&self.trust_directory).is_trusted(cwd) {
            Ok(())
        } else {
            Err(DockerError::Untrusted)
        }
    }

    pub(crate) fn collect(&self, spec: &Spec, input: &[u8]) -> Result<Collected, DockerError> {
        self.check_trust(&spec.cwd)?;
        collect(
            spec,
            input,
            DEADLINE,
            Limits {
                stdout: 1024 * 1024,
                stderr: 64 * 1024,
            },
            Termination::Immediate,
        )
        .map_err(DockerError::Process)
    }

    pub(crate) fn docker(&self, args: Vec<OsString>) -> Result<Vec<u8>, DockerError> {
        let spec = self.make_spec(OsStr::new("docker"), args)?;
        let result = self.collect(&spec, b"")?;
        if result.code == Some(0) {
            Ok(result.stdout)
        } else {
            Err(DockerError::Cli {
                code: result.code,
                stderr: String::from_utf8_lossy(&result.stderr).into_owned(),
            })
        }
    }
}

impl Docker {
    /// Builds a pipe-spawnable Docker CLI command with this connection's flags.
    pub fn cli_spec(&self, args: Vec<OsString>) -> Result<Spec, DockerError> {
        let mut command = connection_flags(&self.connector.endpoint)?;
        command.extend(args);
        self.connector.cli.make_spec(OsStr::new("docker"), command)
    }

    #[doc(hidden)]
    pub fn cli_connection_flags(&self) -> Result<Vec<OsString>, DockerError> {
        connection_flags(&self.connector.endpoint)
    }
}

pub(crate) fn connection_flags(endpoint: &Endpoint) -> Result<Vec<OsString>, DockerError> {
    match endpoint {
        Endpoint::Unix(path) if path.is_absolute() => {
            let mut host = OsString::from("unix://");
            host.push(path);
            Ok(vec!["-H".into(), host])
        }
        Endpoint::Tcp { host, port, tls } if valid_host(host) && *port != 0 => {
            let host = url_host(host);
            let mut flags = vec!["-H".into(), format!("tcp://{host}:{port}").into()];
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
            Ok(flags)
        }
        Endpoint::Ssh { user, host, port }
            if valid_host(host)
                && user.as_ref().is_none_or(|user| valid_ssh_user(user))
                && *port != Some(0) =>
        {
            let mut url = String::from("ssh://");
            if let Some(user) = user {
                url.push_str(user);
                url.push('@');
            }
            url.push_str(&url_host(host));
            if let Some(port) = port {
                url.push_str(&format!(":{port}"));
            }
            Ok(vec!["-H".into(), url.into()])
        }
        _ => Err(DockerError::Invalid("invalid Docker CLI endpoint".into())),
    }
}

fn url_host(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

#[cfg(test)]
#[allow(dead_code)] // The integration tests use the other fake CLI operations.
#[path = "../tests/support/cli.rs"]
mod fixture;

#[cfg(test)]
mod tests {
    use crate::TlsFiles;

    use super::*;

    #[test]
    fn builds_flags_for_each_resolved_endpoint_kind() {
        assert_eq!(
            connection_flags(&Endpoint::Unix("/tmp/with space.sock".into())).unwrap(),
            ["-H", "unix:///tmp/with space.sock"]
        );
        assert_eq!(
            connection_flags(&Endpoint::Tcp {
                host: "::1".into(),
                port: 2376,
                tls: Some(TlsFiles {
                    ca: "/tmp/ca.pem".into(),
                    cert: "/tmp/cert.pem".into(),
                    key: "/tmp/key.pem".into(),
                })
            })
            .unwrap(),
            [
                "-H",
                "tcp://[::1]:2376",
                "--tlsverify",
                "--tlscacert",
                "/tmp/ca.pem",
                "--tlscert",
                "/tmp/cert.pem",
                "--tlskey",
                "/tmp/key.pem"
            ]
        );
        assert_eq!(
            connection_flags(&Endpoint::parse("ssh://dev@build.example.invalid:2222").unwrap())
                .unwrap(),
            ["-H", "ssh://dev@build.example.invalid:2222"]
        );
        assert_eq!(
            // A context must be resolved before building flags.
            connection_flags(&Endpoint::context("desktop-linux").unwrap())
                .unwrap_err()
                .to_string(),
            "invalid Docker CLI endpoint"
        );
    }

    #[test]
    fn refuses_to_spawn_a_prepared_context_command_after_trust_is_revoked() {
        let fixture = super::fixture::Cli::new(true);
        fixture.install("docker", "exit 23");
        let env = fixture.env();
        let cli = CliEnv::from(&env);
        let spec = cli
            .make_spec(
                OsStr::new("docker"),
                ["context", "ls", "--format", "json"]
                    .map(OsString::from)
                    .into(),
            )
            .unwrap();

        std::fs::remove_file(env.trust.directory().join("trust.json")).unwrap();
        let result = cli.collect(&spec, b"");
        assert!(
            matches!(result, Err(DockerError::Untrusted)),
            "prepared context command reached spawn after trust was revoked"
        );
        assert!(fixture.children.pids().is_empty());
    }
}
