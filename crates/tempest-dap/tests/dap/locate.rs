use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf, absolute};
use tempest_dap::{JsDebug, LocateError, locate};

const SERVER: &str = "src/dapDebugServer.js";

fn install(directory: &Path) -> JsDebug {
    let directory = absolute(directory).unwrap();
    let server = directory.join(SERVER);
    fs::create_dir_all(server.parent().unwrap()).unwrap();
    fs::write(&server, "// js-debug server").unwrap();
    JsDebug { directory, server }
}

#[test]
fn explicit_path_wins_over_env_and_app_support() {
    let temp = tempfile::tempdir().unwrap();
    let support = temp.path().join("support");
    install(&support.join("js-debug"));
    let env = install(&temp.path().join("env"));
    let explicit = install(&temp.path().join("explicit"));
    assert_eq!(
        locate(
            Some(&explicit.directory),
            Some(env.directory.as_os_str()),
            &support
        )
        .unwrap(),
        explicit
    );
}

#[test]
fn env_wins_over_app_support() {
    let temp = tempfile::tempdir().unwrap();
    let support = temp.path().join("support");
    install(&support.join("js-debug"));
    let env = install(&temp.path().join("env"));
    assert_eq!(
        locate(None, Some(env.directory.as_os_str()), &support).unwrap(),
        env
    );
}

#[test]
fn app_support_js_debug_is_the_fallback() {
    let support = tempfile::tempdir().unwrap();
    let expected = install(&support.path().join("js-debug"));
    assert_eq!(locate(None, None, support.path()).unwrap(), expected);
}

#[test]
fn an_invalid_explicit_path_falls_through() {
    let temp = tempfile::tempdir().unwrap();
    let explicit = temp.path().join("absent");
    let env = install(&temp.path().join("env"));
    assert_eq!(
        locate(
            Some(&explicit),
            Some(env.directory.as_os_str()),
            temp.path()
        )
        .unwrap(),
        env
    );
}

#[test]
fn a_directory_named_like_the_server_is_not_accepted() {
    let temp = tempfile::tempdir().unwrap();
    let explicit = temp.path().join("explicit");
    fs::create_dir_all(explicit.join(SERVER)).unwrap();
    let expected = install(&temp.path().join("js-debug"));
    assert_eq!(
        locate(Some(&explicit), None, temp.path()).unwrap(),
        expected
    );
}

#[test]
fn not_found_lists_every_checked_path_in_order() {
    let temp = tempfile::tempdir().unwrap();
    let explicit = temp.path().join("missing-explicit");
    let env = temp.path().join("missing-env");
    let paths = [
        explicit.join(SERVER),
        env.join(SERVER),
        temp.path().join("js-debug").join(SERVER),
    ];
    let error = locate(Some(&explicit), Some(env.as_os_str()), temp.path()).unwrap_err();
    let display = error.to_string();
    let LocateError::NotFound { checked } = error;
    assert_eq!(checked, paths);
    assert!(display.contains(&format!(
        "checked: {}, {}, {}",
        paths[0].display(),
        paths[1].display(),
        paths[2].display()
    )));
    assert!(display.contains("js-debug-dap-v1.140.1.tar.gz"));
    assert!(display.contains("TEMPEST_JS_DEBUG"));
}

#[test]
fn empty_env_value_is_ignored() {
    let temp = tempfile::tempdir().unwrap();
    let Err(LocateError::NotFound { checked }) = locate(None, Some(OsStr::new("")), temp.path())
    else {
        panic!("the adapter should be missing");
    };
    assert_eq!(
        checked,
        [PathBuf::from(temp.path()).join("js-debug").join(SERVER)]
    );
}
