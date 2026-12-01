use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use notify::{Event, EventKind, RecursiveMode, Watcher};
use tempest_process::ProcessError;

use crate::{GitError, path_from_bytes};

const DEBOUNCE: Duration = Duration::from_millis(200);
const MAX_LATENCY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GitChange {
    pub head: bool,
    pub index: bool,
    pub refs: bool,
    pub sequence: bool,
}

enum Message {
    Event(notify::Result<Event>),
    Stop,
}

pub struct GitWatcher {
    sender: Sender<Message>,
    stopped: Arc<AtomicBool>,
}

impl GitWatcher {
    /// Watch Git metadata without launching Git. Callbacks run on a worker thread.
    pub fn new(
        git_dir: &Path,
        on_change: impl FnMut(GitChange) + Send + 'static,
    ) -> Result<Self, GitError> {
        let git_dir = git_dir.canonicalize().map_err(watch_error)?;
        let common_dir = common_directory(&git_dir).map_err(watch_error)?;
        let head = read_head(&git_dir, &common_dir);
        let (sender, receiver) = mpsc::channel();
        let events = sender.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stopped = Arc::clone(&stopped);
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = events.send(Message::Event(event));
        })
        .map_err(|error| watch_error(io::Error::other(error)))?;
        if !git_dir.starts_with(&common_dir) || git_dir == common_dir {
            watcher
                .watch(&git_dir, RecursiveMode::Recursive)
                .map_err(|error| watch_error(io::Error::other(error)))?;
        }
        if git_dir != common_dir {
            watcher
                .watch(&common_dir, RecursiveMode::Recursive)
                .map_err(|error| watch_error(io::Error::other(error)))?;
        }
        thread::Builder::new()
            .name("git-watch".into())
            .spawn(move || {
                tempest_project::set_current_thread_utility_qos();
                let _watcher = watcher;
                receive(
                    receiver,
                    &git_dir,
                    &common_dir,
                    head,
                    &worker_stopped,
                    on_change,
                );
            })
            .map_err(watch_error)?;
        Ok(Self { sender, stopped })
    }
}

impl Drop for GitWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = self.sender.send(Message::Stop);
    }
}

fn watch_error(error: io::Error) -> GitError {
    GitError::Process(ProcessError::Io(error))
}

fn common_directory(git_dir: &Path) -> io::Result<PathBuf> {
    match fs::read(git_dir.join("commondir")) {
        Ok(bytes) => {
            let path = path_from_bytes(trim_line_end(&bytes).to_vec())
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            git_dir.join(path).canonicalize()
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(git_dir.to_owned()),
        Err(error) => Err(error),
    }
}

fn trim_line_end(bytes: &[u8]) -> &[u8] {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    bytes.strip_suffix(b"\r").unwrap_or(bytes)
}

fn read_head(git_dir: &Path, common_dir: &Path) -> Option<Vec<u8>> {
    let head = fs::read(git_dir.join("HEAD")).ok()?;
    let Some(reference) = trim_line_end(&head).strip_prefix(b"ref: ") else {
        return Some(head);
    };
    let path = path_from_bytes(reference.to_vec()).ok()?;
    if !path.starts_with("refs")
        || path
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    let root = if ["refs/bisect", "refs/worktree", "refs/rewritten"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
    {
        git_dir
    } else {
        common_dir
    };
    if let Ok(bytes) = fs::read(root.join(path)) {
        return Some(trim_line_end(&bytes).to_vec());
    }
    let packed = fs::read(common_dir.join("packed-refs")).ok()?;
    packed.split(|&byte| byte == b'\n').find_map(|line| {
        let space = line.iter().position(|&byte| byte == b' ')?;
        (line[space + 1..] == *reference).then(|| line[..space].to_vec())
    })
}

fn receive(
    receiver: Receiver<Message>,
    git_dir: &Path,
    common_dir: &Path,
    mut head: Option<Vec<u8>>,
    stopped: &AtomicBool,
    mut publish: impl FnMut(GitChange),
) {
    let mut change = GitChange::default();
    let mut started = None;
    let mut deadline = None::<Instant>;
    loop {
        let message = match deadline {
            Some(deadline) if deadline <= Instant::now() => Err(RecvTimeoutError::Timeout),
            Some(deadline) => {
                receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            }
            None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match message {
            Ok(Message::Event(event)) => {
                if change.add(event, git_dir, common_dir) {
                    let now = Instant::now();
                    let first = *started.get_or_insert(now);
                    deadline = Some((now + DEBOUNCE).min(first + MAX_LATENCY));
                }
            }
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                if change.head || change.refs {
                    let next_head = read_head(git_dir, common_dir);
                    change.head |= head != next_head;
                    head = next_head;
                }
                let change_to_publish = std::mem::take(&mut change);
                if !stopped.load(Ordering::Acquire) {
                    publish(change_to_publish);
                }
                started = None;
                deadline = None;
            }
        }
    }
}

impl GitChange {
    fn add(&mut self, event: notify::Result<Event>, git_dir: &Path, common_dir: &Path) -> bool {
        let mut next = Self::default();
        match event {
            Ok(event) if matches!(event.kind, EventKind::Access(_)) => return false,
            Ok(event) if !event.need_rescan() => {
                for path in event.paths {
                    if let Ok(path) = path.strip_prefix(git_dir) {
                        next.head |= path == Path::new("HEAD");
                        next.index |= path == Path::new("index");
                        next.sequence |= ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"]
                            .iter()
                            .any(|marker| path == Path::new(marker))
                            || path.starts_with("rebase-merge")
                            || path.starts_with("rebase-apply");
                        next.refs |= ref_path(path);
                    }
                    if let Ok(path) = path.strip_prefix(common_dir) {
                        next.refs |= ref_path(path);
                    }
                }
            }
            // A backend error or dropped events makes every part of the snapshot suspect.
            _ => {
                next = Self {
                    head: true,
                    index: true,
                    refs: true,
                    sequence: true,
                };
            }
        }
        self.head |= next.head;
        self.index |= next.index;
        self.refs |= next.refs;
        self.sequence |= next.sequence;
        next != Self::default()
    }
}

fn ref_path(path: &Path) -> bool {
    path == Path::new("packed-refs")
        || (path.starts_with("refs")
            && path.extension().is_none_or(|extension| extension != "lock"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{discover, test_support::Fixture};

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn repo() -> Fixture {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("file.txt"), "base\n").unwrap();
        fixture.commit_at("initial", 1_700_000_000);
        fixture
    }

    fn event(path: PathBuf) -> notify::Result<Event> {
        Ok(Event::new(EventKind::Any).add_path(path))
    }

    fn change_on(git_dir: &Path, edit: impl FnOnce() -> Vec<PathBuf>) -> GitChange {
        let common_dir = common_directory(git_dir).unwrap();
        let head = read_head(git_dir, &common_dir);
        let (send, receiver) = mpsc::channel();
        for path in edit() {
            send.send(Message::Event(event(path))).unwrap();
        }
        let (publish, events) = mpsc::channel();
        thread::scope(|scope| {
            scope.spawn(|| {
                receive(
                    receiver,
                    git_dir,
                    &common_dir,
                    head,
                    &AtomicBool::new(false),
                    |change| {
                        publish.send(change).unwrap();
                    },
                );
            });
            // Drop the input before leaving the scope, even if the receive times out.
            let first = events.recv_timeout(TIMEOUT);
            let extra = events.recv_timeout(DEBOUNCE * 2);
            drop(send);
            assert_eq!(extra, Err(RecvTimeoutError::Timeout));
            first.unwrap()
        })
    }

    #[test]
    fn a_commit_reports_head_index_and_refs() {
        let fixture = repo();
        let git_dir = discover(&fixture.root).unwrap().git_dir;
        let change = change_on(&git_dir, || {
            fs::write(fixture.root.join("file.txt"), "next\n").unwrap();
            fixture.commit_at("next", 1_700_000_001);
            // Symbolic HEAD stays unchanged on disk. The ref update changes its OID.
            vec![git_dir.join("index"), git_dir.join("refs/heads/main")]
        });
        assert_eq!(
            change,
            GitChange {
                head: true,
                index: true,
                refs: true,
                sequence: false
            }
        );
    }

    #[test]
    fn staging_reports_the_index_only() {
        let fixture = repo();
        let git_dir = discover(&fixture.root).unwrap().git_dir;
        fs::write(fixture.root.join("file.txt"), "staged\n").unwrap();
        fixture.git(&["add", "--", "file.txt"]);
        let mut change = GitChange::default();
        assert!(change.add(event(git_dir.join("index")), &git_dir, &git_dir));
        assert_eq!(
            change,
            GitChange {
                index: true,
                ..GitChange::default()
            }
        );
    }

    #[test]
    fn creating_a_branch_reports_refs() {
        let fixture = repo();
        let git_dir = discover(&fixture.root).unwrap().git_dir;
        let change = change_on(&git_dir, || {
            fixture.git(&["branch", "topic/nested"]);
            vec![git_dir.join("refs/heads/topic/nested")]
        });
        assert_eq!(
            change,
            GitChange {
                refs: true,
                ..GitChange::default()
            }
        );
    }

    #[test]
    fn a_stopped_merge_reports_a_sequence() {
        let fixture = repo();
        fixture.git(&["switch", "-c", "topic"]);
        fs::write(fixture.root.join("file.txt"), "topic\n").unwrap();
        fixture.commit_at("topic", 1_700_000_001);
        fixture.git(&["switch", "main"]);
        fs::write(fixture.root.join("file.txt"), "main\n").unwrap();
        fixture.commit_at("main", 1_700_000_002);
        assert!(!fixture.git_output(&["merge", "topic"]).status.success());
        let git_dir = discover(&fixture.root).unwrap().git_dir;
        let marker = git_dir.join("MERGE_HEAD");
        assert!(marker.is_file());
        let mut change = GitChange::default();
        assert!(change.add(event(marker), &git_dir, &git_dir));
        assert!(change.sequence);
    }

    #[test]
    fn a_burst_of_writes_is_coalesced_into_one_event() {
        let fixture = repo();
        let git_dir = discover(&fixture.root).unwrap().git_dir;
        let change = change_on(&git_dir, || {
            let oid = fixture.git(&["rev-parse", "HEAD"]);
            (0..20)
                .map(|i| {
                    let path = git_dir.join("refs/tags").join(format!("tag-{i}"));
                    fs::write(&path, &oid).unwrap();
                    path
                })
                .collect()
        });
        assert_eq!(
            change,
            GitChange {
                refs: true,
                ..GitChange::default()
            }
        );
    }

    #[test]
    fn dropping_the_watcher_stops_callbacks() {
        let fixture = repo();
        let git_dir = discover(&fixture.root).unwrap().git_dir;
        let head = read_head(&git_dir, &git_dir);
        let (sender, receiver) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let watcher = GitWatcher {
            sender,
            stopped: Arc::clone(&stopped),
        };
        let (publish, events) = mpsc::channel();
        let input = watcher.sender.clone();
        thread::scope(|scope| {
            let root = &git_dir;
            scope.spawn(move || {
                receive(receiver, root, root, head, &stopped, |change| {
                    publish.send(change).unwrap();
                });
            });
            fixture.git(&["branch", "before"]);
            input
                .send(Message::Event(event(git_dir.join("refs/heads/before"))))
                .unwrap();
            let first = events.recv_timeout(TIMEOUT);
            drop(watcher);
            assert!(first.unwrap().refs);
            fixture.git(&["branch", "after"]);
            let _ = input.send(Message::Event(event(git_dir.join("refs/heads/after"))));
            let after = events.recv_timeout(TIMEOUT);
            drop(input); // A failed stop must still let the scoped worker exit.
            assert_eq!(after, Err(RecvTimeoutError::Disconnected));
        });
    }

    #[test]
    fn a_linked_worktree_sees_a_ref_updated_in_the_main_worktree() {
        let fixture = repo();
        let linked = fixture.root.with_file_name("linked");
        fixture.git(&["worktree", "add", "-b", "linked", linked.to_str().unwrap()]);
        let git_dir = discover(&linked).unwrap().git_dir;
        let common_dir = discover(&fixture.root).unwrap().git_dir;
        assert_ne!(git_dir, common_dir);
        let change = change_on(&git_dir, || {
            fixture.git(&["branch", "topic"]);
            vec![common_dir.join("refs/heads/topic")]
        });
        assert_eq!(
            change,
            GitChange {
                refs: true,
                ..GitChange::default()
            }
        );
    }
}
