//! Debounced local watching and polling of symlinked configuration targets.
pub use notify::Error as WatchError;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, RecvTimeoutError, Sender},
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
        mut refresh_identity: impl FnMut(&Path) + Send + 'static,
    ) -> notify::Result<Self> {
        let directory = directory.to_owned();
        let (sender, receiver) = mpsc::channel();
        let events = sender.clone();
        thread::Builder::new()
            .name("config-watch".into())
            .spawn(move || {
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
                let (directory, _watcher, mut targets) = match setup {
                    Ok(watched) => watched,
                    Err(error) => {
                        reload(Err(error));
                        return;
                    }
                };
                publish(&targets, &mut reload);
                let mut pending = None;
                let mut next_poll = Instant::now() + POLL;
                loop {
                    let now = Instant::now();
                    if now >= next_poll {
                        let next = snapshots(&directory);
                        if targets
                            .iter()
                            .zip(&next)
                            .any(|(old, new)| (old.symlink || new.symlink) && old != new)
                        {
                            pending.get_or_insert(now + DEBOUNCE);
                        }
                        refresh_identity(&alias);
                        next_poll = now + POLL;
                    }
                    if pending.is_some_and(|deadline| now >= deadline) {
                        targets = snapshots(&directory);
                        publish(&targets, &mut reload);
                        pending = None;
                    }
                    let deadline = pending.map_or(next_poll, |deadline| deadline.min(next_poll));
                    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    {
                        Ok(Message::Changed) => pending = Some(Instant::now() + DEBOUNCE),
                        Ok(Message::Error(error)) => reload(Err(error)),
                        Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => (),
                    }
                }
            })?;
        Ok(Self { sender })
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
            reload(Err(notify::Error::generic(&format!(
                "{} target directory is missing: {}; using defaults and retrying every second",
                file.name(),
                target.target.parent().unwrap().display(),
            ))
            .add_path(PathBuf::from(file.name()))));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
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
        let (sender, receiver) = mpsc::channel();
        let watched_directory = directory.clone();
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            if let Ok(event) = result {
                if relevant(&watched_directory, &event) {
                    let _ = sender.send(());
                }
            }
        })
        .unwrap();
        let targets = watch_directory(&directory, &mut watcher, || {
            fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(&new_target, &link).unwrap();
            receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("retarget must occur after native watch registration");
        })
        .unwrap();
        assert_eq!(
            targets[0].target,
            new_target.canonicalize().unwrap(),
            "the initial poll state must resolve the target after registration"
        );
    }
}
