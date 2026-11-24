use crate::{IgnoreMatcher, WatchError};
use notify::{
    Event, EventKind, RecursiveMode, Watcher,
    event::{CreateKind, ModifyKind, RemoveKind},
};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

const DEBOUNCE: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChangeKind {
    Changed,
    Removed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectChange {
    pub path: PathBuf,
    pub kind: ChangeKind,
}

#[derive(Debug)]
pub enum ProjectEvent {
    Changes(Vec<ProjectChange>),
    Rescan,
}

enum Message {
    Event(Instant, notify::Result<Event>),
    Stop,
}

pub struct ProjectWatcher {
    sender: Sender<Message>,
    stopped: Arc<AtomicBool>,
}

impl ProjectWatcher {
    /// Setup and callbacks run on a worker. A successful setup sends an empty
    /// batch after registration. Dropping the watcher requests stop.
    pub fn new(
        root: &Path,
        mut on_event: impl FnMut(Result<ProjectEvent, WatchError>) + Send + 'static,
    ) -> Result<Self, WatchError> {
        let root = root.to_owned();
        let (sender, receiver) = mpsc::channel();
        let events = sender.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stopped = Arc::clone(&stopped);
        let started_at = SystemTime::now();
        thread::Builder::new()
            .name("project-watch".into())
            .spawn(move || {
                let mut publish = |result| {
                    if !worker_stopped.load(Ordering::Relaxed) {
                        on_event(result);
                    }
                };
                let setup = (|| -> notify::Result<_> {
                    let root = root.canonicalize()?;
                    let mut watcher = notify::recommended_watcher(move |result| {
                        let _ = events.send(Message::Event(Instant::now(), result));
                    })?;
                    watcher.watch(&root, RecursiveMode::Recursive)?;
                    let startup_until = Instant::now() + DEBOUNCE;
                    let matcher = IgnoreMatcher::new(&root, false)?;
                    Ok((root, watcher, matcher, startup_until))
                })();
                match setup {
                    Ok((root, _watcher, matcher, startup_until)) => {
                        publish(Ok(ProjectEvent::Changes(Vec::new())));
                        receive(
                            &root,
                            matcher,
                            receiver,
                            &worker_stopped,
                            (started_at, startup_until),
                            publish,
                        );
                    }
                    Err(error) => publish(Err(error)),
                }
            })?;
        Ok(Self { sender, stopped })
    }
}

impl Drop for ProjectWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.sender.send(Message::Stop);
    }
}

fn receive(
    root: &Path,
    mut matcher: IgnoreMatcher,
    receiver: Receiver<Message>,
    stopped: &AtomicBool,
    startup: (SystemTime, Instant),
    mut publish: impl FnMut(notify::Result<ProjectEvent>),
) {
    let (started_at, startup_until) = startup;
    let mut batch = Batch::default();
    let mut deadline: Option<Instant> = None;
    while !stopped.load(Ordering::Relaxed) {
        let now = Instant::now();
        let message = match deadline {
            Some(deadline) if deadline <= now => Err(RecvTimeoutError::Timeout),
            Some(deadline) => receiver.recv_timeout(deadline - now),
            None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match message {
            Ok(Message::Event(received_at, Ok(mut event))) => {
                // Native backends can replay writes from just before registration.
                if received_at <= startup_until
                    && matches!(
                        event.kind,
                        EventKind::Create(_)
                            | EventKind::Modify(
                                ModifyKind::Any | ModifyKind::Data(_) | ModifyKind::Metadata(_)
                            )
                    )
                {
                    event.paths.retain(|path| {
                        !fs::symlink_metadata(path).is_ok_and(|metadata| {
                            metadata.is_file()
                                && metadata.modified().is_ok_and(|mtime| mtime < started_at)
                        })
                    });
                }
                if batch.add(root, &matcher, event) {
                    deadline = Some(Instant::now() + DEBOUNCE);
                }
            }
            Ok(Message::Event(_, Err(error))) => publish(Err(error)),
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                std::mem::take(&mut batch).flush(root, &mut matcher, &mut publish);
                deadline = None;
            }
        }
    }
}

#[derive(Default)]
struct Batch {
    paths: BTreeMap<PathBuf, bool>,
    rescan: bool,
}

impl Batch {
    fn add(&mut self, root: &Path, matcher: &IgnoreMatcher, event: Event) -> bool {
        if matches!(event.kind, EventKind::Access(_)) {
            return false;
        }
        let mut relevant = event.need_rescan();
        self.rescan |= relevant;
        let known_non_file = matches!(
            event.kind,
            EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder)
        ) || event.info() == Some("is: symlink");

        for path in event.paths {
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            if relative.as_os_str().is_empty() || matcher.excludes_name(relative) {
                continue;
            }
            // An ignore file can exclude itself and still control other paths.
            if !is_gitignore(relative) && matcher.excludes_by_rules(relative, false) {
                continue;
            }
            *self.paths.entry(relative.to_owned()).or_default() |= known_non_file;
            relevant = true;
        }
        relevant
    }

    fn flush(
        self,
        root: &Path,
        matcher: &mut IgnoreMatcher,
        publish: &mut impl FnMut(notify::Result<ProjectEvent>),
    ) {
        let mut rescan = self.rescan;
        let mut changes = Vec::new();
        for (path, known_non_file) in self.paths {
            let kind = match file_kind(root, &path, known_non_file) {
                Ok(Some(kind)) => kind,
                Ok(None) => continue,
                Err(error) => {
                    publish(Err(WatchError::from(error).add_path(root.join(&path))));
                    continue;
                }
            };
            rescan |= is_gitignore(&path);
            changes.push(ProjectChange { path, kind });
        }
        if rescan {
            match IgnoreMatcher::new(root, false) {
                Ok(next) => {
                    *matcher = next;
                    changes.retain(|change| !matcher.is_ignored(&change.path, false));
                    publish(Ok(ProjectEvent::Rescan));
                }
                Err(error) => publish(Err(WatchError::from(error))),
            }
        }
        if !changes.is_empty() {
            publish(Ok(ProjectEvent::Changes(changes)));
        }
    }
}

fn is_gitignore(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == ".gitignore")
}

fn file_kind(root: &Path, relative: &Path, known_non_file: bool) -> io::Result<Option<ChangeKind>> {
    let mut path = root.to_path_buf();
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        path.push(component);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            // Native type hints only matter when there is no current file to inspect.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok((!known_non_file).then_some(ChangeKind::Removed));
            }
            Err(error) => return Err(error),
        };
        if components.peek().is_none() {
            return Ok(metadata.is_file().then_some(ChangeKind::Changed));
        }
        if metadata.is_symlink() {
            return Ok(None);
        }
    }
    Ok(None)
}
