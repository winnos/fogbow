#![cfg(unix)]

use std::{
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    time::Duration,
};

use tempest_process::{Event, ExitStatus, ProcessError, Spec, spawn};

#[test]
fn launches_an_executable_script_without_a_shebang() {
    let dir = tempfile::tempdir().unwrap();
    let program = "tempest-spawn-resolution-script";
    let script = dir.path().join(program);
    fs::write(&script, b"printf resolved\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    assert_launches(dir.path(), program, dir.path());
}

#[test]
fn reports_permission_denied_for_a_non_executable_path_match() {
    let dir = tempfile::tempdir().unwrap();
    let program = "tempest-spawn-resolution-no-execute";
    let script = dir.path().join(program);
    fs::write(&script, b"exit 0\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).unwrap();
    let spec = Spec {
        program: program.into(),
        args: vec![],
        cwd: dir.path().to_owned(),
        env: vec![("PATH".into(), dir.path().as_os_str().into())],
        env_remove: vec![],
    };
    let error = match spawn(&spec) {
        Err(ProcessError::Spawn(error)) => error,
        Err(error) => panic!("expected a spawn error, got {error:?}"),
        Ok(_) => panic!("non-executable launched"),
    };
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}

#[cfg(target_os = "macos")]
#[test]
fn skips_a_path_match_with_a_missing_shebang_interpreter() {
    let dir = tempfile::tempdir().unwrap();
    let program = "tempest-spawn-resolution-stale-shim";
    let shim = dir.path().join(program);
    fs::write(&shim, b"#!/nonexistent/tempest-test-interpreter\n").unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    symlink("/bin/sh", bin.join(program)).unwrap();

    let path = std::env::join_paths([dir.path(), &bin]).unwrap();
    assert_launches(dir.path(), program, Path::new(&path));
}

#[cfg(target_os = "macos")]
#[test]
fn skips_a_symlink_loop_in_path() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    symlink("sh", bin.join("sh")).unwrap();
    assert_eq!(
        bin.join("sh").metadata().unwrap_err().raw_os_error(),
        Some(libc::ELOOP)
    );

    let path = std::env::join_paths([bin.as_path(), Path::new("/bin")]).unwrap();
    assert_launches(dir.path(), "sh", Path::new(&path));
}

#[cfg(target_os = "macos")]
#[test]
fn skips_an_overlong_path_entry() {
    let dir = tempfile::tempdir().unwrap();
    let overlong = Path::new("/").join("x".repeat(1250));
    assert_eq!(
        overlong.join("sh").metadata().unwrap_err().raw_os_error(),
        Some(libc::ENAMETOOLONG)
    );

    let path = std::env::join_paths([overlong.as_path(), Path::new("/bin")]).unwrap();
    assert_launches(dir.path(), "sh", Path::new(&path));
}

#[cfg(target_os = "macos")]
#[test]
fn reports_not_a_directory_for_a_file_as_working_directory() {
    let spec = Spec {
        program: "true".into(),
        args: vec![],
        cwd: "/dev/null".into(),
        env: vec![("PATH".into(), "/usr/bin".into())],
        env_remove: vec![],
    };
    let error = match spawn(&spec) {
        Err(ProcessError::Spawn(error)) => error,
        Err(error) => panic!("expected a spawn error, got {error:?}"),
        Ok(_) => panic!("launched from a file as the working directory"),
    };
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR), "{error:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn reports_not_found_behind_an_unsearchable_path_directory() {
    struct RestorePermissions<'a>(&'a Path, fs::Permissions);

    impl Drop for RestorePermissions<'_> {
        fn drop(&mut self) {
            let _ = fs::set_permissions(self.0, self.1.clone());
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("blocked");
    fs::create_dir(&blocked).unwrap();
    let program = "tempest-spawn-resolution-missing";
    let spec = Spec {
        program: program.into(),
        args: vec![],
        cwd: dir.path().to_owned(),
        env: vec![(
            "PATH".into(),
            std::env::join_paths([blocked.as_path(), Path::new("/usr/bin"), Path::new("/bin")])
                .unwrap(),
        )],
        env_remove: vec![],
    };
    let _restore = RestorePermissions(&blocked, blocked.metadata().unwrap().permissions());
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
    let stat = blocked.join(program).metadata();
    let result = spawn(&spec);
    assert_eq!(stat.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    let error = match result {
        Err(ProcessError::Spawn(error)) => error,
        Err(error) => panic!("expected a spawn error, got {error:?}"),
        Ok(_) => panic!("missing tool launched"),
    };
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

fn assert_launches(cwd: &Path, program: &str, path: &Path) {
    let spec = Spec {
        program: program.into(),
        args: vec!["-c".into(), "printf resolved".into()],
        cwd: cwd.to_owned(),
        env: vec![("PATH".into(), path.as_os_str().into())],
        env_remove: vec![],
    };
    let running = spawn(&spec).unwrap();
    let mut stdout = Vec::new();
    loop {
        match running
            .events()
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
        {
            Event::Stdout(bytes) => stdout.extend(bytes),
            Event::Stderr(bytes) => panic!("unexpected stderr: {bytes:?}"),
            Event::Exited(status) => {
                assert_eq!(status, ExitStatus::Code(0));
                assert_eq!(stdout, b"resolved");
                break;
            }
        }
    }
}

#[test]
fn resolves_a_bare_program_with_the_childs_path() {
    let dir = tempfile::tempdir().unwrap();
    let program = "tempest-spawn-resolution-shell";
    symlink("/bin/sh", dir.path().join(program)).unwrap();
    assert_launches(dir.path(), program, dir.path());
}

#[test]
fn resolves_a_relative_program_with_a_slash_from_the_childs_cwd() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("bin")).unwrap();
    symlink("/bin/sh", dir.path().join("bin/shell")).unwrap();
    assert_launches(dir.path(), "bin/shell", Path::new("/usr/bin:/bin"));
}
