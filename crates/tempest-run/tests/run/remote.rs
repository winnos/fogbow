use std::{fs, path::Path, thread, time::Duration};

use tempest_interpreter::{Interpreter, Remote, RemoteRunning};
use tempest_process::{Event, ExitStatus};
use tempest_run::{
    PackageManager, RemoteRunError, RunError, RunRequest, run_script, run_script_on,
};

use crate::support::{
    cli::{quote, quoted},
    remote::{ALL, Call, FakeRemote, Kind, REMOTE_ROOT, WAIT, gone, wait_until},
};

const KILLER: &str = include_str!("../../../tempest-interpreter/src/remote/killer.js");

fn with_package(test: impl FnOnce(&FakeRemote, RunRequest<'_>)) {
    let fake = FakeRemote::new(true);
    let env = fake.env();
    let package_dir = env.project_root.join("member");
    fs::write(
        package_dir.join("package.json"),
        r#"{"scripts":{"build":"do-build"}}"#,
    )
    .unwrap();
    test(
        &fake,
        RunRequest {
            project_root: env.project_root,
            package_dir: &package_dir,
            script: "build",
            path_env: env.path_env,
        },
    );
}

fn connect(fake: &FakeRemote, kind: Kind) -> Remote {
    Remote::connect(&fake.interpreter(kind), &fake.env()).unwrap()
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

fn assert_clients_and_workload_gone(fake: &FakeRemote) {
    for pid in fake.cli.children.pids() {
        fake.cli.children.assert_pid_gone_within(pid, WAIT);
    }
    fake.assert_remote_gone(WAIT);
}

fn assert_kill_argv(kind: Kind, launch: &Call, kill: &Call) {
    assert_eq!(kill.token, launch.token);
    match kind {
        Kind::Container | Kind::Compose => assert_eq!(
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
                &launch.token,
            ],
        ),
        Kind::Image => assert_eq!(
            kill.argv,
            ["-H", &launch.argv[1], "rm", "-f", &launch.token]
        ),
        Kind::Ssh => {
            let line = format!("'node' '-e' {} '--' '{}'", quoted(KILLER), launch.token);
            assert_eq!(
                kill.argv,
                [&launch.argv[..launch.argv.len() - 1], &[line]].concat()
            );
        }
    }
}

fn assert_stopped(
    fake: &FakeRemote,
    kind: Kind,
    start: impl FnOnce() -> RemoteRunning,
    stop: impl FnOnce(RemoteRunning),
) {
    let grandchild = quote(&fake.cli.path().join("grandchild-sleep.pid"));
    fake.workload(&format!(
        r#"
        /bin/sleep 600 &
        child=$!
        trap 'wait "$child"; exit 143' TERM
        printf '%s\n' "$child" > {grandchild}.tmp
        /bin/mv {grandchild}.tmp {grandchild}
        wait "$child"
        "#
    ));
    let running = start();
    wait_until(WAIT, || {
        !fake.remote_pids().is_empty() && !fake.grandchild_pids().is_empty()
    });
    let launch = fake.launch_calls().pop().unwrap();
    let pid = fake.remote_pids()[0];
    let child = fake.grandchild_pids()[0];
    assert!(!gone(launch.pid) && !gone(-launch.pid));
    assert_ne!(pid, launch.pid);
    assert_eq!(unsafe { libc::getpgid(pid) }, pid);
    assert_eq!(unsafe { libc::getpgid(child) }, pid);

    stop(running);

    fake.cli.children.assert_pid_gone_within(launch.pid, WAIT);
    assert_clients_and_workload_gone(fake);
    assert!(gone(pid) && gone(-pid) && gone(child));
    let kills = fake.kill_calls();
    assert_eq!(kills.len(), 1, "{kind:?}");
    assert_kill_argv(kind, &launch, &kills[0]);
}

fn kill_running(running: RemoteRunning) {
    assert!(running.killer().kill());
    assert!(running.wait_remote_kill(WAIT));
}

#[test]
fn runs_a_script_through_each_remote_interpreter_and_streams_its_output() {
    for kind in ALL {
        with_package(|fake, request| {
            let remote = connect(fake, kind);
            fake.workload("printf out; printf err >&2; exit 3");
            for manager in ["npm", "pnpm"] {
                if manager == "pnpm" {
                    fs::write(request.project_root.join("pnpm-lock.yaml"), []).unwrap();
                }
                let before = fake.launch_calls().len();
                let running = run_script_on(&request, &remote, fake.env().trust).unwrap();
                assert_eq!(
                    output(&running),
                    (b"out".to_vec(), b"err".to_vec(), ExitStatus::Code(3)),
                    "{kind:?} {manager}"
                );
                let calls = fake.launch_calls();
                assert_eq!(calls.len(), before + 1);
                let call = calls.iter().find(|call| call.program == manager).unwrap();
                assert_eq!(call.cwd, Path::new(REMOTE_ROOT).join("member"));
                assert_eq!(call.args, ["run", "build"]);
                assert!(call.environment.is_empty());
                assert_clients_and_workload_gone(fake);
            }
        });
    }
}

#[test]
fn does_not_require_the_package_manager_on_the_host_path() {
    for kind in ALL {
        with_package(|fake, request| {
            let remote = connect(fake, kind);
            assert!(matches!(
                run_script(&request, fake.env().trust),
                Err(RunError::ManagerNotFound(PackageManager::Npm))
            ));
            assert!(fake.cli.children.pids().is_empty());
            let running = run_script_on(&request, &remote, fake.env().trust).unwrap();
            assert_eq!(output(&running).2, ExitStatus::Code(0));
            assert_eq!(fake.launch_calls()[0].program, "npm");
            assert_clients_and_workload_gone(fake);
        });
    }
}

#[test]
fn refuses_an_undeclared_script_or_outside_package_without_spawning() {
    for kind in ALL {
        with_package(|fake, request| {
            let remote = connect(fake, kind);
            let outside = fake.cli.path().join("outside");
            fs::create_dir(&outside).unwrap();
            fs::copy(
                request.package_dir.join("package.json"),
                outside.join("package.json"),
            )
            .unwrap();
            let pids = fake.cli.children.pids();
            for (script, package_dir) in [("missing", request.package_dir), ("build", &outside)] {
                let request = RunRequest {
                    script,
                    package_dir,
                    ..request
                };
                assert!(matches!(
                    run_script_on(&request, &remote, fake.env().trust),
                    Err(RemoteRunError::Run(RunError::UnknownScript))
                ));
                assert_eq!(fake.cli.children.pids(), pids);
            }
        });
    }
}

#[test]
fn refuses_an_untrusted_root_without_spawning_for_every_interpreter() {
    for kind in ALL {
        with_package(|fake, request| {
            let remote = connect(fake, kind);
            let trust = fake.env().trust;
            let requests = fake.engine_requests().len();
            let pids = fake.cli.children.pids();
            fs::remove_file(trust.directory().join("trust.json")).unwrap();
            assert!(matches!(
                run_script_on(&request, &remote, trust),
                Err(RemoteRunError::Run(RunError::Untrusted))
            ));
            assert_eq!(fake.engine_requests().len(), requests);
            assert_eq!(fake.cli.children.pids(), pids);
        });
    }
}

#[test]
fn kill_stops_the_remote_script_and_the_local_client() {
    for kind in ALL {
        with_package(|fake, request| {
            let remote = connect(fake, kind);
            assert_stopped(
                fake,
                kind,
                || run_script_on(&request, &remote, fake.env().trust).unwrap(),
                kill_running,
            );
        });
    }
}

#[test]
fn drop_stops_the_remote_script_and_the_local_client() {
    for kind in ALL {
        with_package(|fake, request| {
            let remote = connect(fake, kind);
            assert_stopped(
                fake,
                kind,
                || run_script_on(&request, &remote, fake.env().trust).unwrap(),
                drop,
            );
        });
    }
}

#[test]
fn a_finished_script_records_no_kill_argv() {
    for kind in ALL {
        with_package(|fake, request| {
            let remote = connect(fake, kind);
            let running = run_script_on(&request, &remote, fake.env().trust).unwrap();
            assert_eq!(output(&running).2, ExitStatus::Code(0));
            assert!(!running.killer().kill());
            drop(running);
            thread::sleep(Duration::from_millis(300));
            assert!(fake.kill_calls().is_empty(), "{kind:?}");
            assert_clients_and_workload_gone(fake);
        });
    }
}

#[test]
fn local_interpreter_delegates_to_run_script() {
    with_package(|fake, request| {
        let env = fake.env();
        fake.cli
            .install("npm", "printf local-out; printf local-err >&2; exit 3");
        let remote = Remote::connect(&Interpreter::Local, &env).unwrap();
        fake.cli.children.expect_spawns(1);
        let running = run_script_on(&request, &remote, env.trust).unwrap();
        assert_eq!(
            output(&running),
            (
                b"local-out".to_vec(),
                b"local-err".to_vec(),
                ExitStatus::Code(3)
            )
        );
        let pids = fake.cli.children.pids();
        assert_eq!(pids.len(), 1);
        assert_eq!(fake.cli.args(pids[0]), ["run", "build"]);
        assert!(fake.launch_calls().is_empty());
        assert_clients_and_workload_gone(fake);
    });
}
