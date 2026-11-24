use std::sync::mpsc;

use rusqlite::{Connection, InterruptHandle, OpenFlags, Row, Rows, types::ValueRef};

use crate::{
    Admission, Error, Page, PageError, QueryError, Value,
    console::{Command, Execution},
};

use super::Engine;

pub(crate) struct Sqlite(Connection);

impl Sqlite {
    pub(crate) fn interrupt_handle(&self) -> InterruptHandle {
        self.0.get_interrupt_handle()
    }

    pub(crate) fn serve(&self, commands: &mpsc::Receiver<Command>) {
        let mut pending = None;
        let mut id = 0;
        while let Some(command) = pending.take().or_else(|| commands.recv().ok()) {
            match command {
                Command::Run { sql, reply } => {
                    id += 1;
                    match self.execute(&sql, id, &reply, commands) {
                        Ok(next) => pending = next,
                        Err(error) => {
                            let _ = reply.send((Execution::Failed(error), !self.0.is_autocommit()));
                        }
                    }
                }
                Command::NextPage { reply, .. } => {
                    let _ = reply.send(Err(PageError::Closed));
                }
                Command::CloseResult(_) => {}
                Command::TransactionOpen(reply) => {
                    let _ = reply.send(!self.0.is_autocommit());
                }
                Command::Close => break,
            }
        }
    }

    fn execute(
        &self,
        sql: &str,
        id: u64,
        reply: &mpsc::Sender<(Execution, bool)>,
        commands: &mpsc::Receiver<Command>,
    ) -> Result<Option<Command>, QueryError> {
        let mut statement = self.0.prepare(sql).map_err(query_error)?;
        if statement.column_count() == 0 {
            let changes_before = self.0.total_changes();
            let count = statement.execute([]).map_err(query_error)?;
            let affected = if changes_before == self.0.total_changes() {
                0
            } else {
                count as u64
            };
            let _ = reply.send((Execution::Affected(affected), !self.0.is_autocommit()));
            return Ok(None);
        }
        let columns = statement
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let width = statement.column_count();
        let mut rows = statement.query([]).map_err(query_error)?;
        // Step once so execution errors and write side effects are observed even when the
        // caller advances without paging this result.
        let first = read_next(&mut rows, width)?;
        let exhausted = first.is_none();
        if reply
            .send((Execution::Rows { id, columns }, !self.0.is_autocommit()))
            .is_err()
        {
            return Ok(None);
        }
        let cursor = Cursor {
            id,
            width,
            rows,
            first,
            exhausted,
        };
        Ok(self.serve_result(cursor, commands))
    }

    // Keep the statement on the session thread while Rows borrows it in this receive loop.
    // Run and session Close go back to the outer loop after both have been dropped.
    fn serve_result(
        &self,
        mut cursor: Cursor<'_>,
        commands: &mpsc::Receiver<Command>,
    ) -> Option<Command> {
        while let Ok(command) = commands.recv() {
            match command {
                Command::NextPage { id, limit, reply } if id == cursor.id => {
                    let page = cursor.read_page(limit).map(|rows| Page {
                        rows,
                        exhausted: cursor.exhausted,
                        transaction_open: !self.0.is_autocommit(),
                    });
                    let closed = page.as_ref().map_or(true, |page| page.exhausted);
                    let _ = reply.send(page.map_err(PageError::Query));
                    if closed {
                        break;
                    }
                }
                Command::NextPage { reply, .. } => {
                    let _ = reply.send(Err(PageError::Closed));
                }
                Command::CloseResult(id) if id == cursor.id => break,
                Command::CloseResult(_) => {}
                Command::TransactionOpen(reply) => {
                    let _ = reply.send(!self.0.is_autocommit());
                }
                command @ (Command::Run { .. } | Command::Close) => return Some(command),
            }
        }
        None
    }
}

struct Cursor<'stmt> {
    id: u64,
    width: usize,
    rows: Rows<'stmt>,
    first: Option<Vec<Value>>,
    exhausted: bool,
}

impl Cursor<'_> {
    fn read_page(&mut self, limit: usize) -> Result<Vec<Vec<Value>>, QueryError> {
        let mut page = Vec::new();
        while page.len() < limit && !self.exhausted {
            let row = match self.first.take() {
                Some(first) => Some(first),
                None => read_next(&mut self.rows, self.width)?,
            };
            match row {
                Some(row) => page.push(row),
                None => self.exhausted = true,
            }
        }
        Ok(page)
    }
}

fn query_error(error: rusqlite::Error) -> QueryError {
    QueryError::Sqlite(error.sqlite_error().map(|error| error.extended_code))
}

fn read_next(rows: &mut Rows<'_>, width: usize) -> Result<Option<Vec<Value>>, QueryError> {
    rows.next()
        .map_err(query_error)?
        .map(|row| read_row(row, width))
        .transpose()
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
