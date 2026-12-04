use std::{
    ffi::{OsStr, OsString},
    fmt::Write as _,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use tempest_process::{Spec, find_executable, spawn};
use tempest_project::TrustStore;

use crate::{
    Endpoint, Interpreter, InterpreterError, PathError, PathMap, RemoteCommand, RemoteRunning,
    path_map::normalize,
    wrap::{self, Wrapped},
};

pub struct InterpreterEnv<'a> {
    pub project_root: &'a Path,
    pub trust: &'a TrustStore,
    pub path_env: &'a OsStr,
}

#[derive(Clone)]
pub struct Remote {
    connection: Option<Arc<Connection>>,
}

struct Connection {
    paths: PathMap,
    trust_directory: PathBuf,
    destination: Endpoint,
    node: PathBuf,
    ssh: PathBuf,
    path_env: OsString,
}

impl Remote {
    pub fn connect(
        interpreter: &Interpreter,
        env: &InterpreterEnv<'_>,
    ) -> Result<Self, InterpreterError> {
        let root = env
            .project_root
            .canonicalize()
            .map_err(|_| InterpreterError::Untrusted)?;
        let trust_directory = env.trust.directory();
        require_trust(trust_directory, &root)?;
        interpreter.validate()?;
        match interpreter {
            Interpreter::Local => Ok(Self { connection: None }),
            Interpreter::Ssh {
                destination,
                remote_root,
                node,
            } => {
                let ssh = find_executable(OsStr::new("ssh"), env.path_env)
                    .ok_or(InterpreterError::SshNotFound)?;
                Ok(Self {
                    connection: Some(Arc::new(Connection {
                        paths: PathMap::new(&root, remote_root).map_err(InterpreterError::Path)?,
                        trust_directory: trust_directory.into(),
                        destination: destination.clone(),
                        node: node.clone(),
                        ssh,
                        path_env: env.path_env.into(),
                    })),
                })
            }
        }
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
        let Wrapped { launch, kill } = wrap::ssh(
            &connection.destination,
            &connection.node,
            &token,
            command,
            &cwd,
        );
        let launch = connection.spec(launch);
        let kill = connection.spec(kill);
        #[cfg(test)]
        before_spawn();
        require_trust(&connection.trust_directory, paths.local_root())?;
        spawn(&launch)
            .map(|running| RemoteRunning::with_remote(running, kill))
            .map_err(InterpreterError::Process)
    }
}

impl Connection {
    fn spec(&self, args: Vec<OsString>) -> Spec {
        Spec {
            program: self.ssh.clone(),
            args,
            cwd: self.paths.local_root().into(),
            env: vec![("PATH".into(), self.path_env.clone())],
            env_remove: Vec::new(),
        }
    }
}

fn require_trust(directory: &Path, root: &Path) -> Result<(), InterpreterError> {
    if TrustStore::load(directory).is_trusted(root) {
        Ok(())
    } else {
        Err(InterpreterError::Untrusted)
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
