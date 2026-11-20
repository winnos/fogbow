use std::{
    fs,
    io::Write,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::Duration,
};
use tempest_project::watch::{ConfigFile, ConfigWatcher};

fn watch(
    directory: &std::path::Path,
) -> (ConfigWatcher, Receiver<(Vec<ConfigFile>, Option<String>)>) {
    let directory = directory.to_owned();
    let (sender, receiver) = mpsc::channel();
    let watcher = ConfigWatcher::new(&directory.clone(), move |files| {
        let files = files.unwrap();
        let text = fs::read_to_string(directory.join("settings.json")).ok();
        sender.send((files, text)).unwrap();
    })
    .unwrap();
    (watcher, receiver)
}

fn assert_quiet(receiver: &Receiver<(Vec<ConfigFile>, Option<String>)>) {
    assert!(
        matches!(
            receiver.recv_timeout(Duration::from_millis(600)),
            Err(RecvTimeoutError::Timeout)
        ),
        "unexpected extra reload"
    );
}

#[test]
fn atomic_replace_of_settings_json_triggers_one_reload() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    fs::write(&path, "{}").unwrap();
    let (_watcher, receiver) = watch(directory.path());
    let mut opened = tempest_project::open_file(&path).unwrap();
    opened
        .disk
        .save(
            &tempest_text::Buffer::new(r#"{"editor.fontSize":18}"#),
            false,
        )
        .unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
        (
            vec![ConfigFile::Settings],
            Some(r#"{"editor.fontSize":18}"#.into())
        )
    );
    assert_quiet(&receiver);
    // A second replacement proves the directory, rather than the original inode, is watched.
    opened
        .disk
        .save(&tempest_text::Buffer::new("{}"), false)
        .unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
        (vec![ConfigFile::Settings], Some("{}".into()))
    );
    assert_quiet(&receiver);
}

#[test]
fn trust_json_write_triggers_no_reload() {
    let directory = tempfile::tempdir().unwrap();
    let (_watcher, receiver) = watch(directory.path());
    for name in [
        "trust.json",
        "trust.lock",
        ".settings.json.stage",
        "settings.json~",
    ] {
        fs::write(directory.path().join(name), "[]").unwrap();
    }
    assert_quiet(&receiver);
    // A real config event proves that the negative assertion is not a dead watcher.
    fs::write(directory.path().join("keymap.json"), "[]").unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
        (vec![ConfigFile::Keymap], None)
    );
    assert_quiet(&receiver);
}

#[test]
fn truncate_then_write_applies_the_final_contents_once() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    fs::write(&path, "{}").unwrap();
    let (_watcher, receiver) = watch(directory.path());
    // Real truncation and partial writes are coalesced, without a fixed sleep.
    let mut file = fs::File::create(&path).unwrap();
    file.write_all(b"{\n\"editor.fontSize\":").unwrap();
    file.flush().unwrap();
    file.write_all(b"18\n}").unwrap();
    file.sync_all().unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
        (
            vec![ConfigFile::Settings],
            Some("{\n\"editor.fontSize\":18\n}".into())
        )
    );
    assert_quiet(&receiver);
}

#[test]
fn deleting_a_config_file_reports_its_name() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    fs::write(&path, "{}").unwrap();
    let (_watcher, receiver) = watch(directory.path());
    fs::remove_file(path).unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
        (vec![ConfigFile::Settings], None)
    );
    assert_quiet(&receiver);
}
