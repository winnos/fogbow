use crate::{HistoryError, ProjectHistory, events::checked_path, store::MAX_FILE_BYTES};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};
use tempest_project::read_bounded;

const MAX_EXPECTED: usize = 256;

/// Own writes awaiting a matching watcher echo.
#[derive(Default)]
pub struct Expected {
    writes: VecDeque<(PathBuf, [u8; 32])>,
    renames: VecDeque<(PathBuf, PathBuf)>,
    removals: VecDeque<PathBuf>,
}

impl Expected {
    pub fn expect(&mut self, path: &Path, bytes: &[u8]) {
        if let Some(position) = self.writes.iter().position(|(pending, _)| pending == path) {
            self.writes.remove(position);
        } else if self.writes.len() == MAX_EXPECTED {
            self.writes.pop_front();
        }
        self.writes
            .push_back((path.to_owned(), Sha256::digest(bytes).into()));
    }

    fn consume(&mut self, path: &Path, object: &[u8; 32]) -> bool {
        let matching = self
            .writes
            .iter()
            .position(|(pending, hash)| pending == path && hash == object);
        matching
            .and_then(|position| self.writes.remove(position))
            .is_some()
    }

    pub fn expect_rename(&mut self, from: &Path, to: &Path) {
        if self.renames.len() == MAX_EXPECTED {
            self.renames.pop_front();
        }
        self.renames.push_back((from.to_owned(), to.to_owned()));
    }

    pub fn expect_removal(&mut self, path: &Path) {
        if self.removals.len() == MAX_EXPECTED {
            self.removals.pop_front();
        }
        self.removals.push_back(path.to_owned());
    }

    fn renames_in(&mut self, changes: &[ExternalChange]) -> Vec<(PathBuf, PathBuf)> {
        let mut matched = Vec::new();
        self.renames.retain(|(from, to)| {
            let paired = changes
                .iter()
                .any(|change| change.removed && change.path == *from)
                && changes
                    .iter()
                    .any(|change| !change.removed && change.path.starts_with(to));
            if paired {
                matched.push((from.clone(), to.clone()));
            }
            !paired
        });
        matched
    }

    fn removals_in(&mut self, changes: &[ExternalChange]) -> Vec<PathBuf> {
        let mut matched = Vec::new();
        self.removals.retain(|pending| {
            let removed = changes
                .iter()
                .any(|change| change.removed && change.path.starts_with(pending));
            if removed {
                matched.push(pending.clone());
            }
            !removed
        });
        matched
    }
}

type Job = Box<dyn FnOnce(&ProjectHistory, &mut Expected) + Send>;

#[derive(Default)]
struct Jobs {
    writes: VecDeque<Job>,
    external: VecDeque<Job>,
    closed: bool,
    finished: bool,
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<Jobs>,
    ready: Condvar,
}

impl Queue {
    fn next(&self) -> Option<Job> {
        let jobs = self.jobs.lock().expect("history queue lock");
        let mut jobs = self
            .ready
            .wait_while(jobs, |jobs| {
                jobs.writes.is_empty() && jobs.external.is_empty() && !jobs.closed
            })
            .expect("history queue lock");
        jobs.writes
            .pop_front()
            .or_else(|| jobs.external.pop_front())
    }
}

/// Serializes history writes, serving saves before queued watcher batches.
pub struct Worker {
    queue: Arc<Queue>,
}

impl Worker {
    pub fn spawn(history: Arc<ProjectHistory>) -> Self {
        let queue = Arc::new(Queue::default());
        let background = Arc::clone(&queue);
        thread::Builder::new()
            .name("tempest-history".into())
            .spawn(move || {
                let mut expected = Expected::default();
                while let Some(job) = background.next() {
                    job(&history, &mut expected);
                }
                background.jobs.lock().expect("history queue lock").finished = true;
                background.ready.notify_one();
            })
            .expect("spawn history worker");
        Self { queue }
    }

    /// Queue a write, in FIFO order with other writes.
    pub fn run(&self, job: impl FnOnce(&ProjectHistory, &mut Expected) + Send + 'static) {
        self.queue
            .jobs
            .lock()
            .expect("history queue lock")
            .writes
            .push_back(Box::new(job));
        self.queue.ready.notify_one();
    }

    /// Queue a watcher batch behind pending writes, in FIFO order with other watcher batches.
    pub fn run_external(&self, job: impl FnOnce(&ProjectHistory, &mut Expected) + Send + 'static) {
        self.queue
            .jobs
            .lock()
            .expect("history queue lock")
            .external
            .push_back(Box::new(job));
        self.queue.ready.notify_one();
    }

    /// Wait up to the limit. The thread keeps finishing queued work after a timeout.
    pub fn drain(self, limit: Duration) -> bool {
        self.close();
        let jobs = self.queue.jobs.lock().expect("history queue lock");
        let (jobs, _) = self
            .queue
            .ready
            .wait_timeout_while(jobs, limit, |jobs| !jobs.finished)
            .expect("history queue lock");
        jobs.finished
    }

    fn close(&self) {
        self.queue.jobs.lock().expect("history queue lock").closed = true;
        self.queue.ready.notify_one();
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.close();
    }
}

pub struct ExternalChange {
    pub path: PathBuf,
    pub removed: bool,
    pub before: Option<Vec<u8>>,
}

pub(crate) enum Observation<'a> {
    PathOnly(&'a Path),
    Changed {
        path: &'a Path,
        before: Option<&'a [u8]>,
        bytes: Vec<u8>,
        object: String,
    },
    Removed(&'a Path),
}

impl ProjectHistory {
    pub const MAX_WATCHER_CONTENT_PATHS: usize = 500;

    pub fn record_external(
        &self,
        changes: &[ExternalChange],
        expected: &mut Expected,
    ) -> Result<Option<u64>, HistoryError> {
        self.observe_external(changes, expected, None, read_bounded)
    }

    /// Capture watcher content only for open files or paths with a prior revision.
    /// Large batches retain paths without creating new content revisions.
    pub fn record_watcher_changes(
        &self,
        changes: &[ExternalChange],
        expected: &mut Expected,
        is_open: impl Fn(&Path) -> bool,
    ) -> Result<Option<u64>, HistoryError> {
        self.observe_external(changes, expected, Some(&is_open), read_bounded)
    }

    fn observe_external(
        &self,
        changes: &[ExternalChange],
        expected: &mut Expected,
        is_open: Option<&dyn Fn(&Path) -> bool>,
        read: impl Fn(&Path, u64) -> io::Result<Vec<u8>>,
    ) -> Result<Option<u64>, HistoryError> {
        let bulk = is_open.is_some() && changes.len() > Self::MAX_WATCHER_CONTENT_PATHS;
        let renames = expected.renames_in(changes);
        let removals = expected.removals_in(changes);
        let mut historical_renames = None;
        let mut observed = Vec::new();
        for change in changes {
            let path = change.path.as_path();
            checked_path(path)?;
            if renames
                .iter()
                .any(|(from, to)| path.starts_with(if change.removed { from } else { to }))
            {
                continue;
            }
            if change.removed {
                if !removals.iter().any(|removed| path.starts_with(removed)) {
                    observed.push(Observation::Removed(path));
                }
                continue;
            }
            let Some(absolute) = external_file(self.root(), path) else {
                continue;
            };
            let previous = if is_open.is_some() && !bulk {
                self.watcher_revision(path, &mut historical_renames)?
            } else {
                None
            };
            let path_only =
                is_open.is_some_and(|is_open| bulk || (previous.is_none() && !is_open(path)));
            let has_expected_write = expected.writes.iter().any(|(pending, _)| pending == path);
            if path_only && !has_expected_write {
                observed.push(Observation::PathOnly(path));
                continue;
            }
            if let Ok(bytes) = read(&absolute, MAX_FILE_BYTES)
                && ProjectHistory::storable(&bytes)
            {
                let object = Sha256::digest(&bytes);
                if !expected.consume(path, &object.into()) {
                    let object = format!("{object:x}");
                    if previous.as_deref() == Some(object.as_str()) {
                        continue;
                    }
                    observed.push(if path_only {
                        Observation::PathOnly(path)
                    } else {
                        Observation::Changed {
                            path,
                            before: change.before.as_deref().filter(|_| previous.is_none()),
                            bytes,
                            object,
                        }
                    });
                }
            }
        }
        self.record_observed(&observed)
    }
}

fn external_file(root: &Path, relative: &Path) -> Option<PathBuf> {
    let parent = root.join(relative.parent()?).canonicalize().ok()?;
    if !parent.starts_with(root) {
        return None;
    }
    let path = parent.join(relative.file_name()?);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || !ProjectHistory::storable_len(metadata.len()) {
        return None;
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn an_oversized_sparse_file_never_reaches_the_reader() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        fs::File::create(root.join("large.ts"))
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        fs::write(root.join("small.ts"), b"small").unwrap();
        let reads = Cell::new(0);
        let read = |path: &Path, limit| {
            reads.set(reads.get() + 1);
            read_bounded(path, limit)
        };

        let support = tempfile::tempdir().unwrap();
        let history =
            ProjectHistory::open(support.path(), &root, crate::Retention::default()).unwrap();
        let changes = ["large.ts", "small.ts"].map(|path| ExternalChange {
            path: path.into(),
            removed: false,
            before: None,
        });
        history
            .observe_external(&changes, &mut Expected::default(), None, read)
            .unwrap();
        assert_eq!(reads.get(), 1);
        let events = history.events().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].path.as_deref(), Some(Path::new("small.ts")));
        assert_eq!(
            history
                .content(events[0].object.as_deref().unwrap(), events[0].len)
                .unwrap(),
            b"small"
        );
    }

    #[test]
    fn a_bulk_batch_with_open_paths_never_reads_file_contents() {
        let directory = tempfile::tempdir().unwrap();
        let support = tempfile::tempdir().unwrap();
        let history = ProjectHistory::open(
            support.path(),
            directory.path(),
            crate::Retention::default(),
        )
        .unwrap();
        let changes: Vec<_> = (0..5000)
            .map(|index| {
                let path = PathBuf::from(format!("{index}.txt"));
                fs::write(directory.path().join(&path), b"changed").unwrap();
                ExternalChange {
                    path,
                    removed: false,
                    before: None,
                }
            })
            .collect();
        let reads = Cell::new(0);
        history
            .observe_external(
                &changes,
                &mut Expected::default(),
                Some(&|_| true),
                |path, limit| {
                    reads.set(reads.get() + 1);
                    read_bounded(path, limit)
                },
            )
            .unwrap();
        assert_eq!(reads.get(), 0);
        assert_eq!(history.events().unwrap().len(), 5000);
    }
}
