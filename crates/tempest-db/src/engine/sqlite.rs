use std::{
    collections::{HashMap, hash_map::Entry},
    io::{BufReader, Read, Write},
    sync::Arc,
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::{
    Connection, InterruptHandle, OpenFlags, OptionalExtension, Row, Rows, Statement, params,
    params_from_iter,
    types::{ToSqlOutput, ValueRef},
};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{
    Admission, Column, CsvReader, EditFailure, Error, ForeignKey, ForeignKeyTarget, GridColumn,
    Index, Page, PageError, Preview, QueryError, ReadOnlyReason, Schema, SubmitError, Table,
    TableKind, TransferError, TransferFormat, Value,
    cancel::{CancelControl, RunSignal, StopReason},
    console::{Command, Execution, RunCommand, TransactionState},
    grid::GridMetadata,
    read_json,
    service::Operation,
    split::sqlite_top_level_tokens,
    transfer::RowWriter,
};

use super::Engine;

pub(crate) struct Sqlite(Connection);

// Dedicated submit and import connections fail immediately on a competing lock.
const WRITE_BUSY_TIMEOUT: Duration = Duration::ZERO;

impl Sqlite {
    fn dedicated<T, E>(
        admission: &Admission,
        connection_error: fn(Error) -> E,
        work: impl FnOnce(&mut Connection, &Operation) -> Result<T, E>,
    ) -> Result<T, E> {
        let operation = admission.operation();
        let mut engine = Self::open(admission).map_err(connection_error)?;
        let _interrupt = operation
            .register_sqlite(engine.interrupt_handle())
            .map_err(connection_error)?;
        let progress = operation.clone();
        engine
            .0
            .progress_handler(1000, Some(move || progress.check().is_err()))
            .map_err(|_| connection_error(Error::SqliteOpen))?;
        work(&mut engine.0, operation)
            .map_err(|error| operation.check().err().map_or(error, connection_error))
    }

    pub(crate) fn introspect(admission: &Admission) -> Result<Schema, Error> {
        Self::dedicated(
            admission,
            |error| error,
            |connection, operation| {
                let transaction = connection.transaction().map_err(sqlite_error)?;
                let schema = read_schema(&transaction).map_err(sqlite_error)?;
                operation.check()?;
                transaction.commit().map_err(sqlite_error)?;
                Ok(schema)
            },
        )
    }

    pub(crate) fn submit(admission: &Admission, preview: &Preview) -> Result<(), SubmitError> {
        Self::dedicated(
            admission,
            SubmitError::Connection,
            |connection, operation| {
                let transaction_error = |error| SubmitError::Transaction(query_error(error));
                connection
                    .busy_timeout(WRITE_BUSY_TIMEOUT)
                    .map_err(transaction_error)?;
                let transaction = connection.transaction().map_err(transaction_error)?;
                for (index, statement) in preview.statements().iter().enumerate() {
                    operation.check().map_err(SubmitError::Connection)?;
                    let parameters =
                        params_from_iter(statement.parameters().iter().map(sqlite_parameter));
                    let affected =
                        transaction
                            .execute(statement.sql(), parameters)
                            .map_err(|error| SubmitError::Edit {
                                index,
                                failure: EditFailure::Query(query_error(error)),
                            })?;
                    if affected != 1 {
                        return Err(SubmitError::Edit {
                            index,
                            failure: EditFailure::AffectedRows(affected),
                        });
                    }
                }
                operation.check().map_err(SubmitError::Connection)?;
                transaction.commit().map_err(transaction_error)
            },
        )
    }

    pub(crate) fn export_table(
        admission: &Admission,
        table: &str,
        format: TransferFormat,
        output: impl Write,
    ) -> Result<(), TransferError> {
        Self::dedicated(
            admission,
            TransferError::Connection,
            |connection, operation| {
                let table = qualified_table(table)?;
                let mut statement = connection
                    .prepare(&format!("SELECT * FROM {table}"))
                    .map_err(transfer_query)?;
                let columns: Vec<_> = statement.column_names().map(str::to_owned).collect();
                let mut writer = RowWriter::new(format, output, &columns)?;
                let mut rows = statement.query([]).map_err(transfer_query)?;
                loop {
                    operation.check().map_err(TransferError::Connection)?;
                    let Some(row) =
                        read_next(&mut rows, columns.len()).map_err(TransferError::Query)?
                    else {
                        break;
                    };
                    writer.write_row(&row)?;
                }
                writer.finish()?;
                operation.check().map_err(TransferError::Connection)
            },
        )
    }

    pub(crate) fn import_table(
        admission: &Admission,
        table: &str,
        format: TransferFormat,
        input: impl Read,
    ) -> Result<usize, TransferError> {
        Self::dedicated(
            admission,
            TransferError::Connection,
            |connection, operation| {
                connection
                    .busy_timeout(WRITE_BUSY_TIMEOUT)
                    .map_err(transfer_query)?;
                let transaction = connection.transaction().map_err(transfer_query)?;
                let qualified = qualified_table(table)?;
                let columns = import_columns(&transaction, table)?;
                let count = match format {
                    TransferFormat::Csv => {
                        import_csv(&transaction, &qualified, &columns, input, operation)?
                    }
                    TransferFormat::Json => {
                        import_json(&transaction, &qualified, &columns, input, operation)?
                    }
                };
                operation.check().map_err(TransferError::Connection)?;
                transaction.commit().map_err(transfer_query)?;
                Ok(count)
            },
        )
    }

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

    pub(crate) fn serve(&self, commands: &mut UnboundedReceiver<Command>, control: &CancelControl) {
        let mut pending = None;
        let mut id = 0;
        while let Some(command) = pending.take().or_else(|| commands.blocking_recv()) {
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
        commands: &mut UnboundedReceiver<Command>,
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
        let editability = sqlite_editability(&self.0, &statement, &run.sql);
        let width = statement.column_count();
        let mut rows = statement.query([]).map_err(query_error)?;
        // Step once so execution errors and write side effects are observed even when the
        // caller advances without paging this result.
        let first = read_next(&mut rows, width)?;
        let exhausted = first.is_none();
        if run
            .reply
            .send((
                Execution::Rows {
                    id,
                    columns,
                    editability,
                },
                self.transaction(false),
            ))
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
        commands: &mut UnboundedReceiver<Command>,
        control: &CancelControl,
        signal: &RunSignal,
    ) -> Option<Command> {
        while let Some(command) = commands.blocking_recv() {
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

fn sqlite_error(error: rusqlite::Error) -> Error {
    Error::Query(query_error(error))
}

fn sqlite_parameter(value: &Value) -> ToSqlOutput<'_> {
    ToSqlOutput::Borrowed(match value {
        Value::Null => ValueRef::Null,
        Value::Int(value) => ValueRef::Integer(*value),
        Value::Real(value) => ValueRef::Real(*value),
        Value::Text(value) => ValueRef::Text(value.as_bytes()),
        Value::Bytes(value) => ValueRef::Blob(value),
    })
}

fn transfer_query(error: rusqlite::Error) -> TransferError {
    TransferError::Query(query_error(error))
}

fn qualified_table(table: &str) -> Result<String, TransferError> {
    if table.contains('\0') {
        return Err(TransferError::MissingTable);
    }
    Ok(format!("main.{}", quote_transfer_identifier(table)))
}

fn quote_transfer_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

struct ImportColumn {
    name: String,
    storage: ImportStorage,
    generated: bool,
}

fn import_columns(
    connection: &Connection,
    table: &str,
) -> Result<Vec<ImportColumn>, TransferError> {
    let strict: bool = connection
        .query_row(
            "SELECT strict FROM pragma_table_list
             WHERE schema = 'main' AND type IN ('table', 'virtual', 'shadow')
               AND name = ?1 COLLATE NOCASE",
            [table],
            |row| row.get(0),
        )
        .optional()
        .map_err(transfer_query)?
        .ok_or(TransferError::MissingTable)?;
    let mut statement = connection
        .prepare("SELECT name, type, hidden FROM pragma_table_xinfo(?1, 'main') ORDER BY cid")
        .map_err(transfer_query)?;
    let columns = statement
        .query_map([table], |row| {
            let data_type = row.get_ref(1)?.as_str()?;
            Ok(ImportColumn {
                name: row.get(0)?,
                storage: ImportStorage::from_declared_type(data_type, strict),
                generated: matches!(row.get::<_, i32>(2)?, 2 | 3),
            })
        })
        .map_err(transfer_query)?;
    columns.collect::<Result<_, _>>().map_err(transfer_query)
}

#[derive(Clone, Copy)]
enum ImportStorage {
    Binary,
    Text,
    Numeric,
    Any,
}

impl ImportStorage {
    fn from_declared_type(data_type: &str, strict: bool) -> Self {
        // Keep SQLite's affinity precedence, with untyped columns read as text.
        let data_type = data_type.to_ascii_uppercase();
        if strict && data_type == "ANY" {
            Self::Any
        } else if data_type.contains("INT") {
            Self::Numeric
        } else if data_type.is_empty()
            || ["CHAR", "CLOB", "TEXT"]
                .iter()
                .any(|kind| data_type.contains(kind))
        {
            Self::Text
        } else if data_type.contains("BLOB") {
            Self::Binary
        } else {
            Self::Numeric
        }
    }

    fn bind(self, value: Value) -> Option<Value> {
        Some(match (self, value) {
            (_, Value::Null) => Value::Null,
            (Self::Binary, Value::Text(value)) => Value::Bytes(STANDARD.decode(value).ok()?),
            (Self::Binary, _) => return None,
            (Self::Text, Value::Int(value)) => Value::Text(value.to_string()),
            (Self::Text, Value::Real(value)) => Value::Text(value.to_string()),
            (Self::Numeric, Value::Text(text)) => {
                if let Ok(value) = text.parse::<i64>() {
                    Value::Int(value)
                } else if let Ok(value) = text.parse::<f64>()
                    && !value.is_nan()
                {
                    Value::Real(value)
                } else {
                    Value::Text(text)
                }
            }
            (_, value) => value,
        })
    }
}

fn import_csv(
    connection: &Connection,
    table: &str,
    columns: &[ImportColumn],
    input: impl Read,
    operation: &Operation,
) -> Result<usize, TransferError> {
    let mut reader = CsvReader::new(BufReader::new(input)).map_err(TransferError::Csv)?;
    let input_columns = reader
        .columns()
        .iter()
        .map(|name| import_column_index(columns, name))
        .collect::<Result<Vec<_>, _>>()?;
    let layout: Vec<_> = input_columns
        .iter()
        .copied()
        .filter(|&index| !columns[index].generated)
        .collect();
    let mut statement = prepare_import(connection, table, columns, &layout)?;
    let mut row_number = 0;
    let mut count = 0;
    while let Some(row) = reader.read_row().map_err(TransferError::Csv)? {
        operation.check().map_err(TransferError::Connection)?;
        row_number += 1;
        let values = row
            .into_iter()
            .zip(&input_columns)
            .filter(|&(_, &index)| !columns[index].generated)
            .map(|(value, _)| value.map_or(Value::Null, Value::Text));
        count += insert_import_row(&mut statement, columns, &layout, values, row_number)?;
    }
    Ok(count)
}

fn import_json(
    connection: &Connection,
    table: &str,
    columns: &[ImportColumn],
    input: impl Read,
    operation: &Operation,
) -> Result<usize, TransferError> {
    let rows = read_json(input).map_err(TransferError::Json)?;
    let mut statements = HashMap::new();
    let mut count = 0;
    for (index, row) in rows.into_iter().enumerate() {
        operation.check().map_err(TransferError::Connection)?;
        let mut fields = row
            .into_iter()
            .map(|(name, value)| Ok((import_column_index(columns, &name)?, value)))
            .collect::<Result<Vec<_>, TransferError>>()?;
        // Table exports include generated values for inspection. SQLite recalculates them on import.
        fields.retain(|(index, _)| !columns[*index].generated);
        fields.sort_unstable_by_key(|(column, _)| *column);
        let (layout, values): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
        // Missing keys need different INSERTs for SQLite to apply its defaults.
        let statement = match statements.entry(layout.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                entry.insert(prepare_import(connection, table, columns, &layout)?)
            }
        };
        count += insert_import_row(statement, columns, &layout, values.into_iter(), index + 1)?;
    }
    Ok(count)
}

fn import_column_index(columns: &[ImportColumn], name: &str) -> Result<usize, TransferError> {
    columns
        .iter()
        .position(|column| column.name == name)
        .ok_or_else(|| TransferError::UnknownColumn(name.into()))
}

fn prepare_import<'a>(
    connection: &'a Connection,
    table: &str,
    columns: &[ImportColumn],
    layout: &[usize],
) -> Result<Statement<'a>, TransferError> {
    let sql = if layout.is_empty() {
        format!("INSERT INTO {table} DEFAULT VALUES")
    } else {
        let names: Vec<_> = layout
            .iter()
            .map(|&index| quote_transfer_identifier(&columns[index].name))
            .collect();
        let placeholders = vec!["?"; layout.len()].join(", ");
        format!(
            "INSERT INTO {table} ({}) VALUES ({placeholders})",
            names.join(", ")
        )
    };
    connection.prepare(&sql).map_err(transfer_query)
}

fn insert_import_row(
    statement: &mut Statement<'_>,
    columns: &[ImportColumn],
    layout: &[usize],
    values: impl Iterator<Item = Value>,
    row: usize,
) -> Result<usize, TransferError> {
    let parameters = layout
        .iter()
        .zip(values)
        .map(|(&index, value)| {
            let column = &columns[index];
            column
                .storage
                .bind(value)
                .ok_or_else(|| TransferError::InvalidBinary {
                    row,
                    column: column.name.clone(),
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    statement
        .execute(params_from_iter(parameters.iter().map(sqlite_parameter)))
        .map_err(|error| TransferError::Insert {
            row,
            error: query_error(error),
        })
}

fn sqlite_editability(
    connection: &Connection,
    statement: &Statement<'_>,
    sql: &str,
) -> Result<GridMetadata, ReadOnlyReason> {
    use ReadOnlyReason::*;

    // SQLite can report underlying base-table origins even for views or self-joins.
    let (database, source) = direct_select_source(sql)?;
    let source_info = connection
        .query_row(
            "SELECT schema, name, type, wr FROM pragma_table_list(?1)
             WHERE name = ?1 COLLATE NOCASE AND (?2 IS NULL OR schema = ?2 COLLATE NOCASE)
             ORDER BY CASE schema WHEN 'temp' THEN 0 WHEN 'main' THEN 1 ELSE 2 END
             LIMIT 1",
            params![source, database],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            },
        )
        .optional()
        .map_err(|_| MetadataUnavailable)?;
    let Some((schema, table, kind, without_rowid)) = source_info else {
        return Err(NotBaseTable);
    };
    if kind == "view" {
        return Err(View);
    }
    // A dedicated submit connection can only address the configured database.
    if kind != "table" || schema != "main" || !statement.readonly() {
        return Err(NotBaseTable);
    }
    let origins = statement
        .columns_with_metadata()
        .map(|column| {
            let name = column.origin_name().ok_or(ExpressionColumn)?;
            if column.database_name() != Some(schema.as_str())
                || column.table_name() != Some(table.as_str())
            {
                return Err(SeveralTables);
            }
            Ok(name.to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (columns, mut primary_key) =
        read_columns(connection, &schema, &table).map_err(|_| MetadataUnavailable)?;

    let use_rowid = primary_key.is_empty()
        && !without_rowid
        && !columns
            .iter()
            .any(|column| column.name.eq_ignore_ascii_case("rowid"))
        && origins.iter().any(|origin| origin == "rowid");
    if use_rowid {
        primary_key.push("rowid".into());
    } else if primary_key.is_empty() {
        return Err(NoPrimaryKey);
    }
    let key_columns = primary_key
        .iter()
        .map(|key| {
            origins
                .iter()
                .position(|column| column == key)
                .ok_or(MissingPrimaryKey)
        })
        .collect::<Result<_, _>>()?;
    let columns = origins
        .into_iter()
        .map(|origin| {
            let data_type = if use_rowid && origin == "rowid" {
                "INTEGER".into()
            } else {
                columns
                    .iter()
                    .find(|column| column.name == origin)
                    .ok_or(MetadataUnavailable)?
                    .data_type
                    .clone()
            };
            Ok(GridColumn {
                name: origin,
                data_type,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(GridMetadata {
        schema: Some(schema),
        table,
        columns,
        key_columns,
    })
}

fn direct_select_source(sql: &str) -> Result<(Option<String>, String), ReadOnlyReason> {
    use ReadOnlyReason::*;

    let mut tokens = sqlite_top_level_tokens(sql).peekable();
    if !tokens
        .next()
        .is_some_and(|token| token.eq_ignore_ascii_case("select"))
    {
        return Err(NotBaseTable);
    }
    if !tokens.any(|token| token.eq_ignore_ascii_case("from")) {
        return Err(ExpressionColumn);
    }
    let first = sqlite_identifier(tokens.next().ok_or(NotBaseTable)?).ok_or(NotBaseTable)?;
    let source = if tokens.next_if_eq(&".").is_some() {
        let table = sqlite_identifier(tokens.next().ok_or(NotBaseTable)?).ok_or(NotBaseTable)?;
        (Some(first), table)
    } else {
        (None, first)
    };
    if tokens.peek() == Some(&"(") {
        return Err(NotBaseTable);
    }
    let mut in_from = true;
    for token in tokens {
        let keyword = |word| token.eq_ignore_ascii_case(word);
        if ["union", "intersect", "except", "join"]
            .into_iter()
            .any(keyword)
            || (in_from && token == ",")
        {
            return Err(SeveralTables);
        }
        if ["where", "group", "having", "order", "limit"]
            .into_iter()
            .any(keyword)
        {
            in_from = false;
        }
    }
    Ok(source)
}

fn sqlite_identifier(token: &str) -> Option<String> {
    let quote = token.chars().next()?;
    match quote {
        '\'' => Some(
            token
                .strip_prefix(quote)?
                .strip_suffix(quote)?
                .replace("''", "'"),
        ),
        '"' => Some(
            token
                .strip_prefix(quote)?
                .strip_suffix(quote)?
                .replace("\"\"", "\""),
        ),
        '`' => Some(
            token
                .strip_prefix(quote)?
                .strip_suffix(quote)?
                .replace("``", "`"),
        ),
        '[' => Some(token.strip_prefix('[')?.strip_suffix(']')?.into()),
        character if character.is_alphanumeric() || character == '_' || !character.is_ascii() => {
            Some(token.into())
        }
        _ => None,
    }
}

fn read_schema(connection: &Connection) -> rusqlite::Result<Schema> {
    let mut statement = connection.prepare(
        "SELECT name, type FROM main.sqlite_schema
         WHERE type IN ('table', 'view') AND name NOT GLOB 'sqlite_*'
         ORDER BY name",
    )?;
    let mut tables = statement
        .query_and_then([], |row| {
            let name: String = row.get(0)?;
            let kind = if row.get_ref(1)?.as_str()? == "view" {
                TableKind::View
            } else {
                TableKind::Table
            };
            let (columns, primary_key, unresolved) = match read_columns(connection, "main", &name) {
                Ok((columns, primary_key)) => (columns, primary_key, None),
                Err(error)
                    if error.sqlite_error().is_some_and(|error| {
                        error.extended_code == rusqlite::ffi::SQLITE_ERROR
                    }) =>
                {
                    (Vec::new(), Vec::new(), Some(query_error(error)))
                }
                Err(error) => return Err(error),
            };
            let (foreign_keys, indexes) = if unresolved.is_some() {
                (Vec::new(), Vec::new())
            } else {
                (
                    read_foreign_keys(connection, &name)?,
                    read_indexes(connection, &name)?,
                )
            };
            Ok::<_, rusqlite::Error>(Table {
                schema: Some("main".into()),
                name,
                kind,
                unresolved,
                columns,
                primary_key,
                foreign_keys,
                indexes,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    resolve_foreign_keys(&mut tables);
    Ok(Schema { tables })
}

fn read_columns(
    connection: &Connection,
    database: &str,
    table: &str,
) -> rusqlite::Result<(Vec<Column>, Vec<String>)> {
    let mut statement = connection.prepare(
        r#"SELECT name, cid, type, "notnull", dflt_value, pk
           FROM pragma_table_xinfo(?1, ?2) ORDER BY cid"#,
    )?;
    let mut columns = Vec::new();
    let mut primary_key = Vec::new();
    let mut rows = statement.query(params![table, database])?;
    while let Some(row) = rows.next()? {
        let column = Column {
            name: row.get(0)?,
            ordinal: row.get(1)?,
            data_type: row.get(2)?,
            nullable: !row.get::<_, bool>(3)?,
            default: row.get(4)?,
        };
        let position: u32 = row.get(5)?;
        if position != 0 {
            primary_key.push((position, column.name.clone()));
        }
        columns.push(column);
    }
    primary_key.sort_unstable_by_key(|(position, _)| *position);
    let primary_key: Vec<_> = primary_key.into_iter().map(|(_, name)| name).collect();
    // An INTEGER PRIMARY KEY alias of rowid can report notnull=0. A PRIMARY KEY
    // backed by an index (for example, INTEGER PRIMARY KEY DESC) is different.
    if let [key] = primary_key.as_slice()
        && let Some(column) = columns.iter_mut().find(|column| {
            column.name == *key
                && column.nullable
                && column.data_type.eq_ignore_ascii_case("INTEGER")
        })
        && !connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_index_list(?1, ?2) WHERE origin = 'pk')",
            params![table, database],
            |row| row.get::<_, bool>(0),
        )?
    {
        column.nullable = false;
    }
    Ok((columns, primary_key))
}

fn read_foreign_keys(connection: &Connection, table: &str) -> rusqlite::Result<Vec<ForeignKey>> {
    let mut statement = connection.prepare(
        r#"SELECT "table", "from", "to", on_update, on_delete, seq
           FROM pragma_foreign_key_list(?1, 'main') ORDER BY id, seq"#,
    )?;
    let mut rows = statement.query([table])?;
    let mut keys: Vec<ForeignKey> = Vec::new();
    while let Some(row) = rows.next()? {
        if row.get::<_, u32>(5)? == 0 {
            keys.push(ForeignKey {
                name: None,
                columns: Vec::new(),
                referenced: ForeignKeyTarget {
                    schema: Some("main".into()),
                    table: row.get(0)?,
                    columns: Vec::new(),
                },
                on_update: row.get(3)?,
                on_delete: row.get(4)?,
                dangling: false,
            });
        }
        let key = keys
            .last_mut()
            .expect("foreign key begins at sequence zero");
        key.columns.push(row.get(1)?);
        if let Some(column) = row.get::<_, Option<String>>(2)? {
            key.referenced.columns.push(column);
        }
    }
    Ok(keys)
}

fn resolve_foreign_keys(tables: &mut [Table]) {
    // Take one child table's keys out so that self-references use the same lookup.
    for index in 0..tables.len() {
        let mut keys = std::mem::take(&mut tables[index].foreign_keys);
        for key in &mut keys {
            let Some(parent) = tables.iter().find(|table| {
                table.kind == TableKind::Table
                    && table.schema == key.referenced.schema
                    && table.name.eq_ignore_ascii_case(&key.referenced.table)
            }) else {
                key.dangling = true;
                continue;
            };
            key.referenced.table.clone_from(&parent.name);
            if key.referenced.columns.is_empty() {
                key.referenced.columns.clone_from(&parent.primary_key);
            }
            key.dangling = key.referenced.columns.len() != key.columns.len();
            for name in &mut key.referenced.columns {
                if let Some(column) = parent
                    .columns
                    .iter()
                    .find(|column| column.name.eq_ignore_ascii_case(name))
                {
                    name.clone_from(&column.name);
                } else {
                    key.dangling = true;
                }
            }
        }
        tables[index].foreign_keys = keys;
    }
}

fn read_indexes(connection: &Connection, table: &str) -> rusqlite::Result<Vec<Index>> {
    let mut indexes = connection
        .prepare(r#"SELECT name, "unique" FROM pragma_index_list(?1, 'main') ORDER BY name"#)?;
    let mut columns =
        connection.prepare("SELECT name FROM pragma_index_info(?1, 'main') ORDER BY seqno")?;
    indexes
        .query_and_then([table], |row| {
            let name: String = row.get(0)?;
            let key_columns = columns
                .query_map([&name], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            Ok::<_, rusqlite::Error>(Index {
                name,
                columns: key_columns,
                unique: row.get(1)?,
            })
        })?
        .collect()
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
        admission.operation().check()?;
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map(Self)
            .map_err(|_| Error::SqliteOpen)
    }

    fn close(self) -> Result<(), Error> {
        self.0.close().map_err(|_| Error::SqliteClose)
    }
}

#[cfg(test)]
mod tests {
    use crate::{DataSource, EngineKind, Gate, SafeMode, Sources};

    use super::*;

    #[test]
    fn dedicated_open_rechecks_safe_mode_after_admission() {
        let root = tempfile::tempdir().unwrap();
        let app_support = tempfile::tempdir().unwrap();
        tempest_project::TrustStore::load(app_support.path())
            .trust(root.path())
            .unwrap();
        Connection::open(root.path().join("sample.db")).unwrap();
        Sources::new(root.path())
            .save(
                app_support.path(),
                "sample",
                &DataSource {
                    name: "Sample".into(),
                    engine: EngineKind::Sqlite,
                    path: Some("sample.db".into()),
                    host: None,
                    port: None,
                    database: None,
                    user: None,
                    tls: None,
                },
            )
            .unwrap();
        let safe_mode = SafeMode::default();
        let gate = Gate::new(app_support.path(), safe_mode.clone());
        let admission = gate.admit(root.path(), "sample").unwrap();
        safe_mode.set_enabled(true);
        assert!(matches!(Sqlite::open(&admission), Err(Error::SafeMode)));
    }
}
