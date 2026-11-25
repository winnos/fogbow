#![cfg(target_os = "macos")]

use std::{
    fs, io,
    os::unix::{
        fs::{PermissionsExt, symlink},
        process::CommandExt,
    },
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use tempest_process::{
    ExitStatus, ProcessError, Spec,
    pty::{Event, Size, spawn},
};

const SIZE: Size = Size { rows: 24, cols: 80 };
const PRINT_RESOLVED: &str = "printf '%s\\n' \"$$\" > shell.pid; printf resolved";

fn spec(cwd: &Path, program: &str, path: &Path) -> Spec {
    Spec {
        program: program.into(),
        args: vec!["-c".into(), PRINT_RESOLVED.into()],
        cwd: cwd.to_owned(),
        env: vec![("PATH".into(), path.as_os_str().into())],
        env_remove: vec!["ENV".into(), "BASH_ENV".into()],
    }
}

fn assert_launches(spec: &Spec) {
    let session = spawn(spec, SIZE).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut output = Vec::new();
    let exit = loop {
        match session
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Event::Output(bytes)) => output.extend(bytes),
            Ok(Event::Exited(status)) => break Ok(status),
            Err(error) => break Err(error),
        }
    };
    drop(session);
    let pid: libc::pid_t = fs::read_to_string(spec.cwd.join("shell.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(pid > 1);
    let deadline = Instant::now() + Duration::from_secs(5);
    for target in [pid, -pid] {
        loop {
            if unsafe { libc::kill(target, 0) } == -1
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                break;
            }
            assert!(Instant::now() < deadline, "process {target} survived");
            thread::sleep(Duration::from_millis(5));
        }
    }
    assert_eq!(exit.unwrap(), ExitStatus::Code(0), "{output:?}");
    assert_eq!(output, b"resolved");
}

fn assert_spawn_error(spec: &Spec, expected: io::ErrorKind) {
    match spawn(spec, SIZE) {
        Err(ProcessError::Spawn(error)) => assert_eq!(error.kind(), expected, "{error:?}"),
        Err(error) => panic!("expected a spawn error, got {error:?}"),
        Ok(_) => panic!("unexpected successful spawn"),
    }
}

#[test]
fn resolves_a_bare_program_with_the_childs_path() {
    let dir = tempfile::tempdir().unwrap();
    let program = "tempest-pty-resolution-shell";
    symlink("/bin/sh", dir.path().join(program)).unwrap();
    assert_launches(&spec(dir.path(), program, dir.path()));
}

#[test]
fn resolves_a_relative_path_entry_from_the_childs_cwd() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("bin")).unwrap();
    symlink("/bin/sh", dir.path().join("bin/shell")).unwrap();
    assert_launches(&spec(dir.path(), "shell", Path::new("bin")));
}

#[test]
fn resolves_a_relative_program_with_a_slash_from_the_childs_cwd() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("bin")).unwrap();
    symlink("/bin/sh", dir.path().join("bin/shell")).unwrap();
    assert_launches(&spec(dir.path(), "bin/shell", Path::new("/usr/bin:/bin")));
}

#[test]
fn reports_permission_denied_for_a_non_executable_path_match() {
    let dir = tempfile::tempdir().unwrap();
    let program = "tempest-pty-resolution-no-execute";
    let file = dir.path().join(program);
    fs::write(&file, b"").unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
    assert_spawn_error(
        &spec(dir.path(), program, dir.path()),
        io::ErrorKind::PermissionDenied,
    );
}

#[test]
fn matches_std_for_a_missing_program_behind_an_unsearchable_path_entry() {
    struct RestorePermissions<'a>(&'a Path, fs::Permissions);

    impl Drop for RestorePermissions<'_> {
        fn drop(&mut self) {
            let _ = fs::set_permissions(self.0, self.1.clone());
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("blocked");
    fs::create_dir(&blocked).unwrap();
    let _restore = RestorePermissions(&blocked, blocked.metadata().unwrap().permissions());
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
    let program = "tempest-pty-resolution-missing";
    let path = std::env::join_paths([blocked.as_path(), Path::new("/bin")]).unwrap();
    let mut command = Command::new(program);
    command.env("PATH", &path).current_dir(dir.path());
    // Use std's fork/execvp path, as the original PTY spawn did.
    unsafe { command.pre_exec(|| Ok(())) };
    let expected = match command.spawn() {
        Err(error) => error.kind(),
        Ok(mut child) => {
            let _ = child.kill();
            let _ = child.wait();
            panic!("missing program launched");
        }
    };
    assert_eq!(expected, io::ErrorKind::NotFound);
    assert_spawn_error(&spec(dir.path(), program, Path::new(&path)), expected);
}

#[test]
fn reports_not_a_directory_for_a_file_as_working_directory() {
    assert_spawn_error(
        &spec(Path::new("/dev/null"), "/bin/sh", Path::new("/bin")),
        io::ErrorKind::NotADirectory,
    );
}

#[test]
fn reports_not_found_for_a_missing_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    assert_spawn_error(
        &spec(&dir.path().join("missing"), "/bin/sh", Path::new("/bin")),
        io::ErrorKind::NotFound,
    );
}

#[test]
fn launches_an_executable_script_without_a_shebang() {
    let dir = tempfile::tempdir().unwrap();
    let program = "tempest-pty-resolution-script";
    let script = dir.path().join(program);
    fs::write(
        &script,
        "printf '%s\\n' \"$$\" > shell.pid; printf '%s' \"$1\"\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let mut spec = spec(dir.path(), program, dir.path());
    spec.args = vec!["resolved".into()];
    assert_launches(&spec);
}
