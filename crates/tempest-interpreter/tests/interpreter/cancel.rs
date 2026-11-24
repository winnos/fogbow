use std::{
    fs,
    os::unix::process::CommandExt,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use tempest_interpreter::{Remote, RemoteCommand, RemoteRunning};
use tempest_process::{Event, ExitStatus};

use crate::support::{
    cli::{quote, quoted},
    remote::{ALL, Call, FakeRemote, Kind, REMOTE_ROOT, RemoteGuard, WAIT, gone, wait_until},
};

const KILLER: &str = include_str!("../../src/remote/killer.js");

#[test]
fn remote_guard_preserves_the_original_panic_when_cleanup_times_out() {
    const FIXTURE_DIR: &str = "TEMPEST_TEST_REMOTE_GUARD_DIR";
    const TEST: &str = "cancel::remote_guard_preserves_the_original_panic_when_cleanup_times_out";
    if let Some(dir) = std::env::var_os(FIXTURE_DIR) {
        let original = std::panic::catch_unwind(|| {
            let _guard = RemoteGuard(dir.into());
            panic!("original test panic");
        })
        .unwrap_err();
        assert_eq!(
            original.downcast_ref::<&str>(),
            Some(&"original test panic")
        );
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    // Keep the child waitable while the guard in the other process tries to clean up.
    let mut child = Command::new("/usr/bin/true")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = child.id();
    let result = (|| {
        fs::write(dir.path().join("remote-waitable.pid"), pid.to_string())?;
        Command::new(std::env::current_exe()?)
            .args(["--exact", TEST, "--nocapture"])
            .env(FIXTURE_DIR, dir.path())
            .output()
    })();
    child.wait().unwrap();
    let pid = i32::try_from(pid).unwrap();
    assert!(gone(pid) && gone(-pid));
    let output = result.unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn start(fake: &FakeRemote, kind: Kind, command: Option<RemoteCommand>) -> RemoteRunning {
    let remote = Remote::connect(&fake.interpreter(kind), &fake.env()).unwrap();
    remote
        .spawn(&command.unwrap_or_else(|| RemoteCommand {
            program: "npm".into(),
            args: vec!["run".into(), "background".into()],
            cwd: Path::new(REMOTE_ROOT).join("member"),
            env: Vec::new(),
        }))
        .unwrap()
}

fn hold(fake: &FakeRemote) -> String {
    let grandchild = quote(&fake.cli.path().join("grandchild-sleep.pid"));
    format!(
        r#"
        /bin/sleep 600 &
        child=$!
        trap 'wait "$child"; exit 143' TERM
        printf '%s\n' "$child" > {grandchild}.tmp
        /bin/mv {grandchild}.tmp {grandchild}
        wait "$child"
    "#
    )
}

fn ready(fake: &FakeRemote) -> (Call, libc::pid_t, libc::pid_t) {
    wait_until(WAIT, || {
        !fake.remote_pids().is_empty() && !fake.grandchild_pids().is_empty()
    });
    let launch = fake.launch_calls().pop().unwrap();
    let pid = fake.remote_pids()[0];
    let child = fake.grandchild_pids()[0];
    assert!(!gone(launch.pid) && !gone(-launch.pid));
    assert_eq!(unsafe { libc::getpgid(pid) }, pid);
    assert_eq!(unsafe { libc::getpgid(child) }, pid);
    assert_ne!(pid, launch.pid);
    (launch, pid, child)
}

fn assert_kill_argv(kind: Kind, launch: &Call, kill: &Call) {
    match kind {
        Kind::Container | Kind::Compose => {
            assert_eq!(
                kill.argv,
                [
                    "-H",
                    &launch.argv[1],
                    "exec",
                    &launch.target,
                    "node",
                    "-e",
                    KILLER,
                    "--",
                    &launch.token
                ]
            );
        }
        Kind::Image => {
            assert_eq!(
                kill.argv,
                ["-H", &launch.argv[1], "rm", "-f", &launch.token]
            );
        }
        Kind::Ssh => {
            let line = format!("'node' '-e' {} '--' '{}'", quoted(KILLER), launch.token);
            assert_eq!(
                kill.argv,
                [&launch.argv[..launch.argv.len() - 1], &[line]].concat()
            );
        }
    }
    assert_eq!(kill.token, launch.token);
}

fn stopped(fake: &FakeRemote, kind: Kind, launch: &Call, pid: libc::pid_t, child: libc::pid_t) {
    fake.cli.children.assert_pid_gone_within(launch.pid, WAIT);
    fake.assert_remote_gone(WAIT);
    assert!(gone(pid) && gone(-pid) && gone(child));
    let kills = fake.kill_calls();
    assert_eq!(kills.len(), 1, "{kind:?}");
    assert_kill_argv(kind, launch, &kills[0]);
    fake.cli.children.assert_gone();
}

#[test]
fn local_only_kill_leaves_the_fake_remote_alive() {
    for kind in ALL {
        let fake = FakeRemote::new(true);
        fake.ignore_kills();
        fake.workload(&hold(&fake));
        let running = start(&fake, kind, None);
        let (launch, pid, child) = ready(&fake);
        assert!(running.killer().kill());
        fake.cli.children.assert_pid_gone_within(launch.pid, WAIT);
        assert!(running.wait_remote_kill(WAIT));
        assert_eq!(fake.kill_calls().len(), 1);
        assert_kill_argv(kind, &launch, &fake.kill_calls()[0]);
        thread::sleep(Duration::from_millis(500));
        assert!(!gone(pid) && !gone(-pid) && !gone(child), "{kind:?}");
        fake.kill_remote_for_cleanup();
        fake.cli.children.assert_gone();
    }
}

#[test]
fn kill_stops_the_local_client_and_the_fake_remote() {
    for kind in ALL {
        let fake = FakeRemote::new(true);
        fake.workload(&hold(&fake));
        let running = start(&fake, kind, None);
        let (launch, pid, child) = ready(&fake);
        let killer = running.killer();
        assert!(killer.kill());
        assert!(running.wait_remote_kill(WAIT));
        assert!(!killer.kill());
        stopped(&fake, kind, &launch, pid, child);
    }
}

#[test]
fn drop_stops_the_local_client_and_the_fake_remote() {
    for kind in ALL {
        let fake = FakeRemote::new(true);
        fake.workload(&hold(&fake));
        let running = start(&fake, kind, None);
        let (launch, pid, child) = ready(&fake);
        let killer = running.killer();
        drop(running);
        stopped(&fake, kind, &launch, pid, child);
        assert!(!killer.kill());
        assert_eq!(fake.kill_calls().len(), 1);
    }
}

#[test]
fn normal_exit_records_no_kill_argv() {
    for kind in ALL {
        let fake = FakeRemote::new(true);
        let running = start(&fake, kind, None);
        assert!(matches!(
            running.events().recv_timeout(WAIT).unwrap(),
            Event::Exited(ExitStatus::Code(0))
        ));
        assert!(!running.killer().kill());
        assert!(running.wait_remote_kill(Duration::ZERO));
        drop(running);
        thread::sleep(Duration::from_millis(300));
        assert!(fake.kill_calls().is_empty(), "{kind:?}");
        fake.cli.children.assert_gone();
        fake.assert_remote_gone(WAIT);
    }
}

#[test]
fn cancel_immediately_after_spawn_never_leaves_the_remote_running() {
    for kind in ALL {
        let fake = FakeRemote::new(true);
        fake.slow_start();
        fake.workload(&hold(&fake));
        let running = start(&fake, kind, None);
        assert!(running.killer().kill());
        assert!(running.wait_remote_kill(WAIT));
        fake.release_start();
        fake.cli.children.assert_gone();
        fake.assert_remote_gone(WAIT);

        // Wait for detachment to prove the startup race exists even if the
        // local client above was killed before it submitted its launch.
        for ignore in [false, true] {
            let fake = FakeRemote::new(true);
            fake.slow_start();
            fake.workload(&hold(&fake));
            if ignore {
                fake.ignore_kills();
            }
            let running = start(&fake, kind, None);
            wait_until(WAIT, || fake.supervisor_started());
            let launch = fake.launch_calls().pop().unwrap();
            assert!(fake.remote_pids().is_empty());
            assert!(running.killer().kill());
            fake.cli.children.assert_pid_gone_within(launch.pid, WAIT);
            assert!(running.wait_remote_kill(WAIT));
            assert_kill_argv(kind, &launch, &fake.kill_calls()[0]);
            fake.release_start();
            if ignore {
                wait_until(WAIT, || !fake.remote_pids().is_empty());
                thread::sleep(Duration::from_millis(500));
                let pid = fake.remote_pids()[0];
                assert!(!gone(pid) && !gone(-pid), "{kind:?}");
                fake.kill_remote_for_cleanup();
            } else {
                fake.assert_remote_gone(WAIT);
                assert!(
                    fake.remote_pids().is_empty(),
                    "tombstone missed for {kind:?}"
                );
            }
            fake.cli.children.assert_gone();
        }
    }
}

#[test]
fn image_kill_retries_once_after_no_such_container() {
    let kind = Kind::Image;
    let fake = FakeRemote::new(true);
    // At the 500 ms retry interval the fourth attempt arrives after 1.2 s.
    fake.rm_misses(3);
    fake.workload(&hold(&fake));
    let running = start(&fake, kind, None);
    let (launch, pid, child) = ready(&fake);
    let started = Instant::now();
    assert!(running.killer().kill());
    assert!(!running.wait_remote_kill(Duration::ZERO));
    assert!(running.wait_remote_kill(WAIT));
    assert!(started.elapsed() >= Duration::from_millis(1200));
    fake.assert_remote_gone(WAIT);
    assert!(gone(pid) && gone(-pid) && gone(child));
    let kills = fake.kill_calls();
    assert_eq!(kills.len(), 4);
    for kill in kills {
        assert_kill_argv(kind, &launch, &kill);
    }
    fake.cli.children.assert_gone();
}

#[test]
fn kill_still_runs_after_trust_is_revoked_mid_run() {
    for kind in ALL {
        let fake = FakeRemote::new(true);
        fake.workload(&hold(&fake));
        let running = start(&fake, kind, None);
        let (launch, pid, child) = ready(&fake);
        fs::remove_file(fake.env().trust.directory().join("trust.json")).unwrap();
        assert!(running.killer().kill());
        assert!(running.wait_remote_kill(WAIT));
        stopped(&fake, kind, &launch, pid, child);
    }
}

#[test]
fn real_launcher_and_killer_stop_the_program_and_its_grandchild() {
    for kind in [Kind::Container, Kind::Ssh] {
        for ignore in [false, true] {
            let fake = FakeRemote::new(true);
            fake.use_real_node();
            if ignore {
                fake.ignore_kills();
            }
            let path = quote(&fake.cli.path().join("remote-real.pid"));
            let mut body = hold(&fake);
            let marker = format!("printf '%s\\n' \"$$\" > {path}.tmp; /bin/mv {path}.tmp {path}\n");
            body.insert_str(0, &marker);
            let running = start(
                &fake,
                kind,
                Some(RemoteCommand {
                    program: "/bin/sh".into(),
                    args: vec!["-c".into(), body.into()],
                    cwd: Path::new(REMOTE_ROOT).join("member"),
                    env: Vec::new(),
                }),
            );
            let (launch, pid, child) = ready(&fake);
            let pid_file = fake.protocol_file(&launch.token, "pid");
            wait_until(WAIT, || {
                fs::read_to_string(&pid_file).is_ok_and(|text| text == format!("G {pid}"))
            });
            assert!(running.killer().kill());
            assert!(running.wait_remote_kill(WAIT));
            if ignore {
                fake.cli.children.assert_pid_gone_within(launch.pid, WAIT);
                thread::sleep(Duration::from_millis(500));
                assert!(!gone(pid) && !gone(-pid) && !gone(child));
                fake.kill_remote_for_cleanup();
                fake.cli.children.assert_gone();
            } else {
                stopped(&fake, kind, &launch, pid, child);
            }
            assert!(!pid_file.exists());
            assert!(!fake.protocol_file(&launch.token, "cancel").exists());
        }
    }
}
