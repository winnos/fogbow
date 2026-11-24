use std::{
    fmt,
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
};

use tokio::{sync::mpsc as async_mpsc, task::AbortHandle};

use crate::{
    Admission, Console, Dialect, EngineKind, Error, Gate, SafeMode,
    cancel::{CancelControl, StopReason},
    console::Command,
    engine::{Engine, mysql, postgres, sqlite::Sqlite},
    grid::GridSource,
    service::{RuntimeThread, ThreadGuard},
};

/// A live database session. Dropping the handle closes its connection.
pub struct Session {
    pub(crate) worker: Arc<Worker>,
    dialect: Dialect,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}

impl Session {
    pub(crate) fn open_sqlite(
        admission: Admission,
        safe_mode: SafeMode,
        source_id: &str,
    ) -> Result<Self, Error> {
        let grid_source = GridSource::new(&admission, source_id);
        let (commands, mut receiver) = async_mpsc::unbounded_channel();
        let (ready, started) = mpsc::sync_channel(1);
        let join = thread::Builder::new()
            .name("tempest-db-sqlite".into())
            .spawn(move || {
                let _live = ThreadGuard::new();
                let mut engine = match Sqlite::open(&admission) {
                    Ok(engine) => engine,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return Ok(());
                    }
                };
                drop(admission);
                let control = Arc::new(CancelControl::new(
                    Some(engine.interrupt_handle()),
                    safe_mode,
                ));
                if let Err(error) = engine.install_cancellation(Arc::clone(&control)) {
                    let _ = ready.send(Err(error));
                } else if ready.send(Ok(Arc::clone(&control))).is_ok() {
                    engine.serve(&mut receiver, &control);
                }
                engine.close()
            })?;
        let control = match started.recv() {
            Ok(Ok(control)) => control,
            Ok(Err(error)) => {
                join_session(join)?;
                return Err(error);
            }
            Err(_) => {
                join_session(join)?;
                return Err(Error::SessionClosed);
            }
        };
        Ok(Self::new(
            commands,
            Join::Thread(join),
            control,
            Dialect::Sqlite,
            grid_source,
        ))
    }

    pub(crate) fn start_network(
        runtime: &RuntimeThread,
        gate: Gate,
        admission: Admission,
        source_id: String,
    ) -> Result<(Self, mpsc::Receiver<Result<(), Error>>), Error> {
        let grid_source = GridSource::new(&admission, &source_id);
        let dialect = match admission.source().engine {
            EngineKind::Postgres => Dialect::Postgres,
            EngineKind::Mysql => Dialect::Mysql,
            EngineKind::Sqlite => unreachable!(),
        };
        let (commands, receiver) = async_mpsc::unbounded_channel();
        let (ready, started) = mpsc::sync_channel(1);
        let (finished, done) = mpsc::sync_channel(1);
        let control = Arc::new(CancelControl::new(None, admission.safe_mode().clone()));
        let task_control = Arc::clone(&control);
        let handle = runtime.spawn(async move {
            match dialect {
                Dialect::Postgres => {
                    postgres::serve(gate, admission, source_id, receiver, &task_control, ready)
                        .await;
                }
                Dialect::Mysql => {
                    mysql::serve(gate, admission, source_id, receiver, &task_control, ready).await;
                }
                Dialect::Sqlite => unreachable!(),
            }
            let _ = finished.send(());
        })?;
        let join = Join::Task(handle, done);
        Ok((
            Self::new(commands, join, control, dialect, grid_source),
            started,
        ))
    }

    fn new(
        commands: async_mpsc::UnboundedSender<Command>,
        join: Join,
        control: Arc<CancelControl>,
        dialect: Dialect,
        grid_source: GridSource,
    ) -> Self {
        Self {
            worker: Arc::new(Worker {
                thread: Mutex::new(Some(WorkerThread { commands, join })),
                control,
                grid_source,
            }),
            dialect,
        }
    }

    pub fn is_open(&self) -> bool {
        self.worker.is_open()
    }

    pub fn close(&self) -> Result<(), Error> {
        self.worker.close()
    }

    pub fn console(&self) -> Console<'_> {
        Console::new(self)
    }

    pub(crate) fn dialect(&self) -> Dialect {
        self.dialect
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

struct WorkerThread {
    commands: async_mpsc::UnboundedSender<Command>,
    join: Join,
}

enum Join {
    Thread(JoinHandle<Result<(), Error>>),
    Task(AbortHandle, mpsc::Receiver<()>),
}

impl Join {
    fn is_finished(&self) -> bool {
        match self {
            Self::Thread(join) => join.is_finished(),
            Self::Task(handle, _) => handle.is_finished(),
        }
    }

    fn wait(self) -> Result<(), Error> {
        match self {
            Self::Thread(join) => join_session(join),
            Self::Task(_, done) => done.recv().map_err(|_| Error::SessionThreadPanicked),
        }
    }
}

pub(crate) struct Worker {
    thread: Mutex<Option<WorkerThread>>,
    pub(crate) control: Arc<CancelControl>,
    pub(crate) grid_source: GridSource,
}

impl Worker {
    pub(crate) fn request<T>(
        &self,
        command: impl FnOnce(mpsc::Sender<T>) -> Command,
    ) -> Result<T, Error> {
        let (reply, receiver) = mpsc::channel();
        self.send(command(reply))?;
        receiver.recv().map_err(|_| self.close_error())
    }

    pub(crate) fn send(&self, command: Command) -> Result<(), Error> {
        self.thread
            .lock()
            .expect("session lock poisoned")
            .as_ref()
            .ok_or_else(|| self.close_error())?
            .commands
            .send(command)
            .map_err(|_| self.close_error())
    }

    pub(crate) fn close_error(&self) -> Error {
        self.control
            .closing()
            .unwrap_or(StopReason::Closed)
            .close_error()
    }

    pub(crate) fn is_open(&self) -> bool {
        self.thread
            .lock()
            .expect("session lock poisoned")
            .as_ref()
            .is_some_and(|worker| !worker.join.is_finished())
    }

    pub(crate) fn close(&self) -> Result<(), Error> {
        let mut worker = self.thread.lock().expect("session lock poisoned");
        if let Some(worker) = worker.take() {
            self.control.shutdown();
            let _ = worker.commands.send(Command::Close);
            worker.join.wait()?;
        }
        Ok(())
    }
}

fn join_session(join: JoinHandle<Result<(), Error>>) -> Result<(), Error> {
    join.join().map_err(|_| Error::SessionThreadPanicked)?
}
