//! Project-scoped history and the background queue used by its write hooks.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use futures::{channel::oneshot, future::BoxFuture};
use gpui::{Context, Task};
use tempest_history::{
    Capture, EventKind, Expected, HistoryError, ProjectHistory, Retention, Worker,
};

use crate::{foundation::Foundation, state::settings::Settings};

const DRAIN_LIMIT: Duration = Duration::from_secs(1);

pub(crate) fn retention(settings: &Settings) -> Retention {
    Retention {
        max_age_days: settings.local_history_max_age_days,
        max_total_bytes: u64::from(settings.local_history_max_size_mb) * 1024 * 1024,
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    root: PathBuf,
    support: PathBuf,
    retention: Retention,
}

#[derive(Default)]
pub(crate) struct Host {
    scope: Option<Scope>,
    opening: Option<Task<()>>,
    recorder: Option<Recorder>,
    stopped: bool,
}

impl Host {
    fn drain(&mut self) -> Option<BoxFuture<'static, ()>> {
        self.opening = None;
        let recorder = self.recorder.take()?;
        let worker = {
            let mut queue = recorder.0.queue.lock().unwrap();
            queue.closed = true;
            queue.worker.take()?
        };
        let (finished, wait) = oneshot::channel();
        std::thread::spawn(move || {
            worker.drain(DRAIN_LIMIT);
            let _ = finished.send(());
        });
        Some(Box::pin(async move {
            let _ = wait.await;
        }))
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        drop(self.drain());
    }
}

#[derive(Default)]
struct Queue {
    worker: Option<Worker>,
    closed: bool,
}

struct Session {
    history: Arc<ProjectHistory>,
    queue: Mutex<Queue>,
}

#[derive(Clone)]
pub(crate) struct Recorder(Arc<Session>);

impl Recorder {
    fn new(history: ProjectHistory) -> Self {
        Self(Arc::new(Session {
            history: Arc::new(history),
            queue: Mutex::default(),
        }))
    }

    #[allow(dead_code)] // History and Git views query the project handle.
    pub(crate) fn history(&self) -> Arc<ProjectHistory> {
        self.0.history.clone()
    }

    fn enqueue(&self, submit: impl FnOnce(&Worker)) {
        let mut queue = self.0.queue.lock().unwrap();
        if !queue.closed {
            let worker = queue
                .worker
                .get_or_insert_with(|| Worker::spawn(self.0.history.clone()));
            submit(worker);
        }
    }

    pub(crate) fn run(&self, job: impl FnOnce(&ProjectHistory, &mut Expected) + Send + 'static) {
        self.enqueue(move |worker| worker.run(job));
    }

    #[allow(dead_code)] // Watcher hooks use the lower-priority queue.
    pub(crate) fn run_external(
        &self,
        job: impl FnOnce(&ProjectHistory, &mut Expected) + Send + 'static,
    ) {
        self.enqueue(move |worker| worker.run_external(job));
    }

    #[allow(dead_code)] // Refactoring, labels and reverts queue groups through this hook.
    pub(crate) fn record(
        &self,
        kind: EventKind,
        label: Option<String>,
        files: Vec<(PathBuf, Vec<u8>)>,
    ) {
        let label_only = files.is_empty();
        self.run(move |history, _| {
            let files: Vec<_> = files
                .into_iter()
                .filter_map(|(path, bytes)| {
                    let (relative, _) = file_path(history.root(), &path)?;
                    Some((relative, bytes))
                })
                .collect();
            if label_only || !files.is_empty() {
                let captures: Vec<_> = files
                    .iter()
                    .map(|(path, bytes)| Capture::Content { path, bytes })
                    .collect();
                log_result(
                    history
                        .record(kind, label.as_deref(), &captures)
                        .map(|_| ()),
                );
            }
        });
    }
}

fn file_path(root: &Path, path: &Path) -> Option<(PathBuf, PathBuf)> {
    let parent = path.parent()?.canonicalize().ok()?;
    let relative = parent.strip_prefix(root).ok()?.join(path.file_name()?);
    let absolute = root.join(&relative);
    match fs::symlink_metadata(&absolute) {
        Ok(metadata) if metadata.is_file() => Some((relative, absolute)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some((relative, absolute)),
        _ => None,
    }
}

fn log_result(result: Result<(), HistoryError>) {
    if let Err(error) = result {
        log::warn!("Could not record local history: {error}");
    }
}

impl Foundation {
    pub(crate) fn sync_local_history(&mut self, cx: &mut Context<Self>) {
        if self.diff.local_history.stopped {
            return;
        }
        let retention = retention(&self.settings);
        self.sync_git_history_retention(retention, cx);
        let scope = self
            .canonical_file_operation_root
            .as_ref()
            .zip(self.git.trust_directory())
            .map(|(root, support)| Scope {
                root: root.clone(),
                support: support.to_owned(),
                retention,
            });
        let host = &mut self.diff.local_history;
        if host.scope == scope {
            return;
        }
        drop(host.drain());
        host.scope = scope;
        let Some(Scope {
            root,
            support,
            retention,
        }) = host.scope.clone()
        else {
            return;
        };
        let open = cx
            .background_executor()
            .spawn(async move { ProjectHistory::open(&support, &root, retention) });
        host.opening = Some(cx.spawn(async move |this, cx| {
            let result = open.await;
            let _ = this.update(cx, |this, cx| {
                let host = &mut this.diff.local_history;
                host.opening = None;
                match result {
                    Ok(history) => host.recorder = Some(Recorder::new(history)),
                    Err(error) => log::warn!("Could not open local history: {error}"),
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn history_recorder(&self) -> Option<Recorder> {
        self.diff.local_history.recorder.clone()
    }

    pub(crate) fn shutdown_local_history(&mut self) -> Option<BoxFuture<'static, ()>> {
        let host = &mut self.diff.local_history;
        host.stopped = true;
        host.drain()
    }
}
