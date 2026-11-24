#![cfg(unix)]

use std::{os::unix::fs::symlink, path::Path, time::Duration};

use tempest_process::{Event, ExitStatus, Spec, spawn};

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
