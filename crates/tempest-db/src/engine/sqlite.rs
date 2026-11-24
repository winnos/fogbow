use rusqlite::{Connection, InterruptHandle, OpenFlags};

use crate::{Admission, Error};

use super::Engine;

pub(crate) struct Sqlite(Connection);

impl Sqlite {
    pub(crate) fn interrupt_handle(&self) -> InterruptHandle {
        self.0.get_interrupt_handle()
    }
}

impl Engine for Sqlite {
    fn open(admission: &Admission) -> Result<Self, Error> {
        let path = admission
            .source()
            .path
            .as_ref()
            .ok_or(Error::MissingSqlitePath)?;
        let path = admission.project_root().join(path);
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map(Self)
            .map_err(|_| Error::SqliteOpen)
    }

    fn close(self) -> Result<(), Error> {
        self.0.close().map_err(|_| Error::SqliteClose)
    }
}
