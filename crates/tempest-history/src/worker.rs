use crate::ProjectHistory;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};

const MAX_EXPECTED: usize = 256;

/// Own writes awaiting a matching watcher echo.
#[derive(Default)]
pub struct Expected {
    writes: VecDeque<(PathBuf, [u8; 32])>,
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
