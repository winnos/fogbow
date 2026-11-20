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

#[test]
fn rapid_successive_saves_end_on_the_final_contents() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    fs::write(&path, "{}").unwrap();
    let (_watcher, receiver) = watch(directory.path());
    let mut opened = tempest_project::open_file(&path).unwrap();
    for size in 10..30 {
        opened
            .disk
            .save(
                &tempest_text::Buffer::new(&format!(r#"{{"editor.fontSize":{size}}}"#)),
                false,
            )
            .unwrap();
    }
    // Every reload reads the file at reload time; the last one must see the last save.
    let mut last = None;
    while let Ok(reload) = receiver.recv_timeout(Duration::from_secs(2)) {
        assert_eq!(reload.0, vec![ConfigFile::Settings]);
        last = reload.1;
    }
    assert_eq!(last.as_deref(), Some(r#"{"editor.fontSize":29}"#));
}

#[test]
fn delete_then_recreate_within_the_quiet_period_reloads_the_new_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    fs::write(&path, "{}").unwrap();
    let (_watcher, receiver) = watch(directory.path());
    fs::remove_file(&path).unwrap();
    fs::write(&path, r#"{"theme":"dark"}"#).unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
        (
            vec![ConfigFile::Settings],
            Some(r#"{"theme":"dark"}"#.into())
        )
    );
    assert_quiet(&receiver);
}

#[test]
fn missing_configuration_directory_is_created_and_watched() {
    let parent = tempfile::tempdir().unwrap();
    let directory = parent.path().join("Application Support/Tempest");
    assert!(!directory.exists());
    let (_watcher, receiver) = watch(&directory);
    assert!(directory.is_dir());
    fs::write(directory.join("settings.json"), "{}").unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
        (vec![ConfigFile::Settings], Some("{}".into()))
    );
}

#[test]
fn saving_through_a_symlinked_settings_json_reloads() {
    let directory = tempfile::tempdir().unwrap();
    let dotfiles = tempfile::tempdir().unwrap();
    let target = dotfiles.path().join("tempest-settings.json");
    fs::write(&target, "{}").unwrap();
    let link = directory.path().join("settings.json");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let (_watcher, receiver) = watch(directory.path());
    // Drain any FSEvents setup events before testing the target save itself.
    while receiver.recv_timeout(Duration::from_millis(600)).is_ok() {}
    // Tempest's own save resolves the link and atomically replaces the target.
    let mut opened = tempest_project::open_file(&link).unwrap();
    opened
        .disk
        .save(&tempest_text::Buffer::new(r#"{"theme":"dark"}"#), false)
        .unwrap();
    assert!(link.is_symlink(), "the save keeps the link");
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
        (
            vec![ConfigFile::Settings],
            Some(r#"{"theme":"dark"}"#.into())
        )
    );
}

#[test]
fn replacing_a_keymap_symlink_watches_its_new_target_directory() {
    let directory = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let old_target = first.path().join("keys.json");
    let new_target = second.path().join("keys.json");
    fs::write(&old_target, "[]").unwrap();
    fs::write(&new_target, "[]").unwrap();
    let link = directory.path().join("keymap.json");
    std::os::unix::fs::symlink(&old_target, &link).unwrap();
    let (_watcher, receiver) = watch(directory.path());
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&new_target, &link).unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap().0,
        vec![ConfigFile::Keymap]
    );
    assert_quiet(&receiver);
    let mut opened = tempest_project::open_file(&link).unwrap();
    opened
        .disk
        .save(&tempest_text::Buffer::new("[ ]"), false)
        .unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap().0,
        vec![ConfigFile::Keymap]
    );
    assert_quiet(&receiver);
    fs::write(&old_target, "[ ]").unwrap();
    assert_quiet(&receiver);
}
