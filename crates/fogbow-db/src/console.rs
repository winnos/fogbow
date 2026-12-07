use std::{
    fmt,
    ops::Range,
    sync::{Arc, mpsc},
    vec,
};

use crate::{
    Canceller, EditableGrid, Error, QueryError, ReadOnlyReason, Statement, Value,
    cancel::{RunSignal, StopReason},
    grid::GridMetadata,
    session::Worker,
    split,
};

#[derive(Debug)]
pub struct Console<'a> {
    session: &'a crate::Session,
}

#[derive(Debug)]
pub struct RunOutcome {
    pub statements: Vec<StatementOutcome>,
    pub transaction_open: bool,
    pub transaction_rolled_back: bool,
}

#[derive(Debug)]
pub struct StatementOutcome {
    pub span: Range<usize>,
    pub status: StatementStatus,
    pub transaction_open: bool,
    pub transaction_rolled_back: bool,
}

#[derive(Debug)]
pub enum StatementStatus {
    Affected(u64),
    Rows(ResultSet),
    Failed(QueryError),
    Cancelled,
    SafeMode,
    Skipped,
}

pub struct ResultSet {
    pub columns: Vec<String>,
    editability: Result<EditableGrid, ReadOnlyReason>,
    worker: Arc<Worker>,
    id: u64,
}

impl fmt::Debug for ResultSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResultSet")
            .field("columns", &self.columns)
            .finish_non_exhaustive()
    }
}

impl ResultSet {
    pub fn editability(&self) -> Result<&EditableGrid, ReadOnlyReason> {
        self.editability.as_ref().map_err(|reason| *reason)
    }

    /// Read up to `limit` rows. An exactly full page can be followed by an empty final page.
    pub fn next_page(&self, limit: usize) -> Result<Page, PageError> {
        self.worker
            .request(|reply| Command::NextPage {
                id: self.id,
                limit,
                reply,
            })
            .map_err(PageError::Session)?
    }

    pub fn close(&self) -> Result<(), Error> {
        self.worker.send(Command::CloseResult(self.id))
    }
}

impl Drop for ResultSet {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[derive(Debug)]
pub struct Page {
    pub rows: Vec<Vec<Value>>,
    pub exhausted: bool,
    pub transaction_open: bool,
}

#[derive(Debug)]
pub enum PageError {
    Closed,
    Cancelled {
        transaction_open: bool,
        transaction_rolled_back: bool,
    },
    Query(QueryError),
    Session(Error),
}

impl fmt::Display for PageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => f.write_str("Database result closed"),
            Self::Cancelled { .. } => f.write_str("Database result cancelled"),
            Self::Query(error) => error.fmt(f),
            Self::Session(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for PageError {}

/// Runs statements in order on the console's existing connection.
pub struct Run<'session, 'sql> {
    worker: &'session Arc<Worker>,
    canceller: Canceller,
    statements: vec::IntoIter<Statement<'sql>>,
    stopped: bool,
    transaction_open: Option<bool>,
    transaction_rolled_back: bool,
}

impl fmt::Debug for Run<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Run")
            .field("remaining", &self.statements.len())
            .field("stopped", &self.stopped)
            .finish()
    }
}

impl<'a> Console<'a> {
    pub(crate) fn new(session: &'a crate::Session) -> Self {
        Self { session }
    }

    pub fn start<'sql>(&self, script: &'sql str) -> Run<'a, 'sql> {
        Run {
            worker: &self.session.worker,
            canceller: self.session.worker.control.new_run(),
            statements: split(script, self.session.dialect()).into_iter(),
            stopped: false,
            transaction_open: None,
            transaction_rolled_back: false,
        }
    }

    /// Execute the whole script. Use `start` to page intermediate results before advancing.
    pub fn run(&self, script: &str) -> Result<RunOutcome, Error> {
        self.start(script).finish()
    }
}

impl Run<'_, '_> {
    pub fn canceller(&self) -> Canceller {
        self.canceller.clone()
    }

    pub fn next_statement(&mut self) -> Result<Option<StatementOutcome>, Error> {
        if let Some(transaction) = self.canceller.signal.page_stop() {
            self.stopped = true;
            self.record_transaction(transaction);
        }
        let Some(statement) = self.statements.next() else {
            return Ok(None);
        };
        let (status, rolled_back) = if self.stopped {
            (StatementStatus::Skipped, false)
        } else {
            let (execution, transaction) = self.worker.request(|reply| {
                Command::Run(RunCommand {
                    sql: statement.text.to_owned(),
                    signal: self.canceller.signal.clone(),
                    reply,
                })
            })?;
            let status = match execution {
                Execution::Affected(count) => StatementStatus::Affected(count),
                Execution::Failed(error) => StatementStatus::Failed(error),
                Execution::Stopped(StopReason::Cancelled) => StatementStatus::Cancelled,
                Execution::Stopped(StopReason::SafeMode) => StatementStatus::SafeMode,
                Execution::Stopped(reason @ StopReason::Closed) => return Err(reason.close_error()),
                Execution::Rows {
                    id,
                    columns,
                    editability,
                } => StatementStatus::Rows(ResultSet {
                    id,
                    columns,
                    editability: editability.map(|metadata| {
                        EditableGrid::new(self.worker.grid_source.clone(), metadata)
                    }),
                    worker: Arc::clone(self.worker),
                }),
            };
            self.stopped = matches!(
                status,
                StatementStatus::Failed(_) | StatementStatus::Cancelled | StatementStatus::SafeMode
            );
            self.record_transaction(transaction);
            (status, transaction.rolled_back)
        };
        Ok(Some(StatementOutcome {
            span: statement.span,
            status,
            transaction_open: self.transaction_open.unwrap_or_default(),
            transaction_rolled_back: rolled_back,
        }))
    }

    fn record_transaction(&mut self, transaction: TransactionState) {
        self.transaction_open = Some(transaction.open);
        self.transaction_rolled_back |= transaction.rolled_back;
    }

    pub fn finish(mut self) -> Result<RunOutcome, Error> {
        let mut statements = Vec::with_capacity(self.statements.len());
        while let Some(statement) = self.next_statement()? {
            statements.push(statement);
        }
        Ok(RunOutcome {
            statements,
            transaction_open: match self.transaction_open {
                Some(open) => open,
                None => self.worker.request(Command::TransactionOpen)?,
            },
            transaction_rolled_back: self.transaction_rolled_back,
        })
    }
}

pub(crate) enum Command {
    Run(RunCommand),
    NextPage {
        id: u64,
        limit: usize,
        reply: mpsc::Sender<Result<Page, PageError>>,
    },
    CloseResult(u64),
    TransactionOpen(mpsc::Sender<bool>),
    Close,
}

pub(crate) struct RunCommand {
    pub(crate) sql: String,
    pub(crate) signal: RunSignal,
    pub(crate) reply: mpsc::Sender<(Execution, TransactionState)>,
}

#[derive(Clone, Copy)]
pub(crate) struct TransactionState {
    pub(crate) open: bool,
    pub(crate) rolled_back: bool,
}

pub(crate) enum Execution {
    Affected(u64),
    Rows {
        id: u64,
        columns: Vec<String>,
        editability: Result<GridMetadata, ReadOnlyReason>,
    },
    Failed(QueryError),
    Stopped(StopReason),
}
