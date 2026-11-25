#![cfg(target_os = "macos")]
//! The macOS PTY exec path must report what std's fork/execvp path reported.

use std::{
    ffi::OsString,
    fs, io,
    os::unix::{
        ffi::OsStringExt,
        fs::{PermissionsExt, symlink},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use tempest_process::{
    ExitStatus, ProcessError, Spec,
    pty::{Event, Size, spawn},
};

const SIZE: Size = Size { rows: 24, cols: 80 };
const PRINT_ARGS: &str = "printf '%s\\n' \"$$\" > shell.pid; printf '[%s]' \"$@\"";

fn spec(cwd: &Path, program: impl Into<PathBuf>, args: &[&str]) -> Spec {
    Spec {
        program: program.into(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
        cwd: cwd.to_owned(),
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        env_remove: vec!["ENV".into(), "BASH_ENV".into()],
    }
}

/// Force std's fork path, as the PTY spawn did before it had its own exec.
fn std_command(spec: &Spec) -> Command {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .envs(spec.env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in &spec.env_remove {
        command.env_remove(key);
    }
    unsafe { command.pre_exec(|| Ok(())) };
    command
}

fn std_error(spec: &Spec) -> Option<io::Error> {
    match std_command(spec).spawn() {
        Err(error) => Some(error),
        Ok(mut child) => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

fn assert_same_error(spec: &Spec, expected: libc::c_int) {
    let std = std_error(spec).expect("std launched the program");
    assert_eq!(std.raw_os_error(), Some(expected), "std: {std:?}");
    match spawn(spec, SIZE) {
        Err(ProcessError::Spawn(error)) => {
            assert_eq!(error.kind(), std.kind(), "{error:?} vs std {std:?}");
            assert_eq!(error.raw_os_error(), std.raw_os_error(), "{error:?}");
        }
        Err(error) => panic!("expected a spawn error, got {error:?}"),
        Ok(_) => panic!("launched where std failed with {std:?}"),
    }
}

fn run(spec: &Spec) -> (Vec<u8>, ExitStatus) {
    assert!(std_error(spec).is_none(), "std could not launch it");
    run_pty(spec)
}

/// Run to exit, then prove the shell's group is gone if the shell recorded its PID.
fn run_pty(spec: &Spec) -> (Vec<u8>, ExitStatus) {
    let session = spawn(spec, SIZE).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut output = Vec::new();
    let status = loop {
        match session
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Event::Output(bytes)) => output.extend(bytes),
            Ok(Event::Exited(status)) => break Some(status),
            Err(_) => break None,
        }
    };
    drop(session);
    if let Ok(pid) = fs::read_to_string(spec.cwd.join("shell.pid")) {
        let pid: libc::pid_t = pid.trim().parse().unwrap();
        assert!(pid > 1);
        let deadline = Instant::now() + Duration::from_secs(5);
        for target in [pid, -pid] {
            while unsafe { libc::kill(target, 0) } == 0
                || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
            {
                assert!(Instant::now() < deadline, "process {target} survived");
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
    let status = status.unwrap_or_else(|| panic!("no exit: {output:?}"));
    (output, status)
}

struct RestorePermissions(PathBuf, fs::Permissions);

impl RestorePermissions {
    fn set(path: &Path, mode: u32) -> Self {
        let restore = Self(path.to_owned(), path.metadata().unwrap().permissions());
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        restore
    }
}

impl Drop for RestorePermissions {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, self.1.clone());
    }
}

#[test]
fn exec_failures_match_std() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let plain = dir.join("plain");
    fs::write(&plain, b"").unwrap();
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).unwrap();
    symlink("loop", dir.join("loop")).unwrap();
    let cases = [
        (spec(dir, dir.join("missing"), &[]), libc::ENOENT),
        (spec(dir, "bin/missing", &[]), libc::ENOENT),
        (spec(dir, "tempest-parity-missing", &[]), libc::ENOENT),
        (spec(dir, "", &[]), libc::ENOENT),
        (spec(dir, "/dev/null/sh", &[]), libc::ENOTDIR),
        (spec(dir, &plain, &[]), libc::EACCES),
        (spec(dir, "/tmp", &[]), libc::EACCES),
        (spec(dir, dir.join("loop"), &[]), libc::ELOOP),
    ];
    for (spec, expected) in &cases {
        assert_same_error(spec, *expected);
    }
}

#[test]
fn working_directory_failures_match_std() {
    let dir = tempfile::tempdir().unwrap();
    let locked = dir.path().join("locked");
    fs::create_dir(&locked).unwrap();
    let _restore = RestorePermissions::set(&locked, 0o000);
    assert_same_error(&spec(&locked, "/bin/sh", &["-c", "exit 0"]), libc::EACCES);
    assert_same_error(
        &spec(&dir.path().join("missing"), "/bin/sh", &[]),
        libc::ENOENT,
    );
}

#[test]
fn an_environment_over_the_argument_limit_matches_std() {
    let dir = tempfile::tempdir().unwrap();
    for program in ["/bin/sh", "sh"] {
        let mut spec = spec(dir.path(), program, &["-c", "exit 0"]);
        spec.env
            .push(("BIG".into(), "x".repeat(2 * 1024 * 1024).into()));
        assert_same_error(&spec, libc::E2BIG);
    }
}

#[test]
fn a_nul_byte_is_rejected_like_std() {
    let dir = tempfile::tempdir().unwrap();
    let mut arg = spec(dir.path(), "/bin/sh", &[]);
    arg.args.push(OsString::from_vec(b"a\0b".to_vec()));
    let mut value = spec(dir.path(), "/bin/sh", &[]);
    value
        .env
        .push(("VALUE".into(), OsString::from_vec(b"a\0b".to_vec())));
    for spec in [arg, value] {
        let std = std_error(&spec).expect("std accepted a NUL byte");
        assert_eq!(std.kind(), io::ErrorKind::InvalidInput);
        assert!(matches!(
            spawn(&spec, SIZE),
            Err(ProcessError::Spawn(error)) if error.kind() == io::ErrorKind::InvalidInput
        ));
    }
}

#[test]
fn an_overwritten_nul_environment_value_is_ignored_like_std() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec(dir.path(), "/usr/bin/true", &[]);
    spec.env.extend([
        ("DUPLICATE".into(), OsString::from_vec(b"a\0b".to_vec())),
        ("DUPLICATE".into(), "valid".into()),
    ]);

    assert_eq!(std_command(&spec).status().unwrap().code(), Some(0));
    let (output, status) = run_pty(&spec);
    assert!(output.is_empty());
    assert_eq!(status, ExitStatus::Code(0));
}

#[test]
fn a_nul_byte_in_an_environment_removal_key_is_ignored_like_std() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec(dir.path(), "/usr/bin/true", &[]);
    spec.env_remove
        .push(OsString::from_vec(b"TEMPEST_REMOVE\0KEY".to_vec()));
    let (output, status) = run(&spec);
    assert!(output.is_empty());
    assert_eq!(status, ExitStatus::Code(0));
}

#[test]
fn passes_special_arguments_through_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let raw = OsString::from_vec(b"\xff\xfe raw".to_vec());
    let mut spec = spec(
        dir.path(),
        "/bin/sh",
        &[
            "-c",
            PRINT_ARGS,
            "sh",
            "",
            "two words",
            "'q\"",
            "$HOME;*",
            "tab\tend",
            "é✓",
        ],
    );
    spec.args.push(raw);
    let (output, status) = run(&spec);
    assert_eq!(status, ExitStatus::Code(0));
    let expected: &[u8] =
        b"[][two words]['q\"][$HOME;*][tab\tend][\xc3\xa9\xe2\x9c\x93][\xff\xfe raw]";
    assert_eq!(output, expected, "{}", String::from_utf8_lossy(&output));
}

#[test]
fn applies_the_specs_environment_to_the_inherited_one() {
    let dir = tempfile::tempdir().unwrap();
    // Cargo sets both in the test process; one is inherited, one removed.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert!(std::env::var_os("CARGO_PKG_NAME").is_some());
    let mut spec = spec(
        dir.path(),
        "/bin/sh",
        &[
            "-c",
            "printf '%s\\n' \"$$\" > shell.pid; \
             printf '%s|%s|%s|%s' \"${CARGO_PKG_NAME-unset}\" \"$SET\" \"$CARGO_MANIFEST_DIR\" \"${#BIG}\"",
        ],
    );
    spec.env.extend([
        ("SET".into(), "a=b c".into()),
        ("BIG".into(), "y".repeat(256 * 1024).into()),
    ]);
    spec.env_remove.push("CARGO_PKG_NAME".into());
    let (output, status) = run(&spec);
    assert_eq!(status, ExitStatus::Code(0));
    let expected = format!("unset|a=b c|{}|{}", env!("CARGO_MANIFEST_DIR"), 256 * 1024);
    assert_eq!(String::from_utf8_lossy(&output), expected);
}

#[test]
fn searches_the_default_path_when_the_spec_removes_path() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec(dir.path(), "sh", &["-c", PRINT_ARGS, "sh", "found"]);
    spec.env.clear();
    spec.env_remove.push("PATH".into());
    let (output, status) = run(&spec);
    assert_eq!(status, ExitStatus::Code(0));
    assert_eq!(output, b"[found]");
}

#[test]
fn an_empty_path_entry_searches_the_childs_cwd() {
    let dir = tempfile::tempdir().unwrap();
    symlink("/bin/sh", dir.path().join("tempest-parity-shell")).unwrap();
    let mut spec = spec(
        dir.path(),
        "tempest-parity-shell",
        &["-c", PRINT_ARGS, "sh", "cwd"],
    );
    spec.env = vec![("PATH".into(), "/nonexistent::/usr/bin".into())];
    let (output, status) = run(&spec);
    assert_eq!(status, ExitStatus::Code(0));
    assert_eq!(output, b"[cwd]");
}

#[test]
fn runs_an_absolute_script_without_a_shebang_through_sh_with_its_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("script");
    fs::write(&script, format!("{PRINT_ARGS}\n")).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let mut spec = spec(dir.path(), &script, &["one two", "", "*"]);
    spec.args.push("three".into());
    let (output, status) = run(&spec);
    assert_eq!(status, ExitStatus::Code(0));
    assert_eq!(output, b"[one two][][*][three]");
}
