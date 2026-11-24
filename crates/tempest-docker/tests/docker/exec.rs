use std::ffi::OsString;
use std::time::{Duration, Instant};

use hyper::Response;
use tempest_docker::{Docker, DockerError, Endpoint, ExecRequest};
use tempest_process::{
    ExitStatus,
    pty::{Event, Session, Size},
};

use crate::support::{
    cli::{Cli, quote, quoted},
    engine::{Engine, body},
};

const SIZE: Size = Size { rows: 24, cols: 80 };
const WAIT: Duration = Duration::from_secs(5);

fn daemon(cli: &Cli) -> (Engine, Docker) {
    let engine = Engine::unix(|request| {
        assert_eq!(request.uri().path(), "/_ping");
        Response::new(body("OK"))
    });
    let docker = Docker::connect(&engine.endpoint(), &cli.env()).unwrap();
    (engine, docker)
}

fn exec(docker: &Docker) -> Session {
    docker
        .exec(&ExecRequest {
            container: "web",
            argv: &["echo".into(), "hello world".into()],
            term: Some("xterm-256color"),
            size: SIZE,
        })
        .unwrap()
}

fn read_until(session: &Session, needle: &[u8]) -> Vec<u8> {
    let deadline = Instant::now() + WAIT;
    let mut output = Vec::new();
    loop {
        match session
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            Event::Output(bytes) => {
                output.extend(bytes);
                if output.windows(needle.len()).any(|window| window == needle) {
                    return output;
                }
            }
            Event::Exited(status) => {
                panic!("pty exited unexpectedly: {status:?}, output: {output:?}")
            }
        }
    }
}

fn finish(session: &Session) -> (Vec<u8>, ExitStatus) {
    let deadline = Instant::now() + WAIT;
    let mut output = Vec::new();
    loop {
        match session
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            Event::Output(bytes) => output.extend(bytes),
            Event::Exited(status) => return (output, status),
        }
    }
}

#[test]
fn execs_through_a_pty_and_round_trips_input() {
    let cli = Cli::new(true);
    cli.install("docker", "[ -t 0 ] && [ -t 1 ] || exit 97\nprintf 'arg=<%s>\\n' \"$@\"\nprintf 'ready\\n'\nIFS= read -r line\nprintf 'relayed:<%s>\\n' \"$line\"");
    let (engine, docker) = daemon(&cli);
    cli.children.expect_spawns(1);
    let session = exec(&docker);
    let initial = read_until(&session, b"ready\r\n");
    assert!(String::from_utf8_lossy(&initial).contains("arg=<hello world>\r\n"));
    let [pid] = cli.children.pids().try_into().unwrap();
    let tempest_docker::Endpoint::Unix(path) = engine.endpoint() else {
        unreachable!()
    };
    assert_eq!(
        cli.args(pid),
        [
            "-H",
            &format!("unix://{}", path.display()),
            "exec",
            "-it",
            "-e",
            "TERM=xterm-256color",
            "web",
            "echo",
            "hello world"
        ]
    );
    session.write(b"line of input\n").unwrap();
    let (output, status) = finish(&session);
    assert_eq!(status, ExitStatus::Code(0));
    assert!(String::from_utf8_lossy(&output).contains("relayed:<line of input>\r\n"));
    cli.children.assert_gone();
}

#[test]
fn resizes_the_terminal() {
    let cli = Cli::new(true);
    cli.install(
        "docker",
        "printf 'ready\\n'\nIFS= read -r line\nexec /bin/stty size",
    );
    let (_engine, docker) = daemon(&cli);
    cli.children.expect_spawns(1);
    let session = exec(&docker);
    read_until(&session, b"ready\r\n");
    session
        .resize(Size {
            rows: 41,
            cols: 123,
        })
        .unwrap();
    session.write(b"size\n").unwrap();
    let (output, status) = finish(&session);
    assert_eq!(status, ExitStatus::Code(0));
    assert!(String::from_utf8_lossy(&output).contains("41 123\r\n"));
    assert_eq!(cli.children.pids().len(), 1);
    cli.children.assert_gone();
}

#[test]
fn refuses_to_exec_for_an_untrusted_root() {
    let cli = Cli::new(true);
    cli.install("docker", "exit 99");
    let (_engine, docker) = daemon(&cli);
    std::fs::remove_file(cli.env().trust.directory().join("trust.json")).unwrap();
    let result = docker.exec(&ExecRequest {
        container: "web",
        argv: &["echo".into()],
        term: None,
        size: SIZE,
    });
    assert!(matches!(result, Err(DockerError::Untrusted)));
    assert!(cli.children.pids().is_empty());
    cli.children.assert_gone();
}

#[test]
fn refuses_an_empty_command_or_a_dash_leading_container() {
    let cli = Cli::new(true);
    cli.install("docker", "exit 99");
    let (_engine, docker) = daemon(&cli);
    let echo = [OsString::from("echo")];
    for (container, argv) in [("web", &[][..]), ("-web", echo.as_slice())] {
        assert!(matches!(
            docker.exec(&ExecRequest {
                container,
                argv,
                term: None,
                size: SIZE
            }),
            Err(DockerError::Invalid(_))
        ));
    }
    assert!(cli.children.pids().is_empty());
    cli.children.assert_gone();
}

#[test]
fn kills_the_exec_process_when_the_session_drops() {
    let cli = Cli::new(true);
    cli.install("docker", "printf 'ready\\n'\nexec /bin/sleep 60");
    let (_engine, docker) = daemon(&cli);
    cli.children.expect_spawns(1);
    let session = exec(&docker);
    read_until(&session, b"ready\r\n");
    let [pid] = cli.children.pids().try_into().unwrap();
    drop(session);
    cli.children.assert_pid_gone_within(pid, WAIT);
    cli.children.assert_gone();
}

#[test]
fn exec_keeps_the_socket_resolved_when_the_context_changes() {
    let cli = Cli::new(true);
    let engine = Engine::unix(|_| Response::new(body("OK")));
    let Endpoint::Unix(path) = engine.endpoint() else {
        unreachable!()
    };
    let context_file = cli.path().join("context.json");
    let context = |socket: &str| {
        serde_json::json!([{
            "Name": "desk",
            "Endpoints": {"docker": {"Host": format!("unix://{socket}")}}
        }])
        .to_string()
    };
    std::fs::write(&context_file, context(path.to_str().unwrap())).unwrap();
    cli.install(
        "docker",
        &format!(
            r#"if [ "$1" = context ]; then exec /bin/cat {}; fi
[ "$1" = -H ] && [ "$2" = {} ]"#,
            quote(&context_file),
            quoted(&format!("unix://{}", path.display()))
        ),
    );
    cli.children.expect_spawns(1);
    let docker = Docker::connect(&Endpoint::context("desk").unwrap(), &cli.env()).unwrap();
    std::fs::write(&context_file, context("/replacement.sock")).unwrap();
    cli.children.expect_spawns(2);
    let session = exec(&docker);
    let (_, status) = finish(&session);
    let [inspect, command] = cli.children.pids().try_into().unwrap();
    assert_eq!(cli.args(inspect), ["context", "inspect", "desk"]);
    assert_eq!(
        &cli.args(command)[..2],
        ["-H", &format!("unix://{}", path.display())]
    );
    assert_eq!(status, ExitStatus::Code(0));
    cli.children.assert_gone();
}

#[test]
#[should_panic(expected = "fixture expected 1 PID markers, saw 0")]
fn fixture_guard_rejects_a_missing_pid_marker() {
    let cli = Cli::new(false);
    cli.children.expect_spawns(1);
}

#[test]
fn fixture_guard_waits_for_the_killed_pid_and_group_on_unwind() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::Command;
    use std::sync::mpsc;
    use std::{panic, thread};

    let cli = Cli::new(false);
    cli.install("docker", "exec /bin/sleep 60");
    cli.children.expect_spawns(1);
    let mut child = Command::new(cli.path().join("bin/docker"))
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = child.id() as libc::pid_t;
    let children = cli.children;
    let (finished, guard) = mpsc::channel();

    thread::scope(|scope| {
        scope.spawn(move || {
            let unwind = panic::catch_unwind(move || {
                let _children = children;
                panic!("trigger fixture cleanup");
            });
            finished.send(unwind.is_err()).unwrap();
        });
        // Observe the exit without reaping it. The PID must still exist until wait().
        let deadline = Instant::now() + WAIT;
        let killed_by_guard = loop {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
                )
            };
            if result == 0 && unsafe { info.si_pid() } == pid {
                break true;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                break false;
            }
            thread::sleep(Duration::from_millis(5));
        };
        let before_reap = guard.recv_timeout(Duration::from_millis(150));
        let status = child.wait().unwrap();

        assert!(killed_by_guard, "fixture guard failed to kill its child");
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        assert_eq!(before_reap, Err(mpsc::RecvTimeoutError::Timeout));
        assert!(guard.recv_timeout(WAIT).unwrap());
        for target in [pid, -pid] {
            assert_eq!(unsafe { libc::kill(target, 0) }, -1);
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ESRCH)
            );
        }
    });
}
