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
/// Replays lag registration by the FSEvents backlog. Past this, report everything.
const REPLAY_WINDOW: Duration = Duration::from_secs(60);
/// Clock slewing and scheduling between two clock reads, not a clock step.
const CLOCK_SLACK: Duration = Duration::from_millis(100);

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
    Event(notify::Result<Event>),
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
        on_event: impl FnMut(Result<ProjectEvent, WatchError>) + Send + 'static,
    ) -> Result<Self, WatchError> {
        Self::with_local_input(root, None, on_event)
    }

    /// Also report one exact project-relative input omitted by the normal listing.
    pub fn with_local_input(
        root: &Path,
        input: Option<&'static str>,
        mut on_event: impl FnMut(Result<ProjectEvent, WatchError>) + Send + 'static,
    ) -> Result<Self, WatchError> {
        let root = root.to_owned();
        let (sender, receiver) = mpsc::channel();
        let events = sender.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stopped = Arc::clone(&stopped);
        let monotonic = Instant::now();
        let started_at = SystemTime::now();
        thread::Builder::new()
            .name("project-watch".into())
            .spawn(move || {
                crate::set_current_thread_utility_qos();
                let mut publish = |result| {
                    if !worker_stopped.load(Ordering::Relaxed) {
                        on_event(result);
                    }
                };
                let setup = (|| -> notify::Result<_> {
                    let root = root.canonicalize()?;
                    let mut watcher = notify::recommended_watcher(move |result| {
                        let _ = events.send(Message::Event(result));
                    })?;
                    watcher.watch(&root, RecursiveMode::Recursive)?;
                    let startup = Startup::registered(&root, monotonic, started_at);
                    let matcher = IgnoreMatcher::new(&root, false)?;
                    Ok((root, watcher, matcher, startup))
                })();
                match setup {
                    Ok((root, _watcher, matcher, startup)) => {
                        publish(Ok(ProjectEvent::Changes(Vec::new())));
                        receive(
                            &root,
                            matcher,
                            receiver,
                            &worker_stopped,
                            startup,
                            input,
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
    startup: Startup,
    input: Option<&str>,
    mut publish: impl FnMut(notify::Result<ProjectEvent>),
) {
    let mut batch = Batch::default();
    let mut input_changed = false;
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
            Ok(Message::Event(Ok(mut event))) => {
                filter_startup_replays(&mut event, &startup);
                let changed = input.is_some_and(|input| local_input_changed(root, input, &event));
                input_changed |= changed;
                if batch.add(root, &matcher, event) || changed {
                    let now = Instant::now();
                    let started = *batch_started.get_or_insert(now);
                    deadline = Some((now + DEBOUNCE).min(started + MAX_LATENCY));
                }
            }
            Ok(Message::Event(Err(error))) => publish(Err(error)),
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                std::mem::take(&mut batch).flush(root, &mut matcher, &mut publish);
                if std::mem::take(&mut input_changed)
                    && let Some(input) = input
                {
                    let kind = if root.join(input).is_file() {
                        ChangeKind::Changed
                    } else {
                        ChangeKind::Removed
                    };
                    publish(Ok(ProjectEvent::Changes(vec![ProjectChange {
                        path: input.into(),
                        kind,
                    }])));
                }
                deadline = None;
                batch_started = None;
            }
        }
    }
}

fn local_input_changed(root: &Path, input: &str, event: &Event) -> bool {
    !matches!(event.kind, EventKind::Access(_))
        && event.paths.iter().any(|path| {
            path.strip_prefix(root).is_ok_and(|path| {
                !path.as_os_str().is_empty() && Path::new(input).starts_with(path)
            })
        })
}

#[test]
fn a_local_input_reacts_to_its_path_and_ancestors_only() {
    let root = Path::new("/project");
    let input = "node_modules/.bin/tool";
    for (path, expected) in [
        ("node_modules/.bin/tool", true),
        ("node_modules/.bin", true),
        ("node_modules", true),
        ("node_modules/.bin/other", false),
        ("src/index.html", false),
        ("", false),
    ] {
        let event = Event::new(EventKind::Modify(ModifyKind::Any)).add_path(root.join(path));
        assert_eq!(local_input_changed(root, input, &event), expected, "{path}");
    }
}

/// What must hold before an old-looking file counts as a replayed pre-start write.
/// Hiding a real change is worse than reporting a replay, so any doubt reports.
#[derive(Clone, Copy)]
#[cfg_attr(not(unix), allow(dead_code))]
struct Startup {
    monotonic: Instant,
    wall: SystemTime,
    replays_until: Instant,
    /// The root's device, when its volume keeps a true inode change time.
    change_time_device: Option<u64>,
}

#[cfg_attr(not(unix), allow(dead_code))]
impl Startup {
    fn registered(root: &Path, monotonic: Instant, wall: SystemTime) -> Self {
        Self {
            monotonic,
            wall,
            replays_until: Instant::now() + REPLAY_WINDOW,
            change_time_device: change_time_device(root),
        }
    }

    /// The device whose files may be compared with the start time right now.
    fn replay_device(&self, wall: SystemTime, now: Instant) -> Option<u64> {
        // After a backward clock step, new files look older than the watcher.
        let clock_kept_up = wall.duration_since(self.wall).is_ok_and(|elapsed| {
            elapsed + CLOCK_SLACK >= now.saturating_duration_since(self.monotonic)
        });
        self.change_time_device
            .filter(|_| now < self.replays_until && clock_kept_up)
    }
}

/// exFAT and FAT report mtime as ctime, HFS+ rounds to seconds and misses mapped
/// writes, and shares use another machine's clock. Only APFS is trusted.
#[cfg(target_os = "macos")]
fn change_time_device(root: &Path) -> Option<u64> {
    use std::{
        ffi::{CStr, CString},
        mem::MaybeUninit,
        os::unix::{ffi::OsStrExt, fs::MetadataExt},
    };

    let path = CString::new(root.as_os_str().as_bytes()).ok()?;
    let mut volume = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `path` is NUL-terminated and `volume` has room for one statfs.
    if unsafe { libc::statfs(path.as_ptr(), volume.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: statfs succeeded, so `volume` is filled.
    let volume = unsafe { volume.assume_init() };
    // SAFETY: the kernel NUL-terminates the filesystem type name.
    let name = unsafe { CStr::from_ptr(volume.f_fstypename.as_ptr()) };
    if name.to_bytes() != b"apfs" {
        return None;
    }
    fs::metadata(root).ok().map(|metadata| metadata.dev())
}

/// Only FSEvents replays writes from before registration.
#[cfg(not(target_os = "macos"))]
fn change_time_device(_: &Path) -> Option<u64> {
    None
}

#[cfg(unix)]
fn filter_startup_replays(event: &mut Event, startup: &Startup) {
    use std::os::unix::fs::MetadataExt;

    if !matches!(
        event.kind,
        EventKind::Create(_)
            | EventKind::Modify(ModifyKind::Any | ModifyKind::Data(_) | ModifyKind::Metadata(_))
    ) {
        return;
    }
    let Some(device) = startup.replay_device(SystemTime::now(), Instant::now()) else {
        return;
    };
    let Ok(started_at) = startup.wall.duration_since(SystemTime::UNIX_EPOCH) else {
        return;
    };

    // Copies can preserve mtime, but creating or updating the inode changes its
    // ctime. A nested mount can keep time differently, so the device must match.
    event.paths.retain(|path| {
        !fs::symlink_metadata(path).is_ok_and(|metadata| {
            metadata.is_file()
                && metadata.dev() == device
                && u64::try_from(metadata.ctime()).ok().is_none_or(|seconds| {
                    (seconds, metadata.ctime_nsec())
                        < (started_at.as_secs(), i64::from(started_at.subsec_nanos()))
                })
        })
    });
}

#[cfg(not(unix))]
fn filter_startup_replays(_: &mut Event, _: &Startup) {
    // Preserve events when inode change time is unavailable.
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
    use notify::event::{DataChange, RenameMode};

    fn event(root: &Path, relative: &str, kind: EventKind) -> Event {
        Event::new(kind).add_path(root.join(relative))
    }

    fn flush(
        root: &Path,
        matcher: &mut IgnoreMatcher,
        events: impl IntoIterator<Item = Event>,
    ) -> Vec<ProjectEvent> {
        let mut batch = Batch::default();
        for event in events {
            batch.add(root, matcher, event);
        }
        let mut published = Vec::new();
        batch.flush(root, matcher, &mut |event| published.push(event.unwrap()));
        published
    }

    fn assert_change(event: &ProjectEvent, path: &str, kind: ChangeKind) {
        let ProjectEvent::Changes(changes) = event else {
            panic!("expected a change batch for {path}, got {event:?}");
        };
        assert_eq!(
            changes,
            &[ProjectChange {
                path: path.into(),
                kind,
            }]
        );
    }

    #[cfg(unix)]
    fn old_file() -> (tempfile::TempDir, PathBuf, Startup) {
        use std::os::unix::fs::MetadataExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("before.ts");
        fs::write(&path, "written before start").unwrap();
        let monotonic = Instant::now();
        let startup = Startup {
            monotonic,
            wall: SystemTime::now(),
            replays_until: monotonic + REPLAY_WINDOW,
            change_time_device: Some(path.metadata().unwrap().dev()),
        };
        (directory, path, startup)
    }

    #[cfg(unix)]
    fn reported(startup: Startup, path: &Path) -> bool {
        let mut event = Event::new(EventKind::Create(CreateKind::File)).add_path(path.into());
        filter_startup_replays(&mut event, &startup);
        !event.paths.is_empty()
    }

    #[cfg(unix)]
    #[test]
    fn write_after_the_clock_moved_back_before_the_start_is_reported() {
        let (_directory, path, startup) = old_file();
        assert!(reported(
            Startup {
                wall: startup.wall + Duration::from_secs(10),
                ..startup
            },
            &path
        ));
    }

    #[cfg(unix)]
    #[test]
    fn write_after_the_clock_moved_back_is_reported() {
        let (_directory, path, startup) = old_file();
        assert!(reported(
            Startup {
                monotonic: startup.monotonic - Duration::from_secs(10),
                ..startup
            },
            &path
        ));
    }

    #[cfg(unix)]
    #[test]
    fn old_change_time_on_an_untrusted_volume_is_reported() {
        let (_directory, path, startup) = old_file();
        assert!(reported(
            Startup {
                change_time_device: None,
                ..startup
            },
            &path
        ));
    }

    #[cfg(unix)]
    #[test]
    fn old_change_time_on_a_nested_volume_is_reported() {
        let (_directory, path, startup) = old_file();
        assert!(reported(
            Startup {
                change_time_device: startup.change_time_device.map(|device| device + 1),
                ..startup
            },
            &path
        ));
    }

    #[cfg(unix)]
    #[test]
    fn old_change_time_after_the_replay_window_is_reported() {
        let (_directory, path, startup) = old_file();
        assert!(reported(
            Startup {
                replays_until: startup.monotonic,
                ..startup
            },
            &path
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_apfs_roots_are_trusted() {
        let monotonic = Instant::now();
        let wall = SystemTime::now();
        assert!(
            Startup::registered(Path::new("/"), monotonic, wall)
                .change_time_device
                .is_some()
        );
        assert_eq!(
            Startup::registered(Path::new("/dev"), monotonic, wall).change_time_device,
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn sleep_or_a_forward_clock_step_keeps_the_filter() {
        let (_directory, _path, startup) = old_file();
        assert_eq!(
            startup.replay_device(
                startup.wall + Duration::from_secs(3600),
                startup.monotonic + Duration::from_secs(1),
            ),
            startup.change_time_device
        );
    }

    #[cfg(unix)]
    #[test]
    fn replayed_pre_start_write_within_the_replay_window_is_not_reported() {
        use std::os::unix::fs::MetadataExt;

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let before = root.join("before.ts");
        fs::write(&before, "written before start").unwrap();
        let old_mtime = before.metadata().unwrap().modified().unwrap();
        let monotonic = Instant::now();
        let startup = Startup {
            monotonic,
            wall: SystemTime::now(),
            replays_until: monotonic + REPLAY_WINDOW,
            change_time_device: Some(before.metadata().unwrap().dev()),
        };
        let copied = root.join("copied.ts");
        fs::copy(&before, &copied).unwrap();
        fs::File::open(&copied)
            .unwrap()
            .set_modified(old_mtime)
            .unwrap();
        assert_eq!(copied.metadata().unwrap().modified().unwrap(), old_mtime);

        let matcher = IgnoreMatcher::new(root, false).unwrap();
        let (publish, events) = mpsc::channel();
        thread::scope(|scope| {
            let (send, receiver) = mpsc::channel();
            scope.spawn(move || {
                receive(
                    root,
                    matcher,
                    receiver,
                    &AtomicBool::new(false),
                    startup,
                    None,
                    |event| publish.send(event).unwrap(),
                );
            });

            let replay = Event::new(EventKind::Create(CreateKind::File))
                .add_path(before)
                .add_path(copied);
            send.send(Message::Event(Ok(replay))).unwrap();
            let published = events
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            assert_change(&published, "copied.ts", ChangeKind::Changed);
        });
    }

    #[test]
    fn create_modify_and_delete_across_windows_are_reported() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let matcher = IgnoreMatcher::new(root, false).unwrap();
        let startup = Startup::registered(root, Instant::now(), SystemTime::now());
        let (publish, events) = mpsc::channel();
        thread::scope(|scope| {
            let (send, receiver) = mpsc::channel();
            scope.spawn(move || {
                receive(
                    root,
                    matcher,
                    receiver,
                    &AtomicBool::new(false),
                    startup,
                    None,
                    |event| publish.send(event).unwrap(),
                );
            });

            let relative = "transient.ts";
            let path = root.join(relative);
            fs::write(&path, "temporary").unwrap();
            send.send(Message::Event(Ok(event(
                root,
                relative,
                EventKind::Create(CreateKind::File),
            ))))
            .unwrap();
            let published = events
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            assert_change(&published, relative, ChangeKind::Changed);

            fs::write(&path, "new contents").unwrap();
            send.send(Message::Event(Ok(event(
                root,
                relative,
                EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            ))))
            .unwrap();
            let published = events
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            assert_change(&published, relative, ChangeKind::Changed);

            fs::remove_file(path).unwrap();
            send.send(Message::Event(Ok(event(
                root,
                relative,
                EventKind::Remove(RemoveKind::File),
            ))))
            .unwrap();
            let published = events
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            assert_change(&published, relative, ChangeKind::Removed);
        });
    }

    #[test]
    fn rapid_writes_to_one_file_collapse_into_one_entry() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join("burst.ts"), "contents").unwrap();
        let mut matcher = IgnoreMatcher::new(root, false).unwrap();
        let published = flush(
            root,
            &mut matcher,
            (0..20).map(|_| event(root, "burst.ts", EventKind::Modify(ModifyKind::Any))),
        );
        let [change] = published.as_slice() else {
            panic!("expected one batch, got {published:?}");
        };
        assert_change(change, "burst.ts", ChangeKind::Changed);
    }

    #[test]
    fn changes_under_node_modules_and_git_are_not_reported() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let parents = [".git", "node_modules", "src/.git", "src/node_modules"];
        for parent in parents {
            fs::create_dir_all(root.join(parent)).unwrap();
        }
        let mut matcher = IgnoreMatcher::new(root, false).unwrap();
        let mut changed = Vec::new();
        for parent in parents {
            let path = root.join(parent).join("excluded.ts");
            fs::write(&path, "excluded").unwrap();
            changed.push(Event::new(EventKind::Create(CreateKind::File)).add_path(path));
        }
        assert!(flush(root, &mut matcher, changed).is_empty());
    }

    #[test]
    fn gitignored_file_is_not_reported() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join(".gitignore"), "*.tmp\n").unwrap();
        let mut matcher = IgnoreMatcher::new(root, false).unwrap();
        fs::write(root.join("ignored.tmp"), "ignored").unwrap();
        assert!(
            flush(
                root,
                &mut matcher,
                [event(
                    root,
                    "ignored.tmp",
                    EventKind::Create(CreateKind::File)
                )],
            )
            .is_empty()
        );
    }

    #[test]
    fn editing_gitignore_emits_rescan_and_applies_the_new_rules() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let ignore = root.join(".gitignore");
        fs::write(&ignore, ".gitignore\nold.ts\n").unwrap();
        let mut matcher = IgnoreMatcher::new(root, false).unwrap();
        fs::write(&ignore, ".gitignore\nnew.ts\n").unwrap();
        fs::write(root.join("new.ts"), "newly ignored").unwrap();
        fs::write(root.join("saved.ts"), "included in the rescan batch").unwrap();

        let modify = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        let create = EventKind::Create(CreateKind::File);
        let published = flush(
            root,
            &mut matcher,
            [
                event(root, ".gitignore", modify),
                event(root, "new.ts", create),
                event(root, "saved.ts", create),
            ],
        );
        let [ProjectEvent::Rescan, change] = published.as_slice() else {
            panic!("expected a rescan followed by changes, got {published:?}");
        };
        assert_change(change, "saved.ts", ChangeKind::Changed);

        fs::write(root.join("old.ts"), "now visible").unwrap();
        let published = flush(
            root,
            &mut matcher,
            [event(root, "new.ts", modify), event(root, "old.ts", create)],
        );
        let [change] = published.as_slice() else {
            panic!("expected one batch after rescan, got {published:?}");
        };
        assert_change(change, "old.ts", ChangeKind::Changed);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_files_and_descendants_are_not_reported() {
        let directory = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let root = directory.path();
        let target = external.path().join("source.ts");
        fs::write(&target, "outside project").unwrap();
        let mut matcher = IgnoreMatcher::new(root, false).unwrap();

        let file_link = root.join("file-link.ts");
        let dir_link = root.join("dir-link");
        std::os::unix::fs::symlink(&target, &file_link).unwrap();
        std::os::unix::fs::symlink(external.path(), &dir_link).unwrap();
        fs::write(file_link, "linked file").unwrap();
        fs::write(dir_link.join("new.ts"), "linked directory").unwrap();
        let kind = EventKind::Modify(ModifyKind::Any);
        assert!(
            flush(
                root,
                &mut matcher,
                [
                    event(root, "file-link.ts", kind),
                    event(root, "dir-link/new.ts", kind),
                ],
            )
            .is_empty()
        );
    }

    #[test]
    fn nested_directory_changes_are_reported() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::create_dir_all(root.join("src/deep")).unwrap();
        let mut matcher = IgnoreMatcher::new(root, false).unwrap();
        fs::write(root.join("src/deep/file.ts"), "nested").unwrap();
        let published = flush(
            root,
            &mut matcher,
            [event(
                root,
                "src/deep/file.ts",
                EventKind::Create(CreateKind::File),
            )],
        );
        let [change] = published.as_slice() else {
            panic!("expected one nested change batch, got {published:?}");
        };
        assert_change(change, "src/deep/file.ts", ChangeKind::Changed);
    }

    #[test]
    fn moving_in_a_directory_reports_only_included_descendants() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        fs::create_dir(&root).unwrap();
        fs::write(root.join(".gitignore"), "ignored/\n").unwrap();
        let outside = directory.path().join("outside");
        fs::create_dir_all(outside.join("ignored")).unwrap();
        fs::write(outside.join("included.ts"), "").unwrap();
        fs::write(outside.join("ignored/excluded.ts"), "").unwrap();
        let mut matcher = IgnoreMatcher::new(&root, false).unwrap();
        let moved = root.join("lib");

        for _ in 0..2 {
            fs::rename(&outside, &moved).unwrap();
            let published = flush(
                &root,
                &mut matcher,
                [event(
                    &root,
                    "lib",
                    EventKind::Modify(ModifyKind::Name(RenameMode::To)),
                )],
            );
            let [ProjectEvent::Rescan, change] = published.as_slice() else {
                panic!("expected a rescan and included descendants, got {published:?}");
            };
            assert_change(change, "lib/included.ts", ChangeKind::Changed);

            fs::rename(&moved, &outside).unwrap();
            let published = flush(
                &root,
                &mut matcher,
                [event(
                    &root,
                    "lib",
                    EventKind::Modify(ModifyKind::Name(RenameMode::From)),
                )],
            );
            let [ProjectEvent::Rescan, change] = published.as_slice() else {
                panic!("expected a rescan and subtree removal, got {published:?}");
            };
            assert_change(change, "lib", ChangeKind::Removed);
        }
    }

    #[test]
    fn dropping_the_watcher_stops_callbacks() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let matcher = IgnoreMatcher::new(root, false).unwrap();
        let (sender, receiver) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let watcher = ProjectWatcher {
            sender,
            stopped: Arc::clone(&stopped),
        };
        watcher
            .sender
            .send(Message::Event(Err(WatchError::generic("late callback"))))
            .unwrap();
        drop(watcher);

        receive(
            root,
            matcher,
            receiver,
            &stopped,
            Startup::registered(root, Instant::now(), SystemTime::now()),
            None,
            |event| {
                panic!("unexpected callback after drop: {event:?}");
            },
        );
    }

    #[test]
    fn receive_delivers_repeated_batches_during_continuous_events() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let path = root.join("continuous.txt");
        let matcher = IgnoreMatcher::new(root, false).unwrap();
        let startup = Startup::registered(root, Instant::now(), SystemTime::now());
        fs::write(&path, b"contents").unwrap();

        let cadence = Duration::from_millis(50);
        let bound = MAX_LATENCY * 2 + Duration::from_millis(600);
        let (publish, events) = mpsc::channel();
        let published: Vec<_> = thread::scope(|scope| {
            let (send, receiver) = mpsc::channel();
            scope.spawn(move || {
                receive(
                    root,
                    matcher,
                    receiver,
                    &AtomicBool::new(false),
                    startup,
                    None,
                    |event| publish.send(event.unwrap()).unwrap(),
                );
            });

            let start = Instant::now();
            while start.elapsed() < bound {
                let event = Event::new(EventKind::Modify(ModifyKind::Any)).add_path(path.clone());
                send.send(Message::Event(Ok(event))).unwrap();
                thread::sleep(cadence);
            }
            events.try_iter().collect()
        });

        assert!(
            published.len() >= 2,
            "expected repeated batches during the event stream, got {published:?}"
        );
        for change in published {
            assert_change(&change, "continuous.txt", ChangeKind::Changed);
        }
    }
}
