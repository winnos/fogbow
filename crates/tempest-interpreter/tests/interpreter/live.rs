use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use tempest_interpreter::{
    Endpoint, Interpreter, InterpreterEnv, Remote, RemoteCommand, RemoteRunning,
};
use tempest_process::{
    Collected, Event, ExitStatus, Limits, ProcessError, Spec, Termination, collect,
    find_executable, spawn,
};

use crate::support::{
    cli::{Cli, quote, quoted},
    remote::wait_until,
};

const WAIT: Duration = Duration::from_secs(10);
const WORKLOAD_WAIT: Duration = Duration::from_secs(5);

struct LiveRun(RemoteRunning);

impl LiveRun {
    fn pid(&self) -> u32 {
        let deadline = Instant::now() + WAIT;
        let mut stdout = Vec::new();
        loop {
            match self
                .0
                .events()
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
            {
                Event::Stdout(bytes) => {
                    stdout.extend(bytes);
                    if let Some(end) = stdout.iter().position(|&byte| byte == b'\n') {
                        let pid = std::str::from_utf8(&stdout[..end])
                            .unwrap()
                            .parse()
                            .unwrap();
                        assert!(pid > 1);
                        return pid;
                    }
                }
                Event::Stderr(bytes) => eprintln!("{}", String::from_utf8_lossy(&bytes)),
                Event::Exited(status) => {
                    panic!("workload exited before reporting its PID: {status:?}")
                }
            }
        }
    }

    fn output(&self) -> (Vec<u8>, Vec<u8>, ExitStatus) {
        let deadline = Instant::now() + WAIT;
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        loop {
            match self
                .0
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

    fn kill(&self) {
        assert!(self.0.killer().kill());
    }
}

impl Drop for LiveRun {
    fn drop(&mut self) {
        self.0.killer().kill();
        self.0.wait_remote_kill(WAIT);
    }
}

fn invoke(spec: &Spec) -> Result<Collected, ProcessError> {
    collect(
        spec,
        b"",
        WAIT,
        Limits {
            stdout: 64 * 1024,
            stderr: 64 * 1024,
        },
        Termination::Immediate,
    )
}

fn checked(output: Result<Collected, ProcessError>) -> Vec<u8> {
    let output = output.unwrap();
    assert_eq!(
        output.code,
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn child_path(cli: &Cli, path: &OsStr) -> OsString {
    env::join_paths(
        std::iter::once(PathBuf::from(cli.env().path_env)).chain(env::split_paths(path)),
    )
    .unwrap()
}

fn assert_local_clients_gone(cli: &Cli) {
    let pids = cli.children.pids();
    assert!(!pids.is_empty(), "no client PID was recorded");
    for pid in pids {
        cli.children.assert_pid_gone_within(pid, WAIT);
    }
}

fn shell(remote: &Remote, line: &str, args: &[&str], env: Vec<(OsString, OsString)>) -> LiveRun {
    let command = RemoteCommand {
        program: "/bin/sh".into(),
        args: ["-c", line]
            .into_iter()
            .chain(args.iter().copied())
            .map(OsString::from)
            .collect(),
        cwd: remote.paths().unwrap().remote_root().into(),
        env,
    };
    LiveRun(remote.spawn(&command).unwrap())
}

const SSH_WORKLOAD: &str = r#"
    child=0
    if [ "$2" = group ]; then
        /bin/sleep 600 &
        child=$!
        trap 'wait "$child"; exit 143' TERM
    fi
    if ! (umask 077; printf '%s %s\n' "$$" "$child" > "$1.next" && ln "$1.next" "$1"); then
        if [ "$child" -ne 0 ]; then kill "$child"; wait "$child"; fi
        exit 125
    fi
    printf '%s\n' "$$"
    if [ "$child" -eq 0 ]; then exec /bin/sleep 600; fi
    wait "$child"
"#;

const SSH_CONTROL: &str = r#"
    const fs = require('node:fs');
    const [directory, operation, job] = process.argv.slice(1);
    const marker = job => `${directory}/${job}`;
    function members(job) {
        const record = fs.readFileSync(marker(job), 'utf8').trim();
        if (!record) return [];
        const [pid, child] = record.split(' ').map(Number);
        if (!Number.isInteger(pid) || pid < 2 || !Number.isInteger(child) || child === 1 || child < 0) {
            throw new Error('invalid live workload PID');
        }
        return child ? [-pid, pid, child] : [pid];
    }
    function signal(id, value) {
        try { process.kill(id, value); return true; }
        catch (error) { if (error.code === 'ESRCH') return false; throw error; }
    }
    function stop(job) {
        // A tombstone prevents a shell still starting up from publishing a PID.
        try { fs.closeSync(fs.openSync(marker(job), 'wx', 0o600)); }
        catch (error) { if (error.code !== 'EEXIST') throw error; }
        const ids = members(job);
        if (ids.length) signal(ids[0], 'SIGKILL');
        return ids;
    }
    function forget(job) {
        fs.rmSync(marker(job), { force: true });
        fs.rmSync(marker(job) + '.next', { force: true });
    }
    switch (operation) {
        case 'probe': console.log(members(job).some(id => signal(id, 0)) ? 'present' : 'gone'); break;
        case 'stop': stop(job); break;
        case 'forget': forget(job); break;
        case 'cleanup': {
            const jobs = ['baseline', 'remote'];
            const ids = jobs.flatMap(stop);
            const deadline = Date.now() + 5000;
            function finish() {
                if (ids.some(id => signal(id, 0))) {
                    if (Date.now() >= deadline) throw new Error('live SSH workload survived');
                    setTimeout(finish, 25);
                } else {
                    jobs.forEach(forget);
                    fs.rmdirSync(directory);
                }
            }
            finish();
            break;
        }
        default: throw new Error('unknown live workload operation');
    }
"#;

struct LiveSsh {
    cli: Cli,
    destination: Endpoint,
    path: OsString,
    prefix: Vec<OsString>,
    directory: String,
}

impl LiveSsh {
    fn start() -> Option<Self> {
        let Some(url) = env::var("TEMPEST_SSH_LIVE")
            .ok()
            .filter(|url| !url.is_empty())
        else {
            eprintln!(
                "skipped: set TEMPEST_SSH_LIVE to an ssh:// URL with prompt-free access and Node"
            );
            return None;
        };
        let destination = Endpoint::parse(&url).expect("valid SSH endpoint");
        let Endpoint { user, host, port } = &destination;
        let path = env::var_os("PATH").unwrap_or_default();
        let real = find_executable(OsStr::new("ssh"), &path).expect("SSH client on PATH");
        let cli = Cli::new(true);
        // An inherited ControlPersist setting could start a separate client.
        cli.install("ssh", &format!("exec {} -S none \"$@\"", quote(&real)));
        let path = child_path(&cli, &path);
        let mut prefix = vec!["-T".into(), "-o".into(), "BatchMode=yes".into()];
        if let Some(port) = port {
            prefix.extend(["-p".into(), port.to_string().into()]);
        }
        let host = user
            .as_ref()
            .map_or_else(|| host.clone(), |user| format!("{user}@{host}"));
        prefix.extend(["--".into(), host.into()]);
        let mut live = Self {
            cli,
            destination,
            path,
            prefix,
            directory: String::new(),
        };
        let result = checked(invoke(&live.spec("mktemp -d /tmp/tempest-live-XXXXXXXXXX")));
        let directory = std::str::from_utf8(&result).unwrap().trim();
        let suffix = directory.strip_prefix("/tmp/tempest-live-").unwrap();
        assert!(suffix.len() == 10 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()));
        live.directory = directory.into();
        Some(live)
    }

    fn spec(&self, line: &str) -> Spec {
        let env = self.cli.env();
        let mut args = self.prefix.clone();
        args.push(line.into());
        Spec {
            program: Path::new(env.path_env).join("ssh"),
            args,
            cwd: env.project_root.to_owned(),
            env: vec![("PATH".into(), self.path.clone())],
            env_remove: vec![],
        }
    }

    fn remote(&self) -> Remote {
        let interpreter = Interpreter::Ssh {
            destination: self.destination.clone(),
            remote_root: "/tmp".into(),
            node: "node".into(),
        };
        Remote::connect(
            &interpreter,
            &InterpreterEnv {
                path_env: &self.path,
                ..self.cli.env()
            },
        )
        .unwrap()
    }

    fn marker(&self, job: &str) -> String {
        format!("{}/{job}", self.directory)
    }

    fn control(&self, operation: &str, job: &str) -> Result<Collected, ProcessError> {
        invoke(&self.spec(&format!(
            "node -e {} -- {} {operation} {}",
            quoted(SSH_CONTROL),
            quoted(&self.directory),
            quoted(job)
        )))
    }

    fn exists(&self, job: &str) -> bool {
        match checked(self.control("probe", job)).as_slice() {
            b"present\n" => true,
            b"gone\n" => false,
            unexpected => panic!("unexpected SSH process probe output: {unexpected:?}"),
        }
    }
}

impl Drop for LiveSsh {
    fn drop(&mut self) {
        if self.directory.is_empty() {
            return;
        }
        let result = self.control("cleanup", "");
        if !thread::panicking() {
            checked(result);
            assert_local_clients_gone(&self.cli);
        }
    }
}

#[test]
#[ignore = "requires TEMPEST_SSH_LIVE and a host with Node"]
fn live_ssh_cancel_stops_the_remote_process_group() {
    let Some(live) = LiveSsh::start() else { return };
    let baseline = live.marker("baseline");
    let line = format!(
        "exec /bin/sh -c {} tempest-live {} single",
        quoted(SSH_WORKLOAD),
        quoted(&baseline)
    );
    let running = LiveRun(spawn(&live.spec(&line)).unwrap().into());
    running.pid();
    assert!(live.exists("baseline"));
    running.kill();
    running.output();
    assert!(live.exists("baseline"));
    checked(live.control("stop", "baseline"));
    wait_until(WORKLOAD_WAIT, || !live.exists("baseline"));
    checked(live.control("forget", "baseline"));

    let remote = live.remote();
    let marker = live.marker("remote");
    let running = shell(
        &remote,
        SSH_WORKLOAD,
        &["tempest-live", &marker, "group"],
        vec![],
    );
    running.pid();
    assert!(live.exists("remote"));
    running.kill();
    wait_until(WORKLOAD_WAIT, || !live.exists("remote"));
    assert!(running.0.wait_remote_kill(WAIT));
    running.output();
    checked(live.control("forget", "remote"));
}
