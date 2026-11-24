use std::sync::{Arc, mpsc};

use rusqlite::{Connection, InterruptHandle, OpenFlags, Row, Rows, types::ValueRef};

use crate::{
    Admission, Error, Page, PageError, QueryError, Value,
    cancel::{CancelControl, RunSignal, StopReason},
    console::{Command, Execution, RunCommand, TransactionState},
};

use super::Engine;

pub(crate) struct Sqlite(Connection);

impl Sqlite {
    pub(crate) fn interrupt_handle(&self) -> InterruptHandle {
        self.0.get_interrupt_handle()
    }

    pub(crate) fn install_cancellation(
        &mut self,
        control: Arc<CancelControl>,
    ) -> Result<(), Error> {
        self.0
            .progress_handler(1000, Some(move || control.progress_should_stop()))
            .map_err(|_| Error::SqliteOpen)
    }

    pub(crate) fn serve(&self, commands: &mpsc::Receiver<Command>, control: &CancelControl) {
        let mut pending = None;
        let mut id = 0;
        while let Some(command) = pending.take().or_else(|| commands.recv().ok()) {
            match command {
                Command::Run(run) => {
                    id += 1;
                    let was_open = !self.0.is_autocommit();
                    control.activate(&run.signal);
                    match guarded(control, &run.signal, || {
                        self.execute(&run, id, commands, control)
                    }) {
                        Ok(next) => pending = next,
                        Err(error) => {
                            let execution = match error {
                                StepError::Query(error) => Execution::Failed(error),
                                StepError::Stopped(reason) => Execution::Stopped(reason),
                            };
                            let _ = run.reply.send((execution, self.transaction(was_open)));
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
        run: &RunCommand,
        id: u64,
        commands: &mpsc::Receiver<Command>,
        control: &CancelControl,
    ) -> Result<Option<Command>, QueryError> {
        let mut statement = self.0.prepare(&run.sql).map_err(query_error)?;
        if statement.column_count() == 0 {
            let changes_before = self.0.total_changes();
            let count = statement.execute([]).map_err(query_error)?;
            let affected = if changes_before == self.0.total_changes() {
                0
            } else {
                count as u64
            };
            let _ = run
                .reply
                .send((Execution::Affected(affected), self.transaction(false)));
            return Ok(None);
        }
        let columns = statement.column_names().map(str::to_owned).collect();
        let width = statement.column_count();
        let mut rows = statement.query([]).map_err(query_error)?;
        // Step once so execution errors and write side effects are observed even when the
        // caller advances without paging this result.
        let first = read_next(&mut rows, width)?;
        let exhausted = first.is_none();
        if run
            .reply
            .send((Execution::Rows { id, columns }, self.transaction(false)))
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
        Ok(self.serve_result(cursor, commands, control, &run.signal))
    }

    // Keep the statement on the session thread while Rows borrows it in this receive loop.
    // Run and session Close go back to the outer loop after both have been dropped.
    fn serve_result(
        &self,
        mut cursor: Cursor<'_>,
        commands: &mpsc::Receiver<Command>,
        control: &CancelControl,
        signal: &RunSignal,
    ) -> Option<Command> {
        while let Ok(command) = commands.recv() {
            match command {
                Command::NextPage { id, limit, reply } if id == cursor.id => {
                    let was_open = !self.0.is_autocommit();
                    let page = match guarded(control, signal, || cursor.read_page(limit)) {
                        Ok(rows) => Ok(Page {
                            rows,
                            exhausted: cursor.exhausted,
                            transaction_open: !self.0.is_autocommit(),
                        }),
                        Err(StepError::Query(error)) => {
                            drop(cursor);
                            signal.record_page_stop(self.transaction(was_open));
                            let _ = reply.send(Err(PageError::Query(error)));
                            return None;
                        }
                        Err(StepError::Stopped(reason)) => {
                            drop(cursor);
                            let transaction = self.transaction(was_open);
                            signal.record_page_stop(transaction);
                            let error = match reason {
                                StopReason::Cancelled => PageError::Cancelled {
                                    transaction_open: transaction.open,
                                    transaction_rolled_back: transaction.rolled_back,
                                },
                                _ => PageError::Session(reason.close_error()),
                            };
                            let _ = reply.send(Err(error));
                            return None;
                        }
                    };
                    let closed = page.as_ref().map_or(true, |page| page.exhausted);
                    let _ = reply.send(page);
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
                command @ (Command::Run(_) | Command::Close) => return Some(command),
            }
        }
        None
    }

    fn transaction(&self, was_open: bool) -> TransactionState {
        let open = !self.0.is_autocommit();
        TransactionState {
            open,
            rolled_back: was_open && !open,
        }
    }
}

enum StepError {
    Query(QueryError),
    Stopped(StopReason),
}

fn guarded<T>(
    control: &CancelControl,
    signal: &RunSignal,
    work: impl FnOnce() -> Result<T, QueryError>,
) -> Result<T, StepError> {
    if let Some(reason) = control.stop(signal) {
        return Err(StepError::Stopped(reason));
    }
    work().map_err(|error| {
        control
            .stop(signal)
            .map_or(StepError::Query(error), StepError::Stopped)
    })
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
