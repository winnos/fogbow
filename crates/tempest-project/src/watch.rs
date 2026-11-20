//! Debounced directory watching survives atomic saves and filters unrelated writes.
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};

const DEBOUNCE: Duration = Duration::from_millis(200);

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
    Event(Event),
    Error(notify::Error),
    Stop,
}

pub struct ConfigWatcher {
    sender: Sender<Message>,
}

impl ConfigWatcher {
    /// Setup, callbacks and teardown run on a worker; dropping only requests stop.
    /// The first callback reports setup errors or both files after registration,
    /// closing the startup read/watch gap. Later changes follow a quiet period.
    pub fn new(
        directory: &Path,
        mut reload: impl FnMut(notify::Result<Vec<ConfigFile>>) + Send + 'static,
    ) -> notify::Result<Self> {
        let directory = directory.to_owned();
        let (sender, receiver) = mpsc::channel();
        let events = sender.clone();
        thread::Builder::new()
            .name("config-watch".into())
            .spawn(move || {
                let setup = (|| -> notify::Result<_> {
                    std::fs::create_dir_all(&directory)?;
                    let directory = directory.canonicalize()?;
                    let mut watcher =
                        notify::recommended_watcher(move |result: notify::Result<Event>| {
                            let message = match result {
                                Ok(event) if matches!(event.kind, EventKind::Access(_)) => return,
                                Ok(event) => Message::Event(event),
                                Err(error) => Message::Error(error),
                            };
                            let _ = events.send(message);
                        })?;
                    let mut targets = Vec::new();
                    let mut directories = BTreeSet::new();
                    refresh_targets(&directory, &mut watcher, &mut targets, &mut directories)?;
                    Ok((directory, watcher, targets, directories))
                })();
                let (directory, mut watcher, mut targets, mut directories) = match setup {
                    Ok(watched) => watched,
                    Err(error) => {
                        reload(Err(error));
                        return;
                    }
                };
                reload(Ok(vec![ConfigFile::Settings, ConfigFile::Keymap]));
                let mut pending = BTreeSet::new();
                loop {
                    let message = if pending.is_empty() {
                        receiver.recv().map_err(|_| RecvTimeoutError::Disconnected)
                    } else {
                        receiver.recv_timeout(DEBOUNCE)
                    };
                    match message {
                        Ok(Message::Event(event)) => {
                            for (file, target) in &targets {
                                if event.need_rescan()
                                    || event.paths.iter().any(|path| {
                                        path == target || path == &directory.join(file.name())
                                    })
                                {
                                    pending.insert(*file);
                                }
                            }
                            if !pending.is_empty()
                                && let Err(error) = refresh_targets(
                                    &directory,
                                    &mut watcher,
                                    &mut targets,
                                    &mut directories,
                                )
                            {
                                reload(Err(error));
                            }
                        }
                        Ok(Message::Error(error)) => reload(Err(error)),
                        Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            reload(Ok(std::mem::take(&mut pending).into_iter().collect()))
                        }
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

// Watch containing directories so an atomic target replacement keeps working.
// Resolve the links again on config events to follow a newly published link.
fn refresh_targets(
    directory: &Path,
    watcher: &mut RecommendedWatcher,
    targets: &mut Vec<(ConfigFile, PathBuf)>,
    directories: &mut BTreeSet<PathBuf>,
) -> notify::Result<()> {
    let mut next = BTreeSet::from([directory.to_owned()]);
    *targets = [ConfigFile::Settings, ConfigFile::Keymap]
        .into_iter()
        .map(|file| {
            let path = directory.join(file.name());
            let target = path.canonicalize().unwrap_or_else(|_| {
                // Keep watching a missing target's parent so recreation is seen.
                std::fs::read_link(&path).map_or(path.clone(), |link| {
                    let target = directory.join(link);
                    target
                        .parent()
                        .and_then(|parent| parent.canonicalize().ok())
                        .and_then(|parent| target.file_name().map(|name| parent.join(name)))
                        .unwrap_or(target)
                })
            });
            if let Some(parent) = target.parent() {
                next.insert(parent.to_owned());
            }
            (file, target)
        })
        .collect();
    for directory in next.difference(directories) {
        watcher.watch(directory, RecursiveMode::NonRecursive)?;
    }
    for directory in directories.difference(&next) {
        watcher.unwatch(directory)?;
    }
    *directories = next;
    Ok(())
}
