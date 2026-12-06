use crate::browser::{BrowserGuard, BrowserKind};
use crate::protocol::SourceBreakpoint;
use crate::session::{CANCELLATION_POLL, Start, Transport, check_cancelled};
use crate::{JsDebug, Session, SessionError, SessionEvent};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::ffi::OsStr;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use tempest_process::{Event, Running, Spec, find_executable_in, spawn};
use tempest_project::TrustStore;

pub const DEFAULT_ATTACH_PORT: u16 = 9229;
const MAX_SOCKET_PATH_BYTES: usize = 103;
const LISTENING: &[u8] = b"Debug server listening at ";

pub enum LaunchTarget<'a> {
    Program(&'a Path),
    Runtime {
        executable: &'a str,
        args: &'a [String],
    },
}

pub struct LaunchConfig<'a> {
    pub project_root: &'a Path,
    pub target: LaunchTarget<'a>,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub stop_on_entry: bool,
    pub path_env: &'a OsStr,
    pub breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
    pub exception_filters: Vec<String>,
}

pub struct AttachConfig<'a> {
    pub project_root: &'a Path,
    pub host: &'a str,
    pub port: u16,
    pub path_env: &'a OsStr,
    pub breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
    pub exception_filters: Vec<String>,
}

pub struct BrowserConfig<'a> {
    pub project_root: &'a Path,
    pub browser: BrowserKind,
    pub request: BrowserRequest,
    pub web_root: &'a Path,
    pub path_env: &'a OsStr,
    pub breakpoints: Vec<(PathBuf, Vec<SourceBreakpoint>)>,
    pub exception_filters: Vec<String>,
}

pub enum BrowserRequest {
    Launch {
        target: BrowserTarget,
        executable: PathBuf,
        runtime_args: Vec<String>,
    },
    Attach {
        port: u16,
        url: Option<String>,
    },
}

pub enum BrowserTarget {
    Url(String),
    File(PathBuf),
}

impl Session {
    pub fn launch(
        js_debug: &JsDebug,
        config: LaunchConfig<'_>,
        trust: &TrustStore,
    ) -> Result<(Self, Receiver<SessionEvent>), SessionError> {
        Self::launch_with_cancellation(js_debug, config, trust, None)
    }

    /// Launch a session, polling the signal until the launch request is sent.
    pub fn launch_cancellable(
        js_debug: &JsDebug,
        config: LaunchConfig<'_>,
        trust: &TrustStore,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Self, Receiver<SessionEvent>), SessionError> {
        Self::launch_with_cancellation(js_debug, config, trust, Some(cancelled))
    }

    fn launch_with_cancellation(
        js_debug: &JsDebug,
        config: LaunchConfig<'_>,
        trust: &TrustStore,
        cancelled: Option<&dyn Fn() -> bool>,
    ) -> Result<(Self, Receiver<SessionEvent>), SessionError> {
        let project_root = trusted_root(config.project_root, trust)?;
        let cwd = project_path(config.cwd, &project_root)?;
        let target = match config.target {
            LaunchTarget::Program(program) => {
                ResolvedTarget::Program(project_path(program, &project_root)?)
            }
            LaunchTarget::Runtime { executable, args } => {
                let runtime = find_executable_in(OsStr::new(executable), config.path_env, &cwd)
                    .ok_or_else(|| SessionError::RuntimeNotFound(executable.to_owned()))?;
                ResolvedTarget::Runtime(runtime, args)
            }
        };
        let node = find_executable_in(OsStr::new("node"), config.path_env, &cwd)
            .ok_or(SessionError::NodeNotFound)?;
        let arguments = launch_arguments(target, config.args, &cwd, &node, config.stop_on_entry)?;
        start_adapter(
            js_debug,
            node,
            config.path_env,
            Start {
                adapter_id: "pwa-node",
                request: "launch",
                arguments,
                breakpoints: config.breakpoints,
                exception_filters: config.exception_filters,
                project_root,
                trust_directory: trust.directory().to_owned(),
            },
            None,
            cancelled,
        )
    }

    pub fn attach(
        js_debug: &JsDebug,
        config: AttachConfig<'_>,
        trust: &TrustStore,
    ) -> Result<(Self, Receiver<SessionEvent>), SessionError> {
        Self::attach_with_cancellation(js_debug, config, trust, None)
    }

    /// Attach to a debuggee, polling the signal until the attach request is sent.
    pub fn attach_cancellable(
        js_debug: &JsDebug,
        config: AttachConfig<'_>,
        trust: &TrustStore,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Self, Receiver<SessionEvent>), SessionError> {
        Self::attach_with_cancellation(js_debug, config, trust, Some(cancelled))
    }

    fn attach_with_cancellation(
        js_debug: &JsDebug,
        config: AttachConfig<'_>,
        trust: &TrustStore,
        cancelled: Option<&dyn Fn() -> bool>,
    ) -> Result<(Self, Receiver<SessionEvent>), SessionError> {
        let project_root = trusted_root(config.project_root, trust)?;
        let node = find_executable_in(OsStr::new("node"), config.path_env, &project_root)
            .ok_or(SessionError::NodeNotFound)?;
        let address = if config.host.contains(':') && !config.host.starts_with('[') {
            Cow::Owned(format!("[{}]", config.host))
        } else {
            Cow::Borrowed(config.host)
        };
        let arguments = json!({
            "type": "pwa-node", "request": "attach", "name": "Tempest",
            "address": address, "port": config.port,
        });
        start_adapter(
            js_debug,
            node,
            config.path_env,
            Start {
                adapter_id: "pwa-node",
                request: "attach",
                arguments,
                breakpoints: config.breakpoints,
                exception_filters: config.exception_filters,
                project_root,
                trust_directory: trust.directory().to_owned(),
            },
            None,
            cancelled,
        )
    }

    pub fn launch_browser(
        js_debug: &JsDebug,
        mut config: BrowserConfig<'_>,
        trust: &TrustStore,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Self, Receiver<SessionEvent>), SessionError> {
        let project_root = trusted_root(config.project_root, trust)?;
        check_cancelled(cancelled)?;
        let node = find_executable_in(OsStr::new("node"), config.path_env, &project_root)
            .ok_or(SessionError::NodeNotFound)?;
        let (browser, profile) = match &mut config.request {
            BrowserRequest::Launch { executable, .. } => {
                *executable = executable
                    .canonicalize()
                    .ok()
                    .filter(|path| path.is_file())
                    .ok_or_else(|| SessionError::BrowserNotFound {
                        browser: config.browser,
                        checked: vec![executable.clone()],
                    })?;
                let (browser, profile) =
                    BrowserGuard::new(executable.clone()).map_err(SessionError::Io)?;
                (Some(browser), Some(profile))
            }
            BrowserRequest::Attach { .. } => (None, None),
        };
        let arguments = browser_arguments(&config, &project_root, profile.as_deref())?;
        let request = match config.request {
            BrowserRequest::Launch { .. } => "launch",
            BrowserRequest::Attach { .. } => "attach",
        };
        start_adapter(
            js_debug,
            node,
            config.path_env,
            Start {
                adapter_id: config.browser.adapter_id(),
                request,
                arguments,
                breakpoints: config.breakpoints,
                exception_filters: config.exception_filters,
                project_root,
                trust_directory: trust.directory().to_owned(),
            },
            browser,
            Some(cancelled),
        )
    }
}

fn browser_arguments(
    config: &BrowserConfig<'_>,
    project_root: &Path,
    profile: Option<&Path>,
) -> Result<Value, SessionError> {
    let web_root = project_path(config.web_root, project_root)?;
    let mut arguments = json!({
        "type": config.browser.adapter_id(), "name": "Tempest", "webRoot": dap_path(&web_root)?,
    });
    match &config.request {
        BrowserRequest::Launch {
            target,
            executable,
            runtime_args,
        } => {
            let profile = profile
                .ok_or_else(|| SessionError::Adapter("Browser profile is missing".into()))?;
            arguments["request"] = json!("launch");
            arguments["runtimeExecutable"] = json!(dap_path(executable)?);
            arguments["runtimeArgs"] = json!(runtime_args);
            arguments["userDataDir"] = json!(dap_path(profile)?);
            arguments["cleanUp"] = json!("wholeBrowser");
            match target {
                BrowserTarget::Url(url) => arguments["url"] = json!(url),
                BrowserTarget::File(file) => {
                    arguments["file"] = json!(dap_path(&project_path(file, project_root)?)?);
                }
            }
        }
        BrowserRequest::Attach { port, url } => {
            arguments["request"] = json!("attach");
            arguments["address"] = json!("127.0.0.1");
            arguments["port"] = json!(port);
            if let Some(url) = url {
                arguments["url"] = json!(url);
            }
        }
    }
    Ok(arguments)
}

enum ResolvedTarget<'a> {
    Program(PathBuf),
    Runtime(PathBuf, &'a [String]),
}

fn launch_arguments(
    target: ResolvedTarget<'_>,
    args: &[String],
    cwd: &Path,
    node: &Path,
    stop_on_entry: bool,
) -> Result<Value, SessionError> {
    let mut arguments = json!({
        "type": "pwa-node", "request": "launch", "name": "Tempest",
        "args": args, "cwd": dap_path(cwd)?, "console": "internalConsole",
        "stopOnEntry": stop_on_entry, "autoAttachChildProcesses": true,
    });
    match target {
        ResolvedTarget::Program(program) => {
            arguments["program"] = json!(dap_path(&program)?);
            arguments["runtimeExecutable"] = json!(dap_path(node)?);
        }
        ResolvedTarget::Runtime(executable, args) => {
            arguments["runtimeExecutable"] = json!(dap_path(&executable)?);
            arguments["runtimeArgs"] = json!(args);
        }
    }
    Ok(arguments)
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
    browser: Option<Arc<BrowserGuard>>,
    cancelled: Option<&dyn Fn() -> bool>,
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
    if let Some(cancelled) = cancelled {
        check_cancelled(cancelled)?;
    }
    let running = spawn(&spec).map_err(SessionError::Process)?;
    let killer = running.killer();
    let result = (|| {
        wait_until_listening(&running, Duration::from_secs(10), cancelled)?;
        Session::start_cancellable(
            Transport {
                connect: Box::new(move || UnixStream::connect(&socket)),
                process: Some(running),
                socket_dir: Some(directory),
                js_debug: true,
                browser,
            },
            start,
            cancelled,
        )
    })();
    if result.is_err() && cancelled.is_some() {
        killer.kill_now_and_wait(Duration::from_secs(1));
    }
    result
}

fn wait_until_listening(
    running: &Running,
    timeout: Duration,
    cancelled: Option<&dyn Fn() -> bool>,
) -> Result<(), SessionError> {
    let deadline = Instant::now() + timeout;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();

    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        let receive_timeout = if let Some(cancelled) = cancelled {
            check_cancelled(cancelled)?;
            remaining.min(CANCELLATION_POLL)
        } else {
            remaining
        };
        match running.events().recv_timeout(receive_timeout) {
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
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    running.killer().kill();
    Err(SessionError::AdapterTimeout)
}

#[path = "python.rs"]
pub(super) mod python;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeAdapter;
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
                    target: LaunchTarget::Program(&program),
                    args: &[],
                    cwd: root,
                    stop_on_entry: false,
                    path_env: self.bin.path().as_os_str(),
                    breakpoints: Vec::new(),
                    exception_filters: Vec::new(),
                },
                &trust,
            )
        }

        fn attach_config(&self) -> AttachConfig<'_> {
            AttachConfig {
                project_root: self.project.path(),
                host: "127.0.0.1",
                port: DEFAULT_ATTACH_PORT,
                path_env: self.bin.path().as_os_str(),
                breakpoints: Vec::new(),
                exception_filters: Vec::new(),
            }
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

    fn received_launch(target: ResolvedTarget<'_>, args: &[String]) -> Value {
        let root = tempfile::tempdir().unwrap();
        let support = tempfile::tempdir().unwrap();
        TrustStore::load(support.path()).trust(root.path()).unwrap();
        let (fake, connect) = FakeAdapter::new();
        let arguments = launch_arguments(
            target,
            args,
            Path::new("/project"),
            Path::new("/bin/node"),
            true,
        )
        .unwrap();
        let (_session, _events) = Session::start(
            Transport {
                connect,
                process: None,
                socket_dir: None,
                js_debug: false,
                browser: None,
            },
            Start {
                adapter_id: "pwa-node",
                request: "launch",
                arguments,
                breakpoints: Vec::new(),
                exception_filters: Vec::new(),
                project_root: root.path().canonicalize().unwrap(),
                trust_directory: support.path().to_owned(),
            },
        )
        .unwrap();
        let connection = fake.connection(0);
        connection.wait_for("launch");
        connection.received("launch").pop().unwrap()
    }

    #[test]
    fn a_program_launch_sets_auto_attach() {
        let args = received_launch(
            ResolvedTarget::Program("/project/app.js".into()),
            &["file name".into()],
        );
        assert_eq!(
            args,
            json!({
                "type": "pwa-node", "request": "launch", "name": "Tempest",
                "program": "/project/app.js", "args": ["file name"], "cwd": "/project",
                "console": "internalConsole", "stopOnEntry": true,
                "runtimeExecutable": "/bin/node", "autoAttachChildProcesses": true,
            })
        );
    }

    #[test]
    fn a_runtime_launch_sends_the_executable_and_its_arguments() {
        let runtime_args = ["run".into(), "start".into()];
        let args = received_launch(
            ResolvedTarget::Runtime("/bin/npm".into(), &runtime_args),
            &[],
        );
        assert_eq!(
            args,
            json!({
                "type": "pwa-node", "request": "launch", "name": "Tempest",
                "args": [], "cwd": "/project", "console": "internalConsole", "stopOnEntry": true,
                "runtimeExecutable": "/bin/npm", "runtimeArgs": ["run", "start"],
                "autoAttachChildProcesses": true,
            })
        );
    }

    fn runtime_launch(adapter: &Adapter, cwd: &Path, trusted: bool) -> SessionError {
        let root = adapter.project.path();
        let mut trust = TrustStore::load(adapter.support.path());
        if trusted {
            trust.trust(root).unwrap();
        }
        Session::launch(
            &adapter.debug,
            LaunchConfig {
                project_root: root,
                target: LaunchTarget::Runtime {
                    executable: "npm",
                    args: &[],
                },
                args: &[],
                cwd,
                stop_on_entry: false,
                path_env: adapter.bin.path().as_os_str(),
                breakpoints: Vec::new(),
                exception_filters: Vec::new(),
            },
            &trust,
        )
        .err()
        .expect("runtime launch must fail before the adapter starts")
    }

    #[test]
    fn a_runtime_launch_rejects_a_cwd_outside_the_project() {
        let adapter = Adapter::new("exit 1");
        assert!(matches!(runtime_launch(&adapter, adapter.bin.path(), true),
            SessionError::Adapter(message) if message == "Program is outside the project"));
    }

    #[test]
    fn a_runtime_launch_requires_trust() {
        let adapter = Adapter::new("exit 1");
        assert!(matches!(
            runtime_launch(&adapter, adapter.project.path(), false),
            SessionError::Untrusted
        ));
    }

    #[test]
    fn a_missing_runtime_executable_is_reported() {
        let adapter = Adapter::new("exit 1");
        assert!(
            matches!(runtime_launch(&adapter, adapter.project.path(), true),
            SessionError::RuntimeNotFound(name) if name == "npm")
        );
    }

    #[test]
    fn an_adapter_that_exits_before_listening_reports_its_stderr() {
        let adapter = Adapter::new("printf 'boom\\n' >&2\nexit 1");
        assert!(
            matches!(adapter.launch(), Err(SessionError::Adapter(message)) if message == "boom")
        );
    }

    #[test]
    fn attach_cancellable_returns_cancelled_while_the_adapter_never_listens() {
        let adapter = Adapter::new("exec /bin/sleep 30");
        let root = adapter.project.path();
        let mut trust = TrustStore::load(adapter.support.path());
        trust.trust(root).unwrap();
        let checks = std::cell::Cell::new(0);
        let cancelled = || {
            checks.set(checks.get() + 1);
            checks.get() >= 2
        };
        let started = Instant::now();
        assert!(matches!(
            Session::attach_cancellable(
                &adapter.debug,
                adapter.attach_config(),
                &trust,
                &cancelled
            ),
            Err(SessionError::Cancelled)
        ));
        // The first check permits spawn. The next check cancels the wait for readiness.
        assert!(checks.get() >= 2);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn attach_cancellable_requires_trust() {
        let adapter = Adapter::new("exit 1");
        let trust = TrustStore::load(adapter.support.path());
        assert!(matches!(
            Session::attach_cancellable(&adapter.debug, adapter.attach_config(), &trust, &|| true),
            Err(SessionError::Untrusted)
        ));
    }

    #[test]
    fn an_adapter_that_never_listens_times_out() {
        let adapter = Adapter::new("exec /bin/sleep 30");
        let process = adapter.spawn();
        assert!(matches!(
            wait_until_listening(&process, Duration::from_millis(300), None),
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

    fn browser_config(
        root: &Path,
        browser: BrowserKind,
        request: BrowserRequest,
    ) -> BrowserConfig<'_> {
        BrowserConfig {
            project_root: root,
            browser,
            request,
            web_root: root,
            path_env: OsStr::new(""),
            breakpoints: Vec::new(),
            exception_filters: Vec::new(),
        }
    }

    #[test]
    fn browser_launch_arguments_carry_the_executable_profile_url_and_absolute_web_root() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let config = browser_config(
            project.path(),
            BrowserKind::Chrome,
            BrowserRequest::Launch {
                target: BrowserTarget::Url("http://localhost:5173".into()),
                executable: "/Applications/Google Chrome".into(),
                runtime_args: vec!["--headless=new".into()],
            },
        );
        assert_eq!(
            browser_arguments(
                &config,
                &root,
                Some(Path::new("/tmp/tempest-browser-profile"))
            )
            .unwrap(),
            json!({
                "type": "pwa-chrome", "request": "launch", "name": "Tempest",
                "url": "http://localhost:5173", "webRoot": root,
                "runtimeExecutable": "/Applications/Google Chrome",
                "runtimeArgs": ["--headless=new"], "userDataDir": "/tmp/tempest-browser-profile",
                "cleanUp": "wholeBrowser",
            })
        );
    }

    #[test]
    fn browser_attach_arguments_use_the_port_and_carry_no_profile() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let config = browser_config(
            project.path(),
            BrowserKind::Edge,
            BrowserRequest::Attach {
                port: crate::DEFAULT_BROWSER_ATTACH_PORT,
                url: Some("http://localhost:5173".into()),
            },
        );
        assert_eq!(
            browser_arguments(&config, &root, None).unwrap(),
            json!({
                "type": "pwa-msedge", "request": "attach", "name": "Tempest",
                "address": "127.0.0.1", "port": 9222, "url": "http://localhost:5173",
                "webRoot": root,
            })
        );
    }

    #[test]
    fn a_web_root_outside_the_project_is_refused() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let mut config = browser_config(
            project.path(),
            BrowserKind::Chrome,
            BrowserRequest::Attach {
                port: crate::DEFAULT_BROWSER_ATTACH_PORT,
                url: None,
            },
        );
        config.web_root = outside.path();
        assert!(matches!(browser_arguments(&config, &root, None),
            Err(SessionError::Adapter(message)) if message == "Program is outside the project"));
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
