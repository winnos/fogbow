//! Debounced native watching with a one-second poll fallback for settings and
//! keymap snapshots, including symlink targets. Unchanged snapshots are skipped.
pub use notify::Error as WatchError;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant, SystemTime},
};

const DEBOUNCE: Duration = Duration::from_millis(200);
const POLL: Duration = Duration::from_secs(1);
const FILES: [ConfigFile; 2] = [ConfigFile::Settings, ConfigFile::Keymap];

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ConfigFile {
    Settings,
    Keymap,
}

impl ConfigFile {
    pub fn name(self) -> &'static str {
        match self {
            Self::Settings => "settings.json",
            Self::Keymap => "keymap.json",
        }
    }
}

enum Message {
    Changed,
    Error(notify::Error),
    Stop,
}

pub struct ConfigWatcher {
    sender: Sender<Message>,
}

impl ConfigWatcher {
    /// Setup, callbacks and teardown run on a worker; dropping only requests stop.
    /// Each snapshot rereads both files. A missing linked directory reports a
    /// status note after that snapshot, so defaults apply without hiding the note.
    pub fn new(
        directory: &Path,
        reload: impl FnMut(notify::Result<Vec<ConfigFile>>) + Send + 'static,
    ) -> notify::Result<Self> {
        Self::with_identity_poll(directory, reload, |_| {})
    }

    /// Identity refreshes include the original directory alias on every poll.
    pub fn with_identity_poll(
        directory: &Path,
        mut reload: impl FnMut(notify::Result<Vec<ConfigFile>>) + Send + 'static,
        refresh_identity: impl FnMut(&Path) + Send + 'static,
    ) -> notify::Result<Self> {
        let directory = directory.to_owned();
        let (sender, receiver) = mpsc::channel();
        let events = sender.clone();
        thread::Builder::new()
            .name("config-watch".into())
            .spawn(move || {
                crate::set_current_thread_utility_qos();
                let alias = directory.clone();
                let setup = (|| -> notify::Result<_> {
                    std::fs::create_dir_all(&directory)?;
                    let directory = directory.canonicalize()?;
                    let watched_directory = directory.clone();
                    let mut watcher =
                        notify::recommended_watcher(move |result: notify::Result<Event>| {
                            let message = match result {
                                Ok(event) if relevant(&watched_directory, &event) => {
                                    Message::Changed
                                }
                                Ok(_) => return,
                                Err(error) => Message::Error(error),
                            };
                            let _ = events.send(message);
                        })?;
                    let targets = watch_directory(&directory, &mut watcher, || {})?;
                    Ok((directory, watcher, targets))
                })();
                let (directory, _watcher, targets) = match setup {
                    Ok(watched) => watched,
                    Err(error) => {
                        reload(Err(error));
                        return;
                    }
                };
                run(
                    &directory,
                    &alias,
                    targets,
                    receiver,
                    reload,
                    refresh_identity,
                );
            })?;
        Ok(Self { sender })
    }
}

fn run(
    directory: &Path,
    alias: &Path,
    published: [Target; 2],
    receiver: Receiver<Message>,
    reload: impl FnMut(notify::Result<Vec<ConfigFile>>),
    refresh_identity: impl FnMut(&Path),
) {
    run_with_clock(
        directory,
        alias,
        published,
        reload,
        refresh_identity,
        Instant::now,
        |timeout| receiver.recv_timeout(timeout),
    );
}

fn run_with_clock(
    directory: &Path,
    alias: &Path,
    mut published: [Target; 2],
    mut reload: impl FnMut(notify::Result<Vec<ConfigFile>>),
    mut refresh_identity: impl FnMut(&Path),
    clock: impl Fn() -> Instant,
    mut receive: impl FnMut(Duration) -> Result<Message, RecvTimeoutError>,
) {
    publish(&published, &mut reload);
    let mut pending = None;
    let mut next_poll = clock() + POLL;
    loop {
        let now = clock();
        if now >= next_poll {
            if snapshots(directory) != published {
                pending.get_or_insert(now + DEBOUNCE);
            }
            refresh_identity(alias);
            next_poll = now + POLL;
        }
        if pending.is_some_and(|deadline| now >= deadline) {
            let next = snapshots(directory);
            if next != published {
                publish(&next, &mut reload);
                published = next;
            }
            pending = None;
        }
        let deadline = pending.map_or(next_poll, |deadline| deadline.min(next_poll));
        match receive(deadline.saturating_duration_since(clock())) {
            Ok(Message::Changed) => pending = Some(clock() + DEBOUNCE),
            Ok(Message::Error(error)) => reload(Err(error)),
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => (),
        }
    }
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        let _ = self.sender.send(Message::Stop);
    }
}

fn relevant(directory: &Path, event: &Event) -> bool {
    !matches!(event.kind, EventKind::Access(_))
        && (event.need_rescan()
            || event.paths.iter().any(|path| {
                FILES
                    .iter()
                    .any(|file| path == &directory.join(file.name()))
            }))
}

#[derive(Eq, PartialEq)]
struct Target {
    symlink: bool,
    target: PathBuf,
    modified: Option<SystemTime>,
    size: Option<u64>,
    #[cfg(unix)]
    changed: Option<(i64, i64)>,
    #[cfg(unix)]
    identity: Option<(u64, u64)>,
    missing_directory: bool,
}

fn snapshots(directory: &Path) -> [Target; 2] {
    FILES.map(|file| {
        let path = directory.join(file.name());
        let target = path
            .canonicalize()
            .unwrap_or_else(|_| unresolved_target(&path));
        let metadata = std::fs::metadata(&path).ok();
        let missing_directory = target.parent().is_some_and(|parent| !parent.is_dir());
        Target {
            symlink: path.is_symlink(),
            target,
            modified: metadata
                .as_ref()
                .and_then(|metadata| metadata.modified().ok()),
            size: metadata.as_ref().map(|metadata| metadata.len()),
            #[cfg(unix)]
            changed: metadata
                .as_ref()
                .map(|metadata| (metadata.ctime(), metadata.ctime_nsec())),
            #[cfg(unix)]
            identity: metadata
                .as_ref()
                .map(|metadata| (metadata.dev(), metadata.ino())),
            missing_directory,
        }
    })
}

// Canonicalization stops at a missing directory. Follow the remaining file-link
// chain to keep its missing parent visible, normalizing existing parents so a
// cyclic link cannot grow an unbounded sequence of equivalent paths.
fn unresolved_target(path: &Path) -> PathBuf {
    let mut target = path.to_owned();
    let mut visited = std::collections::HashSet::new();
    while let (Some(parent), Some(name)) = (target.parent(), target.file_name()) {
        let Ok(parent) = parent.canonicalize() else {
            break;
        };
        target = parent.join(name);
        if !visited.insert(target.clone()) {
            break;
        }
        match std::fs::read_link(&target) {
            Ok(link) => target = parent.join(link),
            Err(_) => break,
        }
    }
    target
}

// Register exactly once, before resolving targets. The hook retargets a real
// link after registration so tests can detect a stale initial snapshot.
fn watch_directory(
    directory: &Path,
    watcher: &mut RecommendedWatcher,
    after_watch: impl FnOnce(),
) -> notify::Result<[Target; 2]> {
    watcher.watch(directory, RecursiveMode::NonRecursive)?;
    after_watch();
    Ok(snapshots(directory))
}

fn publish(targets: &[Target; 2], reload: &mut impl FnMut(notify::Result<Vec<ConfigFile>>)) {
    reload(Ok(FILES.to_vec()));
    for (file, target) in FILES.iter().zip(targets) {
        if target.missing_directory {
            reload(Err(missing_target_note(
                *file,
                target.target.parent().unwrap(),
            )));
        }
    }
}

/// Build the status note for a config file whose symlink target directory is missing.
pub fn missing_target_note(file: ConfigFile, directory: &Path) -> WatchError {
    WatchError::generic(&format!(
        "{} target directory is missing: {}; using defaults and retrying every second",
        file.name(),
        directory.display(),
    ))
    .add_path(PathBuf::from(file.name()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    const SETUP_TIMEOUT: Duration = Duration::from_secs(30);
    const RELOAD_TIMEOUT: Duration = Duration::from_secs(3);

    fn watch_without_native_events(
        directory: &Path,
        reload: impl FnMut(notify::Result<Vec<ConfigFile>>) + Send + 'static,
    ) -> ConfigWatcher {
        let directory = directory.to_owned();
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let targets = snapshots(&directory);
            run(&directory, &directory, targets, receiver, reload, |_| {});
        });
        ConfigWatcher { sender }
    }

    fn settings_reloads(directory: &Path) -> (ConfigWatcher, Receiver<String>) {
        let path = directory.join("settings.json");
        let (sender, receiver) = mpsc::channel();
        let watcher = watch_without_native_events(directory, move |files| {
            assert_eq!(files.unwrap(), FILES);
            let _ = sender.send(fs::read_to_string(&path).unwrap());
        });
        assert_eq!(receiver.recv_timeout(SETUP_TIMEOUT).unwrap(), "{}");
        (watcher, receiver)
    }

    #[test]
    fn poll_reloads_a_regular_settings_file_without_native_events() {
        let directory = tempfile::tempdir().unwrap();
        let settings = directory.path().join("settings.json");
        fs::write(&settings, "{}").unwrap();
        let (_watcher, reloads) = settings_reloads(directory.path());

        fs::write(&settings, "{ }").unwrap();
        assert_eq!(reloads.recv_timeout(RELOAD_TIMEOUT).unwrap(), "{ }");
    }

    #[test]
    fn late_native_event_after_a_poll_reload_publishes_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let dotfiles = tempfile::tempdir().unwrap();
        let target = dotfiles.path().join("settings.json");
        fs::write(&target, "{}").unwrap();
        std::os::unix::fs::symlink(&target, directory.path().join("settings.json")).unwrap();
        let (watcher, reloads) = settings_reloads(directory.path());

        fs::write(&target, "{ }").unwrap();
        assert_eq!(reloads.recv_timeout(RELOAD_TIMEOUT).unwrap(), "{ }");
        watcher.sender.send(Message::Changed).unwrap();
        assert_eq!(
            reloads.recv_timeout(Duration::from_millis(600)),
            Err(RecvTimeoutError::Timeout),
            "a late event must not republish the snapshot"
        );
    }

    fn length_and_mtime(path: &Path) -> (u64, SystemTime) {
        let metadata = fs::metadata(path).unwrap();
        (metadata.len(), metadata.modified().unwrap())
    }

    #[test]
    fn native_event_reloads_a_same_length_write_with_the_old_mtime() {
        let directory = tempfile::tempdir().unwrap();
        let settings = directory.path().join("settings.json");
        fs::write(&settings, "{}").unwrap();
        let (watcher, reloads) = settings_reloads(directory.path());
        let before = length_and_mtime(&settings);

        let mut file = fs::OpenOptions::new().write(true).open(&settings).unwrap();
        file.write_all(b"[]").unwrap();
        file.set_modified(before.1).unwrap();
        assert_eq!(length_and_mtime(&settings), before);
        watcher.sender.send(Message::Changed).unwrap();
        assert_eq!(reloads.recv_timeout(RELOAD_TIMEOUT), Ok("[]".into()));
    }

    #[test]
    fn native_event_reloads_a_same_length_replacement_with_the_old_mtime() {
        let directory = tempfile::tempdir().unwrap();
        let settings = directory.path().join("settings.json");
        fs::write(&settings, "{}").unwrap();
        let (watcher, reloads) = settings_reloads(directory.path());
        let before = length_and_mtime(&settings);

        let stage = directory.path().join("stage");
        let mut file = fs::File::create(&stage).unwrap();
        file.write_all(b"[]").unwrap();
        file.set_modified(before.1).unwrap();
        fs::rename(stage, &settings).unwrap();
        assert_eq!(length_and_mtime(&settings), before);
        watcher.sender.send(Message::Changed).unwrap();
        assert_eq!(reloads.recv_timeout(RELOAD_TIMEOUT), Ok("[]".into()));
    }

    #[test]
    fn native_event_reloads_after_settings_become_readable() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let settings = directory.path().join("settings.json");
        fs::write(&settings, "{}").unwrap();
        fs::set_permissions(&settings, fs::Permissions::from_mode(0o000)).unwrap();
        let (watcher, reloads) = watch(directory.path());
        let before = length_and_mtime(&settings);

        fs::set_permissions(&settings, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(length_and_mtime(&settings), before);
        watcher.sender.send(Message::Changed).unwrap();
        assert_eq!(
            reloads.recv_timeout(RELOAD_TIMEOUT),
            Ok((FILES.to_vec(), Some("{}".into())))
        );
    }

    #[test]
    fn settings_and_keymap_events_are_relevant() {
        let directory = Path::new("/config");
        for name in ["settings.json", "keymap.json"] {
            let event = Event::new(EventKind::Any).add_path(directory.join(name));
            assert!(relevant(directory, &event), "{name} event was ignored");
        }
    }

    #[test]
    fn native_change_waits_for_debounce_and_publishes_before_polling() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let settings = root.join("settings.json");
        fs::write(&settings, "{}").unwrap();
        let initial_targets = snapshots(root);
        fs::write(&settings, "{ }").unwrap();

        let start = Instant::now();
        let now = std::cell::Cell::new(start);
        let (sender, receiver) = mpsc::channel();
        sender.send(Message::Changed).unwrap();
        let mut publications = 0;
        run_with_clock(
            root,
            root,
            initial_targets,
            |result| {
                assert_eq!(result.unwrap(), FILES);
                publications += 1;
                if publications == 2 {
                    assert!(now.get() > start, "published without debouncing");
                    assert_eq!(fs::read_to_string(&settings).unwrap(), "{ }");
                    sender.send(Message::Stop).unwrap();
                }
            },
            |_| panic!("polled before publishing the native change"),
            || now.get(),
            |timeout| match receiver.try_recv() {
                Ok(message) => Ok(message),
                Err(mpsc::TryRecvError::Disconnected) => Err(RecvTimeoutError::Disconnected),
                Err(mpsc::TryRecvError::Empty) => {
                    // Advance virtual time only when the receiver would block.
                    now.set(now.get() + timeout);
                    Err(RecvTimeoutError::Timeout)
                }
            },
        );
        assert_eq!(publications, 2);
    }

    #[test]
    #[ignore = "waits for native watcher registration, which can stall on a loaded host; run scripts/test-native-watch.sh"]
    fn initial_snapshot_resolves_retarget_after_registration() {
        let directory = tempfile::tempdir().unwrap();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let old_target = first.path().join("settings.json");
        let new_target = second.path().join("settings.json");
        fs::write(&old_target, "{}").unwrap();
        fs::write(&new_target, "{ }").unwrap();
        let link = directory.path().join("settings.json");
        std::os::unix::fs::symlink(&old_target, &link).unwrap();
        let directory = directory.path().canonicalize().unwrap();
        let mut watcher = notify::recommended_watcher(|_: notify::Result<Event>| {}).unwrap();
        let targets = watch_directory(&directory, &mut watcher, || {
            fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(&new_target, &link).unwrap();
        })
        .unwrap();
        assert_eq!(
            targets[0].target,
            new_target.canonicalize().unwrap(),
            "the initial poll state must resolve the target after registration"
        );
    }

    fn watch(directory: &Path) -> (ConfigWatcher, Receiver<(Vec<ConfigFile>, Option<String>)>) {
        let settings = directory.join("settings.json");
        let (sender, receiver) = mpsc::channel();
        let watcher = watch_without_native_events(directory, move |files| {
            let files = files.unwrap();
            let text = fs::read_to_string(&settings).ok();
            let _ = sender.send((files, text));
        });
        // The initial callback acknowledges setup and closes the read/watch gap.
        assert_eq!(
            receiver.recv_timeout(SETUP_TIMEOUT).unwrap().0,
            FILES.to_vec()
        );
        (watcher, receiver)
    }

    fn assert_quiet<T>(receiver: &Receiver<T>) {
        // Give the worker time to poll and reach a debounce deadline.
        assert!(
            matches!(
                receiver.recv_timeout(POLL + DEBOUNCE + Duration::from_millis(600)),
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
        let (watcher, receiver) = watch(directory.path());
        let mut opened = crate::open_file(&path).unwrap();
        opened
            .disk
            .save(
                &tempest_text::Buffer::new(r#"{"editor.fontSize":18}"#),
                false,
            )
            .unwrap();
        watcher.sender.send(Message::Changed).unwrap();
        assert_eq!(
            receiver.recv_timeout(RELOAD_TIMEOUT).unwrap(),
            (FILES.to_vec(), Some(r#"{"editor.fontSize":18}"#.into()))
        );
        assert_quiet(&receiver);
        // The next atomic replacement must also be detected.
        opened
            .disk
            .save(&tempest_text::Buffer::new("{}"), false)
            .unwrap();
        watcher.sender.send(Message::Changed).unwrap();
        assert_eq!(
            receiver.recv_timeout(RELOAD_TIMEOUT).unwrap(),
            (FILES.to_vec(), Some("{}".into()))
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
            let path = directory.path().join(name);
            fs::write(&path, "[]").unwrap();
            assert!(!relevant(
                directory.path(),
                &Event::new(EventKind::Any).add_path(path)
            ));
        }
        assert_quiet(&receiver);
        // A config write proves that the worker is still publishing changes.
        fs::write(directory.path().join("keymap.json"), "[]").unwrap();
        assert_eq!(
            receiver.recv_timeout(RELOAD_TIMEOUT).unwrap(),
            (FILES.to_vec(), None)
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
            receiver.recv_timeout(RELOAD_TIMEOUT).unwrap(),
            (FILES.to_vec(), Some("{\n\"editor.fontSize\":18\n}".into()))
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
            receiver.recv_timeout(RELOAD_TIMEOUT).unwrap(),
            (FILES.to_vec(), None)
        );
        assert_quiet(&receiver);
    }

    #[test]
    fn rapid_successive_saves_end_on_the_final_contents() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        fs::write(&path, "{}").unwrap();
        let (watcher, receiver) = watch(directory.path());
        let mut opened = crate::open_file(&path).unwrap();
        for size in 10..30 {
            opened
                .disk
                .save(
                    &tempest_text::Buffer::new(&format!(r#"{{"editor.fontSize":{size}}}"#)),
                    false,
                )
                .unwrap();
            watcher.sender.send(Message::Changed).unwrap();
        }
        let deadline = Instant::now() + RELOAD_TIMEOUT;
        loop {
            let (files, contents) = receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("worker did not publish the last save");
            assert_eq!(files, FILES);
            if contents.as_deref() == Some(r#"{"editor.fontSize":29}"#) {
                break;
            }
        }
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
            receiver.recv_timeout(RELOAD_TIMEOUT).unwrap(),
            (FILES.to_vec(), Some(r#"{"theme":"dark"}"#.into()))
        );
        assert_quiet(&receiver);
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
        // Tempest's own save resolves the link and atomically replaces the target.
        let mut opened = crate::open_file(&link).unwrap();
        opened
            .disk
            .save(&tempest_text::Buffer::new(r#"{"theme":"dark"}"#), false)
            .unwrap();
        assert!(link.is_symlink(), "the save keeps the link");
        assert_eq!(
            receiver.recv_timeout(RELOAD_TIMEOUT).unwrap(),
            (FILES.to_vec(), Some(r#"{"theme":"dark"}"#.into()))
        );
    }

    #[test]
    fn replacing_a_keymap_symlink_polls_its_new_target_directory() {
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
            receiver.recv_timeout(RELOAD_TIMEOUT).unwrap().0,
            FILES.to_vec()
        );
        assert_quiet(&receiver);
        let mut opened = crate::open_file(&link).unwrap();
        opened
            .disk
            .save(&tempest_text::Buffer::new("[ ]"), false)
            .unwrap();
        assert_eq!(
            receiver.recv_timeout(RELOAD_TIMEOUT).unwrap().0,
            FILES.to_vec()
        );
        assert_quiet(&receiver);
        fs::write(&old_target, "[ ]").unwrap();
        assert_quiet(&receiver);
    }

    #[test]
    fn dropping_a_watcher_does_not_wait_for_a_slow_reload() {
        let directory = tempfile::tempdir().unwrap();
        let (entered, started) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let mut blocked = Some(blocked);
        let watcher = watch_without_native_events(directory.path(), move |result| {
            result.unwrap();
            if let Some(blocked) = blocked.take() {
                entered.send(()).unwrap();
                blocked.recv().unwrap();
            }
        });
        started.recv_timeout(SETUP_TIMEOUT).unwrap();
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
        let watcher = watch_without_native_events(directory, move |result| {
            let snapshot = result
                .map(|_| {
                    (
                        fs::read_to_string(path.join("settings.json")).unwrap_or_default(),
                        fs::read_to_string(path.join("keymap.json")).unwrap_or_default(),
                    )
                })
                .map_err(|error| error.to_string());
            let _ = sender.send(snapshot);
        });
        (watcher, receiver)
    }

    fn await_snapshot(
        receiver: &Receiver<Result<(String, String), String>>,
        expected: (&str, &str),
        timeout: Duration,
    ) {
        let deadline = Instant::now() + timeout;
        loop {
            let snapshot = receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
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
        await_snapshot(&receiver, ("", ""), SETUP_TIMEOUT);
        let initial_note = receiver.recv_timeout(RELOAD_TIMEOUT).unwrap().unwrap_err();
        assert!(initial_note.contains("settings.json") && initial_note.contains("absent"));
        fs::write(directory.path().join("keymap.json"), "[ ]").unwrap();
        await_snapshot(&receiver, ("", "[ ]"), RELOAD_TIMEOUT);
        let note = receiver.recv_timeout(RELOAD_TIMEOUT).unwrap().unwrap_err();
        assert!(note.contains("settings.json") && note.contains("absent"));
    }

    #[test]
    fn target_directory_appearing_later_is_picked_up_by_the_poll() {
        let directory = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let target = external.path().join("absent/settings.json");
        std::os::unix::fs::symlink(&target, directory.path().join("settings.json")).unwrap();
        let (_watcher, receiver) = watch_results(directory.path());
        await_snapshot(&receiver, ("", ""), SETUP_TIMEOUT);
        fs::create_dir(target.parent().unwrap()).unwrap();
        fs::write(&target, "{ }").unwrap();
        await_snapshot(&receiver, ("{ }", ""), RELOAD_TIMEOUT);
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
        await_snapshot(&receiver, ("{}", ""), SETUP_TIMEOUT);
        fs::remove_dir_all(&parent).unwrap();
        await_snapshot(&receiver, ("", ""), RELOAD_TIMEOUT);
        let note = receiver.recv_timeout(RELOAD_TIMEOUT).unwrap().unwrap_err();
        assert!(note.contains("settings.json") && note.contains("dotfiles"));
        fs::create_dir(&parent).unwrap();
        fs::write(&target, "{ }").unwrap();
        await_snapshot(&receiver, ("{ }", ""), RELOAD_TIMEOUT);
    }

    #[test]
    fn sustained_unrelated_writes_do_not_delay_a_pending_settings_change() {
        let directory = tempfile::tempdir().unwrap();
        let (watcher, receiver) = watch(directory.path());
        let watched_directory = directory.path().to_owned();
        let noise = directory.path().join("sync-metadata");
        let (stop, stopped) = mpsc::channel();
        let writer = std::thread::spawn(move || {
            loop {
                fs::write(&noise, "updated").unwrap();
                assert!(!relevant(
                    &watched_directory,
                    &Event::new(EventKind::Any).add_path(noise.clone())
                ));
                if !matches!(
                    stopped.recv_timeout(Duration::from_millis(25)),
                    Err(RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
        fs::write(directory.path().join("settings.json"), "{ }").unwrap();
        watcher.sender.send(Message::Changed).unwrap();
        let reload = receiver.recv_timeout(RELOAD_TIMEOUT);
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
        fs::write(&target, r#"{"editor.fontSize":22}"#).unwrap();
        assert_eq!(
            receiver.recv_timeout(RELOAD_TIMEOUT).unwrap().1,
            Some(r#"{"editor.fontSize":22}"#.into())
        );
    }

    #[test]
    fn in_directory_alias_saved_by_atomic_rename_reloads() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("keys.real.json");
        fs::write(&target, "[]").unwrap();
        // A second hop ending inside the watched directory must also be polled.
        std::os::unix::fs::symlink("keys.real.json", directory.path().join("current.json"))
            .unwrap();
        std::os::unix::fs::symlink("current.json", directory.path().join("keymap.json")).unwrap();
        let (_watcher, receiver) = watch_results(directory.path());
        await_snapshot(&receiver, ("", "[]"), SETUP_TIMEOUT);
        let staged = directory.path().join("keys.stage");
        fs::write(&staged, "[ ]").unwrap();
        fs::rename(staged, target).unwrap();
        await_snapshot(&receiver, ("", "[ ]"), RELOAD_TIMEOUT);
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
        await_snapshot(&receiver, ("", ""), SETUP_TIMEOUT);
        let note = receiver.recv_timeout(RELOAD_TIMEOUT).unwrap().unwrap_err();
        assert!(note.contains("settings.json") && note.contains("target directory is missing"));
        // An unrelated reload must retain the note while the chain is unresolved.
        fs::write(directory.path().join("keymap.json"), "[ ]").unwrap();
        await_snapshot(&receiver, ("", "[ ]"), RELOAD_TIMEOUT);
        assert!(
            receiver
                .recv_timeout(RELOAD_TIMEOUT)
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
        await_snapshot(&receiver, ("{ }", "[ ]"), RELOAD_TIMEOUT);
        assert_quiet(&receiver);
    }

    #[test]
    fn multi_hop_link_keeps_note_for_missing_middle_directory() {
        assert_multi_hop_note(true);
    }

    #[test]
    fn multi_hop_link_keeps_note_for_missing_target_directory() {
        assert_multi_hop_note(false);
    }
}
