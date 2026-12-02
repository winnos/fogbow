use super::*;
use std::{fs, os::unix::fs::symlink};

fn peer(root: &Path, script: &str, watchdog: Duration) -> (StylelintWorker, mpsc::Receiver<()>) {
    fs::write(
        root.join("package.json"),
        r#"{"devDependencies":{"stylelint":"1"}}"#,
    )
    .unwrap();
    fs::write(root.join(".stylelintrc"), "rules: {}").unwrap();
    fs::create_dir_all(root.join("node_modules/.bin")).unwrap();
    symlink("/usr/bin/true", root.join("node_modules/.bin/node")).unwrap();
    symlink("/usr/bin/true", root.join("node_modules/.bin/stylelint")).unwrap();
    let path = root.join("node_modules/.bin").into_os_string();
    let spec = Spec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: root.into(),
        env: vec![("PATH".into(), path.clone())],
        env_remove: vec![],
    };
    let (exited, exit) = mpsc::channel();
    let worker = StylelintWorker::start(root, true, Some(&path), Some(spec), watchdog, move || {
        let _ = exited.send(());
    })
    .unwrap();
    (worker, exit)
}

fn lint(worker: &StylelintWorker, root: &Path) -> LintResult {
    let (finished, result) = mpsc::channel();
    worker.lint(root.join("a.css"), String::new(), move |result| {
        let _ = finished.send(result);
    });
    result.recv_timeout(Duration::from_secs(5)).unwrap()
}

fn assert_reaped(root: &Path, count: usize) {
    let pids = fs::read_to_string(root.join("pids")).unwrap();
    assert_eq!(pids.lines().count(), count);
    for pid in pids.lines() {
        let pid: i32 = pid.parse().unwrap();
        assert_eq!(unsafe { libc::kill(-pid, 0) }, -1, "group {pid} survived");
    }
}

#[test]
fn stylelint_watchdog_restarts_once_and_reaps_both_processes() {
    let dir = tempfile::tempdir().unwrap();
    let (worker, exit) = peer(
        dir.path(),
        "echo $$ >> pids; read request; exec /bin/sleep 120",
        Duration::from_millis(250),
    );
    let error = lint(&worker, dir.path()).unwrap_err();
    assert!(
        matches!(error, StylelintWorkerError::Failed(error) if error.kind() == io::ErrorKind::TimedOut)
    );
    drop(worker);
    exit.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_reaped(dir.path(), 2);
}

#[test]
fn stylelint_retries_a_crash_and_closes_stdin_before_killing_the_group() {
    let dir = tempfile::tempdir().unwrap();
    let (worker, exit) = peer(
        dir.path(),
        r#"if [ ! -f pids ]; then
            echo $$ > pids
            read request
            exit 23
        fi
        echo $$ >> pids
        read request
        printf '%s\n' '{"id":1,"diagnostics":[]}'
        if ! read request; then
            : > stdin-closed
        fi
        exec /bin/sleep 120"#,
        Duration::from_secs(2),
    );
    assert!(lint(&worker, dir.path()).unwrap().is_empty());
    drop(worker);
    exit.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(dir.path().join("stdin-closed").is_file());
    assert_reaped(dir.path(), 2);
}
