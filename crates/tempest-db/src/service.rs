use std::{
    fmt,
    future::Future,
    path::Path,
    pin::Pin,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use futures_util::future::{Either, select};
use rusqlite::InterruptHandle;
use tokio::{
    sync::{mpsc as async_mpsc, watch},
    task::{AbortHandle, JoinSet},
};

use crate::{EngineKind, Error, Gate, Session, session::Worker};

/// Transient application state shared by the database gate and its callers.
#[derive(Clone, Default)]
pub struct SafeMode(Arc<SafeModeState>);

struct SafeModeState {
    enabled: AtomicBool,
    services: Mutex<Vec<Weak<Mutex<Workers>>>>,
    sweep: watch::Sender<()>,
    sqlite: Mutex<Vec<Weak<InterruptHandle>>>,
}

impl Default for SafeModeState {
    fn default() -> Self {
        Self {
            enabled: AtomicBool::default(),
            services: Mutex::default(),
            sweep: watch::channel(()).0,
            sqlite: Mutex::default(),
        }
    }
}

impl fmt::Debug for SafeMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SafeMode")
            .field("enabled", &self.is_enabled())
            .finish()
    }
}

impl SafeMode {
    pub fn is_enabled(&self) -> bool {
        self.0.enabled.load(Ordering::SeqCst)
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut services = self.0.services.lock().expect("Safe Mode lock poisoned");
        self.0.enabled.store(enabled, Ordering::SeqCst);
        if enabled {
            let mut sqlite = self.0.sqlite.lock().expect("Safe Mode lock poisoned");
            self.0.sweep.send_replace(());
            sqlite.retain(|operation| {
                let Some(handle) = operation.upgrade() else {
                    return false;
                };
                handle.interrupt();
                true
            });
            drop(sqlite);
            services.retain(|service| {
                let Some(service) = service.upgrade() else {
                    return false;
                };
                service.lock().expect("service lock poisoned").shutdown();
                true
            });
        }
    }

    pub(crate) fn operation(&self) -> Operation {
        Operation {
            safe_mode: self.clone(),
            sweep: self.0.sweep.subscribe(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Operation {
    safe_mode: SafeMode,
    sweep: watch::Receiver<()>,
}

impl Operation {
    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.safe_mode.is_enabled() || self.sweep.has_changed().unwrap_or(true) {
            return Err(Error::SafeMode);
        }
        Ok(())
    }

    pub(crate) fn register_sqlite(
        &self,
        handle: InterruptHandle,
    ) -> Result<Arc<InterruptHandle>, Error> {
        let mut sqlite = self
            .safe_mode
            .0
            .sqlite
            .lock()
            .expect("Safe Mode lock poisoned");
        self.check()?;
        let handle = Arc::new(handle);
        sqlite.retain(|operation| operation.strong_count() != 0);
        sqlite.push(Arc::downgrade(&handle));
        Ok(handle)
    }

    pub(crate) async fn run<T>(&self, work: impl Future<Output = T>) -> Result<T, Error> {
        self.check()?;
        let mut sweep = self.sweep.clone();
        match select(std::pin::pin!(sweep.changed()), std::pin::pin!(work)).await {
            Either::Left(_) => Err(Error::SafeMode),
            Either::Right((result, _)) => Ok(result),
        }
    }
}

/// Owns the database runtime and coordinates the lifetime of its sessions.
pub struct Service {
    gate: Gate,
    safe_mode: SafeMode,
    workers: Arc<Mutex<Workers>>,
}

impl fmt::Debug for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Service")
            .field("safe_mode", &self.safe_mode)
            .finish_non_exhaustive()
    }
}

impl Service {
    pub fn new(app_support: &Path, safe_mode: SafeMode) -> Result<Self, Error> {
        let mut services = safe_mode
            .0
            .services
            .lock()
            .expect("Safe Mode lock poisoned");
        let mut workers = Workers::default();
        if !safe_mode.is_enabled() {
            workers.start_runtime()?;
        }
        let workers = Arc::new(Mutex::new(workers));
        services.retain(|service| service.strong_count() != 0);
        services.push(Arc::downgrade(&workers));
        drop(services);
        Ok(Self {
            gate: Gate::new(app_support, safe_mode.clone()),
            safe_mode,
            workers,
        })
    }

    pub fn open(&self, project_root: &Path, source_id: &str) -> Result<Session, Error> {
        let admission = self.gate.admit(project_root, source_id)?;
        let operation = admission.operation().clone();
        // Hold the same lock Safe Mode takes to sweep this service's workers.
        let mut workers = self.workers.lock().expect("service lock poisoned");
        if self.safe_mode.is_enabled() {
            return Err(Error::SafeMode);
        }
        let (session, ready) = match admission.source().engine {
            EngineKind::Sqlite => {
                workers.start_runtime()?;
                (
                    Session::open_sqlite(admission, self.safe_mode.clone(), source_id)?,
                    None,
                )
            }
            EngineKind::Postgres | EngineKind::Mysql => {
                workers.start_runtime()?;
                let (session, ready) = Session::start_network(
                    workers.runtime.as_ref().expect("runtime started"),
                    self.gate.clone(),
                    admission,
                    source_id.to_owned(),
                )?;
                (session, Some(ready))
            }
        };
        workers
            .sessions
            .retain(|worker| worker.upgrade().is_some_and(|worker| worker.is_open()));
        workers.sessions.push(Arc::downgrade(&session.worker));
        drop(workers);
        if let Some(ready) = ready
            && let Err(error) = ready
                .recv()
                .unwrap_or_else(|_| Err(session.worker.close_error()))
        {
            session.close()?;
            return Err(error);
        }
        if let Err(error) = operation.check() {
            session.close()?;
            return Err(error);
        }
        Ok(session)
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.workers
            .lock()
            .expect("service lock poisoned")
            .shutdown();
    }
}

#[derive(Default)]
struct Workers {
    runtime: Option<RuntimeThread>,
    sessions: Vec<Weak<Worker>>,
}

impl Workers {
    fn start_runtime(&mut self) -> Result<(), Error> {
        if self.runtime.is_none() {
            self.runtime = Some(RuntimeThread::start()?);
        }
        Ok(())
    }

    fn shutdown(&mut self) {
        for session in self
            .sessions
            .drain(..)
            .filter_map(|session| session.upgrade())
        {
            let _ = session.close();
        }
        self.runtime.take();
    }
}

type Job = (
    Pin<Box<dyn Future<Output = ()> + Send>>,
    mpsc::SyncSender<AbortHandle>,
);

pub(crate) struct RuntimeThread {
    jobs: Option<async_mpsc::UnboundedSender<Job>>,
    join: Option<JoinHandle<()>>,
}

impl RuntimeThread {
    pub(crate) fn start() -> Result<Self, Error> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (jobs, mut receiver) = async_mpsc::unbounded_channel::<Job>();
        let (ready, started) = mpsc::sync_channel(1);
        let join = thread::Builder::new()
            .name("tempest-db".into())
            .spawn(move || {
                let _live = ThreadGuard::new();
                let _ = ready.send(());
                runtime.block_on(async move {
                    let mut running = JoinSet::new();
                    loop {
                        let job = if running.is_empty() {
                            receiver.recv().await
                        } else {
                            match select(
                                std::pin::pin!(receiver.recv()),
                                std::pin::pin!(running.join_next()),
                            )
                            .await
                            {
                                Either::Left((job, _)) => job,
                                Either::Right(_) => continue,
                            }
                        };
                        let Some((job, started)) = job else { break };
                        let _ = started.send(running.spawn(job));
                    }
                    running.shutdown().await;
                    assert!(running.is_empty());
                });
            })?;
        let thread = Self {
            jobs: Some(jobs),
            join: Some(join),
        };
        started.recv().map_err(|_| Error::SessionClosed)?;
        Ok(thread)
    }

    pub(crate) fn spawn(
        &self,
        job: impl Future<Output = ()> + Send + 'static,
    ) -> Result<AbortHandle, Error> {
        let (started, handle) = mpsc::sync_channel(1);
        self.jobs
            .as_ref()
            .ok_or(Error::SessionClosed)?
            .send((Box::pin(job), started))
            .map_err(|_| Error::SessionClosed)?;
        handle.recv().map_err(|_| Error::SessionClosed)
    }
}

impl Drop for RuntimeThread {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

static LIVE_THREADS: AtomicUsize = AtomicUsize::new(0);

#[doc(hidden)]
pub fn live_threads() -> usize {
    LIVE_THREADS.load(Ordering::SeqCst)
}

pub(crate) struct ThreadGuard;

impl ThreadGuard {
    pub(crate) fn new() -> Self {
        LIVE_THREADS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for ThreadGuard {
    fn drop(&mut self) {
        LIVE_THREADS.fetch_sub(1, Ordering::SeqCst);
    }
}
