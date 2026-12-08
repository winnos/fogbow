//! Project-scoped history and the background queue used by its write hooks.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use fogbow_history::{
    Capture, EventKind, Expected, ExternalChange, HistoryError, ProjectHistory, Retention, Worker,
};
use fogbow_project::{ChangeKind, ProjectChange, read_bounded};
use fogbow_text::Buffer;
use futures::{channel::oneshot, future::BoxFuture};
use gpui::{Context, Entity, Task};

use crate::{
    foundation::Foundation,
    local_history_vcs::MAX_BYTES as SNAPSHOT_BYTE_LIMIT,
    refactor::{HistoryMark, Origin},
    state::{
        refactor::{EditPlan, FsOp, Target},
        settings::Settings,
    },
    tree::{PackageManifestChanged, ProjectFilesChanged, ProjectTree},
};

const FILE_LIMIT: u64 = 8 * 1024 * 1024;
const DRAIN_LIMIT: Duration = Duration::from_secs(1);
const TRASH_FILE_LIMIT: usize = 1000;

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
    pub(crate) fn new(history: ProjectHistory) -> Self {
        Self(Arc::new(Session {
            history: Arc::new(history),
            queue: Mutex::default(),
        }))
    }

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

    pub(crate) fn run_external(
        &self,
        job: impl FnOnce(&ProjectHistory, &mut Expected) + Send + 'static,
    ) {
        self.enqueue(move |worker| worker.run_external(job));
    }

    pub(crate) fn expect_rename(
        &self,
        from: &Path,
        to: &Path,
        record: bool,
    ) -> Option<SaveCapture> {
        let (from, source) = item_path(self.0.history.root(), from)?;
        let to = item_path(self.0.history.root(), to)?.0;
        let before = record
            .then(|| read_before(&source).ok().flatten())
            .flatten();
        Some(self.on_publication(move |history, expected| {
            expected.expect_rename(&from, &to);
            if record {
                let mut captures = Vec::new();
                if let Some(bytes) = &before {
                    captures.push(Capture::Baseline { path: &from, bytes });
                }
                captures.push(Capture::Renamed {
                    from: &from,
                    to: &to,
                });
                log_result(
                    history
                        .record(EventKind::Rename, None, &captures)
                        .map(|_| ()),
                );
            }
        }))
    }

    pub(crate) fn snapshot_trash(&self, path: &Path) -> Option<SaveCapture> {
        let (relative, absolute) = item_path(self.0.history.root(), path)?;
        // Past the file limit no removal is expected, so the watcher records each deletion.
        let mut files = Vec::new();
        // Files past the byte budget record only their deletion.
        let mut omitted = Vec::new();
        let mut remaining = SNAPSHOT_BYTE_LIMIT;
        for path in trash_files(&absolute)? {
            let Some((relative, absolute)) = file_path(self.0.history.root(), &path) else {
                continue;
            };
            let Ok(metadata) = fs::symlink_metadata(&absolute) else {
                continue;
            };
            if !metadata.is_file() || !ProjectHistory::storable_len(metadata.len()) {
                continue;
            }
            if metadata.len() > remaining {
                omitted.push(relative);
                continue;
            }
            let Some(bytes) = read_before(&absolute).ok().flatten() else {
                continue;
            };
            let len = bytes.len() as u64;
            if len > remaining {
                omitted.push(relative);
                continue;
            }
            remaining -= len;
            files.push((relative, bytes));
        }
        Some(self.on_publication(move |history, expected| {
            expected.expect_removal(&relative);
            let captures: Vec<_> = files
                .iter()
                .flat_map(|(path, bytes)| {
                    [Capture::Baseline { path, bytes }, Capture::Deleted { path }]
                })
                .chain(omitted.iter().map(|path| Capture::Deleted { path }))
                .collect();
            log_result(
                history
                    .record(EventKind::Delete, Some("Move to Trash"), &captures)
                    .map(|_| ()),
            );
            if !omitted.is_empty() {
                let label = format!("Move to Trash ({} files not stored)", omitted.len());
                log_result(
                    history
                        .record(EventKind::Label, Some(&label), &[])
                        .map(|_| ()),
                );
            }
        }))
    }

    pub(crate) fn on_publication(
        &self,
        job: impl FnOnce(&ProjectHistory, &mut Expected) + Send + 'static,
    ) -> SaveCapture {
        let (publish, outcome) = mpsc::channel();
        self.run(move |history, expected| {
            if outcome.recv().is_ok() {
                job(history, expected);
            }
        });
        SaveCapture(publish)
    }

    pub(crate) fn read_before(&self, path: &Path) -> Option<Vec<u8>> {
        let (_, absolute) = file_path(self.0.history.root(), path)?;
        read_before(&absolute).ok().flatten()
    }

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

    pub(crate) fn begin_write_group(
        &self,
        kind: EventKind,
        label: String,
        before: Vec<(PathBuf, Buffer)>,
        renames: Vec<(PathBuf, PathBuf)>,
    ) -> WriteGroup {
        let (publish, published) = mpsc::channel::<PublishedWrite>();
        self.run(move |history, expected| {
            let before: Vec<_> = before
                .into_iter()
                .map(|(path, buffer)| (path, buffer.serialize()))
                .collect();
            let writes: Vec<_> = published.into_iter().collect();
            let mut captures: Vec<_> = before
                .iter()
                .map(|(path, text)| Capture::Content {
                    path,
                    bytes: text.as_bytes(),
                })
                .collect();
            for write in &writes {
                let path = &write.path;
                if let Some(bytes) = &write.before {
                    captures.push(Capture::Content { path, bytes });
                }
                if let Some(bytes) = &write.after {
                    expected.expect(path, bytes);
                    captures.push(Capture::Content { path, bytes });
                }
            }
            captures.extend(
                renames
                    .iter()
                    .map(|(from, to)| Capture::Renamed { from, to }),
            );
            log_result(history.record(kind, Some(&label), &captures).map(|_| ()));
        });
        WriteGroup {
            history: self.history(),
            publish,
        }
    }

    pub(crate) fn prepare_save(&self, path: &Path, buffer: &Buffer) -> Option<SaveCapture> {
        if !ProjectHistory::storable_len(buffer.len_bytes() as u64) {
            return None;
        }
        let (relative, absolute) = file_path(self.0.history.root(), path)?;
        let post = buffer.serialize().into_bytes();
        if !ProjectHistory::storable(&post) {
            return None;
        }
        let before = read_before(&absolute).ok()?;
        let (publish, outcome) = mpsc::channel();
        // Put the expectation ahead of watcher jobs before starting the disk write.
        // A conflicting write drops the ticket and leaves no stale expectation.
        self.run(move |history, expected| {
            if outcome.recv().is_ok() {
                expected.expect(&relative, &post);
                log_result(history.record_save(&relative, before.as_deref(), &post));
            }
        });
        Some(SaveCapture(publish))
    }

    #[cfg(test)]
    pub(crate) fn flush_for_test(&self) {
        let (done, finished) = mpsc::channel();
        self.run_external(move |_, _| done.send(()).unwrap());
        finished
            .recv_timeout(Duration::from_secs(600))
            .expect("history worker stopped or did not drain within 600 s");
    }
}

fn trash_files(path: &Path) -> Option<Vec<PathBuf>> {
    fn collect(path: PathBuf, files: &mut Vec<PathBuf>) -> Option<()> {
        let metadata = fs::symlink_metadata(&path).ok()?;
        if metadata.is_dir() {
            for item in fs::read_dir(path).ok()? {
                collect(item.ok()?.path(), files)?;
            }
        } else if metadata.is_file() {
            if files.len() == TRASH_FILE_LIMIT {
                return None;
            }
            files.push(path);
        }
        Some(())
    }
    let mut files = Vec::new();
    collect(path.to_owned(), &mut files)?;
    Some(files)
}

fn scoped_path(root: &Path, path: &Path, include_dirs: bool) -> Option<(PathBuf, PathBuf)> {
    let parent = path.parent()?.canonicalize().ok()?;
    let relative = parent.strip_prefix(root).ok()?.join(path.file_name()?);
    let absolute = root.join(&relative);
    match fs::symlink_metadata(&absolute) {
        Ok(metadata) if metadata.is_file() || (include_dirs && metadata.is_dir()) => {
            Some((relative, absolute))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some((relative, absolute)),
        _ => None,
    }
}

fn item_path(root: &Path, path: &Path) -> Option<(PathBuf, PathBuf)> {
    scoped_path(root, path, true)
}

struct PublishedWrite {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
}

/// Keeps the worker's place in the queue until the operation's writes have published.
#[derive(Clone)]
pub(crate) struct WriteGroup {
    history: Arc<ProjectHistory>,
    publish: mpsc::Sender<PublishedWrite>,
}

impl WriteGroup {
    pub(crate) fn prepare_write(
        &self,
        path: &Path,
        before: Option<Vec<u8>>,
        bytes: &[u8],
    ) -> Option<impl FnOnce() + use<>> {
        let path = path.strip_prefix(self.history.root()).ok()?.to_owned();
        let after = ProjectHistory::storable_len(bytes.len() as u64).then(|| bytes.to_vec());
        if before.is_none() && after.is_none() {
            return None;
        }
        let write = PublishedWrite {
            path,
            before,
            after,
        };
        let publish = self.publish.clone();
        Some(move || {
            let _ = publish.send(write);
        })
    }
}

pub(crate) struct SaveCapture(mpsc::Sender<()>);

impl SaveCapture {
    pub(crate) fn saved(self) {
        let _ = self.0.send(());
    }
}

fn file_path(root: &Path, path: &Path) -> Option<(PathBuf, PathBuf)> {
    scoped_path(root, path, false)
}

fn read_before(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match read_bounded(path, FILE_LIMIT) {
        Ok(bytes) if ProjectHistory::storable(&bytes) => Ok(Some(bytes)),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn log_result(result: Result<(), HistoryError>) {
    if let Err(error) = result {
        log::warn!("Could not record local history: {error}");
    }
}

impl Foundation {
    pub(crate) fn attach_history_events(
        &mut self,
        project: &Entity<ProjectTree>,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe(project, |this, project, event: &ProjectFilesChanged, cx| {
            if this.project.as_ref() != Some(&project) {
                return;
            }
            this.install_inputs_changed(&event.0, cx);
            if let Some(recorder) = this.history_recorder()
                && this.canonical_file_operation_root.as_deref() == Some(recorder.0.history.root())
            {
                this.record_watcher_history(recorder, event.0.clone());
            }
        })
        .detach();
        cx.subscribe(project, |this, project, _: &PackageManifestChanged, cx| {
            if this.project.as_ref() == Some(&project) {
                this.refresh_install_notice(cx);
            }
        })
        .detach();
    }

    pub(crate) fn record_watcher_history(&self, recorder: Recorder, changes: Arc<[ProjectChange]>) {
        let root = recorder.0.history.root();
        let mut open = HashMap::new();
        if changes.len() <= ProjectHistory::MAX_WATCHER_CONTENT_PATHS {
            for doc in &self.documents.tabs {
                if doc.is_diff() {
                    continue;
                }
                let Some((relative, buffer)) = doc
                    .key()
                    .and_then(|key| key.path().strip_prefix(root).ok())
                    .zip(doc.buffer.as_ref())
                else {
                    continue;
                };
                if !changes.iter().any(|change| {
                    !matches!(change.kind, ChangeKind::Removed) && change.path == relative
                }) {
                    continue;
                }
                let before = (!doc.dirty
                    && ProjectHistory::storable_len(buffer.len_bytes() as u64))
                .then(|| buffer.snapshot());
                open.insert(relative.to_owned(), before);
            }
        }
        recorder.run_external(move |history, expected| {
            let changes: Vec<_> = changes
                .iter()
                .map(|change| ExternalChange {
                    before: open
                        .get(&change.path)
                        .and_then(Option::as_ref)
                        .map(|buffer| buffer.serialize().into_bytes()),
                    path: change.path.clone(),
                    removed: change.kind == ChangeKind::Removed,
                })
                .collect();
            log_result(
                history
                    .record_watcher_changes(&changes, expected)
                    .map(|_| ()),
            );
        });
    }

    pub(crate) fn begin_refactor_history(
        &self,
        plan: &EditPlan,
        origin: &Origin,
    ) -> Option<WriteGroup> {
        let recorder = self.history_recorder()?;
        let root = recorder.0.history.root();
        let files: Vec<_> = plan
            .files
            .iter()
            .filter(|file| !matches!(file.target, Target::Created))
            .filter_map(|file| {
                let path = file.key.path().strip_prefix(root).ok()?;
                ProjectHistory::storable_len(file.before.len_bytes() as u64)
                    .then(|| (path.to_owned(), file.before.snapshot()))
            })
            .collect();
        let renames: Vec<_> = plan
            .ops
            .iter()
            .filter_map(|op| match op {
                FsOp::Rename { from, to } => Some((
                    from.strip_prefix(root).ok()?.to_owned(),
                    to.strip_prefix(root).ok()?.to_owned(),
                )),
                FsOp::Create { .. } | FsOp::Delete { .. } => None,
            })
            .collect();
        let kind = match origin.history {
            HistoryMark::Refactor => EventKind::Refactor,
            HistoryMark::Revert => EventKind::Revert,
        };
        let label = if plan.label.is_empty() {
            &origin.label
        } else {
            &plan.label
        }
        .clone();
        Some(recorder.begin_write_group(kind, label, files, renames))
    }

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

    #[cfg(test)]
    pub(crate) fn flush_local_history_for_test(&mut self, _cx: &mut gpui::TestAppContext) {
        if let Some(recorder) = self.history_recorder() {
            recorder.flush_for_test();
        }
    }
}
