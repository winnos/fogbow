use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

use tempest_format::{
    TscDiagnostic, TscError, TscLocation, check_typescript_project, parse_tsc_output,
};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap()
}

fn captured() -> Vec<TscDiagnostic> {
    parse_tsc_output(&fixture(), include_str!("fixtures/tsc-output.txt"))
}

#[test]
fn parses_file_line_column_code_and_message() {
    let rows = captured();
    assert!(rows.contains(&TscDiagnostic {
        location: Some(TscLocation {
            path: fixture().join("src/session/store.ts"),
            line: 6,
            column: 7,
        }),
        code: "TS6133".into(),
        message: "'DEFAULT_RETRIES' is declared but its value is never read.".into(),
    }));
}

#[test]
fn continuation_lines_join_the_previous_message() {
    let rows = captured();
    let row = rows.iter().find(|row| row.code == "TS2322").unwrap();
    assert_eq!(
        row.message,
        "Type 'number | \"3\"' is not assignable to type 'number'.\n  Type 'string' is not assignable to type 'number'."
    );
}

#[test]
fn fileless_errors_go_to_the_project_group() {
    let rows = captured();
    let row = rows.iter().find(|row| row.code == "TS18003").unwrap();
    assert!(row.location.is_none());
    assert!(row.message.starts_with("No inputs were found"));
}

#[test]
fn paths_resolve_against_the_compiler_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("src (old)/bad.ts");
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(&file, "").unwrap();
    let output = format!(
        "src (old)/bad.ts(1,2): error TS1111: relative\n{}(3,4): error TS1112: absolute",
        file.display()
    );
    let rows = parse_tsc_output(&root, &output);
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row.location.unwrap().path, file);
    }
}

#[test]
fn the_pinned_compiler_reports_the_known_error_in_a_ts() {
    let root = fixture();
    assert!(
        root.join("node_modules/typescript/bin/tsc").is_file(),
        "run fixtures/ts-sample/prepare.sh to install the pinned compiler"
    );
    let rows = check_typescript_project(
        &root,
        None,
        true,
        &env::var_os("PATH").unwrap(),
        Duration::from_secs(60),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(rows.iter().any(|row| {
        row.code == "TS2322"
            && row
                .location
                .as_ref()
                .is_some_and(|location| location.path == root.join("src/session/store.ts"))
    }));
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, sync::atomic::Ordering, thread, time::Instant};

    fn stub(root: &Path, source: &str) {
        fs::create_dir_all(root.join("node_modules/typescript/bin")).unwrap();
        fs::write(root.join("node_modules/typescript/bin/tsc"), "").unwrap();
        fs::write(root.join("tsconfig.json"), "{}").unwrap();
        let node = root.join("node");
        fs::write(&node, format!("#!/bin/sh\n{source}\n")).unwrap();
        fs::set_permissions(node, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn an_untrusted_root_never_spawns_the_compiler() {
        let dir = tempfile::tempdir().unwrap();
        stub(dir.path(), ": > spawned");
        let result = check_typescript_project(
            dir.path(),
            None,
            false,
            dir.path().as_os_str(),
            Duration::from_secs(5),
            &AtomicBool::new(false),
        );
        assert!(!dir.path().join("spawned").exists());
        assert_eq!(result, Err(TscError::Untrusted));
    }

    #[test]
    fn a_configured_sdk_uses_its_sibling_bin() {
        let dir = tempfile::tempdir().unwrap();
        stub(dir.path(), r#"printf '%s\n' "$@" > args"#);
        fs::create_dir_all(dir.path().join("sdk/lib")).unwrap();
        fs::create_dir_all(dir.path().join("sdk/bin")).unwrap();
        fs::write(dir.path().join("sdk/bin/tsc"), "").unwrap();
        check_typescript_project(
            dir.path(),
            Some(Path::new("sdk/lib")),
            true,
            dir.path().as_os_str(),
            Duration::from_secs(5),
            &AtomicBool::new(false),
        )
        .unwrap();
        let args = fs::read_to_string(dir.path().join("args")).unwrap();
        assert_eq!(
            args,
            format!(
                "{}\n--noEmit\n--pretty\nfalse\n-p\ntsconfig.json\n",
                dir.path()
                    .canonicalize()
                    .unwrap()
                    .join("sdk/bin/tsc")
                    .display()
            )
        );
    }

    #[test]
    fn cancelling_a_running_check_kills_its_process_group() {
        let dir = tempfile::tempdir().unwrap();
        stub(
            dir.path(),
            r#"/bin/sleep 30 &
printf '%s\n' "$$ $!" > pids
wait"#,
        );
        let cancelled = AtomicBool::new(false);
        thread::scope(|scope| {
            let finished = scope.spawn(|| {
                check_typescript_project(
                    dir.path(),
                    None,
                    true,
                    dir.path().as_os_str(),
                    Duration::from_secs(10),
                    &cancelled,
                )
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            let pids = loop {
                if let Ok(record) = fs::read_to_string(dir.path().join("pids")) {
                    let pids = record
                        .split_whitespace()
                        .filter_map(|pid| pid.parse::<libc::pid_t>().ok())
                        .collect::<Vec<_>>();
                    if pids.len() == 2 {
                        break pids;
                    }
                }
                assert!(Instant::now() < deadline, "stub compiler never started");
                thread::sleep(Duration::from_millis(10));
            };
            cancelled.store(true, Ordering::Relaxed);
            assert_eq!(finished.join().unwrap(), Err(TscError::Cancelled));
            while unsafe { libc::killpg(pids[0], 0) } == 0 {
                assert!(
                    Instant::now() < deadline,
                    "compiler group survived cancellation: {pids:?}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        });
    }
}
