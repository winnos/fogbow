use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use fogbow_plugins::{
    DisabledReason, ManifestError, Notice, PluginId, REQUIRED_FILE, RequiredError, Source,
    suggestions,
};
use fogbow_project::TrustStore;
use serde_json::json;
use tempfile::TempDir;

use crate::support::PluginDirs;

fn project(contents: &str) -> TempDir {
    let project = tempfile::tempdir().unwrap();
    let required = project.path().join(".fogbow/plugins.json");
    fs::create_dir_all(required.parent().unwrap()).unwrap();
    fs::write(required, contents).unwrap();
    project
}

fn missing(text: &str) -> Notice {
    Notice::NotInstalled {
        id: PluginId::parse(text).unwrap(),
    }
}

fn disabled(text: &str, reason: DisabledReason) -> Notice {
    Notice::Disabled {
        id: PluginId::parse(text).unwrap(),
        reason,
    }
}

#[test]
fn missing_file_yields_nothing() {
    let project = tempfile::tempdir().unwrap();
    let registry = PluginDirs::new().store().discover();
    assert_eq!(suggestions(project.path(), &registry), (vec![], vec![]));
}

#[test]
fn missing_plugin_is_suggested_for_install() {
    let project = project(r#"{"required":["acme.hello"]}"#);
    assert_eq!(REQUIRED_FILE, ".fogbow/plugins.json");
    let registry = PluginDirs::new().store().discover();
    assert_eq!(
        suggestions(project.path(), &registry),
        (vec![missing("acme.hello")], vec![])
    );
}

#[test]
fn rejected_manifest_counts_as_not_installed() {
    let project = project(r#"{"required":["acme.bad"]}"#);
    let dirs = PluginDirs::new();
    let bad = dirs.plugin(Source::User, "acme.bad");
    fs::write(bad.join("fogbow-plugin.json"), b"{").unwrap();
    let registry = dirs.store().discover();

    let [error] = registry.errors() else {
        panic!("expected one discovery error");
    };
    assert_eq!(error.directory, bad);
    assert!(matches!(&error.errors[..], [ManifestError::Parse { .. }]));
    assert_eq!(
        suggestions(project.path(), &registry),
        (vec![missing("acme.bad")], vec![])
    );
}

#[test]
fn disabled_and_crash_disabled_plugins_are_reported_with_a_reason() {
    let project = project(r#"{"required":["acme.crashed","acme.disabled"]}"#);
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, "acme.disabled");
    dirs.plugin(Source::User, "acme.crashed");
    let store = dirs.store();
    let state = json!({"version": 1, "plugins": {
        "acme.crashed": {"enabled": true, "crashDisabled": "1.0.0"}
    }});
    fs::write(store.plugins_dir().join("state.json"), state.to_string()).unwrap();

    assert_eq!(
        suggestions(project.path(), &store.discover()),
        (
            vec![
                disabled("acme.crashed", DisabledReason::Crashed),
                disabled("acme.disabled", DisabledReason::User),
            ],
            vec![],
        )
    );
}

#[test]
fn enabled_plugin_yields_no_notice() {
    let project = project(r#"{"required":["acme.hello"]}"#);
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, "acme.hello");
    let store = dirs.store();
    store
        .enable(&PluginId::parse("acme.hello").unwrap())
        .unwrap();

    assert_eq!(
        suggestions(project.path(), &store.discover()),
        (vec![], vec![])
    );
}

#[test]
fn invalid_ids_are_errors_and_do_not_abort_the_list() {
    let project = project(r#"{"required":["Bad.Id","acme.one","../two","acme.three"]}"#);
    let registry = PluginDirs::new().store().discover();
    assert_eq!(
        suggestions(project.path(), &registry),
        (
            vec![missing("acme.one"), missing("acme.three")],
            vec![
                RequiredError::BadId {
                    file: REQUIRED_FILE.into(),
                    index: 0,
                    text: "Bad.Id".into()
                },
                RequiredError::BadId {
                    file: REQUIRED_FILE.into(),
                    index: 2,
                    text: "../two".into()
                },
            ],
        )
    );
}

#[test]
fn malformed_file_reports_line_and_column() {
    let project = project("{\n  \"required\": [\n    }\n  ]\n}");
    let registry = PluginDirs::new().store().discover();
    assert_eq!(
        suggestions(project.path(), &registry),
        (
            vec![],
            vec![RequiredError::Parse {
                file: REQUIRED_FILE.into(),
                line: 3,
                column: 5
            }]
        )
    );
}

#[test]
fn duplicate_ids_yield_one_notice() {
    let project = project(r#"{"required":["acme.first","acme.second","acme.first"]}"#);
    let registry = PluginDirs::new().store().discover();
    assert_eq!(
        suggestions(project.path(), &registry),
        (vec![missing("acme.first"), missing("acme.second")], vec![])
    );
}

#[test]
fn trusted_and_untrusted_projects_get_identical_suggestions() {
    let contents = r#"{"required":["acme.missing","acme.disabled"]}"#;
    let trusted = project(contents);
    let untrusted = project(contents);
    let trust_directory = tempfile::tempdir().unwrap();
    TrustStore::load(trust_directory.path())
        .trust(trusted.path())
        .unwrap();
    let trust = TrustStore::load(trust_directory.path());
    assert!(trust.is_trusted(trusted.path()));
    assert!(!trust.is_trusted(untrusted.path()));

    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, "acme.disabled");
    let registry = dirs.store().discover();
    let expected = (
        vec![
            missing("acme.missing"),
            disabled("acme.disabled", DisabledReason::User),
        ],
        vec![],
    );
    assert_eq!(suggestions(trusted.path(), &registry), expected);
    assert_eq!(suggestions(untrusted.path(), &registry), expected);
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut contents = BTreeMap::new();
    let mut directories = vec![root.to_owned()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                directories.push(path.clone());
                contents.insert(path, None);
            } else {
                contents.insert(path.clone(), Some(fs::read(path).unwrap()));
            }
        }
    }
    contents
}

#[test]
fn suggestions_do_not_change_the_plugins_directory() {
    let project = project(r#"{"required":["acme.disabled","acme.missing"]}"#);
    let dirs = PluginDirs::new();
    dirs.plugin(Source::User, "acme.disabled");
    let store = dirs.store();
    store
        .disable(&PluginId::parse("acme.disabled").unwrap())
        .unwrap();
    let registry = store.discover();
    let plugins_before = snapshot(store.plugins_dir());
    let project_before = snapshot(project.path());

    assert_eq!(
        suggestions(project.path(), &registry),
        (
            vec![
                disabled("acme.disabled", DisabledReason::User),
                missing("acme.missing")
            ],
            vec![]
        )
    );
    assert_eq!(snapshot(store.plugins_dir()), plugins_before);
    assert_eq!(snapshot(project.path()), project_before);
}

#[test]
fn required_file_must_contain_exactly_one_required_array() {
    let registry = PluginDirs::new().store().discover();
    for invalid in [
        r#"[["acme.hello"]]"#,
        r#"{"required":[],"extra":true}"#,
        r#"{"required":[],"required":[]}"#,
        r#"{"required":[42]}"#,
        r#"{}"#,
        r#"{"required":[]} {}"#,
    ] {
        let project = project(invalid);
        let (notices, errors) = suggestions(project.path(), &registry);
        assert!(notices.is_empty(), "{invalid}");
        assert!(
            matches!(&errors[..], [RequiredError::Parse { .. }]),
            "{invalid}: {errors:?}"
        );
    }
}

#[test]
fn unreadable_required_file_is_reported() {
    let project = tempfile::tempdir().unwrap();
    fs::create_dir_all(project.path().join(".fogbow/plugins.json")).unwrap();
    let registry = PluginDirs::new().store().discover();
    assert_eq!(
        suggestions(project.path(), &registry),
        (
            vec![],
            vec![RequiredError::Unreadable {
                file: REQUIRED_FILE.into(),
                kind: io::ErrorKind::InvalidData
            }]
        )
    );
}

#[test]
fn required_file_is_limited_to_one_mibibyte() {
    const LIMIT: usize = 1024 * 1024;
    let mut contents = br#"{"required":["acme.hello"]}"#.to_vec();
    contents.resize(LIMIT, b' ');
    let project = project(std::str::from_utf8(&contents).unwrap());
    let registry = PluginDirs::new().store().discover();

    assert_eq!(
        suggestions(project.path(), &registry),
        (vec![missing("acme.hello")], vec![])
    );

    contents.push(b' ');
    fs::write(project.path().join(REQUIRED_FILE), contents).unwrap();
    assert_eq!(
        suggestions(project.path(), &registry),
        (
            vec![],
            vec![RequiredError::Unreadable {
                file: REQUIRED_FILE.into(),
                kind: io::ErrorKind::InvalidData
            }]
        )
    );
}

#[cfg(unix)]
#[test]
fn fifo_required_file_is_reported_without_blocking() {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, sync::mpsc, time::Duration};

    let project = tempfile::tempdir().unwrap();
    let required = project.path().join(REQUIRED_FILE);
    fs::create_dir_all(required.parent().unwrap()).unwrap();
    let path = CString::new(required.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o644) }, 0);

    let root = project.path().to_owned();
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let registry = PluginDirs::new().store().discover();
        let _ = send.send(suggestions(&root, &registry));
    });
    let result = receive.recv_timeout(Duration::from_secs(5));
    if result.is_err() {
        // Unblock the reader so the test process can exit.
        let _ = fs::OpenOptions::new().write(true).open(&required);
    }
    assert_eq!(
        result.expect("suggestions blocked on a FIFO in the project"),
        (
            vec![],
            vec![RequiredError::Unreadable {
                file: REQUIRED_FILE.into(),
                kind: io::ErrorKind::InvalidData
            }]
        )
    );
}
