use std::{
    ffi::{OsStr, OsString},
    fmt::Write as _,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use tempest_docker::{Docker, DockerError};
use tempest_process::{Spec, find_executable, spawn};
use tempest_project::TrustStore;

use crate::{
    DockerEnv, Endpoint, Interpreter, InterpreterError, PathError, PathMap, RemoteCommand,
    RemoteRunning,
    model::{validate_container, validate_mount_path},
    path_map::normalize,
    wrap::{self, Wrapped},
};

#[derive(Clone)]
pub struct Remote {
    connection: Option<Arc<Connection>>,
}

struct Connection {
    paths: PathMap,
    trust_directory: PathBuf,
    target: Target,
}

enum Target {
    Docker(Docker, DockerTarget),
    Ssh {
        destination: Endpoint,
        node: PathBuf,
        ssh: PathBuf,
        path_env: OsString,
    },
}

enum DockerTarget {
    Container { name: String, node: PathBuf },
    Image(String),
}

impl Remote {
    pub fn connect(
        interpreter: &Interpreter,
        env: &DockerEnv<'_>,
    ) -> Result<Self, InterpreterError> {
        let root = env
            .project_root
            .canonicalize()
            .map_err(|_| InterpreterError::Untrusted)?;
        let trust_directory = env.trust.directory();
        require_trust(trust_directory, &root)?;
        interpreter.validate()?;
        let (remote_root, target) = match interpreter {
            Interpreter::Local => return Ok(Self { connection: None }),
            Interpreter::Container {
                endpoint,
                container,
                remote_root,
                node,
            } => {
                let docker = Docker::connect(endpoint, env).map_err(docker_error)?;
                let container = DockerTarget::Container {
                    name: container.clone(),
                    node: node.clone(),
                };
                (remote_root, Target::Docker(docker, container))
            }
            Interpreter::Image {
                endpoint,
                image,
                remote_root,
            } => {
                validate_mount_path(&root)?;
                let docker = Docker::connect(endpoint, env).map_err(docker_error)?;
                (
                    remote_root,
                    Target::Docker(docker, DockerTarget::Image(image.clone())),
                )
            }
            Interpreter::Compose {
                endpoint,
                project,
                service,
                remote_root,
                node,
            } => {
                let docker = Docker::connect(endpoint, env).map_err(docker_error)?;
                let name = compose_container(&docker, project, service)?;
                let container = DockerTarget::Container {
                    name,
                    node: node.clone(),
                };
                (remote_root, Target::Docker(docker, container))
            }
            Interpreter::Ssh {
                destination,
                remote_root,
                node,
            } => {
                let ssh = find_executable(OsStr::new("ssh"), env.path_env)
                    .ok_or(InterpreterError::SshNotFound)?;
                (
                    remote_root,
                    Target::Ssh {
                        destination: destination.clone(),
                        node: node.clone(),
                        ssh,
                        path_env: env.path_env.into(),
                    },
                )
            }
        };
        Ok(Self {
            connection: Some(Arc::new(Connection {
                paths: PathMap::new(&root, remote_root).map_err(InterpreterError::Path)?,
                trust_directory: trust_directory.into(),
                target,
            })),
        })
    }

    pub fn is_local(&self) -> bool {
        self.connection.is_none()
    }

    pub fn paths(&self) -> Option<&PathMap> {
        self.connection.as_ref().map(|connection| &connection.paths)
    }

    pub fn spawn(&self, command: &RemoteCommand) -> Result<RemoteRunning, InterpreterError> {
        self.spawn_command(
            command,
            #[cfg(test)]
            || {},
        )
    }

    fn spawn_command(
        &self,
        command: &RemoteCommand,
        #[cfg(test)] before_spawn: impl FnOnce(),
    ) -> Result<RemoteRunning, InterpreterError> {
        let connection = self.connection.as_ref().ok_or(InterpreterError::Local)?;
        let paths = &connection.paths;
        require_trust(&connection.trust_directory, paths.local_root())?;
        command.validate()?;
        let cwd = normalize(&command.cwd).map_err(InterpreterError::Path)?;
        if !cwd.starts_with(paths.remote_root()) {
            return Err(InterpreterError::Path(PathError::Outside(
                command.cwd.clone(),
            )));
        }
        let token = token().map_err(InterpreterError::Io)?;
        let Wrapped { launch, kill, env } = match &connection.target {
            Target::Docker(_, DockerTarget::Container { name, node }) => {
                wrap::container(name, node, &token, command, &cwd)
            }
            Target::Docker(_, DockerTarget::Image(name)) => wrap::image(
                name,
                paths.local_root(),
                paths.remote_root(),
                &token,
                command,
                &cwd,
            ),
            Target::Ssh {
                destination, node, ..
            } => wrap::ssh(destination, node, &token, command, &cwd),
        };
        let launch = connection.spec(launch, env)?;
        let kill = connection.spec(kill, Vec::new())?;
        let image_run = matches!(connection.target, Target::Docker(_, DockerTarget::Image(_)));
        #[cfg(test)]
        before_spawn();
        require_trust(&connection.trust_directory, paths.local_root())?;
        spawn(&launch)
            .map(|running| RemoteRunning::with_remote(running, kill, image_run))
            .map_err(InterpreterError::Process)
    }
}

impl Connection {
    fn spec(
        &self,
        args: Vec<OsString>,
        env: Vec<(OsString, OsString)>,
    ) -> Result<Spec, InterpreterError> {
        match &self.target {
            Target::Docker(docker, _) => {
                let mut spec = docker.cli_spec(args).map_err(docker_error)?;
                spec.env.extend(env);
                Ok(spec)
            }
            Target::Ssh { ssh, path_env, .. } => Ok(Spec {
                program: ssh.clone(),
                args,
                cwd: self.paths.local_root().into(),
                env: vec![("PATH".into(), path_env.clone())],
                env_remove: Vec::new(),
            }),
        }
    }
}

fn compose_container(
    docker: &Docker,
    project: &str,
    service: &str,
) -> Result<String, InterpreterError> {
    let containers = docker.containers().map_err(docker_error)?;
    let mut running = containers.into_iter().filter(|container| {
        let labels = &container.labels;
        container.state == "running"
            && labels
                .get("com.docker.compose.project")
                .is_some_and(|value| value == project)
            && labels
                .get("com.docker.compose.service")
                .is_some_and(|value| value == service)
    });
    let first = running
        .next()
        .ok_or_else(|| InterpreterError::ServiceNotRunning {
            project: project.into(),
            service: service.into(),
        })?;
    let replica_one = |container: &tempest_docker::Container| {
        container
            .labels
            .get("com.docker.compose.container-number")
            .is_some_and(|value| value == "1")
    };
    let container = if replica_one(&first) {
        first
    } else if let Some(second) = running.next() {
        if replica_one(&second) {
            second
        } else {
            running
                .find(replica_one)
                .ok_or_else(|| InterpreterError::AmbiguousService {
                    project: project.into(),
                    service: service.into(),
                })?
        }
    } else {
        first
    };
    validate_container(&container.id)?;
    Ok(container.id)
}

fn require_trust(directory: &Path, root: &Path) -> Result<(), InterpreterError> {
    if TrustStore::load(directory).is_trusted(root) {
        Ok(())
    } else {
        Err(InterpreterError::Untrusted)
    }
}

fn docker_error(error: DockerError) -> InterpreterError {
    match error {
        DockerError::Untrusted => InterpreterError::Untrusted,
        other => InterpreterError::Docker(other),
    }
}

fn token() -> io::Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let mut token = String::with_capacity(32);
    for byte in bytes {
        write!(token, "{byte:02x}").expect("writing to a String is infallible");
    }
    Ok(token)
}

#[cfg(test)]
mod tests;
