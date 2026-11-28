use std::{fs, os::unix::fs::symlink};

use super::*;

const TEST_WAIT: Duration = Duration::from_secs(10);

fn command(root: &Path, script: &str) -> Spec {
    let bin = root.join("node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    symlink("/usr/bin/true", bin.join("node")).unwrap();
    symlink("/usr/bin/true", bin.join("eslint")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"devDependencies":{"eslint":"10.14.0"}}"#,
    )
    .unwrap();
    fs::write(root.join("eslint.config.mjs"), "").unwrap();
    Spec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: root.into(),
        env: vec![("PATH".into(), bin.into_os_string())],
        env_remove: vec![],
    }
}

fn wait_for(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < TEST_WAIT, "worker condition timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

fn assert_group_gone(pid: u32) {
    wait_for(|| unsafe { libc::killpg(pid as _, 0) } != 0
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH));
}

#[test]
fn the_idle_driver_blocks_until_a_socket_event() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let spec = command(&root, "while IFS= read -r request; do :; done");
    let worker = EslintWorker::spawn_with_command(&root, true, spec).unwrap();
    wait_for(|| worker.shared.lock().unwrap().idle_waits > 0);
    thread::sleep(Duration::from_millis(400));
    let waits = worker.shared.lock().unwrap().idle_waits;
    assert_eq!(waits, 1);
}

#[test]
fn an_idle_worker_exit_reaps_its_group_with_inherited_pipes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let spec = command(
        &root,
        r#"
        printf '%s\n' "$$" >> starts
        id=1
        if [ ! -e helper.pid ]; then
            id=0
            /bin/sleep 60 &
            printf '%s\n' "$!" > helper.pid
        fi
        while IFS= read -r request; do
            id=$((id+1))
            printf '{"id":%s,"ready":true,"report":{"ignored":false,"diagnostics":[]}}\n' "$id"
        done
    "#,
    );
    let worker = EslintWorker::spawn_with_command(&root, true, spec).unwrap();
    let leader = worker.pid().unwrap();
    let file = Path::new("a.js");
    wait_for(|| worker.shared.lock().unwrap().idle_waits > 0);
    worker.lint(file, "", TEST_WAIT).unwrap();
    let helper: libc::pid_t = fs::read_to_string(root.join("helper.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    wait_for(|| worker.shared.lock().unwrap().idle_waits >= 2);
    assert_eq!(unsafe { libc::getpgid(helper) }, leader as libc::pid_t);
    assert_eq!(
        unsafe { libc::kill(leader as libc::pid_t, libc::SIGKILL) },
        0
    );

    // The helper holds the output pipes open. The group must go away on its own.
    assert_group_gone(leader);
    assert_eq!(unsafe { libc::kill(helper, 0) }, -1);
    wait_for(|| worker.pid().is_none());
    assert_eq!(
        fs::read_to_string(root.join("starts"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    worker.lint(file, "", TEST_WAIT).unwrap();
    assert_ne!(worker.pid().unwrap(), leader);
}

#[test]
fn a_newer_lint_for_the_same_file_replaces_the_queued_one() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let spec = command(
        &root,
        r#"
        id=0
        while IFS= read -r request; do
            id=$((id+1))
            printf '%s\n' "$request" >> received
            if [ "$id" = 1 ]; then
                printf ready > ready
                while [ ! -f proceed ]; do /bin/sleep 0.02; done
            fi
            printf '{"id":%s,"report":{"ignored":false,"diagnostics":[]}}\n' "$id"
        done
    "#,
    );
    let worker = EslintWorker::spawn_with_command(&root, true, spec).unwrap();
    let queue = |file: &str, text: &str| {
        let (result, reply) = mpsc::channel();
        worker
            .enqueue(Job {
                operation: Operation::Lint,
                file: root.join(file),
                text: text.into(),
                queued: Instant::now(),
                timeout: TEST_WAIT,
                result,
            })
            .unwrap();
        reply
    };
    let active = queue("other.js", "in flight");
    wait_for(|| root.join("ready").is_file());
    let old = queue("same.js", "old");
    let latest = queue("same.js", "new");
    let superseded = old.recv_timeout(Duration::from_secs(1));
    fs::write(root.join("proceed"), "").unwrap();
    assert!(
        matches!(superseded, Ok(Err(EslintWorkerError::Superseded))),
        "{superseded:?}"
    );
    active.recv_timeout(TEST_WAIT).unwrap().unwrap();
    latest.recv_timeout(TEST_WAIT).unwrap().unwrap();
    let received = fs::read_to_string(root.join("received")).unwrap();
    assert_eq!(received.lines().count(), 2);
    assert!(received.contains(r#""text":"new""#), "{received}");
    assert!(!received.contains(r#""text":"old""#), "{received}");
}

#[test]
fn a_hung_request_past_the_watchdog_kills_the_group_and_restarts_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let spec = command(
        &root,
        r#"
        printf '%s\n' "$$" >> starts
        if [ -e first ]; then
            IFS= read -r request
            printf '{"id":2,"ready":true,"report":{"ignored":false,"diagnostics":[]}}\n'
            IFS= read -r request
        else
            printf first > first
        fi
        /bin/sleep 60 &
        printf '%s' "$!" > child.pid
        wait
    "#,
    );
    let worker = EslintWorker::start(
        root.clone(),
        spec,
        Watchdogs {
            cold: Duration::from_secs(3),
            warm: Duration::from_secs(1),
        },
    )
    .unwrap();
    let file = Path::new("a.js");
    let first = worker.pid().unwrap();
    let result = worker.lint(file, &"x".repeat(4 * 1024 * 1024), TEST_WAIT);
    assert!(
        matches!(&result, Err(EslintWorkerError::Failed(reason)) if reason.contains("watchdog")),
        "{result:?}"
    );
    assert_group_gone(first);
    wait_for(|| worker.pid().is_some_and(|pid| pid != first));
    let second = worker.pid().unwrap();
    worker.lint(file, "", TEST_WAIT).unwrap();
    let result = worker.lint(file, "", Duration::from_secs(2));
    assert!(
        matches!(&result, Err(EslintWorkerError::Stopped(reason)) if reason.contains("watchdog")),
        "{result:?}"
    );
    assert_group_gone(second);
    assert_eq!(
        fs::read_to_string(root.join("starts"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}
