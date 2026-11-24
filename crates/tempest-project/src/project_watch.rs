use crate::{IgnoreMatcher, WatchError, index_files};
use notify::{
    Event, EventKind, RecursiveMode, Watcher,
    event::{CreateKind, ModifyKind, RemoveKind},
};
use std::{
    collections::{BTreeMap, BTreeSet},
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
const MAX_LATENCY: Duration = Duration::from_secs(1);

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
    /// Filtered paths. A removed directory represents removal of its subtree.
    Changes(Vec<ProjectChange>),
    /// Rebuild any project-wide state. Changes in the same batch follow this event.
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
    let mut batch_started: Option<Instant> = None;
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
                    let now = Instant::now();
                    let started = *batch_started.get_or_insert(now);
                    deadline = Some((now + DEBOUNCE).min(started + MAX_LATENCY));
                }
            }
            Ok(Message::Event(_, Err(error))) => publish(Err(error)),
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                std::mem::take(&mut batch).flush(root, &mut matcher, &mut publish);
                deadline = None;
                batch_started = None;
            }
        }
    }
}

#[derive(Default)]
struct Batch {
    paths: BTreeMap<PathBuf, PathHints>,
    rescan: bool,
}

#[derive(Default)]
struct PathHints {
    directory: bool,
    symlink: bool,
    renamed_or_removed: bool,
}

enum PathKind {
    File(ChangeKind),
    Directory(ChangeKind),
}

impl Batch {
    fn add(&mut self, root: &Path, matcher: &IgnoreMatcher, event: Event) -> bool {
        if matches!(event.kind, EventKind::Access(_)) {
            return false;
        }
        let mut relevant = event.need_rescan();
        self.rescan |= relevant;
        let directory = matches!(
            event.kind,
            EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder)
        );
        let symlink = event.info() == Some("is: symlink");
        let renamed_or_removed = matches!(
            event.kind,
            EventKind::Modify(ModifyKind::Name(_)) | EventKind::Remove(_)
        );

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
            let hints = self.paths.entry(relative.to_owned()).or_default();
            hints.directory |= directory;
            hints.symlink |= symlink;
            hints.renamed_or_removed |= renamed_or_removed;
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
        let mut changes = BTreeMap::new();
        let mut arrived = BTreeSet::new();
        for (path, hints) in self.paths {
            let was_directory = matcher.contains_directory(&path);
            let kind = match path_kind(root, &path, &hints, was_directory) {
                Ok(Some(PathKind::File(kind))) => {
                    rescan |= was_directory || is_gitignore(&path);
                    kind
                }
                Ok(Some(PathKind::Directory(kind))) => {
                    if matcher.is_ignored(&path, true) {
                        continue;
                    }
                    if kind == ChangeKind::Changed {
                        if !was_directory || hints.renamed_or_removed {
                            rescan = true;
                            arrived.insert(path);
                        }
                        continue;
                    }
                    rescan = true;
                    kind
                }
                Ok(None) => continue,
                Err(error) => {
                    publish(Err(WatchError::from(error).add_path(root.join(&path))));
                    continue;
                }
            };
            changes.insert(path, kind);
        }
        if rescan {
            match IgnoreMatcher::new(root, false) {
                Ok(next) => {
                    *matcher = next;
                    changes.retain(|path, kind| {
                        *kind == ChangeKind::Removed || !matcher.is_ignored(path, false)
                    });
                    publish(Ok(ProjectEvent::Rescan));
                }
                Err(error) => publish(Err(WatchError::from(error))),
            }
        }
        if !arrived.is_empty() {
            match index_files(root) {
                Ok(files) => {
                    for file in files {
                        if file
                            .ancestors()
                            .skip(1)
                            .any(|parent| arrived.contains(parent))
                        {
                            changes.insert(file, ChangeKind::Changed);
                        }
                    }
                }
                Err(error) => publish(Err(WatchError::from(error))),
            }
        }
        if !changes.is_empty() {
            publish(Ok(ProjectEvent::Changes(
                changes
                    .into_iter()
                    .map(|(path, kind)| ProjectChange { path, kind })
                    .collect(),
            )));
        }
    }
}

fn is_gitignore(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == ".gitignore")
}

fn path_kind(
    root: &Path,
    relative: &Path,
    hints: &PathHints,
    was_directory: bool,
) -> io::Result<Option<PathKind>> {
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
                return Ok(if was_directory || hints.directory {
                    Some(PathKind::Directory(ChangeKind::Removed))
                } else {
                    (!hints.symlink).then_some(PathKind::File(ChangeKind::Removed))
                });
            }
            Err(error) => return Err(error),
        };
        if components.peek().is_none() {
            return Ok(if metadata.is_dir() {
                Some(PathKind::Directory(ChangeKind::Changed))
            } else {
                metadata
                    .is_file()
                    .then_some(PathKind::File(ChangeKind::Changed))
            });
        }
        if metadata.is_symlink() {
            return Ok(None);
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receive_delivers_a_batch_during_continuous_events() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let path = root.join("continuous.txt");
        fs::write(&path, b"contents").unwrap();
        let matcher = IgnoreMatcher::new(root, false).unwrap();
        let (send, receiver) = mpsc::channel();
        let (publish, events) = mpsc::channel();
        let cadence = Duration::from_millis(50);
        let bound = MAX_LATENCY + Duration::from_millis(600);

        let (start, first) = thread::scope(|scope| {
            let startup = (SystemTime::now(), Instant::now());
            scope.spawn(move || {
                receive(
                    root,
                    matcher,
                    receiver,
                    &AtomicBool::new(false),
                    startup,
                    |event| publish.send((Instant::now(), event)).unwrap(),
                );
            });

            let start = Instant::now();
            while start.elapsed() < bound {
                let event = Event::new(EventKind::Modify(ModifyKind::Any)).add_path(path.clone());
                send.send(Message::Event(Instant::now(), Ok(event)))
                    .unwrap();
                thread::sleep(cadence);
            }
            let first = events.try_recv();
            send.send(Message::Stop).unwrap();
            (start, first)
        });

        let (published_at, event) = first.expect("no batch published during the event stream");
        assert!(published_at.duration_since(start) <= bound);
        let ProjectEvent::Changes(changes) = event.unwrap() else {
            panic!("expected a change batch");
        };
        assert_eq!(
            changes,
            [ProjectChange {
                path: "continuous.txt".into(),
                kind: ChangeKind::Changed,
            }]
        );
    }
}
