//! Background Git operations for the attached project.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    error::Error,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use futures::{
    FutureExt, StreamExt,
    channel::{mpsc as events, oneshot},
    future::{BoxFuture, Either, Shared, join, select},
};
use gpui::{Context, Div, InteractiveElement as _, Stateful, Task};
use tempest_git::{
    Cancel, Entry, GitError, GitWatcher, Progress, Repository, Revision, Sequence, discover,
};
use tempest_history::{HistoryStore, Retention};
use tempest_project::{ProjectWatcher, TrustStore};

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dialog::Dialog,
        git::{GitState, Off, Ready, Repo},
        git_markers::{Base, classify},
    },
};

const REFRESH_DEBOUNCE: Duration = Duration::from_millis(200);
// Give the Git metadata and project watchers time to deliver their own debounced batch.
const AFTER_WRITE: Duration = Duration::from_millis(250);
const INDEX_BUSY: &str = "Another Git command is using the repository — try again";
const MARKER_DEBOUNCE: Duration = Duration::from_millis(120);
const GIT_READ_EXIT_LIMIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) state: GitState,
    pub(crate) session: Option<GitSession>,
    event_task: Option<Task<()>>,
    active: Option<u64>,
    next_job: u64,
    trust_directory: Option<PathBuf>,
    opening_task: Option<Task<()>>,
    pending_trust_prompt: Option<PathBuf>,
    pub(crate) status_generation: u64,
    pub(crate) scope_paths: RefCell<Option<(u64, Arc<HashSet<PathBuf>>)>>,
    pub(crate) untracked_count: usize,
    conflicts: bool,
    pub(crate) marker_epoch: u64,
    marker_task: Option<Task<()>>,
    marker_timer: Option<Task<()>>,
    pub(crate) marker_root: Option<PathBuf>,
    pub(crate) marker_press: Option<crate::editor::changes::MarkerPress>,
    pub(crate) marker_selection:
        Option<(crate::state::documents::DocumentId, std::ops::Range<usize>)>,
    pub(crate) perf_marker_document: Option<crate::state::documents::DocumentId>,
    #[cfg(test)]
    pub(crate) watch_native: bool,
    history_refresh: Option<(Retention, Task<()>)>,
    pub(crate) window: crate::state::git_window::GitWindow,
    pub(crate) log: crate::git_log::Host,
    pub(crate) history: crate::git_history::Host,
    pub(crate) stash: crate::stash_view::Host,
    #[cfg(test)]
    pub(crate) before_blame: Option<Box<dyn FnOnce() + Send>>,
}

type Callback = Box<dyn FnOnce(&mut Foundation, &mut Context<Foundation>) + Send>;

impl Host {
    pub(crate) fn has_conflicts(&self) -> bool {
        matches!(self.state.repo, Repo::Ready(_)) && self.conflicts
    }

    pub(crate) fn trust_directory(&self) -> Option<&Path> {
        self.trust_directory.as_deref()
    }

    pub(crate) fn history(&self, retention: Retention) -> Option<Arc<HistoryStore>> {
        let session = self.session.as_ref()?;
        (session.retention == retention).then(|| session.history.clone())
    }
}
type Job = Box<dyn FnOnce(&Repository, &mut dyn FnMut(Progress), &Cancel) -> Done + Send>;
type ProgressBatch = Arc<Mutex<Vec<Progress>>>;

struct Done {
    error: Option<String>,
    callback: Callback,
}

struct Write {
    id: u64,
    title: String,
    cancellable: bool,
    job: Job,
}

enum Command {
    Write(Write),
    Refresh,
    Stop,
    #[cfg(test)]
    Drain(Sender<()>),
}

enum Event {
    Started(u64, String, bool),
    Progress(ProgressBatch),
    Finished(Result<Ready, GitError>, Done),
    Status(Result<Ready, GitError>),
}

#[derive(Default)]
struct Control {
    stopped: bool,
    running: Option<(u64, Cancel)>,
    outstanding: usize,
}

#[derive(Clone)]
struct Refresh {
    commands: Sender<Command>,
    queued: Arc<AtomicBool>,
}

impl Refresh {
    fn request(&self) {
        if !self.queued.swap(true, Ordering::AcqRel) {
            let _ = self.commands.send(Command::Refresh);
        }
    }
}

#[derive(Default)]
struct Reads {
    next_id: u64,
    handles: HashMap<u64, Cancel>,
    drained: Option<oneshot::Sender<()>>,
}

struct ReadGuard {
    reads: Arc<Mutex<Reads>>,
    id: u64,
}

impl Drop for ReadGuard {
    fn drop(&mut self) {
        let mut reads = self.reads.lock().unwrap();
        reads.handles.remove(&self.id);
        if reads.handles.is_empty()
            && let Some(drained) = reads.drained.take()
        {
            let _ = drained.send(());
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadOutcome<T> {
    Done(T),
    Dropped,
    Cancelled,
}

pub(crate) struct GitSession {
    pub(crate) repo: Arc<Repository>,
    pub(crate) history: Arc<HistoryStore>,
    refresh: Refresh,
    control: Arc<Mutex<Control>>,
    snapshot_cancel: Cancel,
    writes_finished: Arc<AtomicU64>,
    exited: Shared<oneshot::Receiver<()>>,
    reads: Arc<Mutex<Reads>>,
    _watchers: Option<(GitWatcher, ProjectWatcher)>,
    #[cfg(test)]
    pub(crate) watch_ready: Receiver<()>,
    #[cfg(test)]
    pub(crate) snapshots: Receiver<()>,
    retention: Retention,
}

pub(crate) struct Started {
    session: GitSession,
    receiver: events::UnboundedReceiver<Event>,
}

impl GitSession {
    #[cfg(test)]
    pub(crate) fn start(
        repo: Repository,
        git_dir: &Path,
        app_support: &Path,
        watch_native: bool,
    ) -> Result<Started, Off> {
        Self::start_with_retention(
            repo,
            git_dir,
            app_support,
            watch_native,
            Retention::default(),
        )
    }

    fn start_with_retention(
        repo: Repository,
        git_dir: &Path,
        app_support: &Path,
        watch_native: bool,
        retention: Retention,
    ) -> Result<Started, Off> {
        let repo = Arc::new(repo);
        let history = HistoryStore::open(app_support, retention)
            .map(Arc::new)
            .map_err(|error| Off::Failed(error.to_string()))?;
        let (commands, queue) = mpsc::channel();
        let (publish, receiver) = events::unbounded();
        let control = Arc::new(Mutex::new(Control::default()));
        let snapshot_cancel = Cancel::new();
        let writes_finished = Arc::new(AtomicU64::new(0));
        let refresh = Refresh {
            commands,
            queued: Arc::new(AtomicBool::new(false)),
        };
        #[cfg(test)]
        let (ready, watch_ready) = mpsc::channel();
        let watchers = if watch_native {
            let git_refresh = refresh.clone();
            let git_watcher = GitWatcher::new(git_dir, move |_| git_refresh.request())?;
            let project_refresh = refresh.clone();
            let project_watcher = ProjectWatcher::new(repo.worktree(), move |event| {
                match event {
                    Ok(_event) => {
                        project_refresh.request();
                        #[cfg(test)]
                        if matches!(_event, tempest_project::ProjectEvent::Changes(changes) if changes.is_empty()) {
                            let _ = ready.send(());
                        }
                    }
                    Err(error) => log::warn!("Could not watch the Git worktree: {error}"),
                }
            })
            .map_err(|error| Off::Failed(error.to_string()))?;
            Some((git_watcher, project_watcher))
        } else {
            #[cfg(test)]
            let _ = ready.send(());
            None
        };

        #[cfg(test)]
        let (snapshot_probe, snapshots) = mpsc::channel();
        let worker = Worker {
            repo: Arc::clone(&repo),
            refresh_queued: Arc::clone(&refresh.queued),
            control: Arc::clone(&control),
            snapshot_cancel: snapshot_cancel.clone(),
            writes_finished: Arc::clone(&writes_finished),
            publish,
            #[cfg(test)]
            snapshot_probe,
        };
        let (exit, exited) = oneshot::channel();
        thread::Builder::new()
            .name("git-write".into())
            .spawn(move || {
                tempest_project::set_current_thread_utility_qos();
                worker.run(queue);
                let _ = exit.send(());
            })
            .map_err(|error| Off::Failed(error.to_string()))?;
        Ok(Started {
            session: Self {
                repo,
                history,
                refresh,
                control,
                snapshot_cancel,
                writes_finished,
                exited: exited.shared(),
                reads: Default::default(),
                _watchers: watchers,
                #[cfg(test)]
                watch_ready,
                #[cfg(test)]
                snapshots,
                retention,
            },
            receiver,
        })
    }

    #[cfg(test)]
    pub(crate) fn worker_exit(&self) -> Shared<oneshot::Receiver<()>> {
        self.exited.clone()
    }

    #[cfg(test)]
    pub(crate) fn drain(&self) {
        let (send, done) = mpsc::channel();
        self.refresh.commands.send(Command::Drain(send)).unwrap();
        done.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}

impl Drop for GitSession {
    fn drop(&mut self) {
        self.snapshot_cancel.cancel();
        let running = {
            let mut control = self.control.lock().unwrap();
            control.stopped = true;
            control.running.take()
        };
        if let Some((_, cancel)) = running {
            cancel.cancel();
        }
        for cancel in self.reads.lock().unwrap().handles.values() {
            cancel.cancel();
        }
        let _ = self.refresh.commands.send(Command::Stop);
    }
}

struct Worker {
    repo: Arc<Repository>,
    refresh_queued: Arc<AtomicBool>,
    control: Arc<Mutex<Control>>,
    snapshot_cancel: Cancel,
    writes_finished: Arc<AtomicU64>,
    publish: events::UnboundedSender<Event>,
    #[cfg(test)]
    snapshot_probe: Sender<()>,
}

impl Worker {
    fn run(self, queue: Receiver<Command>) {
        let mut deferred = VecDeque::new();
        let mut done = None;
        let mut refresh_at = Some(Instant::now());
        while !self.control.lock().unwrap().stopped {
            if refresh_at.is_some_and(|at| at <= Instant::now()) {
                let event = match done.take() {
                    Some(done) => Event::Finished(self.snapshot(), done),
                    None => Event::Status(self.snapshot()),
                };
                let _ = self.publish.unbounded_send(event);
                #[cfg(test)]
                let _ = self.snapshot_probe.send(());
                refresh_at = None;
                continue;
            }
            let ready = done.is_none().then(|| deferred.pop_front()).flatten();
            let command = ready.map_or_else(
                || match refresh_at {
                    Some(at) => queue.recv_timeout(at.saturating_duration_since(Instant::now())),
                    None => queue.recv().map_err(|_| RecvTimeoutError::Disconnected),
                },
                Ok,
            );
            match command {
                Ok(Command::Write(write)) if done.is_none() => {
                    done = self.write(write);
                    refresh_at = Some(Instant::now() + AFTER_WRITE);
                }
                Ok(Command::Refresh) => {
                    self.refresh_queued.store(false, Ordering::Release);
                    refresh_at.get_or_insert_with(|| Instant::now() + REFRESH_DEBOUNCE);
                }
                #[cfg(test)]
                Ok(Command::Drain(send)) if done.is_none() => {
                    if refresh_at.is_some() {
                        refresh_at = Some(Instant::now());
                        deferred.push_front(Command::Drain(send));
                    } else {
                        let _ = send.send(());
                    }
                }
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(command) => deferred.push_back(command),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn snapshot(&self) -> Result<Ready, GitError> {
        let status = {
            let _span = crate::measurement::WorkSpan::new("git.status");
            self.repo.status_cancellable(&self.snapshot_cancel)?
        };
        let sequence = match self.repo.sequence_cancellable(&self.snapshot_cancel) {
            Ok(sequence) => sequence,
            Err(error @ (GitError::Untrusted | GitError::UntrustedWorktree(_))) => {
                return Err(error);
            }
            Err(_) => Sequence::Unreadable,
        };
        Ok(Ready {
            worktree: self.repo.worktree().to_owned(),
            head: status.head,
            entries: status.entries,
            sequence,
        })
    }

    fn write(&self, write: Write) -> Option<Done> {
        let cancel = Cancel::new();
        {
            let mut control = self.control.lock().unwrap();
            if control.stopped {
                return None;
            }
            control.running = Some((write.id, cancel.clone()));
        }
        let _ =
            self.publish
                .unbounded_send(Event::Started(write.id, write.title, write.cancellable));
        let progress = ProgressBatch::default();
        let done = (write.job)(
            &self.repo,
            &mut |event| {
                let mut batch = progress.lock().unwrap();
                let first = batch.is_empty();
                batch.retain(|previous| remote(previous) != remote(&event));
                batch.push(event);
                if first {
                    let _ = self
                        .publish
                        .unbounded_send(Event::Progress(Arc::clone(&progress)));
                }
            },
            &cancel,
        );
        self.writes_finished.fetch_add(1, Ordering::Release);
        let mut control = self.control.lock().unwrap();
        control.running = None;
        control.outstanding -= 1;
        Some(done)
    }
}

fn remote(event: &Progress) -> &str {
    match event {
        Progress::Phase { remote, .. } | Progress::Message { remote, .. } => remote,
    }
}

fn write_error(error: &(dyn Error + 'static)) -> String {
    let mut source = Some(error);
    while let Some(error) = source {
        match error.downcast_ref::<GitError>() {
            Some(GitError::Locked { path }) if path.ends_with("index.lock") => {
                return INDEX_BUSY.into();
            }
            Some(GitError::Failed { stderr, .. })
                if stderr.lines().any(|line| {
                    line.contains("Unable to create")
                        && line.contains("index.lock")
                        && line.contains("File exists")
                }) =>
            {
                return INDEX_BUSY.into();
            }
            _ => source = error.source(),
        }
    }
    error.to_string()
}

impl Foundation {
    pub(crate) fn reset_git_project(&mut self) {
        self.git = Host::default();
        self.merge = Default::default();
        self.diff = Default::default();
        if self
            .dialog
            .as_ref()
            .is_some_and(Dialog::is_repository_trust)
        {
            self.replace_dialog(None);
        }
        for doc in &mut self.documents.tabs {
            doc.annotate = Default::default();
        }
    }

    pub(crate) fn begin_git_trust(&mut self, directory: PathBuf) {
        self.reset_git_project();
        self.git.trust_directory = Some(directory);
    }

    pub(crate) fn detect_repository(&mut self, cx: &mut Context<Self>) {
        self.git.state.repo = Repo::Off(Off::Untrusted);
        if self.server_trust() != Some(true) {
            return;
        }
        let (Some(root), Some(directory)) =
            (self.project_root.clone(), self.git.trust_directory.clone())
        else {
            return;
        };
        let Some(found) = discover(&root) else {
            self.git.state.repo = Repo::Off(Off::NoRepository);
            return;
        };
        self.git.marker_root = Some(found.worktree.clone());
        self.git.state.repo = Repo::Opening;
        let path_env = self.lsp_environment.path.clone();
        let retention = crate::local_history::retention(&self.settings);
        #[cfg(test)]
        let watch_native = self.git.watch_native;
        // Integration tests link the regular library build.
        #[cfg(not(test))]
        let watch_native = !cx.is_test();
        let task = cx.background_executor().spawn(async move {
            let git_dir = found.git_dir.clone();
            let trust = TrustStore::load(&directory);
            let repo = Repository::open(found, &root, &trust, &path_env)?;
            GitSession::start_with_retention(repo, &git_dir, &directory, watch_native, retention)
        });
        self.git.opening_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(started) => this.install_git_session(started, cx),
                    Err(error) => {
                        if let Off::UntrustedWorktree(path) = &error {
                            this.git.pending_trust_prompt = Some(path.clone());
                        }
                        this.git.state.repo = Repo::Off(error);
                        this.show_pending_git_trust(cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn show_pending_git_trust(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_none()
            && self.save_batch.is_none()
            && !self.quit_started
            && let Some(path) = self.git.pending_trust_prompt.take()
        {
            self.clear_menu(cx);
            self.tooltips.hide_on_input();
            self.replace_dialog(Some(Dialog::trust_repository(path.display().to_string())));
        }
    }

    pub(crate) fn answer_repository_trust(&mut self, trust: bool, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        if !dialog.is_repository_trust() || dialog.busy {
            return;
        }
        let (Repo::Off(Off::UntrustedWorktree(path)), Some(directory)) =
            (&self.git.state.repo, &self.git.trust_directory)
        else {
            return;
        };
        if !trust {
            self.replace_dialog(None);
            cx.notify();
            return;
        }
        dialog.busy = true;
        let path = path.clone();
        let directory = directory.clone();
        let save = cx
            .background_executor()
            .spawn(async move { TrustStore::load(directory).trust(path) });
        self.git.opening_task = Some(cx.spawn(async move |this, cx| {
            let result = save.await;
            let _ = this.update(cx, |this, cx| {
                this.replace_dialog(result.as_ref().err().map(|error| {
                    Dialog::notice("Could not trust repository".into(), error.to_string())
                }));
                if result.is_ok() {
                    this.detect_repository(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn install_git_session(&mut self, started: Started, cx: &mut Context<Self>) {
        let Started {
            session,
            mut receiver,
        } = started;
        self.git.state = GitState::default();
        self.git.state.repo = Repo::Opening;
        self.git.log = Default::default();
        self.git.history = Default::default();
        self.git.window.close_history();
        self.git.marker_root = Some(session.repo.worktree().to_owned());
        self.git.session = Some(session);
        self.git.event_task = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = receiver.next().await {
                if this
                    .update(cx, |this, cx| this.apply_git_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn test_apply_git_status(&mut self, ready: Ready, cx: &mut Context<Self>) {
        self.apply_git_event(Event::Status(Ok(ready)), cx);
    }

    fn apply_git_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Started(id, title, cancellable) => {
                self.git.active = Some(id);
                self.git.state.start_write(title, cancellable);
            }
            Event::Progress(progress) => {
                let batch = std::mem::take(&mut *progress.lock().unwrap());
                for event in batch {
                    self.git.state.progress(event);
                }
            }
            Event::Finished(snapshot, done) => {
                self.git.active = None;
                self.git.state.write_finished();
                self.git.state.result_line = done.error;
                self.apply_git_snapshot(snapshot);
                (done.callback)(self, cx);
                self.sync_commit_after_write(cx);
                self.refresh_merge_views(cx);
                self.git.marker_epoch += 1;
                self.sync_git_markers(cx);
                self.sync_git_log(true, cx);
                self.load_stashes(cx);
                self.sync_annotations(cx);
            }
            Event::Status(snapshot) => {
                let changed = self.apply_git_snapshot(snapshot);
                self.refresh_merge_views(cx);
                self.git.marker_epoch += 1;
                self.sync_git_markers(cx);
                self.sync_git_log(false, cx);
                self.load_stashes(cx);
                self.sync_annotations(cx);
                if !changed && !self.documents.active().is_some_and(|doc| doc.is_diff()) {
                    return;
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn apply_git_snapshot(&mut self, snapshot: Result<Ready, GitError>) -> bool {
        let repo = match snapshot {
            Ok(ready) => Repo::Ready(ready),
            Err(error) => {
                if matches!(error, GitError::Untrusted | GitError::UntrustedWorktree(_)) {
                    self.git.session = None;
                }
                Repo::Off(error.into())
            }
        };
        if self.git.state.repo == repo {
            return false;
        }
        self.git.conflicts = matches!(&repo, Repo::Ready(ready)
            if ready.entries.iter().any(|entry| matches!(entry, Entry::Conflicted { .. })));
        self.git.untracked_count = match &repo {
            Repo::Ready(ready) => ready
                .entries
                .iter()
                .filter(|entry| matches!(entry, Entry::Untracked { .. }))
                .count(),
            _ => 0,
        };
        self.git.state.repo = repo;
        self.git.status_generation += 1;
        true
    }

    pub(crate) fn sync_git_markers(&mut self, cx: &mut Context<Self>) {
        let repo = self
            .git
            .session
            .as_ref()
            .map(|session| Arc::clone(&session.repo))
            .filter(|_| matches!(self.git.state.repo, Repo::Ready(_)));
        let perf_document = self.git.perf_marker_document;
        if repo.is_none() && perf_document.is_none() {
            for doc in &mut self.documents.tabs {
                if doc.changes.path.is_some() {
                    doc.changes = Default::default();
                }
            }
            return;
        }
        let mut edited = false;
        let mut notice = false;
        let active = self.documents.active;
        for doc in &mut self.documents.tabs {
            if doc.merge().is_some() {
                continue;
            }
            let path = repo.as_ref().and_then(|repo| {
                doc.key()
                    .filter(|_| doc.valid_utf8)
                    .and_then(|key| key.path().strip_prefix(repo.worktree()).ok())
            });
            if doc.changes.path.as_deref() != path {
                let path = path.map(Path::to_owned);
                doc.changes = Default::default();
                doc.changes.path = path;
            }
            let changes = &mut doc.changes;
            if changes.generation != changes.queued {
                changes.queued = changes.generation;
                edited |= changes.tracked();
            }
            // A conflicted file opening in the merge view has no change markers.
            if active == Some(doc.id)
                && !changes.filter_noticed
                && !self.merge.is_opening(doc.id)
                && self.dialog.is_none()
                && self.save_batch.is_none()
                && !self.quit_started
                && changes.base.as_ref().is_some_and(|base| base.filtered)
            {
                changes.filter_noticed = true;
                notice = true;
            }
        }
        if notice {
            self.replace_dialog(Some(Dialog::notice(
                "Changes unavailable for filtered files".into(),
                "Git stores a filtered version of this file.".into(),
            )));
            cx.notify();
        }
        if edited {
            let timer = cx.background_executor().timer(MARKER_DEBOUNCE);
            self.git.marker_timer = Some(cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| {
                    this.git.marker_timer = None;
                    this.sync_git_markers(cx);
                });
            }));
        }
        if self.git.marker_task.is_some() || self.git.marker_timer.is_some() {
            return;
        }
        let epoch = self.git.marker_epoch;
        let Some((id, path, generation, base, buffer, refresh_base)) =
            self.documents.tabs.iter().find_map(|doc| {
                let changes = &doc.changes;
                let path = changes.path.clone();
                if path.is_none() && perf_document != Some(doc.id) {
                    return None;
                }
                let refresh = path.is_some() && changes.base_epoch != epoch;
                if !refresh && (!changes.tracked() || changes.computed == Some(changes.generation))
                {
                    return None;
                }
                Some((
                    doc.id,
                    path,
                    changes.generation,
                    changes.base.clone(),
                    doc.buffer.as_ref()?.snapshot(),
                    refresh,
                ))
            })
        else {
            return;
        };
        let work_repo = repo.clone();
        let work_path = path.clone();
        let work = cx.background_executor().spawn(async move {
            let base = if let (true, Some(repo), Some(path)) = (refresh_base, work_repo, work_path)
            {
                load_marker_base(&repo, &path, base.as_deref()).map(Arc::new)
            } else {
                Ok(base.unwrap_or_default())
            }?;
            let started = Instant::now();
            let rows = if !base.filtered && (base.head.is_some() || base.index.is_some()) {
                classify(
                    base.head.as_deref(),
                    base.index.as_deref(),
                    buffer.to_string().as_bytes(),
                )
            } else {
                Vec::new()
            };
            Ok::<_, GitError>((base, rows, started.elapsed()))
        });
        self.git.marker_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.git.marker_task = None;
                if this.git.marker_epoch == epoch
                    && let Some(doc) = this.documents.get_mut(id)
                    && doc.changes.path == path
                    && (perf_document == Some(id)
                        || repo
                            .as_ref()
                            .zip(path.as_ref())
                            .is_some_and(|(repo, path)| {
                                doc.key().is_some_and(|key| {
                                    key.path().strip_prefix(repo.worktree()).ok() == Some(path)
                                })
                            }))
                {
                    let (base, rows, elapsed) = result.unwrap_or_else(|error| {
                        log::warn!("Could not read Git marker base: {error}");
                        (Arc::default(), Vec::new(), Duration::ZERO)
                    });
                    doc.changes.base_epoch = epoch;
                    doc.changes.base = Some(base);
                    if doc.changes.publish(generation, rows) {
                        if perf_document == Some(id) {
                            crate::measurement::record(|m| {
                                m.git_recomputed(elapsed.as_secs_f64() * 1000.)
                            });
                        }
                        cx.notify();
                    }
                }
                this.sync_git_markers(cx);
            });
        }));
    }

    pub(crate) fn git_write_pending(&self) -> bool {
        self.git.state.activity.is_some()
            || self
                .git
                .session
                .as_ref()
                .is_some_and(|session| session.control.lock().unwrap().outstanding > 0)
    }

    pub(crate) fn git_write<T, E>(
        &mut self,
        title: impl Into<String>,
        cancellable: bool,
        job: impl FnOnce(&Repository, &mut dyn FnMut(Progress), &Cancel) -> Result<T, E>
        + Send
        + 'static,
        on_done: impl FnOnce(&mut Self, Result<T, E>, &mut Context<Self>) + Send + 'static,
    ) -> bool
    where
        T: Send + 'static,
        E: Error + Send + 'static,
    {
        let Some(session) = &self.git.session else {
            return false;
        };
        self.git.next_job = self.git.next_job.wrapping_add(1);
        let mut control = session.control.lock().unwrap();
        let sent = session
            .refresh
            .commands
            .send(Command::Write(Write {
                id: self.git.next_job,
                title: title.into(),
                cancellable,
                job: Box::new(move |repo, progress, cancel| {
                    let result = job(repo, progress, cancel);
                    Done {
                        error: result.as_ref().err().map(|error| write_error(error)),
                        callback: Box::new(move |this, cx| on_done(this, result, cx)),
                    }
                }),
            }))
            .is_ok();
        if sent {
            control.outstanding += 1;
        }
        sent
    }

    pub(crate) fn git_read<T: Send + 'static>(
        &self,
        job: impl FnOnce(&Repository) -> T + Send + 'static,
        on_done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &self.git.session else {
            return;
        };
        let marker = self.git.state.begin_read();
        let epoch = Arc::clone(&session.writes_finished);
        let before = epoch.load(Ordering::Acquire);
        let repo = Arc::clone(&session.repo);
        let task = cx.background_executor().spawn(async move { job(&repo) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.git.session.as_ref().is_some_and(|current| {
                    Arc::ptr_eq(&current.writes_finished, &epoch)
                        && epoch.load(Ordering::Acquire) == before
                }) && this.git.state.accept(marker)
                {
                    on_done(this, result, cx);
                }
            });
        })
        .detach();
    }

    // The Log, Stash, History and Annotate batches use this for their reads.
    #[allow(dead_code)]
    pub(crate) fn git_read_cancellable<T: Send + 'static>(
        &self,
        job: impl FnOnce(&Repository, &Cancel) -> T + Send + 'static,
        on_done: impl FnOnce(&mut Self, ReadOutcome<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Option<Cancel> {
        let session = self.git.session.as_ref()?;
        let marker = self.git.state.begin_read();
        let epoch = Arc::clone(&session.writes_finished);
        let before = epoch.load(Ordering::Acquire);
        let repo = Arc::clone(&session.repo);
        let cancel = Cancel::new();
        let id = {
            let mut reads = session.reads.lock().unwrap();
            let id = reads.next_id;
            reads.next_id += 1;
            reads.handles.insert(id, cancel.clone());
            id
        };
        let guard = ReadGuard {
            reads: Arc::clone(&session.reads),
            id,
        };
        let job_cancel = cancel.clone();
        let task = cx.background_executor().spawn(async move {
            let result = job(&repo, &job_cancel);
            drop(guard);
            result
        });
        let completion_cancel = cancel.clone();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let outcome = if completion_cancel.is_cancelled() {
                    ReadOutcome::Cancelled
                } else if this.git.session.as_ref().is_some_and(|current| {
                    Arc::ptr_eq(&current.writes_finished, &epoch)
                        && epoch.load(Ordering::Acquire) == before
                }) && this.git.state.accept(marker)
                {
                    ReadOutcome::Done(result)
                } else {
                    ReadOutcome::Dropped
                };
                on_done(this, outcome, cx);
            });
        })
        .detach();
        Some(cancel)
    }

    pub(crate) fn cancel_git_write(&self) {
        if let Some(session) = &self.git.session
            && let Some(activity) = &self.git.state.activity
            && activity.cancellable
            && let Some((id, cancel)) = &session.control.lock().unwrap().running
            && self.git.active == Some(*id)
        {
            cancel.cancel();
        }
    }

    pub(crate) fn request_git_status(&self) {
        if let Some(session) = &self.git.session {
            session.refresh.request();
        }
    }

    pub(crate) fn shutdown_git(&mut self) -> Option<BoxFuture<'static, ()>> {
        self.git.history_refresh = None;
        let session = self.git.session.take()?;
        self.git.event_task = None;
        let exited = session.exited.clone();
        let reads_drained = {
            let mut reads = session.reads.lock().unwrap();
            (!reads.handles.is_empty()).then(|| {
                let (drained, wait) = oneshot::channel();
                reads.drained = Some(drained);
                wait
            })
        };
        drop(session);
        let timeout = crate::project_switch::deadline(GIT_READ_EXIT_LIMIT);
        Some(Box::pin(async move {
            let reads = async move {
                if let Some(drained) = reads_drained
                    && matches!(select(drained, timeout).await, Either::Right(_))
                {
                    log::warn!("Timed out waiting for Git reads to exit");
                }
            };
            // A cancelled write must finish its termination grace and reap the child.
            let _ = join(exited, reads).await;
        }))
    }

    pub(crate) fn sync_git_history_retention(
        &mut self,
        retention: Retention,
        cx: &mut Context<Self>,
    ) {
        let (Some(session), Some(directory)) = (&self.git.session, self.git.trust_directory())
        else {
            return;
        };
        if session.retention == retention {
            self.git.history_refresh = None;
            return;
        }
        if self
            .git
            .history_refresh
            .as_ref()
            .is_some_and(|(pending, _)| *pending == retention)
        {
            return;
        }
        let directory = directory.to_owned();
        let open = cx
            .background_executor()
            .spawn(async move { HistoryStore::open(&directory, retention).map(Arc::new) });
        self.git.history_refresh = Some((
            retention,
            cx.spawn(async move |this, cx| {
                let result = open.await;
                let _ = this.update(cx, |this, _| match result {
                    Ok(history) => {
                        if let Some(session) = &mut this.git.session {
                            session.history = history;
                            session.retention = retention;
                        }
                    }
                    Err(error) => log::warn!("Could not reload Git local history: {error}"),
                });
            }),
        ));
    }

    pub(crate) fn warn_git_operation_on_quit(&mut self, cx: &mut Context<Self>) -> bool {
        let busy = self
            .git
            .session
            .as_ref()
            .is_some_and(|session| session.control.lock().unwrap().outstanding != 0);
        if busy && self.dialog.is_none() && self.save_batch.is_none() && !self.quit_started {
            self.replace_dialog(Some(Dialog::notice(
                "A Git operation is running".into(),
                "Wait for it to finish or cancel it before quitting.".into(),
            )));
            cx.notify();
        }
        busy
    }
}

fn load_marker_base(
    repo: &Repository,
    path: &Path,
    current: Option<&Base>,
) -> Result<Base, GitError> {
    let filtered = match current {
        Some(base) => base.filtered,
        None => repo.has_content_filter(path)?,
    };
    if filtered {
        return Ok(Base {
            filtered,
            ..Base::default()
        });
    }
    Ok(Base {
        head: repo.read_blob(Revision::Head, path)?,
        index: repo.read_blob(Revision::Index, path)?,
        filtered,
    })
}

pub(crate) fn register(
    mut element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    if ActionId::Quit.spec().enabled(context, true) {
        element = element.capture_action(cx.listener(|this, _: &actions::Quit, _, cx| {
            if this.warn_git_operation_on_quit(cx) {
                cx.stop_propagation();
            }
        }));
    }
    if ActionId::CloseWindow.spec().enabled(context, true) {
        element = element.capture_action(cx.listener(|this, _: &actions::CloseWindow, _, cx| {
            if this.warn_git_operation_on_quit(cx) {
                cx.stop_propagation();
            }
        }));
    }
    element
}
