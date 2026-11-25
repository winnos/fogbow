use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::fs::symlink,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

use tempest_process::{
    Collected, Event, ExitStatus, Limits, Running, Spec, Termination, collect, find_executable,
    spawn,
};
use tempfile::TempDir;

use super::{KILLER, LAUNCHER};

const WAIT: Duration = Duration::from_secs(5);

struct Node {
    dir: TempDir,
    node: PathBuf,
    token: String,
}

impl Node {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let node = find_executable(OsStr::new("node"), &env::var_os("PATH").unwrap_or_default())
            .expect("real Node is required for launcher and killer tests");
        Self {
            dir: tempfile::tempdir().unwrap(),
            node,
            token: format!(
                "{:016x}{:016x}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ),
        }
    }

    fn path(&self, file: &str) -> PathBuf {
        self.dir.path().join(file)
    }

    fn protocol(&self, extension: &str) -> PathBuf {
        self.path(&format!("tempest-{}.{extension}", self.token))
    }

    fn spec(&self, args: Vec<OsString>) -> Spec {
        Spec {
            program: self.node.clone(),
            args,
            cwd: self.dir.path().into(),
            env: vec![("TMPDIR".into(), self.dir.path().into())],
            env_remove: Vec::new(),
        }
    }

    fn script(&self, source: &str, words: &[&str]) -> Spec {
        let mut args = vec![
            "-e".into(),
            source.into(),
            "--".into(),
            self.token.clone().into(),
        ];
        args.extend(words.iter().map(OsString::from));
        self.spec(args)
    }

    fn run(&self, words: &[&str]) -> Running {
        spawn(&self.script(LAUNCHER, words)).unwrap()
    }

    fn shell(&self, body: &str) -> Running {
        self.run(&["/bin/sh", "-c", body, &self.token])
    }

    fn kill(&self) -> Collected {
        let killed = output(&self.script(KILLER, &[]));
        assert_eq!(killed.code, Some(0), "{killed:?}");
        killed
    }

    fn ready(&self) -> Vec<i32> {
        wait_until(WAIT, || self.path("ready").exists());
        fs::read_to_string(self.path("pids"))
            .unwrap()
            .split_whitespace()
            .map(|pid| pid.parse().unwrap())
            .collect()
    }

    fn published(&self) {
        wait_until(WAIT, || {
            fs::read_to_string(self.protocol("pid")).is_ok_and(|pid| pid.starts_with("G "))
        });
    }

    fn assert_clean(&self) {
        assert!(!self.protocol("pid").exists());
        assert!(!self.protocol("cancel").exists());
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let recorded = fs::read_to_string(self.path("pids")).unwrap_or_default();
        let mut survivors: Vec<i32> = recorded
            .split_whitespace()
            .filter_map(|pid| pid.parse().ok())
            .filter(|&pid| pid > 1 && !gone(pid))
            .collect();
        // Cover failure before a detached launcher or workload publishes its PID.
        let ps = Command::new("/bin/ps")
            .args(["-axww", "-o", "pid=", "-o", "command="])
            .output()
            .unwrap();
        survivors.extend(
            String::from_utf8_lossy(&ps.stdout)
                .lines()
                .filter_map(|line| {
                    let (pid, command) = line.trim_start().split_once(char::is_whitespace)?;
                    command
                        .split_ascii_whitespace()
                        .any(|word| word == self.token)
                        .then(|| pid.parse::<i32>().unwrap())
                }),
        );
        survivors.sort_unstable();
        survivors.dedup();
        for &pid in &survivors {
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
                libc::kill(pid, libc::SIGKILL);
            }
        }
        if !thread::panicking() {
            assert!(
                survivors.is_empty(),
                "Node test left PIDs alive: {survivors:?}"
            );
        }
    }
}

fn output(spec: &Spec) -> Collected {
    collect(
        spec,
        &[],
        WAIT,
        Limits {
            stdout: 65536,
            stderr: 65536,
        },
        Termination::Immediate,
    )
    .unwrap()
}

fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !predicate() {
        assert!(
            Instant::now() < deadline,
            "condition did not hold within {timeout:?}"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn gone(pid: i32) -> bool {
    (unsafe { libc::kill(pid, 0) } == -1)
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

fn finished(running: &Running, timeout: Duration) -> (Vec<u8>, Vec<u8>, ExitStatus) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let deadline = Instant::now() + timeout;
    loop {
        match running
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            Event::Stdout(bytes) => stdout.extend(bytes),
            Event::Stderr(bytes) => stderr.extend(bytes),
            Event::Exited(status) => return (stdout, stderr, status),
        }
    }
}

const HOLD: &str = r#"printf '%s\n' "$$" "$PPID" > pids; : > ready; exec /bin/sleep 600"#;
const HOLD_GROUP: &str =
    r#"/bin/sleep 600 & printf '%s\n' "$$" "$!" "$PPID" > pids; : > ready; wait"#;

#[test]
fn launcher_runs_the_program_in_its_own_group_and_forwards_the_exit_code() {
    let node = Node::new();
    let running = node.shell(
        r#"printf '%s\n' "$$" "$PPID" > pids; : > ready
        while [ ! -f proceed ]; do /bin/sleep 0.01; done
        printf out; printf err >&2; exit 7"#,
    );
    let pids = node.ready();
    assert_eq!(unsafe { libc::getpgid(pids[0]) }, pids[0]);
    assert_ne!(unsafe { libc::getpgid(pids[1]) }, pids[0]);
    fs::write(node.path("proceed"), []).unwrap();
    assert_eq!(
        finished(&running, WAIT),
        (b"out".to_vec(), b"err".to_vec(), ExitStatus::Code(7))
    );
    node.assert_clean();
}

#[test]
fn launcher_passes_dash_leading_arguments_through_unchanged() {
    let node = Node::new();
    let running = node.run(&["/usr/bin/printf", "%s\n", "--json", "-t", "--", "a b"]);
    assert_eq!(
        finished(&running, WAIT),
        (
            b"--json\n-t\n--\na b\n".to_vec(),
            vec![],
            ExitStatus::Code(0)
        )
    );
}

#[test]
fn launcher_prepends_its_node_directory_to_path() {
    let node = Node::new();
    let exec = output(&node.spec(vec!["-p".into(), "process.execPath".into()]));
    assert_eq!(exec.code, Some(0));
    let dir = std::path::Path::new(std::str::from_utf8(&exec.stdout).unwrap().trim())
        .parent()
        .unwrap();
    let running = node.shell(r#"printf '%s' "$PATH""#);
    let (stdout, _, status) = finished(&running, WAIT);
    assert_eq!(status, ExitStatus::Code(0));
    assert_eq!(
        env::split_paths(OsStr::new(std::str::from_utf8(&stdout).unwrap()))
            .next()
            .as_deref(),
        Some(dir)
    );
}

#[test]
fn launcher_reports_a_missing_program_with_127() {
    let node = Node::new();
    let running = node.run(&["./missing-program"]);
    let (_, stderr, status) = finished(&running, WAIT);
    assert_eq!(status, ExitStatus::Code(127));
    assert!(!stderr.is_empty());
    node.assert_clean();
}

#[test]
fn launcher_forwards_a_signal_death_as_128_plus_the_signal() {
    let node = Node::new();
    let running = node.shell(r#"kill -TERM "$$""#);
    assert_eq!(finished(&running, WAIT).2, ExitStatus::Code(143));
}

#[test]
fn launcher_started_after_a_cancel_tombstone_never_runs_the_program() {
    let node = Node::new();
    fs::write(node.protocol("cancel"), []).unwrap();
    let running = node.shell(": > marker");
    assert_eq!(finished(&running, WAIT).2, ExitStatus::Code(143));
    assert!(!node.path("marker").exists());
    node.assert_clean();
}

#[test]
fn launcher_refuses_an_existing_pid_file() {
    let node = Node::new();
    fs::write(node.protocol("pid"), "existing").unwrap();
    let running = node.shell(": > marker");
    assert_eq!(finished(&running, WAIT).2, ExitStatus::Code(125));
    assert!(!node.path("marker").exists());
    assert_eq!(
        fs::read_to_string(node.protocol("pid")).unwrap(),
        "existing"
    );
}

#[test]
fn local_group_kill_alone_leaves_the_launched_program_alive() {
    let node = Node::new();
    let running = node.shell(HOLD);
    let pids = node.ready();
    node.published();
    assert!(running.killer().kill());
    assert_eq!(finished(&running, WAIT).2, ExitStatus::Signal(15));
    wait_until(WAIT, || gone(pids[1]) && gone(-pids[1]));
    assert!(!gone(pids[0]));
    node.kill();
    wait_until(WAIT, || gone(pids[0]) && gone(-pids[0]));
    node.assert_clean();
}

#[test]
fn killer_stops_the_whole_detached_group_and_cleans_up() {
    let node = Node::new();
    let running = node.shell(HOLD_GROUP);
    let pids = node.ready();
    node.published();
    assert!(!gone(pids[1]));
    node.kill();
    assert_eq!(finished(&running, WAIT).2, ExitStatus::Code(143));
    wait_until(WAIT, || gone(pids[0]) && gone(-pids[0]) && gone(pids[1]));
    node.assert_clean();
}

#[test]
fn killer_escalates_to_sigkill_when_the_group_ignores_sigterm() {
    let node = Node::new();
    let running = node.shell(&format!("trap '' TERM; {HOLD}"));
    let pids = node.ready();
    node.published();
    let start = Instant::now();
    node.kill();
    assert_eq!(finished(&running, WAIT).2, ExitStatus::Code(137));
    wait_until(WAIT, || gone(pids[0]) && gone(-pids[0]));
    assert!((Duration::from_secs(2)..Duration::from_secs(6)).contains(&start.elapsed()));
}

#[test]
fn killer_before_any_launcher_leaves_only_the_tombstone() {
    let node = Node::new();
    node.kill();
    assert!(node.protocol("cancel").is_file());
    assert!(!node.protocol("pid").exists());
}

#[test]
fn killer_ignores_a_pid_file_that_is_a_symlink() {
    let node = Node::new();
    let guard = spawn(&Spec {
        program: "/bin/sh".into(),
        args: [
            "-c",
            r#"printf '%s\n' "$$" > pids; : > ready; exec /bin/sleep 600"#,
            &node.token,
        ]
        .map(OsString::from)
        .into(),
        cwd: node.dir.path().into(),
        env: vec![],
        env_remove: vec![],
    })
    .unwrap();
    let pids = node.ready();
    fs::write(node.path("target"), format!("G {}", pids[0])).unwrap();
    symlink(node.path("target"), node.protocol("pid")).unwrap();
    node.kill();
    assert!(!gone(pids[0]));
    assert!(guard.killer().kill());
    assert_eq!(finished(&guard, WAIT).2, ExitStatus::Signal(15));
    wait_until(WAIT, || gone(pids[0]) && gone(-pids[0]));
}

fn gated_group_publication() -> String {
    const PUBLISH: &str = "    const group = 'G ' + child.pid;";
    let source = LAUNCHER.replace(
        PUBLISH,
        &format!(
            r#"
    const publish = path.join(os.tmpdir(), 'publish');
    fs.writeFileSync(publish + '.ready', '');
    const deadline = Date.now() + 5000;
    while (!fs.existsSync(publish) && Date.now() < deadline) {{
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 5);
    }}
{PUBLISH}"#
        ),
    );
    assert_ne!(source, LAUNCHER);
    source
}

#[test]
fn killer_waits_for_group_publication_before_returning_success() {
    let node = Node::new();
    let source = gated_group_publication();
    let body = format!("trap '' TERM; {HOLD}");
    let running = spawn(&node.script(&source, &["/bin/sh", "-c", &body, &node.token])).unwrap();
    let pids = node.ready();
    wait_until(WAIT, || node.path("publish.ready").exists());
    assert_eq!(
        fs::read_to_string(node.protocol("pid")).unwrap(),
        format!("L {}", pids[1])
    );
    let killer = spawn(&node.script(KILLER, &[])).unwrap();
    wait_until(WAIT, || node.protocol("cancel").exists());
    let before_publication = killer.events().recv_timeout(Duration::from_millis(200));
    fs::write(node.path("publish"), []).unwrap();
    assert_eq!(finished(&running, WAIT).2, ExitStatus::Code(137));
    wait_until(WAIT, || gone(pids[0]) && gone(-pids[0]));
    assert!(
        matches!(
            before_publication,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ),
        "killer finished before group publication: {before_publication:?}"
    );
    assert_eq!(finished(&killer, WAIT).2, ExitStatus::Code(0));
    node.assert_clean();
}

#[test]
fn immediate_cancel_never_leaves_a_survivor() {
    const DETACH: &str = "import subprocess,sys; sys.exit(subprocess.Popen(sys.argv[1:], start_new_session=True).wait())";
    let source = gated_group_publication();
    for round in 0..10 {
        let node = Node::new();
        let mut spec = node.script(
            &source,
            &[
                "/bin/sh",
                "-c",
                r#"printf '%s\n' "$$" > pids; /bin/sleep 1; exit 42"#,
                &node.token,
            ],
        );
        spec.args.insert(0, spec.program.into());
        spec.args.splice(0..0, ["-c".into(), DETACH.into()]);
        spec.program =
            find_executable(OsStr::new("python3"), &env::var_os("PATH").unwrap()).unwrap();
        let running = spawn(&spec).unwrap();
        wait_until(WAIT, || node.path("publish.ready").exists());
        assert!(
            fs::read_to_string(node.protocol("pid"))
                .unwrap()
                .starts_with("L ")
        );
        let killer = spawn(&node.script(KILLER, &[])).unwrap();
        wait_until(WAIT, || node.protocol("cancel").exists());
        fs::write(node.path("publish"), []).unwrap();
        assert_eq!(finished(&killer, WAIT).2, ExitStatus::Code(0));
        let status = finished(&running, WAIT).2;
        assert!(
            matches!(status, ExitStatus::Code(143 | 0)),
            "round {round}: {status:?}"
        );
        let pids = fs::read_to_string(node.path("pids")).unwrap_or_default();
        for pid in pids
            .split_whitespace()
            .map(|pid| pid.parse::<i32>().unwrap())
        {
            wait_until(WAIT, || gone(pid) && gone(-pid));
        }
        node.assert_clean();
    }
}

#[test]
fn launcher_kills_leftover_group_members_after_normal_exit() {
    let node = Node::new();
    let running =
        node.shell(r#"/bin/sleep 600 & printf '%s\n' "$$" "$!" > pids; : > ready; exit 0"#);
    assert_eq!(
        finished(&running, Duration::from_secs(2)).2,
        ExitStatus::Code(0)
    );
    let pids = node.ready();
    wait_until(Duration::from_secs(2), || gone(pids[1]) && gone(-pids[0]));
    node.assert_clean();
}

#[cfg(target_os = "macos")]
fn zombie_fixture(node: &Node) -> (PathBuf, PathBuf) {
    let python = find_executable(OsStr::new("python3"), &env::var_os("PATH").unwrap()).unwrap();
    let fixture = node.path("zombie_group.py");
    fs::write(
        &fixture,
        include_str!("../../tests/support/zombie_group.py"),
    )
    .unwrap();
    (python, fixture)
}

#[cfg(target_os = "macos")]
#[test]
fn launcher_keeps_the_workload_status_with_a_zombie_only_group() {
    let node = Node::new();
    let (python, fixture) = zombie_fixture(&node);
    let running = node.run(&[
        python.to_str().unwrap(),
        fixture.to_str().unwrap(),
        "workload",
    ]);
    let (_, stderr, status) = finished(&running, WAIT);
    fs::write(node.path("reap-zombie"), []).unwrap();
    wait_until(WAIT, || node.path("zombie-reaped").exists());
    assert_eq!(
        status,
        ExitStatus::Code(42),
        "{}",
        String::from_utf8_lossy(&stderr)
    );
    node.assert_clean();
}

#[cfg(target_os = "macos")]
#[test]
fn killer_succeeds_with_a_zombie_only_group() {
    let node = Node::new();
    let (python, fixture) = zombie_fixture(&node);
    let mut spec = node.spec(vec![
        fixture.into_os_string(),
        "killer".into(),
        node.node.clone().into_os_string(),
        KILLER.into(),
        node.token.clone().into(),
    ]);
    spec.program = python;
    let killed = output(&spec);
    assert_eq!(
        killed.code,
        Some(0),
        "{}",
        String::from_utf8_lossy(&killed.stderr)
    );
    node.assert_clean();
}
