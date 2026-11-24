use std::sync::mpsc;

use rusqlite::{Connection, InterruptHandle, OpenFlags, Row, types::ValueRef};

use crate::{Admission, Error, QueryError, ResultSet, StatementStatus, Value, console::Command};

use super::Engine;

pub(crate) struct Sqlite(Connection);

impl Sqlite {
    pub(crate) fn interrupt_handle(&self) -> InterruptHandle {
        self.0.get_interrupt_handle()
    }

    pub(crate) fn serve(&self, commands: &mpsc::Receiver<Command>) {
        while let Ok(command) = commands.recv() {
            match command {
                Command::Run { sql, reply } => {
                    let status = self.execute(&sql).unwrap_or_else(StatementStatus::Failed);
                    let _ = reply.send((status, !self.0.is_autocommit()));
                }
                Command::TransactionOpen(reply) => {
                    let _ = reply.send(!self.0.is_autocommit());
                }
                Command::Close => break,
            }
        }
    }

    fn execute(&self, sql: &str) -> Result<StatementStatus, QueryError> {
        let mut statement = self.0.prepare(sql).map_err(query_error)?;
        if statement.column_count() == 0 {
            let changes_before = self.0.total_changes();
            let count = statement.execute([]).map_err(query_error)?;
            let affected = if changes_before == self.0.total_changes() {
                0
            } else {
                count as u64
            };
            return Ok(StatementStatus::Affected(affected));
        }
        let columns = statement
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let width = statement.column_count();
        let mut cursor = statement.query([]).map_err(query_error)?;
        let mut rows = Vec::new();
        while let Some(row) = cursor.next().map_err(query_error)? {
            rows.push(read_row(row, width)?);
        }
        Ok(StatementStatus::Rows(ResultSet { columns, rows }))
    }
}

fn query_error(error: rusqlite::Error) -> QueryError {
    QueryError::Sqlite(error.sqlite_error().map(|error| error.extended_code))
}

fn read_row(row: &Row<'_>, width: usize) -> Result<Vec<Value>, QueryError> {
    (0..width)
        .map(|index| {
            Ok(match row.get_ref(index).map_err(query_error)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(value) => Value::Int(value),
                ValueRef::Real(value) => Value::Real(value),
                ValueRef::Text(value) => Value::Text(
                    std::str::from_utf8(value)
                        .map_err(|_| QueryError::InvalidText)?
                        .into(),
                ),
                ValueRef::Blob(value) => Value::Bytes(value.to_vec()),
            })
        })
        .collect()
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
