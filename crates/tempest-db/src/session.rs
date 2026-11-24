use std::{
    fmt,
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
};

use crate::{
    Admission, Console, Dialect, Error, SafeMode,
    cancel::{CancelControl, StopReason},
    console::Command,
    engine::{Engine, sqlite::Sqlite},
    service::ThreadGuard,
};

/// A live database session. Dropping the handle closes its connection.
pub struct Session {
    pub(crate) worker: Arc<Worker>,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}

impl Session {
    pub(crate) fn open_sqlite(admission: Admission, safe_mode: SafeMode) -> Result<Self, Error> {
        let (commands, receiver) = mpsc::channel();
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
                let control = Arc::new(CancelControl::new(engine.interrupt_handle(), safe_mode));
                if let Err(error) = engine.install_cancellation(Arc::clone(&control)) {
                    let _ = ready.send(Err(error));
                } else if ready.send(Ok(Arc::clone(&control))).is_ok() {
                    engine.serve(&receiver, &control);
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
        Ok(Self {
            worker: Arc::new(Worker {
                thread: Mutex::new(Some(WorkerThread { commands, join })),
                control,
            }),
        })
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
        Dialect::Sqlite
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

struct WorkerThread {
    commands: mpsc::Sender<Command>,
    join: JoinHandle<Result<(), Error>>,
}

pub(crate) struct Worker {
    thread: Mutex<Option<WorkerThread>>,
    pub(crate) control: Arc<CancelControl>,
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

    fn close_error(&self) -> Error {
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
            join_session(worker.join)?;
        }
        Ok(())
    }
}

fn join_session(join: JoinHandle<Result<(), Error>>) -> Result<(), Error> {
    join.join().map_err(|_| Error::SessionThreadPanicked)?
}
