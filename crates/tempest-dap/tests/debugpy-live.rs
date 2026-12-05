//! Opt-in stdio and teardown probes for the pinned debugpy adapter.

#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use tempest_dap::framing::{FrameReader, write_frame};
use tempest_dap::protocol::SourceBreakpoint;
use tempest_dap::{PythonConfig, PythonTarget, Session, SessionEvent, probe_debugpy};
use tempest_project::TrustStore;

const WAIT: Duration = Duration::from_secs(15);
const REAP: Duration = Duration::from_secs(1);

struct Adapter {
    child: Child,
    group: i32,
    stdin: Option<ChildStdin>,
    frames: Receiver<Value>,
    debuggee: Option<i32>,
}

impl Adapter {
    fn start(private_cwd: &Path) -> Self {
        let python = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/python-live/.venv/bin/python");
        assert!(
            python.is_file(),
            "Run fixtures/python-live/prepare.sh first"
        );
        let mut child = Command::new(python)
            .args(["-I", "-m", "debugpy.adapter"])
            .current_dir(private_cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let (sender, frames) = mpsc::channel();
        let stdout = child.stdout.take().unwrap();
        thread::spawn(move || {
            let mut reader = FrameReader::new(stdout);
            while let Some(frame) = reader.read_frame().unwrap() {
                if sender
                    .send(serde_json::from_slice(&frame).unwrap())
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            group: child.id() as i32,
            stdin: child.stdin.take(),
            child,
            frames,
            debuggee: None,
        }
    }

    fn send(&mut self, seq: u64, command: &str, arguments: Value) {
        let request =
            json!({"seq": seq, "type": "request", "command": command, "arguments": arguments});
        write_frame(
            self.stdin.as_mut().unwrap(),
            &serde_json::to_vec(&request).unwrap(),
        )
        .unwrap();
    }

    fn wait_for(
        &mut self,
        matches: impl Fn(&Value) -> bool,
    ) -> Result<Value, mpsc::RecvTimeoutError> {
        let deadline = Instant::now() + WAIT;
        loop {
            let message = self
                .frames
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
            if message["event"] == "process" {
                self.debuggee = message["body"]["systemProcessId"]
                    .as_i64()
                    .map(|pid| pid as i32);
            }
            if matches(&message) {
                return Ok(message);
            }
        }
    }

    fn response(&mut self, seq: u64) -> Result<Value, mpsc::RecvTimeoutError> {
        self.wait_for(|frame| frame["type"] == "response" && frame["request_seq"] == seq)
    }

    fn initialize(&mut self) {
        self.send(
            1,
            "initialize",
            json!({
                "adapterID": "debugpy", "pathFormat": "path",
                "linesStartAt1": true, "columnsStartAt1": true
            }),
        );
        let reply = self
            .response(1)
            .expect("debugpy did not initialize over stdio");
        assert_eq!(reply["success"], true, "{reply}");
    }

    fn launch(&mut self, root: &Path) -> i32 {
        fs::write(
            root.join("sleep.py"),
            "import time\nprint('sleeping', flush=True)\ntime.sleep(60)\n",
        )
        .unwrap();
        self.send(
            2,
            "launch",
            json!({
                "program": root.join("sleep.py"), "cwd": root,
                "console": "internalConsole", "justMyCode": true
            }),
        );
        self.wait_for(|frame| frame["event"] == "initialized")
            .unwrap();
        self.send(3, "configurationDone", json!({}));
        assert_eq!(self.response(3).unwrap()["success"], true);
        assert_eq!(self.response(2).unwrap()["success"], true);
        self.wait_for(|frame| {
            frame["event"] == "output"
                && frame["body"]["output"]
                    .as_str()
                    .is_some_and(|output| output.contains("sleeping"))
        })
        .expect("sleeping script did not start");
        self.debuggee
            .expect("debugpy did not report the debuggee PID")
    }

    fn signal_group(&self, signal: i32) {
        unsafe { libc::killpg(self.group, signal) };
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        self.stdin.take();
        if self.group != 0 {
            self.signal_group(libc::SIGKILL);
            self.child.wait().ok();
        }
        if let Some(pid) = self.debuggee {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

fn gone(pid: i32) -> bool {
    let state = Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&state.stdout);
    state.trim().is_empty() || state.trim().starts_with('Z')
}

fn wait_gone(pid: i32) -> bool {
    let deadline = Instant::now() + REAP;
    while !gone(pid) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    true
}

fn parent(pid: i32) -> i32 {
    let output = Command::new("/bin/ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8(output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

fn private_directory() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

#[test]
#[ignore = "requires the pinned debugpy installation"]
fn debugpy_adapter_speaks_dap_on_stdio() {
    let private = private_directory();
    let mut adapter = Adapter::start(private.path());
    adapter.initialize();
    println!(
        "P0d debugpy -I -m debugpy.adapter in a private cwd answered DAP initialize over stdio"
    );
}

#[test]
#[ignore = "requires the pinned debugpy installation"]
fn a_group_signal_reaps_adapter_launcher_and_debuggee() {
    let private = private_directory();
    let project = tempfile::tempdir().unwrap();
    // A same-named project module is outside the adapter's isolated import path.
    fs::write(project.path().join("json.py"), "\"Project module.\"\n").unwrap();
    let mut adapter = Adapter::start(private.path());
    adapter.initialize();
    let debuggee = adapter.launch(project.path());
    let launcher = parent(debuggee);
    let launcher_group = unsafe { libc::getpgid(launcher) };
    let debuggee_group = unsafe { libc::getpgid(debuggee) };
    assert!(launcher_group > 0 && debuggee_group > 0);
    let adapter_session = unsafe { libc::getsid(adapter.group) };
    let launcher_session = unsafe { libc::getsid(launcher) };
    let debuggee_session = unsafe { libc::getsid(debuggee) };
    assert!(adapter_session > 0 && launcher_session > 0 && debuggee_session > 0);
    println!(
        "P0d debugpy launcher shares adapter group: {}; debuggee shares adapter group: {}; debuggee has its own group: {}",
        launcher_group == adapter.group,
        debuggee_group == adapter.group,
        debuggee_group == debuggee
    );
    println!(
        "P0d debugpy launcher shares adapter session: {}; debuggee shares adapter session: {}",
        launcher_session == adapter_session,
        debuggee_session == adapter_session
    );

    // Mirror SessionShutdown::disconnect, request, and wait_for_adapter.
    adapter.send(4, "disconnect", json!({"terminateDebuggee": true}));
    let response = adapter.response(4);
    println!(
        "P0d disconnect terminateDebuggee reply success: {:?}",
        response.as_ref().map(|frame| &frame["success"])
    );
    adapter.stdin.take();
    adapter.signal_group(libc::SIGTERM);
    adapter.signal_group(libc::SIGKILL);
    adapter.child.wait().unwrap();
    adapter.group = 0;
    let launcher_gone = wait_gone(launcher);
    let debuggee_gone = wait_gone(debuggee);
    println!(
        "P0d after disconnect, EOF, SIGTERM and immediate SIGKILL: adapter reaped, launcher gone: {launcher_gone}, debuggee gone: {debuggee_gone}"
    );
    if debuggee_gone {
        adapter.debuggee = None;
    }
    assert!(launcher_gone && debuggee_gone);
    assert_eq!(response.unwrap()["success"], true);
}

#[test]
#[ignore = "requires the pinned debugpy installation"]
fn a_project_module_named_like_the_stdlib_does_not_break_the_adapter() {
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let python =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/python-live/.venv/bin/python");
    assert!(
        python.is_file(),
        "Run fixtures/python-live/prepare.sh first"
    );
    let mut trust = TrustStore::load(support.path());
    trust.trust(project.path()).unwrap();
    assert!(probe_debugpy(project.path(), &python, &trust, &|| false).unwrap());
    fs::write(
        project.path().join("json.py"),
        "raise RuntimeError('project json.py must not load in the adapter')\n",
    )
    .unwrap();
    let program = project.path().join("app.py");
    fs::write(
        &program,
        "import os, time\nprint('ready', os.getpid(), flush=True)\ntime.sleep(60)\n",
    )
    .unwrap();
    let (session, events) = Session::launch_python_cancellable(
        PythonConfig {
            project_root: project.path(),
            target: PythonTarget::Program(&program),
            interpreter: &python,
            args: &[],
            cwd: project.path(),
            path_env: std::ffi::OsStr::new("/usr/bin:/bin"),
            breakpoints: vec![(
                program.clone(),
                vec![SourceBreakpoint {
                    line: 3,
                    condition: None,
                    hit_condition: None,
                    log_message: None,
                }],
            )],
            exception_filters: Vec::new(),
        },
        &trust,
        &|| false,
    )
    .unwrap();
    let deadline = Instant::now() + WAIT;
    let mut debuggee = None;
    let mut stopped = false;
    while debuggee.is_none() || !stopped {
        match events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("debuggee never reached the initial breakpoint")
        {
            SessionEvent::Output { text, .. } => {
                if let Some(pid) = text.trim().strip_prefix("ready ") {
                    debuggee = Some(pid.parse::<i32>().unwrap());
                }
            }
            SessionEvent::Stopped { reason, .. } => stopped = reason == "breakpoint",
            SessionEvent::Ended { reason } => panic!("session ended early: {reason:?}"),
            _ => {}
        }
    }
    let debuggee = debuggee.unwrap();
    let launcher = parent(debuggee);
    let adapter = parent(launcher);
    let bridge = parent(adapter);
    let shutdown = session.shutdown_handle();
    shutdown.disconnect(true, REAP);
    shutdown.request();
    shutdown.wait_for_adapter(REAP);
    for (name, pid) in [
        ("bridge", bridge),
        ("adapter", adapter),
        ("launcher", launcher),
        ("debuggee", debuggee),
    ] {
        assert!(wait_gone(pid), "{name} {pid} survived shutdown");
    }
    println!("P19 pinned debugpy stopped at the initial breakpoint through the bridge");
    println!(
        "P19 disconnect, request and forced wait reaped bridge, adapter, launcher and debuggee"
    );
}
