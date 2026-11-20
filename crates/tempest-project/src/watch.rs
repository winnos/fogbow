//! Debounced directory watching survives atomic saves and filters unrelated writes.
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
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
    Changed(ConfigFile),
    Error(notify::Error),
    Stop,
}

pub struct ConfigWatcher {
    watcher: Option<RecommendedWatcher>,
    sender: Sender<Message>,
    worker: Option<JoinHandle<()>>,
}

impl ConfigWatcher {
    /// The callback runs off the UI thread after a quiet period, once per changed file.
    pub fn new(
        directory: &Path,
        mut reload: impl FnMut(notify::Result<Vec<ConfigFile>>) + Send + 'static,
    ) -> notify::Result<Self> {
        std::fs::create_dir_all(directory)?;
        let directory = directory.canonicalize()?;
        let (sender, receiver) = mpsc::channel();
        let events = sender.clone();
        let watched = directory.clone();
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            let event = match result {
                Ok(event) => event,
                Err(error) => {
                    let _ = events.send(Message::Error(error));
                    return;
                }
            };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            for file in [ConfigFile::Settings, ConfigFile::Keymap] {
                if event.need_rescan()
                    || event.paths.iter().any(|path| {
                        path.parent() == Some(watched.as_path())
                            && path.file_name() == Some(std::ffi::OsStr::new(file.name()))
                    })
                {
                    let _ = events.send(Message::Changed(file));
                }
            }
        })?;
        watcher.watch(&directory, RecursiveMode::NonRecursive)?;
        let worker = thread::Builder::new()
            .name("config-watch".into())
            .spawn(move || {
                let mut pending = BTreeSet::new();
                loop {
                    let message = if pending.is_empty() {
                        receiver.recv().map_err(|_| RecvTimeoutError::Disconnected)
                    } else {
                        receiver.recv_timeout(DEBOUNCE)
                    };
                    match message {
                        Ok(Message::Changed(file)) => {
                            pending.insert(file);
                        }
                        Ok(Message::Error(error)) => reload(Err(error)),
                        Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            reload(Ok(std::mem::take(&mut pending).into_iter().collect()))
                        }
                    }
                }
            })?;
        Ok(Self {
            watcher: Some(watcher),
            sender,
            worker: Some(worker),
        })
    }
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        drop(self.watcher.take());
        let _ = self.sender.send(Message::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
