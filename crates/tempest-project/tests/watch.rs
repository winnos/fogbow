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
    // The initial callback acknowledges setup and closes the read/watch gap.
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap().0,
        vec![ConfigFile::Settings, ConfigFile::Keymap]
    );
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
            vec![ConfigFile::Settings, ConfigFile::Keymap],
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
        (
            vec![ConfigFile::Settings, ConfigFile::Keymap],
            Some("{}".into())
        )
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
        (vec![ConfigFile::Settings, ConfigFile::Keymap], None)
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
            vec![ConfigFile::Settings, ConfigFile::Keymap],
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
        (vec![ConfigFile::Settings, ConfigFile::Keymap], None)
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
        assert_eq!(reload.0, vec![ConfigFile::Settings, ConfigFile::Keymap]);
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
            vec![ConfigFile::Settings, ConfigFile::Keymap],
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
        (
            vec![ConfigFile::Settings, ConfigFile::Keymap],
            Some("{}".into())
        )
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
            vec![ConfigFile::Settings, ConfigFile::Keymap],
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
        vec![ConfigFile::Settings, ConfigFile::Keymap]
    );
    assert_quiet(&receiver);
    let mut opened = tempest_project::open_file(&link).unwrap();
    opened
        .disk
        .save(&tempest_text::Buffer::new("[ ]"), false)
        .unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap().0,
        vec![ConfigFile::Settings, ConfigFile::Keymap]
    );
    assert_quiet(&receiver);
    fs::write(&old_target, "[ ]").unwrap();
    assert_quiet(&receiver);
}

#[test]
fn watcher_setup_errors_are_reported_off_the_caller_thread() {
    let parent = tempfile::tempdir().unwrap();
    let directory = parent.path().join("file-not-directory");
    fs::write(&directory, "occupied").unwrap();
    let caller = std::thread::current().id();
    let (sender, receiver) = mpsc::channel();
    let watcher = ConfigWatcher::new(&directory, move |result| {
        sender
            .send((std::thread::current().id(), result.unwrap_err().to_string()))
            .unwrap();
    });
    assert!(
        watcher.is_ok(),
        "filesystem setup must run in the watcher worker"
    );
    let (worker, error) = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_ne!(caller, worker);
    assert!(!error.is_empty());
}

#[test]
fn dropping_a_watcher_does_not_wait_for_a_slow_reload() {
    let directory = tempfile::tempdir().unwrap();
    let (entered, started) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let mut blocked = Some(blocked);
    let watcher = ConfigWatcher::new(directory.path(), move |result| {
        result.unwrap();
        if let Some(blocked) = blocked.take() {
            entered.send(()).unwrap();
            blocked.recv().unwrap();
        }
    })
    .unwrap();
    fs::write(directory.path().join("settings.json"), "{}").unwrap();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let (finished, dropped) = mpsc::channel();
    let caller = std::thread::spawn(move || {
        drop(watcher);
        finished.send(()).unwrap();
    });
    let returned = dropped.recv_timeout(Duration::from_secs(1)).is_ok();
    release.send(()).unwrap();
    caller.join().unwrap();
    assert!(
        returned,
        "dropping on the UI thread must not join a slow reader"
    );
}

// Keep errors as observations: an unavailable external directory must not stop
// successful snapshots or the independent local keymap.
fn watch_results(
    directory: &std::path::Path,
) -> (ConfigWatcher, Receiver<Result<(String, String), String>>) {
    let path = directory.to_owned();
    let (sender, receiver) = mpsc::channel();
    let watcher = ConfigWatcher::new(directory, move |result| {
        let snapshot = result
            .map(|_| {
                (
                    fs::read_to_string(path.join("settings.json")).unwrap_or_default(),
                    fs::read_to_string(path.join("keymap.json")).unwrap_or_default(),
                )
            })
            .map_err(|error| error.to_string());
        let _ = sender.send(snapshot);
    })
    .unwrap();
    (watcher, receiver)
}

fn await_snapshot(receiver: &Receiver<Result<(String, String), String>>, expected: (&str, &str)) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = receiver
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .expect("watcher stopped or did not reload both files");
        if snapshot
            .as_ref()
            .is_ok_and(|(settings, keymap)| (settings.as_str(), keymap.as_str()) == expected)
        {
            return;
        }
    }
}

#[test]
fn dangling_symlink_parent_at_startup_does_not_stop_keymap_reload() {
    let directory = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(
        directory.path().join("absent/settings.json"),
        directory.path().join("settings.json"),
    )
    .unwrap();
    let (_watcher, receiver) = watch_results(directory.path());
    let first = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    // Even an initial watch error must leave local monitoring operational.
    assert!(first.is_ok() || first.unwrap_err().contains("absent"));
    fs::write(directory.path().join("keymap.json"), "[ ]").unwrap();
    await_snapshot(&receiver, ("", "[ ]"));
    let note = receiver
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap_err();
    assert!(note.contains("settings.json") && note.contains("absent"));
}

#[test]
fn target_directory_appearing_later_is_picked_up_by_the_poll() {
    let directory = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let target = external.path().join("absent/settings.json");
    std::os::unix::fs::symlink(&target, directory.path().join("settings.json")).unwrap();
    let (_watcher, receiver) = watch_results(directory.path());
    let _ = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    fs::create_dir(target.parent().unwrap()).unwrap();
    fs::write(&target, "{ }").unwrap();
    await_snapshot(&receiver, ("{ }", ""));
}

#[test]
fn disappearing_target_directory_reports_a_note_and_recovers() {
    let directory = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let parent = external.path().join("dotfiles");
    fs::create_dir(&parent).unwrap();
    let target = parent.join("settings.json");
    fs::write(&target, "{}").unwrap();
    std::os::unix::fs::symlink(&target, directory.path().join("settings.json")).unwrap();
    let (_watcher, receiver) = watch_results(directory.path());
    await_snapshot(&receiver, ("{}", ""));
    fs::remove_dir_all(&parent).unwrap();
    await_snapshot(&receiver, ("", ""));
    let note = receiver
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap_err();
    assert!(note.contains("settings.json") && note.contains("dotfiles"));
    fs::create_dir(&parent).unwrap();
    fs::write(&target, "{ }").unwrap();
    await_snapshot(&receiver, ("{ }", ""));
}

#[test]
fn sustained_unrelated_writes_do_not_delay_a_pending_settings_change() {
    let directory = tempfile::tempdir().unwrap();
    let (_watcher, receiver) = watch(directory.path());
    let noise = directory.path().join("sync-metadata");
    let (stop, stopped) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        loop {
            fs::write(&noise, "updated").unwrap();
            if !matches!(
                stopped.recv_timeout(Duration::from_millis(25)),
                Err(RecvTimeoutError::Timeout)
            ) {
                break;
            }
        }
    });
    fs::write(directory.path().join("settings.json"), "{ }").unwrap();
    let reload = receiver.recv_timeout(Duration::from_secs(3));
    stop.send(()).unwrap();
    writer.join().unwrap();
    assert_eq!(reload.unwrap().1.as_deref(), Some("{ }"));
}

#[test]
fn in_directory_alias_saved_in_place_reloads() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("settings.real.json");
    fs::write(&target, "{}").unwrap();
    std::os::unix::fs::symlink("settings.real.json", directory.path().join("settings.json"))
        .unwrap();
    let (_watcher, receiver) = watch(directory.path());
    while receiver.recv_timeout(Duration::from_millis(600)).is_ok() {}
    fs::write(&target, r#"{"editor.fontSize":22}"#).unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(5)).unwrap().1,
        Some(r#"{"editor.fontSize":22}"#.into())
    );
}

#[test]
fn in_directory_alias_saved_by_atomic_rename_reloads() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("keys.real.json");
    fs::write(&target, "[]").unwrap();
    // A second hop ending inside the watched directory must also be polled.
    std::os::unix::fs::symlink("keys.real.json", directory.path().join("current.json")).unwrap();
    std::os::unix::fs::symlink("current.json", directory.path().join("keymap.json")).unwrap();
    let (_watcher, receiver) = watch_results(directory.path());
    await_snapshot(&receiver, ("", "[]"));
    while receiver.recv_timeout(Duration::from_millis(600)).is_ok() {}
    let staged = directory.path().join("keys.stage");
    fs::write(&staged, "[ ]").unwrap();
    fs::rename(staged, target).unwrap();
    await_snapshot(&receiver, ("", "[ ]"));
}

fn assert_multi_hop_note(missing_middle: bool) {
    let directory = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let middle = external.path().join("middle");
    let terminal = external.path().join("terminal");
    fs::create_dir(&terminal).unwrap();
    if !missing_middle {
        fs::create_dir(&middle).unwrap();
        std::os::unix::fs::symlink(
            terminal.join("absent/settings.json"),
            middle.join("current.json"),
        )
        .unwrap();
    }
    std::os::unix::fs::symlink(
        middle.join("current.json"),
        directory.path().join("alias.json"),
    )
    .unwrap();
    std::os::unix::fs::symlink("alias.json", directory.path().join("settings.json")).unwrap();
    let (_watcher, receiver) = watch_results(directory.path());
    await_snapshot(&receiver, ("", ""));
    let note = receiver
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap_err();
    assert!(note.contains("settings.json") && note.contains("target directory is missing"));
    // An unrelated reload must retain the note while the chain is unresolved.
    fs::write(directory.path().join("keymap.json"), "[ ]").unwrap();
    await_snapshot(&receiver, ("", "[ ]"));
    assert!(
        receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err()
            .contains("settings.json")
    );
    if missing_middle {
        fs::create_dir(&middle).unwrap();
        std::os::unix::fs::symlink(terminal.join("settings.json"), middle.join("current.json"))
            .unwrap();
        fs::write(terminal.join("settings.json"), "{ }").unwrap();
    } else {
        fs::create_dir(terminal.join("absent")).unwrap();
        fs::write(terminal.join("absent/settings.json"), "{ }").unwrap();
    }
    await_snapshot(&receiver, ("{ }", "[ ]"));
    assert!(
        matches!(
            receiver.recv_timeout(Duration::from_millis(600)),
            Err(RecvTimeoutError::Timeout)
        ),
        "recovery clears the note"
    );
}

#[test]
fn multi_hop_link_keeps_note_for_missing_middle_directory() {
    assert_multi_hop_note(true);
}

#[test]
fn multi_hop_link_keeps_note_for_missing_target_directory() {
    assert_multi_hop_note(false);
}
