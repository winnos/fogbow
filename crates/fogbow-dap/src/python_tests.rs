use super::*;
use crate::framing::{FrameReader, write_frame};
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::thread;
use std::time::Instant;

const WAIT: Duration = Duration::from_secs(5);
const REAP: Duration = Duration::from_secs(2);

struct Project {
    root: tempfile::TempDir,
    support: tempfile::TempDir,
    program: PathBuf,
    interpreter: PathBuf,
}

impl Project {
    fn new(mode: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("app.py");
        fs::write(&program, "").unwrap();
        let interpreter = root.path().join("bin/python");
        fs::create_dir(interpreter.parent().unwrap()).unwrap();
        let adapter = root.path().join("fake_debugpy_adapter.py");
        fs::write(&adapter, include_str!("bridge/fake_debugpy_adapter.py")).unwrap();
        let script = format!(
            "#!/bin/sh\nset -eu\nroot=${{0%/bin/*}}\n\
             test \"$1\" = -I\n\
             if [ \"$2\" = -m ]; then\n\
               test \"$3\" = debugpy.adapter\n\
               exec /usr/bin/python3 -I \"$root/fake_debugpy_adapter.py\" \"$root\" {mode}\n\
             fi\n\
             if [ \"$2\" = -c ]; then exec /usr/bin/python3 -I -S -c \"$3\"; fi\n\
             printf '%s\\n' \"$$\" > \"$root/bridge\"\n\
             printf '%s\\n' \"$2\" > \"$root/bridge-file\"\n\
             exec /usr/bin/python3 \"$@\"\n"
        );
        fs::write(&interpreter, script).unwrap();
        fs::set_permissions(&interpreter, fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            root,
            support: tempfile::tempdir().unwrap(),
            program,
            interpreter,
        }
    }

    fn trust(&self) -> TrustStore {
        let mut trust = TrustStore::load(self.support.path());
        trust.trust(self.root.path()).unwrap();
        trust
    }

    fn config<'a>(&'a self, target: PythonTarget<'a>) -> PythonConfig<'a> {
        PythonConfig {
            project_root: self.root.path(),
            target,
            interpreter: &self.interpreter,
            args: &[],
            cwd: self.root.path(),
            path_env: OsStr::new("/usr/bin:/bin"),
            breakpoints: Vec::new(),
            exception_filters: Vec::new(),
        }
    }

    fn launch(&self) -> (Session, Receiver<SessionEvent>) {
        Session::launch_python_cancellable(
            self.config(PythonTarget::Program(&self.program)),
            &self.trust(),
            &|| false,
        )
        .unwrap()
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.root.path().join(name)).unwrap()
    }

    fn pid(&self, name: &str) -> i32 {
        self.read(name).trim().parse().unwrap()
    }
}

fn debuggee(events: &Receiver<SessionEvent>) -> i32 {
    let deadline = Instant::now() + WAIT;
    loop {
        if let SessionEvent::Output { text, .. } = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("debuggee did not start")
            && let Some(pid) = text.strip_prefix("debuggee ")
        {
            return pid.parse().unwrap();
        }
    }
}

fn assert_gone(pid: i32, group: bool) {
    assert_gone_by(pid, group, REAP);
}

fn assert_gone_by(pid: i32, group: bool, timeout: Duration) {
    let target = if group { -pid } else { pid };
    let deadline = Instant::now() + timeout;
    while unsafe { libc::kill(target, 0) } == 0 {
        if Instant::now() >= deadline {
            unsafe { libc::kill(target, libc::SIGKILL) };
            panic!("process or group {target} survived shutdown");
        }
        thread::sleep(Duration::from_millis(10));
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() != Some(libc::ESRCH) {
        let output = std::process::Command::new("/bin/ps")
            .args(["-axo", "pid=,pgid=,stat=,comm="])
            .output()
            .unwrap();
        assert!(output.status.success(), "ps failed: {}", output.status);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let rows = stdout
            .lines()
            .filter(|row| {
                let mut fields = row.split_whitespace();
                fields
                    .nth(usize::from(group))
                    .and_then(|id| id.parse().ok())
                    == Some(pid)
            })
            .collect::<Vec<_>>();
        assert_gone_after_probe(target, error, &rows);
    }
}

fn assert_gone_after_probe(target: i32, error: std::io::Error, rows: &[&str]) {
    if target < 0 && error.raw_os_error() == Some(libc::EPERM) && rows.is_empty() {
        return;
    }
    panic!("kill({target}, 0) returned {error}. Matching ps rows: {rows:?}");
}

#[test]
fn eperm_with_no_matching_process_group_is_gone() {
    assert_gone_after_probe(-12345, std::io::Error::from_raw_os_error(libc::EPERM), &[]);
}

#[test]
#[should_panic(expected = "Matching ps rows: [")]
fn eperm_with_a_matching_process_group_is_not_gone() {
    assert_gone_after_probe(
        -12345,
        std::io::Error::from_raw_os_error(libc::EPERM),
        &["12346 12345 S python3"],
    );
}

#[test]
fn a_python_session_initializes_over_the_bridge() {
    let project = Project::new("normal");
    let mut config = project.config(PythonTarget::Program(&project.program));
    config.breakpoints = vec![(
        project.program.clone(),
        vec![SourceBreakpoint {
            line: 1,
            condition: None,
            hit_condition: None,
            log_message: None,
        }],
    )];
    let (session, events) =
        Session::launch_python_cancellable(config, &project.trust(), &|| false).unwrap();
    let pid = debuggee(&events);
    session.disconnect().unwrap();
    assert_gone(pid, true);
}

#[test]
fn launch_arguments_carry_program_or_module_and_the_interpreter() {
    let project = Project::new("normal");
    let alias = project.root.path().join("bin/python3");
    std::os::unix::fs::symlink(&project.interpreter, &alias).unwrap();
    let args = ["arg with spaces".into(), "".into()];
    for target in [
        PythonTarget::Program(&project.program),
        PythonTarget::Module("pkg.app"),
    ] {
        let mut config = project.config(target);
        config.args = &args;
        config.interpreter = &alias;
        let (session, events) =
            Session::launch_python_cancellable(config, &project.trust(), &|| false).unwrap();
        let pid = debuggee(&events);
        let launch: Value = serde_json::from_str(&project.read("launch.json")).unwrap();
        assert_eq!(launch["python"], json!([alias]));
        assert_eq!(launch["cwd"], json!(project.root.path()));
        assert_eq!(launch["args"], json!(["arg with spaces", ""]));
        assert_eq!(launch["console"], "internalConsole");
        assert_eq!(launch["justMyCode"], true);
        assert_eq!(launch["subProcess"], false);
        if launch["module"].is_null() {
            assert_eq!(launch["program"], json!(project.program));
        } else {
            assert_eq!(launch["module"], "pkg.app");
            assert!(launch["program"].is_null());
        }
        session.disconnect().unwrap();
        assert_gone(pid, true);
    }
}

#[test]
fn a_python_debug_launch_keeps_the_opened_root_spelling() {
    let project = Project::new("normal");
    let parent = tempfile::tempdir().unwrap();
    let alias = parent.path().join("opened-project");
    std::os::unix::fs::symlink(project.root.path(), &alias).unwrap();
    let canonical_root = project.root.path().canonicalize().unwrap();
    let program = canonical_root.join("app.py");
    let mut config = project.config(PythonTarget::Program(&program));
    config.project_root = &alias;
    config.cwd = &canonical_root;
    let (session, events) =
        Session::launch_python_cancellable(config, &project.trust(), &|| false).unwrap();
    let pid = debuggee(&events);
    let launch: Value = serde_json::from_str(&project.read("launch.json")).unwrap();
    session.disconnect().unwrap();
    assert_gone(pid, true);
    assert_eq!(launch["program"], json!(alias.join("app.py")));
    assert_eq!(launch["cwd"], json!(alias));
}

#[test]
fn the_bridge_script_is_staged_in_a_private_directory() {
    let project = Project::new("normal");
    let (session, events) = project.launch();
    let pid = debuggee(&events);
    let path = project.read("bridge-file");
    let path = Path::new(path.trim());
    let directory = path.parent().unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), BRIDGE);
    assert_eq!(
        directory.metadata().unwrap().permissions().mode() & 0o777,
        0o700
    );
    session.disconnect().unwrap();
    assert_gone(pid, true);
}

#[test]
fn an_untrusted_project_is_refused() {
    let project = Project::new("normal");
    let trust = TrustStore::load(project.support.path());
    assert!(matches!(
        Session::launch_python_cancellable(
            project.config(PythonTarget::Program(&project.program)),
            &trust,
            &|| false,
        ),
        Err(SessionError::Untrusted)
    ));
    assert!(matches!(
        probe_debugpy(project.root.path(), &project.interpreter, &trust, &|| false),
        Err(SessionError::Untrusted)
    ));
    assert!(!project.root.path().join("bridge").exists());
}

#[test]
fn a_project_debugpy_folder_is_not_detected_as_installed() {
    let project = Project::new("normal");
    fs::create_dir(project.root.path().join("debugpy")).unwrap();
    fs::write(project.root.path().join("debugpy/__init__.py"), "").unwrap();
    assert!(
        !probe_debugpy(
            project.root.path(),
            &project.interpreter,
            &project.trust(),
            &|| false
        )
        .unwrap()
    );
}

#[test]
fn a_missing_debugpy_reports_the_adapter_error() {
    let project = Project::new("missing");
    let result = Session::launch_python_cancellable(
        project.config(PythonTarget::Program(&project.program)),
        &project.trust(),
        &|| false,
    );
    assert!(
        matches!(&result, Err(SessionError::Adapter(message)) if message.contains("ModuleNotFoundError")),
        "{:?}",
        result.err()
    );
}

#[test]
fn shutdown_kills_the_bridge_and_adapter_group() {
    let project = Project::new("normal");
    let (session, events) = project.launch();
    let pid = debuggee(&events);
    let bridge = project.pid("bridge");
    let adapter = project.pid("adapter");
    assert_eq!(unsafe { libc::getsid(adapter) }, adapter);
    assert_eq!(unsafe { libc::getsid(pid) }, adapter);
    assert_eq!(unsafe { libc::getpgid(pid) }, pid);
    let shutdown = session.shutdown_handle();
    shutdown.disconnect(true, WAIT);
    shutdown.request();
    shutdown.wait_for_adapter(REAP);
    assert!(project.root.path().join("disconnect").is_file());
    assert_gone(pid, true);
    assert_gone(bridge, true);
    assert_gone(adapter, false);
}

#[test]
fn forced_adapter_shutdown_without_a_disconnect_kills_the_debuggee() {
    let project = Project::new("normal");
    let (session, events) = project.launch();
    let pid = debuggee(&events);
    let shutdown = session.shutdown_handle();
    shutdown.request();
    shutdown.wait_for_adapter(REAP);
    assert_gone(pid, true);
    assert_gone(project.pid("bridge"), true);
    assert_gone(project.pid("adapter"), false);
}

#[test]
fn socket_eof_and_sigterm_each_kill_a_debuggee_without_a_forced_kill() {
    check_raw_shutdown(false);
}

#[test]
fn cancelling_before_configuration_done_disconnects_and_reaps_the_debuggee() {
    check_raw_shutdown(true);
}

fn check_raw_shutdown(early: bool) {
    for signal in [false, true] {
        let project = Project::new(if early { "early" } else { "normal" });
        let (directory, socket) = socket_directory().unwrap();
        let bridge_path = directory.path().join("bridge.py");
        fs::write(&bridge_path, BRIDGE).unwrap();
        let running = spawn(&Spec {
            program: project.interpreter.clone(),
            args: vec![
                "-I".into(),
                bridge_path.into_os_string(),
                socket.clone().into_os_string(),
                project.interpreter.as_os_str().to_owned(),
            ],
            cwd: directory.path().to_owned(),
            env: Vec::new(),
            env_remove: Vec::new(),
        })
        .unwrap();
        wait_until_listening(&running, WAIT, None).unwrap();
        let mut stream = UnixStream::connect(socket).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut frames = FrameReader::new(stream.try_clone().unwrap());
        let requests = [
            (1, "initialize", json!({"adapterID": "debugpy"})),
            (2, "launch", json!({})),
            (3, "configurationDone", json!({})),
        ];
        for (seq, command, arguments) in requests.into_iter().take(if early { 2 } else { 3 }) {
            write_frame(
                &mut stream,
                &serde_json::to_vec(&json!({
                    "seq": seq, "type": "request", "command": command, "arguments": arguments,
                }))
                .unwrap(),
            )
            .unwrap();
        }
        loop {
            let message: Value =
                serde_json::from_slice(&frames.read_frame().unwrap().unwrap()).unwrap();
            assert!(!early || message["event"] != "process");
            if (early && message["event"] == "initialized") || message["event"] == "output" {
                break;
            }
        }
        let pid = project.pid("debuggee");
        let bridge = project.pid("bridge");
        if signal {
            assert_eq!(unsafe { libc::killpg(bridge, libc::SIGTERM) }, 0);
        } else {
            stream.shutdown(std::net::Shutdown::Both).unwrap();
        }
        assert_gone(pid, true);
        assert_gone(bridge, true);
        if early {
            assert!(project.root.path().join("disconnect").is_file());
        }
        // Holding Running confirms its Drop did not send either signal.
        drop(running);
    }
}

#[test]
fn cancelling_during_start_leaves_no_process() {
    let project = Project::new("hang");
    let marker = project.root.path().join("adapter");
    let result = Session::launch_python_cancellable(
        project.config(PythonTarget::Program(&project.program)),
        &project.trust(),
        &|| marker.is_file(),
    );
    assert!(matches!(result, Err(SessionError::Cancelled)));
    assert_gone(project.pid("bridge"), true);
    assert_gone(project.pid("adapter"), false);
}

#[test]
fn stop_during_initialized_reaps_the_bridge_adapter_and_debuggee_before_returning() {
    let project = Project::new("early");
    let marker = project.root.path().join("initialized");
    let result = Session::launch_python_cancellable(
        project.config(PythonTarget::Program(&project.program)),
        &project.trust(),
        &|| marker.is_file(),
    );
    assert!(matches!(result, Err(SessionError::Cancelled)));
    assert_python_processes_already_gone(&project);
}

#[test]
fn stop_after_start_reaps_the_bridge_adapter_and_debuggee_before_ended() {
    let project = Project::new("slow-disconnect");
    let (session, events) = project.launch();
    debuggee(&events);
    let shutdown = session.shutdown_handle();
    shutdown.request();
    loop {
        if matches!(
            events.recv_timeout(WAIT).unwrap(),
            SessionEvent::Ended { .. }
        ) {
            break;
        }
    }
    assert_python_processes_already_gone(&project);
    shutdown.wait_for_adapter(REAP);
    assert!(project.root.path().join("disconnect").is_file());
}

#[test]
fn a_stalled_adapter_reaps_the_unreported_debuggee_before_ended() {
    let project = Project::new("withhold-process");
    let (session, events) = project.launch();
    assert_eq!(
        unsafe { libc::kill(project.pid("adapter"), libc::SIGSTOP) },
        0
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    session.shutdown_handle().request();
    loop {
        if matches!(
            events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("the stalled session did not end within the quit limit"),
            SessionEvent::Ended { .. }
        ) {
            break;
        }
    }
    assert_python_processes_already_gone(&project);
}

fn assert_python_processes_already_gone(project: &Project) {
    for (target, group) in [
        (project.pid("debuggee"), true),
        (project.pid("bridge"), true),
        (project.pid("adapter"), false),
    ] {
        assert_gone_by(target, group, Duration::ZERO);
    }
}
