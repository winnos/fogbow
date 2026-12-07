use std::{
    fmt,
    future::Future,
    io::{Read, Write},
    path::Path,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread,
};

// Network operations await bounded channels on their runtime thread. The
// synchronous API waits for those same channels on the caller's thread,
// including when the caller itself is running inside an async runtime.
pub(crate) fn wait_for_channel<T>(future: impl Future<Output = T>) -> T {
    struct Unpark(thread::Thread);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(tokio::task::coop::unconstrained(future));
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => thread::park(),
        }
    }
}

use crate::{
    CsvError, CsvWriter, EngineKind, Error, Gate, JsonError, JsonWriter, PageError, QueryError,
    ResultSet, Value,
    engine::{mysql::Mysql, postgres::Postgres, sqlite::Sqlite},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferFormat {
    Csv,
    Json,
}

#[derive(Debug)]
pub enum TransferError {
    Connection(Error),
    Result(PageError),
    Query(QueryError),
    Csv(CsvError),
    Json(JsonError),
    MissingTable,
    UnknownColumn(String),
    InvalidBinary { row: usize, column: String },
    Insert { row: usize, error: QueryError },
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connection(error) => error.fmt(f),
            Self::Result(error) => error.fmt(f),
            Self::Query(error) => error.fmt(f),
            Self::Csv(error) => error.fmt(f),
            Self::Json(error) => error.fmt(f),
            Self::MissingTable => f.write_str("No table with that name"),
            Self::UnknownColumn(name) => write!(f, "Unknown import column {name:?}"),
            Self::InvalidBinary { row, column } => {
                write!(f, "Invalid base64 in row {row}, column {column:?}")
            }
            Self::Insert { row, error } => write!(f, "Could not import row {row}. {error}"),
        }
    }
}

impl std::error::Error for TransferError {}

/// Export the unread rows of an open result, using its existing cursor.
pub fn export_result(
    result: &ResultSet,
    format: TransferFormat,
    output: impl Write,
) -> Result<(), TransferError> {
    let mut writer = RowWriter::new(format, output, &result.columns)?;
    loop {
        let page = result.next_page(128).map_err(TransferError::Result)?;
        for row in page.rows {
            writer.write_row(&row)?;
        }
        if page.exhausted {
            return writer.finish();
        }
    }
}

/// Export a table on a dedicated connection admitted for this operation.
pub fn export_table(
    gate: &Gate,
    project_root: &Path,
    source_id: &str,
    table: &str,
    format: TransferFormat,
    output: impl Write,
) -> Result<(), TransferError> {
    let admission = gate
        .admit(project_root, source_id)
        .map_err(TransferError::Connection)?;
    match admission.source().engine {
        EngineKind::Sqlite => Sqlite::export_table(&admission, table, format, output),
        EngineKind::Postgres => Postgres::export_table(admission, table, format, output),
        EngineKind::Mysql => Mysql::export_table(admission, table, format, output),
    }
}

/// Insert all input rows in one transaction. Returns the number of input rows inserted.
pub fn import_table(
    gate: &Gate,
    project_root: &Path,
    source_id: &str,
    table: &str,
    format: TransferFormat,
    input: impl Read,
) -> Result<usize, TransferError> {
    let admission = gate
        .admit(project_root, source_id)
        .map_err(TransferError::Connection)?;
    match admission.source().engine {
        EngineKind::Sqlite => Sqlite::import_table(&admission, table, format, input),
        EngineKind::Postgres => Postgres::import_table(admission, table, format, input),
        EngineKind::Mysql => Mysql::import_table(admission, table, format, input),
    }
}

pub(crate) enum RowWriter<'a, W> {
    Csv(CsvWriter<W>),
    Json(JsonWriter<'a, W>),
}

impl<'a, W: Write> RowWriter<'a, W> {
    pub(crate) fn new(
        format: TransferFormat,
        output: W,
        columns: &'a [String],
    ) -> Result<Self, TransferError> {
        match format {
            TransferFormat::Csv => CsvWriter::new(output, columns)
                .map(Self::Csv)
                .map_err(TransferError::Csv),
            TransferFormat::Json => JsonWriter::new(output, columns)
                .map(Self::Json)
                .map_err(TransferError::Json),
        }
    }

    pub(crate) fn write_row(&mut self, row: &[Value]) -> Result<(), TransferError> {
        match self {
            Self::Csv(writer) => writer.write_row(row).map_err(TransferError::Csv),
            Self::Json(writer) => writer.write_row(row).map_err(TransferError::Json),
        }
    }

    pub(crate) fn finish(self) -> Result<(), TransferError> {
        match self {
            Self::Csv(_) => Ok(()),
            Self::Json(writer) => writer.finish().map_err(TransferError::Json),
        }
    }
}
