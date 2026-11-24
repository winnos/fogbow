use std::{fmt, ops::Range, sync::mpsc, vec};

use crate::{Error, QueryError, Statement, Value, session::Worker, split};

#[derive(Debug)]
pub struct Console<'a> {
    session: &'a crate::Session,
}

#[derive(Debug)]
pub struct RunOutcome {
    pub statements: Vec<StatementOutcome>,
    pub transaction_open: bool,
}

#[derive(Debug)]
pub struct StatementOutcome {
    pub span: Range<usize>,
    pub status: StatementStatus,
    pub transaction_open: bool,
}

#[derive(Debug)]
pub enum StatementStatus {
    Affected(u64),
    Rows(ResultSet),
    Failed(QueryError),
    Skipped,
}

#[derive(Debug)]
pub struct ResultSet {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

/// Runs statements in order on the console's existing connection.
pub struct Run<'session, 'sql> {
    worker: &'session Worker,
    statements: vec::IntoIter<Statement<'sql>>,
    stopped: bool,
    transaction_open: Option<bool>,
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
            statements: split(script, self.session.dialect()).into_iter(),
            stopped: false,
            transaction_open: None,
        }
    }

    pub fn run(&self, script: &str) -> Result<RunOutcome, Error> {
        self.start(script).finish()
    }
}

impl Run<'_, '_> {
    pub fn next_statement(&mut self) -> Result<Option<StatementOutcome>, Error> {
        let Some(statement) = self.statements.next() else {
            return Ok(None);
        };
        let status = if self.stopped {
            StatementStatus::Skipped
        } else {
            let (status, transaction_open) = self.worker.request(|reply| Command::Run {
                sql: statement.text.to_owned(),
                reply,
            })?;
            self.stopped = matches!(status, StatementStatus::Failed(_));
            self.transaction_open = Some(transaction_open);
            status
        };
        Ok(Some(StatementOutcome {
            span: statement.span,
            status,
            transaction_open: self.transaction_open.unwrap_or_default(),
        }))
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
        })
    }
}

pub(crate) enum Command {
    Run {
        sql: String,
        reply: mpsc::Sender<(StatementStatus, bool)>,
    },
    TransactionOpen(mpsc::Sender<bool>),
    Close,
}
