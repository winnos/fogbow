use fogbow_dap::protocol::SourceBreakpoint;
use fogbow_dap::{
    BrowserConfig, BrowserKind, BrowserRequest, BrowserTarget, DebugState, EndReason, JS_DEBUG_ENV,
    JsDebug, Session, SessionEvent, discover, locate,
};
use fogbow_process::find_executable;
use fogbow_project::TrustStore;
use serde_json::json;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};

const TIMEOUT: Duration = Duration::from_secs(20);
const BREAKPOINT_LINE: u32 = 6;
const PROFILE_FLAG: &str = "--user-data-dir=";

struct Project {
    root: tempfile::TempDir,
    support: tempfile::TempDir,
    trust: TrustStore,
}

impl Project {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("src")).unwrap();
        fs::create_dir(root.path().join("dist")).unwrap();
        for (path, content) in [
            (
                "index.html",
                include_str!("../../../../fixtures/browser-debuggee/index.html"),
            ),
            (
                "src/main.ts",
                include_str!("../../../../fixtures/browser-debuggee/src/main.ts"),
            ),
            (
                "dist/main.js",
                include_str!("../../../../fixtures/browser-debuggee/dist/main.js"),
            ),
            (
                "dist/main.js.map",
                include_str!("../../../../fixtures/browser-debuggee/dist/main.js.map"),
            ),
        ] {
            fs::write(root.path().join(path), content).unwrap();
        }
        let support = tempfile::tempdir().unwrap();
        let mut trust = TrustStore::load(support.path());
        trust.trust(root.path()).unwrap();
        Self {
            root,
            support,
            trust,
        }
    }

    fn start(&self, adapter: &JsDebug, path: &OsStr, chrome: &Path) -> BrowserRun {
        let pid_file = self.support.path().join("adapter.pid");
        let wrapper = self.support.path().join("server.cjs");
        fs::write(
            &wrapper,
            format!(
                "require('fs').writeFileSync({}, String(process.pid));\nrequire({});\n",
                json!(pid_file),
                json!(adapter.server),
            ),
        )
        .unwrap();
        let adapter = JsDebug {
            directory: adapter.directory.clone(),
            server: wrapper,
        };
        let root = self.root.path().canonicalize().unwrap();
        let source = root.join("src/main.ts");
        let (session, events) = Session::launch_browser(
            &adapter,
            BrowserConfig {
                project_root: &root,
                browser: BrowserKind::Chrome,
                request: BrowserRequest::Launch {
                    target: BrowserTarget::File(root.join("index.html")),
                    executable: chrome.to_owned(),
                    runtime_args: vec!["--headless=new".into()],
                },
                web_root: &root,
                path_env: path,
                breakpoints: vec![(
                    source.clone(),
                    vec![SourceBreakpoint::line(BREAKPOINT_LINE)],
                )],
                exception_filters: Vec::new(),
            },
            &self.trust,
            &|| false,
        )
        .expect("start the Chrome session");
        let adapter = Pid::from_u32(fs::read_to_string(pid_file).unwrap().parse().unwrap());
        BrowserRun {
            session,
            events,
            adapter,
            source,
            seen: Vec::new(),
        }
    }
}

struct BrowserRun {
    session: Session,
    events: Receiver<SessionEvent>,
    adapter: Pid,
    source: PathBuf,
    seen: Vec<SessionEvent>,
}

struct Chrome {
    pid: Pid,
    profile: PathBuf,
    argv: Vec<OsString>,
}

fn refresh_processes(system: &mut System) {
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        ProcessRefreshKind::new()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always),
    );
}

fn process_group(pid: Pid) -> u32 {
    let output = Command::new("/bin/ps")
        .args(["-o", "pgid=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    assert!(output.status.success(), "read process group for {pid}");
    std::str::from_utf8(&output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

impl BrowserRun {
    fn chrome(&mut self, executable: &Path) -> Chrome {
        let deadline = Instant::now() + TIMEOUT;
        let mut system = System::new();
        loop {
            refresh_processes(&mut system);
            if let Some(process) = system.processes().values().find(|process| {
                process.parent() == Some(self.adapter)
                    && process.exe() == Some(executable)
                    && process.status() != ProcessStatus::Zombie
            }) {
                let argv = process.cmd().to_vec();
                let profiles: Vec<_> = argv
                    .iter()
                    .filter_map(|arg| arg.to_str()?.strip_prefix(PROFILE_FLAG))
                    .collect();
                if let [profile] = profiles.as_slice() {
                    return Chrome {
                        pid: process.pid(),
                        profile: PathBuf::from(profile),
                        argv,
                    };
                }
                panic!("expected one {PROFILE_FLAG}<path> argument; Chrome argv: {argv:?}");
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "Chrome was not observed; events: {:#?}",
                self.seen
            );
            match self
                .events
                .recv_timeout(remaining.min(Duration::from_millis(20)))
            {
                Ok(event) => {
                    let ended = matches!(event, SessionEvent::Ended { .. });
                    self.seen.push(event);
                    assert!(
                        !ended,
                        "session ended before Chrome was observed; events: {:#?}",
                        self.seen
                    );
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(error) => panic!("waiting for Chrome: {error}; events: {:#?}", self.seen),
            }
        }
    }

    fn source_map(&mut self) -> Result<(), String> {
        let mut state = DebugState::new();
        for event in &self.seen {
            state.apply(event);
        }
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(reason) = &state.ended {
                return Err(format!(
                    "session ended before the source-map stop: {reason:?}"
                ));
            }
            if let Some((session, thread)) = self.seen.iter().find_map(|event| match event {
                SessionEvent::Stopped {
                    session,
                    thread_id: Some(thread),
                    reason,
                    ..
                } if reason == "breakpoint"
                    && state
                        .session(*session)
                        .and_then(|s| s.breakpoints.get(&self.source))
                        .is_some_and(|breakpoints| {
                            breakpoints.iter().any(|breakpoint| {
                                breakpoint.verified && breakpoint.line == Some(BREAKPOINT_LINE)
                            })
                        }) =>
                {
                    Some((*session, *thread))
                }
                _ => None,
            }) {
                let frames = self
                    .session
                    .stack_trace(session, thread)
                    .wait(TIMEOUT)
                    .map_err(|error| error.to_string())?;
                let frame = frames.first().ok_or("no top stack frame")?;
                if frame.line == BREAKPOINT_LINE
                    && frame
                        .source
                        .as_ref()
                        .and_then(|source| source.path.as_deref())
                        .map(Path::new)
                        == Some(self.source.as_path())
                {
                    return Ok(());
                }
                return Err(format!(
                    "expected {}:{BREAKPOINT_LINE}, got {frame:?}",
                    self.source.display()
                ));
            }
            let event = self
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|error| {
                    format!("waiting for a verified TypeScript breakpoint and pause: {error}")
                })?;
            state.apply(&event);
            self.seen.push(event);
        }
    }
}

fn wait_for_end(events: &Receiver<SessionEvent>, seen: &mut Vec<SessionEvent>) -> EndReason {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let event = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|error| panic!("waiting for session end: {error}; events: {seen:#?}"));
        if let SessionEvent::Ended { reason } = event {
            return reason;
        }
        seen.push(event);
    }
}

fn assert_reaped(profile: &Path) {
    assert!(
        !profile.exists(),
        "profile remains at {}",
        profile.display()
    );
    let mut system = System::new();
    refresh_processes(&mut system);
    let path = profile.to_str().unwrap();
    let remaining: Vec<_> = system
        .processes()
        .values()
        .filter(|process| {
            process.status() != ProcessStatus::Zombie
                && process
                    .cmd()
                    .iter()
                    .any(|arg| arg.to_string_lossy().contains(path))
        })
        .map(|process| (process.pid(), process.exe()))
        .collect();
    assert!(
        remaining.is_empty(),
        "browser profile processes still running: {remaining:?}"
    );
}

#[test]
#[ignore = "needs Chrome and js-debug; run scripts/test-browser-debug.sh"]
fn chrome_binds_a_typescript_breakpoint_through_the_source_map_and_is_reaped() {
    use fogbow_project::migration::{legacy_support_root, support_root};

    let home = env::home_dir().expect("home directory");
    let current = support_root(&home);
    let support = if current.exists() {
        current
    } else {
        legacy_support_root(&home)
    };
    let adapter = locate(None, env::var_os(JS_DEBUG_ENV).as_deref(), &support)
        .expect("run scripts/prepare-js-debug.sh and export FOGBOW_JS_DEBUG");
    let path = env::var_os("PATH").unwrap_or_default();
    assert!(
        find_executable(OsStr::new("node"), &path).is_some(),
        "Node must be on PATH"
    );
    let chrome = discover(BrowserKind::Chrome, &home, &Path::is_file)
        .expect("Google Chrome is required")
        .canonicalize()
        .unwrap();

    let project = Project::new();
    let mut run = project.start(&adapter, &path, &chrome);
    let first = run.chrome(&chrome);
    eprintln!("Chrome argv: {:?}", first.argv);
    let chrome_group = process_group(first.pid);
    let adapter_group = process_group(run.adapter);
    eprintln!(
        "Chrome PID {} PGID {chrome_group}; js-debug PID {} PGID {adapter_group}",
        first.pid, run.adapter
    );
    assert_ne!(
        chrome_group, adapter_group,
        "Chrome must be detached from the adapter group"
    );

    let mapped = run.source_map();
    if let Err(error) = &mapped {
        eprintln!("Source-map check failed: {error}; events: {:#?}", run.seen);
    }
    let disconnect = run.session.disconnect();
    assert_eq!(
        wait_for_end(&run.events, &mut run.seen),
        EndReason::Disconnected
    );
    assert_reaped(&first.profile);
    eprintln!("Normal disconnect reaped Chrome and removed its profile");

    let mut run = project.start(&adapter, &path, &chrome);
    let second = run.chrome(&chrome);
    assert_ne!(first.profile, second.profile);
    let status = Command::new("/bin/kill")
        .args(["-KILL", &run.adapter.to_string()])
        .status()
        .unwrap();
    assert!(status.success(), "SIGKILL the js-debug adapter");
    let reason = wait_for_end(&run.events, &mut run.seen);
    assert!(
        matches!(
            reason,
            EndReason::AdapterExited {
                signal: Some(9),
                ..
            } | EndReason::ConnectionClosed
        ),
        "unexpected end after SIGKILL: {reason:?}"
    );
    assert_reaped(&second.profile);
    eprintln!("Adapter SIGKILL reaped Chrome and removed its profile");
    disconnect.unwrap();
    mapped.unwrap();
}
