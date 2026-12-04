use std::{fs, path::Path, time::Duration};

use tempest_interpreter::{
    Interpreter, InterpreterError, PathError, Remote, RemoteCommand, RemoteRunning,
};
use tempest_process::{Event, ExitStatus, Spec, spawn};

use crate::support::{
    cli::{Cli, quoted},
    remote::{FakeRemote, REMOTE_ROOT, WAIT, wait_until},
};

const LAUNCHER: &str = include_str!("../../src/remote/launcher.js");

fn connect(fake: &FakeRemote) -> Remote {
    let remote = Remote::connect(&fake.interpreter(), &fake.env()).unwrap();
    assert!(!remote.is_local());
    let paths = remote.paths().unwrap();
    assert_eq!(
        paths.local_root(),
        fake.env().project_root.canonicalize().unwrap()
    );
    assert_eq!(paths.remote_root(), Path::new(REMOTE_ROOT));
    remote
}

fn command() -> RemoteCommand {
    RemoteCommand {
        program: "npm".into(),
        args: ["run".into(), "check activity".into()].into(),
        cwd: Path::new(REMOTE_ROOT).join("member"),
        env: vec![("MARK".into(), "arg ' value".into())],
    }
}

fn output(running: &RemoteRunning) -> (Vec<u8>, Vec<u8>, ExitStatus) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    loop {
        match running.events().recv_timeout(WAIT).unwrap() {
            Event::Stdout(bytes) => stdout.extend(bytes),
            Event::Stderr(bytes) => stderr.extend(bytes),
            Event::Exited(status) => return (stdout, stderr, status),
        }
    }
}

#[test]
fn connect_refuses_an_untrusted_root_before_any_contact() {
    let fake = FakeRemote::new(false);
    for interpreter in [fake.interpreter(), Interpreter::Local] {
        assert!(
            matches!(
                Remote::connect(&interpreter, &fake.env()),
                Err(InterpreterError::Untrusted)
            ),
            "{interpreter:?}"
        );
    }
    assert!(fake.cli.children.pids().is_empty());
}

#[test]
fn connect_reports_ssh_missing_from_the_supplied_path() {
    let fake = FakeRemote::new(true);
    let cli = Cli::new(true);
    assert!(matches!(
        Remote::connect(&fake.interpreter(), &cli.env()),
        Err(InterpreterError::SshNotFound)
    ));
    assert!(cli.children.pids().is_empty());
}

#[test]
fn connect_rejects_an_invalid_ssh_interpreter_before_looking_up_ssh() {
    let fake = FakeRemote::new(true);
    let cli = Cli::new(true);
    let invalid = |change: fn(&mut Interpreter)| {
        let mut interpreter = fake.interpreter();
        change(&mut interpreter);
        interpreter
    };
    for interpreter in [
        invalid(|interpreter| {
            let Interpreter::Ssh { node, .. } = interpreter else {
                unreachable!()
            };
            *node = "-e".into();
        }),
        invalid(|interpreter| {
            let Interpreter::Ssh { destination, .. } = interpreter else {
                unreachable!()
            };
            destination.host = "-oProxyCommand=x".into();
        }),
    ] {
        for env in [fake.env(), cli.env()] {
            assert!(
                matches!(
                    Remote::connect(&interpreter, &env),
                    Err(InterpreterError::Invalid(_))
                ),
                "{interpreter:?}"
            );
        }
    }
    assert!(fake.cli.children.pids().is_empty());
    assert!(cli.children.pids().is_empty());
}

#[test]
fn spawn_streams_stdout_and_stderr_separately_and_returns_the_remote_exit_code() {
    let fake = FakeRemote::new(true);
    fake.workload("printf out; printf err >&2; exit 7");
    let remote = connect(&fake);
    let running = remote.spawn(&command()).unwrap();
    assert_eq!(
        output(&running),
        (b"out".to_vec(), b"err".to_vec(), ExitStatus::Code(7))
    );
    assert_eq!(fake.remote_pids().len(), 1);
    fake.cli.children.assert_gone();
    fake.assert_remote_gone(WAIT);
}

#[test]
fn spawn_records_the_expected_remote_argv() {
    let fake = FakeRemote::new(true);
    fake.workload("printf '%s' \"$MARK\"");
    let remote = connect(&fake);
    let command = command();
    let running = remote.spawn(&command).unwrap();
    assert_eq!(
        output(&running),
        (b"arg ' value".to_vec(), vec![], ExitStatus::Code(0))
    );
    let calls = fake.launch_calls();
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call.cwd, command.cwd);
    assert_eq!(call.environment["MARK"], "arg ' value");
    assert_eq!(call.program, "npm");
    assert_eq!(call.args, ["run", "check activity"]);
    let token = &call.token;
    assert_eq!(token.len(), 32);
    assert!(
        token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    let cwd = command.cwd.to_str().unwrap();
    let line = format!(
        "cd -- '{}' && exec env {} 'node' '-e' {} '--' '{}' 'npm' 'run' 'check activity'",
        cwd,
        quoted("MARK=arg ' value"),
        quoted(LAUNCHER),
        token
    );
    assert_eq!(
        call.argv,
        [
            "-T",
            "-o",
            "BatchMode=yes",
            "-p",
            "2222",
            "--",
            "build@remote.invalid",
            &line
        ]
    );
    fake.cli.children.assert_gone();
    fake.assert_remote_gone(WAIT);
}

#[test]
fn spawn_refuses_a_cwd_outside_the_remote_root() {
    let fake = FakeRemote::new(true);
    let remote = connect(&fake);
    let mut command = command();
    command.cwd = Path::new(REMOTE_ROOT).join("../outside");
    assert!(matches!(
        remote.spawn(&command),
        Err(InterpreterError::Path(PathError::Outside(path))) if path == command.cwd
    ));
    assert!(fake.cli.children.pids().is_empty());
}

#[test]
fn spawn_on_a_local_interpreter_is_refused() {
    let fake = FakeRemote::new(true);
    let remote = Remote::connect(&Interpreter::Local, &fake.env()).unwrap();
    assert!(remote.is_local());
    assert!(remote.paths().is_none());
    assert!(matches!(
        remote.spawn(&command()),
        Err(InterpreterError::Local)
    ));
    assert!(fake.cli.children.pids().is_empty());
}

#[test]
fn spawn_refuses_an_untrusted_root_without_spawning() {
    let fake = FakeRemote::new(true);
    let remote = connect(&fake);
    let before = fake.cli.children.pids();
    fs::remove_file(fake.env().trust.directory().join("trust.json")).unwrap();
    assert!(matches!(
        remote.spawn(&command()),
        Err(InterpreterError::Untrusted)
    ));
    assert_eq!(fake.cli.children.pids(), before);
}

#[test]
fn from_running_wraps_a_local_process() {
    let cli = Cli::new(true);
    cli.install("sleeper", "exec /bin/sleep 600");
    cli.children.expect_spawns(1);
    let running = RemoteRunning::from(
        spawn(&Spec {
            program: cli.path().join("bin/sleeper"),
            args: Vec::new(),
            cwd: cli.env().project_root.into(),
            env: Vec::new(),
            env_remove: Vec::new(),
        })
        .unwrap(),
    );
    let pid = cli.children.pids()[0];
    assert!(running.killer().kill());
    cli.children
        .assert_pid_gone_within(pid, Duration::from_secs(5));
}

#[test]
#[should_panic(expected = "fake remote survived")]
fn fixture_guard_reports_a_surviving_fake_remote() {
    let fake = FakeRemote::new(true);
    fake.workload("exec /bin/sleep 600");
    let remote = connect(&fake);
    let running = remote.spawn(&command()).unwrap();
    wait_until(WAIT, || !fake.remote_pids().is_empty());
    drop(fake);
    drop(running);
}
