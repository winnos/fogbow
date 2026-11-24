use crate::protocol::SourceBreakpoint;
use crate::session::{Start, Transport};
use crate::{JsDebug, Session, SessionError, SessionEvent};
use serde_json::json;
use std::ffi::OsStr;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use tempest_process::{Event, Running, Spec, find_executable_in, spawn};
use tempest_project::TrustStore;

pub const DEFAULT_ATTACH_PORT: u16 = 9229;
const MAX_SOCKET_PATH_BYTES: usize = 103;
const LISTENING: &[u8] = b"Debug server listening at ";

pub struct LaunchConfig<'a> {
    pub project_root: &'a Path,
    pub program: &'a Path,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub stop_on_entry: bool,
    pub path_env: &'a OsStr,
    pub breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
}

pub struct AttachConfig<'a> {
    pub project_root: &'a Path,
    pub host: &'a str,
    pub port: u16,
    pub path_env: &'a OsStr,
    pub breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
}

impl Session {
    pub fn launch(
        js_debug: &JsDebug,
        config: LaunchConfig<'_>,
        trust: &TrustStore,
    ) -> Result<(Self, Receiver<SessionEvent>), SessionError> {
        let project_root = trusted_root(config.project_root, trust)?;
        let program = project_path(config.program, &project_root)?;
        let cwd = project_path(config.cwd, &project_root)?;
        let node = find_executable_in(OsStr::new("node"), config.path_env, &cwd)
            .ok_or(SessionError::NodeNotFound)?;
        let arguments = json!({
            "type": "pwa-node", "request": "launch", "name": "Tempest",
            "program": dap_path(&program)?, "args": config.args, "cwd": dap_path(&cwd)?,
            "console": "internalConsole", "stopOnEntry": config.stop_on_entry,
            "runtimeExecutable": dap_path(&node)?,
        });
        start_adapter(
            js_debug,
            node,
            config.path_env,
            Start {
                request: "launch",
                arguments,
                breakpoints: config.breakpoints,
                project_root,
                trust_directory: trust.directory().to_owned(),
            },
        )
    }

    pub fn attach(
        js_debug: &JsDebug,
        config: AttachConfig<'_>,
        trust: &TrustStore,
    ) -> Result<(Self, Receiver<SessionEvent>), SessionError> {
        let project_root = trusted_root(config.project_root, trust)?;
        let node = find_executable_in(OsStr::new("node"), config.path_env, &project_root)
            .ok_or(SessionError::NodeNotFound)?;
        let arguments = json!({
            "type": "pwa-node", "request": "attach", "name": "Tempest",
            "address": config.host, "port": config.port,
        });
        start_adapter(
            js_debug,
            node,
            config.path_env,
            Start {
                request: "attach",
                arguments,
                breakpoints: config.breakpoints,
                project_root,
                trust_directory: trust.directory().to_owned(),
            },
        )
    }
}

fn trusted_root(path: &Path, trust: &TrustStore) -> Result<PathBuf, SessionError> {
    let root = path.canonicalize().map_err(|_| SessionError::Untrusted)?;
    if !TrustStore::load(trust.directory()).is_trusted(&root) {
        return Err(SessionError::Untrusted);
    }
    Ok(root)
}

fn project_path(path: &Path, root: &Path) -> Result<PathBuf, SessionError> {
    path.canonicalize()
        .ok()
        .filter(|path| path.starts_with(root))
        .ok_or_else(|| SessionError::Adapter("Program is outside the project".into()))
}

fn dap_path(path: &Path) -> Result<&str, SessionError> {
    path.to_str()
        .ok_or_else(|| SessionError::Adapter("Debug launch paths must be valid UTF-8".into()))
}

fn socket_directory() -> Result<(tempfile::TempDir, PathBuf), SessionError> {
    let directory = tempfile::Builder::new()
        .prefix("tdap")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .map_err(SessionError::Io)?;
    let socket = directory.path().join("dap.sock");
    if socket.as_os_str().as_encoded_bytes().len() > MAX_SOCKET_PATH_BYTES {
        return Err(SessionError::SocketPath);
    }
    Ok((directory, socket))
}

fn start_adapter(
    js_debug: &JsDebug,
    node: PathBuf,
    path_env: &OsStr,
    start: Start,
) -> Result<(Session, Receiver<SessionEvent>), SessionError> {
    let (directory, socket) = socket_directory()?;
    let spec = Spec {
        program: node,
        args: vec![
            js_debug.server.clone().into_os_string(),
            socket.clone().into_os_string(),
        ],
        cwd: start.project_root.clone(),
        env: vec![("PATH".into(), path_env.to_owned())],
        env_remove: Vec::new(),
    };
    if !TrustStore::load(&start.trust_directory).is_trusted(&start.project_root) {
        return Err(SessionError::Untrusted);
    }
    let running = spawn(&spec).map_err(SessionError::Process)?;
    wait_until_listening(&running, Duration::from_secs(10))?;
    Session::start(
        Transport {
            connect: Box::new(move || UnixStream::connect(&socket)),
            process: Some(running),
            socket_dir: Some(directory),
        },
        start,
    )
}

pub(crate) fn wait_until_listening(
    running: &Running,
    timeout: Duration,
) -> Result<(), SessionError> {
    let deadline = Instant::now() + timeout;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();

    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        match running.events().recv_timeout(remaining) {
            Ok(Event::Stdout(bytes)) => {
                stdout.extend(bytes);
                if stdout
                    .split(|&byte| byte == b'\n')
                    .any(|line| line.starts_with(LISTENING))
                {
                    return Ok(());
                }
                // Only an unfinished line can become the listening line when the next chunk arrives.
                if let Some(last) = stdout.iter().rposition(|&byte| byte == b'\n') {
                    stdout.drain(..=last);
                }
            }
            Ok(Event::Stderr(bytes)) => stderr.extend(bytes),
            Ok(Event::Exited(_)) | Err(RecvTimeoutError::Disconnected) => {
                return Err(SessionError::Adapter(
                    String::from_utf8_lossy(&stderr).trim().to_owned(),
                ));
            }
            Err(RecvTimeoutError::Timeout) => break,
        }
    }
    running.killer().kill();
    Err(SessionError::AdapterTimeout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io;
    use tempfile::TempDir;

    struct Adapter {
        project: TempDir,
        bin: TempDir,
        support: TempDir,
        debug: JsDebug,
        node: PathBuf,
    }

    impl Adapter {
        fn new(script: &str) -> Self {
            let project = tempfile::tempdir().unwrap();
            let bin = tempfile::tempdir().unwrap();
            let node = bin.path().join("node");
            fs::write(&node, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&node, Permissions::from_mode(0o755)).unwrap();
            let support = tempfile::tempdir().unwrap();
            let directory = support.path().join("adapter with spaces");
            let server = directory.join("src/dapDebugServer.js");
            fs::create_dir_all(server.parent().unwrap()).unwrap();
            fs::write(&server, "").unwrap();
            Self {
                project,
                bin,
                support,
                debug: JsDebug { directory, server },
                node,
            }
        }

        fn launch(&self) -> Result<(Session, Receiver<SessionEvent>), SessionError> {
            let root = self.project.path();
            let program = root.join("app.js");
            fs::write(&program, "").unwrap();
            let mut trust = TrustStore::load(self.support.path());
            trust.trust(root).unwrap();
            Session::launch(
                &self.debug,
                LaunchConfig {
                    project_root: root,
                    program: &program,
                    args: &[],
                    cwd: root,
                    stop_on_entry: false,
                    path_env: self.bin.path().as_os_str(),
                    breakpoints: Vec::new(),
                },
                &trust,
            )
        }

        fn spawn(&self) -> Running {
            spawn(&Spec {
                program: self.node.clone(),
                args: Vec::new(),
                cwd: self.project.path().to_owned(),
                env: Vec::new(),
                env_remove: Vec::new(),
            })
            .unwrap()
        }
    }

    #[test]
    fn an_adapter_that_exits_before_listening_reports_its_stderr() {
        let adapter = Adapter::new("printf 'boom\\n' >&2\nexit 1");
        assert!(
            matches!(adapter.launch(), Err(SessionError::Adapter(message)) if message == "boom")
        );
    }

    #[test]
    fn an_adapter_that_never_listens_times_out() {
        let adapter = Adapter::new("exec /bin/sleep 30");
        let process = adapter.spawn();
        assert!(matches!(
            wait_until_listening(&process, Duration::from_millis(300)),
            Err(SessionError::AdapterTimeout)
        ));
        assert!(matches!(
            process.events().recv_timeout(Duration::from_secs(3)),
            Ok(Event::Exited(_))
        ));
    }

    #[test]
    fn the_socket_directory_is_private() {
        let (directory, socket) = socket_directory().unwrap();
        assert_eq!(
            fs::metadata(directory.path()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(socket, directory.path().join("dap.sock"));
    }

    #[test]
    fn the_adapter_receives_the_server_path_then_the_socket_path() {
        let adapter = Adapter::new(
            r#"printf '%s\n' "$@" > "${0%/*}/adapter-arguments"
printf 'Debug server listening at %s\n' "$2"
exec /bin/sleep 30"#,
        );
        assert!(
            matches!(adapter.launch(), Err(SessionError::Io(error)) if error.kind() == io::ErrorKind::NotFound)
        );
        let arguments = fs::read_to_string(adapter.bin.path().join("adapter-arguments")).unwrap();
        let mut arguments = arguments.lines();
        assert_eq!(
            arguments.next().map(Path::new),
            Some(adapter.debug.server.as_path())
        );
        let socket = Path::new(arguments.next().unwrap());
        assert!(socket.is_absolute() && socket.ends_with("dap.sock"));
        assert!(arguments.next().is_none());
        assert!(!socket.parent().unwrap().exists());
    }
}
