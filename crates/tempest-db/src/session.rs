use std::{
    fmt,
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
};

use rusqlite::InterruptHandle;

use crate::{
    Admission, Console, Dialect, Error,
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
    pub(crate) fn open_sqlite(admission: Admission) -> Result<Self, Error> {
        let (commands, receiver) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let join = thread::Builder::new()
            .name("tempest-db-sqlite".into())
            .spawn(move || {
                let _live = ThreadGuard::new();
                let engine = match Sqlite::open(&admission) {
                    Ok(engine) => engine,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return Ok(());
                    }
                };
                drop(admission);
                if ready.send(Ok(engine.interrupt_handle())).is_ok() {
                    engine.serve(&receiver);
                }
                engine.close()
            })?;
        let interrupt = match started.recv() {
            Ok(Ok(interrupt)) => interrupt,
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
            worker: Arc::new(Worker(Mutex::new(Some(WorkerThread {
                commands,
                interrupt,
                join,
            })))),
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
    interrupt: InterruptHandle,
    join: JoinHandle<Result<(), Error>>,
}

pub(crate) struct Worker(Mutex<Option<WorkerThread>>);

impl Worker {
    pub(crate) fn request<T>(
        &self,
        command: impl FnOnce(mpsc::Sender<T>) -> Command,
    ) -> Result<T, Error> {
        let (reply, receiver) = mpsc::channel();
        self.send(command(reply))?;
        receiver.recv().map_err(|_| Error::SessionClosed)
    }

    pub(crate) fn send(&self, command: Command) -> Result<(), Error> {
        self.0
            .lock()
            .expect("session lock poisoned")
            .as_ref()
            .ok_or(Error::SessionClosed)?
            .commands
            .send(command)
            .map_err(|_| Error::SessionClosed)
    }

    pub(crate) fn is_open(&self) -> bool {
        self.0
            .lock()
            .expect("session lock poisoned")
            .as_ref()
            .is_some_and(|worker| !worker.join.is_finished())
    }

    pub(crate) fn close(&self) -> Result<(), Error> {
        let mut worker = self.0.lock().expect("session lock poisoned");
        if let Some(worker) = worker.take() {
            worker.interrupt.interrupt();
            let _ = worker.commands.send(Command::Close);
            join_session(worker.join)?;
        }
        Ok(())
    }
}

fn join_session(join: JoinHandle<Result<(), Error>>) -> Result<(), Error> {
    join.join().map_err(|_| Error::SessionThreadPanicked)?
}
