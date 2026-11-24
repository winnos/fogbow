use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use tempest_docker::{DiscoveryEnv, Docker, DockerError, RemoveOptions, default_endpoint};
use tempest_interpreter::{DockerEnv, Endpoint, Interpreter, Remote, RemoteCommand, RemoteRunning};
use tempest_process::{
    Collected, Event, ExitStatus, Limits, ProcessError, Spec, Termination, collect,
    find_executable, spawn,
};

use crate::support::{
    cli::{Cli, quote, quoted},
    remote::wait_until,
};

const IMAGE: &str = "node:22-alpine";
const WAIT: Duration = Duration::from_secs(10);
const WORKLOAD_WAIT: Duration = Duration::from_secs(5);
const SLEEP: &str = "printf '%s\\n' \"$$\"; exec /bin/sleep 600";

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

struct LiveDocker {
    docker: Docker,
    cli: Cli,
    path: OsString,
    config: PathBuf,
    endpoint: Endpoint,
    image_name: PathBuf,
}

impl LiveDocker {
    fn start() -> Option<Self> {
        if env::var("TEMPEST_DOCKER_LIVE").as_deref() != Ok("1") {
            eprintln!("skipped: set TEMPEST_DOCKER_LIVE=1 with {IMAGE} present locally");
            return None;
        }
        let home = PathBuf::from(env::var_os("HOME").expect("HOME for Docker configuration"));
        let config =
            env::var_os("DOCKER_CONFIG").map_or_else(|| home.join(".docker"), PathBuf::from);
        let path = env::var_os("PATH").unwrap_or_default();
        let real = find_executable(OsStr::new("docker"), &path).expect("Docker CLI on PATH");
        let cli = Cli::new(true);
        let image_name = cli.path().join("image-name");
        // Rotate each original word to the end of argv. On the image launch
        // shape, record the exact disposable name and forbid registry pulls.
        cli.install(
            "docker",
            &format!(
                r#"
            remaining=$#
            while [ "$remaining" -gt 0 ]; do
                word=$1
                shift
                remaining=$((remaining - 1))
                if [ "$word" = run ] && [ "${{1-}}" = --rm ] &&
                   [ "${{2-}}" = --init ] && [ "${{3-}}" = --name ]; then
                    printf '%s\n' "$4" > {} || exit 125
                    set -- "$@" run --pull=never
                else
                    set -- "$@" "$word"
                fi
            done
            exec {} "$@"
        "#,
                quote(&image_name),
                quote(&real)
            ),
        );
        let path = child_path(&cli, &path);
        let docker_env = DockerEnv {
            path_env: &path,
            config_dir: &config,
            ..cli.env()
        };
        let host = env::var("DOCKER_HOST").ok();
        let context = env::var("DOCKER_CONTEXT").ok();
        let tls_verify = env::var_os("DOCKER_TLS_VERIFY");
        let cert_path = env::var_os("DOCKER_CERT_PATH").map(PathBuf::from);
        let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let discovery = DiscoveryEnv {
            docker_host: host.as_deref(),
            docker_context: context.as_deref(),
            docker_tls_verify: tls_verify.as_deref(),
            docker_cert_path: cert_path.as_deref(),
            xdg_runtime_dir: runtime.as_deref(),
            ..DiscoveryEnv::new(&home)
        };
        let endpoint = default_endpoint(&discovery, &docker_env).unwrap();
        let docker = Docker::connect(&endpoint, &docker_env).unwrap();
        Some(Self {
            docker,
            cli,
            path,
            config,
            endpoint,
            image_name,
        })
    }

    fn spec(&self, args: &[&str]) -> Spec {
        self.docker
            .cli_spec(args.iter().map(OsString::from).collect())
            .unwrap()
    }

    fn container(&self) -> Container<'_> {
        let suffix = self.cli.path().file_name().unwrap().to_str().unwrap();
        let name = format!("tempest-live-{}-{suffix}", std::process::id());
        let guard = Container {
            live: self,
            fixed_name: Some(name),
        };
        let name = guard.fixed_name.as_deref().unwrap();
        checked(invoke(&self.spec(&[
            "create",
            "--pull=never",
            "--init",
            "--name",
            name,
            IMAGE,
            "/bin/sleep",
            "600",
        ])));
        self.docker.start(name).unwrap();
        guard
    }

    fn remote(&self, container: Option<String>) -> Remote {
        let interpreter = match container {
            Some(container) => Interpreter::Container {
                endpoint: self.endpoint.clone(),
                container,
                remote_root: "/tmp".into(),
                node: "node".into(),
            },
            None => Interpreter::Image {
                endpoint: self.endpoint.clone(),
                image: IMAGE.into(),
                remote_root: "/work".into(),
            },
        };
        Remote::connect(
            &interpreter,
            &DockerEnv {
                path_env: &self.path,
                config_dir: &self.config,
                ..self.cli.env()
            },
        )
        .unwrap()
    }
}

struct Container<'a> {
    live: &'a LiveDocker,
    fixed_name: Option<String>,
}

impl Container<'_> {
    fn name(&self) -> Option<String> {
        self.fixed_name.clone().or_else(|| {
            let name = fs::read_to_string(&self.live.image_name).ok()?;
            let name = name.trim();
            let token = name.strip_prefix("tempest-")?;
            (token.len() == 32 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .then(|| name.to_owned())
        })
    }

    fn exists(&self) -> bool {
        let name = self
            .name()
            .expect("disposable container name was not recorded");
        let name = format!("/{name}");
        self.live
            .docker
            .containers()
            .unwrap()
            .iter()
            .any(|container| container.names.contains(&name))
    }

    fn process_exists(&self, pid: u32) -> bool {
        let name = self.fixed_name.as_deref().unwrap();
        let line = format!("if [ -d /proc/{pid} ]; then printf present; else printf gone; fi");
        match checked(invoke(
            &self.live.spec(&["exec", name, "/bin/sh", "-c", &line]),
        ))
        .as_slice()
        {
            b"present" => true,
            b"gone" => false,
            unexpected => panic!("unexpected process probe output: {unexpected:?}"),
        }
    }
}

impl Drop for Container<'_> {
    fn drop(&mut self) {
        if let Some(name) = self.name() {
            let result = self.live.docker.remove(
                &name,
                RemoveOptions {
                    force: true,
                    volumes: false,
                },
            );
            if !thread::panicking() {
                assert!(
                    matches!(result, Ok(()) | Err(DockerError::NotFound(_))),
                    "remove disposable container: {result:?}"
                );
                assert!(!self.exists());
            }
        }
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

#[test]
#[ignore = "requires TEMPEST_DOCKER_LIVE=1 and a real daemon"]
fn live_killing_only_the_docker_exec_client_leaves_the_container_process() {
    let Some(live) = LiveDocker::start() else {
        return;
    };
    let container = live.container();
    let name = container.fixed_name.as_deref().unwrap();
    let running = LiveRun(
        spawn(&live.spec(&["exec", name, "/bin/sh", "-c", SLEEP]))
            .unwrap()
            .into(),
    );
    let pid = running.pid();
    assert!(container.process_exists(pid));
    running.kill();
    running.output();
    assert!(container.process_exists(pid));
    checked(invoke(&live.spec(&[
        "exec",
        name,
        "/bin/kill",
        "-KILL",
        &pid.to_string(),
    ])));
    wait_until(WORKLOAD_WAIT, || !container.process_exists(pid));
    assert_local_clients_gone(&live.cli);
}

#[test]
#[ignore = "requires TEMPEST_DOCKER_LIVE=1 and a real daemon"]
fn live_container_cancel_stops_the_process_inside_the_container() {
    let Some(live) = LiveDocker::start() else {
        return;
    };
    let container = live.container();
    let remote = live.remote(container.fixed_name.clone());
    let running = shell(&remote, SLEEP, &[], vec![]);
    let pid = running.pid();
    assert!(container.process_exists(pid));
    let started = Instant::now();
    running.kill();
    wait_until(WORKLOAD_WAIT, || !container.process_exists(pid));
    assert!(started.elapsed() <= WORKLOAD_WAIT);
    assert!(running.0.wait_remote_kill(WAIT));
    running.output();
    assert_local_clients_gone(&live.cli);
}

#[test]
#[ignore = "requires TEMPEST_DOCKER_LIVE=1 and a real daemon"]
fn live_image_cancel_removes_the_named_container() {
    let Some(live) = LiveDocker::start() else {
        return;
    };
    let container = Container {
        live: &live,
        fixed_name: None,
    };
    let remote = live.remote(None);
    let running = shell(&remote, SLEEP, &[], vec![]);
    running.pid();
    assert!(container.exists());
    let started = Instant::now();
    running.kill();
    wait_until(WAIT, || !container.exists());
    assert!(started.elapsed() <= WAIT);
    assert!(running.0.wait_remote_kill(WAIT));
    running.output();
    assert_local_clients_gone(&live.cli);
}

#[test]
#[ignore = "requires TEMPEST_DOCKER_LIVE=1 and a real daemon"]
fn live_exec_passes_environment_by_name_and_forwards_the_exit_code() {
    let Some(live) = LiveDocker::start() else {
        return;
    };
    let container = live.container();
    let image = Container {
        live: &live,
        fixed_name: None,
    };
    for name in [container.fixed_name.clone(), None] {
        let remote = live.remote(name);
        let value = "value ' set by the CLI";
        let running = shell(
            &remote,
            r#"printf '%s' "$TEMPEST_LIVE_MARK"; printf err >&2; exit 7"#,
            &[],
            vec![("TEMPEST_LIVE_MARK".into(), value.into())],
        );
        assert_eq!(
            running.output(),
            (
                value.as_bytes().to_vec(),
                b"err".to_vec(),
                ExitStatus::Code(7)
            )
        );
    }
    wait_until(WAIT, || !image.exists());
    assert_local_clients_gone(&live.cli);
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
        let Endpoint::Ssh { user, host, port } = &destination else {
            panic!("TEMPEST_SSH_LIVE must be an ssh:// URL");
        };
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
            &DockerEnv {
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
