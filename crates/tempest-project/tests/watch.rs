use std::{fs, sync::mpsc, time::Duration};
use tempest_project::watch::{ConfigFile, ConfigWatcher};

const FILES: [ConfigFile; 2] = [ConfigFile::Settings, ConfigFile::Keymap];
const WATCH_TIMEOUT: Duration = Duration::from_secs(30);

#[test]
#[ignore = "waits for native watcher registration, which can stall on a loaded host; run scripts/test-native-watch.sh"]
fn native_watcher_creates_the_directory_and_reloads() {
    let parent = tempfile::tempdir().unwrap();
    let directory = parent.path().join("Application Support/Tempest");
    assert!(!directory.exists());
    let settings = directory.join("settings.json");
    let watched_settings = settings.clone();
    let (sender, receiver) = mpsc::channel();
    let _watcher = ConfigWatcher::new(&directory, move |files| {
        let contents = fs::read_to_string(&watched_settings).ok();
        let _ = sender.send((files.unwrap(), contents));
    })
    .unwrap();
    assert_eq!(
        receiver.recv_timeout(WATCH_TIMEOUT).unwrap(),
        (FILES.to_vec(), None)
    );
    assert!(directory.is_dir());
    fs::write(settings, "{}").unwrap();
    assert_eq!(
        receiver.recv_timeout(WATCH_TIMEOUT).unwrap(),
        (FILES.to_vec(), Some("{}".into()))
    );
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
    let (worker, error) = receiver.recv_timeout(WATCH_TIMEOUT).unwrap();
    assert_ne!(caller, worker);
    assert!(!error.is_empty());
}
