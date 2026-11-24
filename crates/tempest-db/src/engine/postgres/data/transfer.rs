use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    io::{BufReader, Read, Write},
};

use tokio::sync::mpsc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use tokio_postgres::{
    Client, GenericClient, Statement, Transaction,
    types::{Kind, Type},
};

use crate::{
    Admission, CsvReader, Error, JsonRow, QueryError, TransferError, TransferFormat, Value,
    read_json,
    service::{Operation, RuntimeThread},
    sqlgen::quote_identifier,
    transfer::{RowWriter, wait_for_channel},
};

use super::super::next_row;
use super::catalog::{ATTRIBUTES, cast_type};
use super::{
    Postgres, complete_transaction, qualified, query_error, receive, start_operation,
    text_parameter,
};

impl Postgres {
    pub(crate) fn export_table(
        admission: Admission,
        table: &str,
        format: TransferFormat,
        output: impl Write,
    ) -> Result<(), TransferError> {
        let runtime = RuntimeThread::start().map_err(TransferError::Connection)?;
        let (send, rows) = mpsc::channel(16);
        let table = table.to_owned();
        let guard = admission.operation().clone();
        let outcome = start_operation(&runtime, admission, TransferError::Connection, |client| {
            read_export(client, table, send)
        })?;
        write_export(rows, format, output, &guard, outcome)
    }

    pub(crate) fn import_table(
        admission: Admission,
        table: &str,
        format: TransferFormat,
        input: impl Read,
    ) -> Result<usize, TransferError> {
        let runtime = RuntimeThread::start().map_err(TransferError::Connection)?;
        let (send, rows) = mpsc::channel(16);
        let table = table.to_owned();
        let outcome = start_operation(
            &runtime,
            admission,
            TransferError::Connection,
            |mut client| async move {
                let transaction = client.transaction().await.map_err(transfer_query)?;
                let result = insert_input(&transaction, &table, rows).await;
                complete_transaction(transaction, result, transfer_query).await
            },
        )?;
        let parsed = parse_input(send, format, input);
        let database = receive(outcome, TransferError::Connection);
        if matches!(database, Err(TransferError::Connection(Error::SafeMode))) {
            return database;
        }
        parsed?;
        database
    }
}

enum ExportPart {
    Columns(Vec<String>),
    Row(Vec<Value>),
}

async fn read_export(
    client: Client,
    table: String,
    send: mpsc::Sender<ExportPart>,
) -> Result<(), TransferError> {
    let relation = resolve_table(&client, &table, false).await?;
    let sql = format!("SELECT * FROM {}", relation.name);
    let statement = client.prepare(&sql).await.map_err(transfer_query)?;
    let columns = statement
        .columns()
        .iter()
        .map(|column| column.name().to_owned())
        .collect();
    let types: Vec<_> = statement
        .columns()
        .iter()
        .map(|column| column.type_().clone())
        .collect();
    drop(statement);
    if send.send(ExportPart::Columns(columns)).await.is_err() {
        return Ok(());
    }
    let mut stream = Some(Box::pin(
        client
            .simple_query_raw(&sql)
            .await
            .map_err(transfer_query)?,
    ));
    use futures_util::StreamExt;
    match stream
        .as_mut()
        .expect("open PostgreSQL query")
        .next()
        .await
        .transpose()
        .map_err(transfer_query)?
    {
        Some(tokio_postgres::SimpleQueryMessage::RowDescription(_)) => {}
        _ => return Err(TransferError::Query(QueryError::Postgres(None))),
    }
    while let Some(row) = next_row(&mut stream, &types)
        .await
        .map_err(TransferError::Query)?
    {
        if send.send(ExportPart::Row(row)).await.is_err() {
            break;
        }
    }
    Ok(())
}

fn write_export(
    mut rows: mpsc::Receiver<ExportPart>,
    format: TransferFormat,
    output: impl Write,
    guard: &Operation,
    outcome: std::sync::mpsc::Receiver<Result<(), TransferError>>,
) -> Result<(), TransferError> {
    let columns = match wait_for_channel(rows.recv()) {
        Some(ExportPart::Columns(columns)) => Some(columns),
        _ => None,
    };
    let written = (|| -> Result<_, TransferError> {
        let Some(columns) = &columns else {
            // Opening the connection or preparing the query may have failed.
            return Ok(None);
        };
        let mut writer = RowWriter::new(format, output, columns)?;
        while let Some(ExportPart::Row(row)) = wait_for_channel(rows.recv()) {
            guard.check().map_err(TransferError::Connection)?;
            writer.write_row(&row)?;
        }
        Ok(Some(writer))
    })();
    // A writer error must release the producer before waiting for its outcome.
    drop(rows);
    let database = receive(outcome, TransferError::Connection);
    guard.check().map_err(TransferError::Connection)?;
    let writer = written?;
    database?;
    if let Some(writer) = writer {
        writer.finish()?;
    }
    Ok(())
}

enum ImportPart {
    Header(Vec<String>),
    Row(JsonRow),
    End,
}

fn parse_input(
    send: mpsc::Sender<ImportPart>,
    format: TransferFormat,
    input: impl Read,
) -> Result<(), TransferError> {
    let send = |part| wait_for_channel(send.send(part));
    match format {
        TransferFormat::Csv => {
            let mut reader = CsvReader::new(BufReader::new(input)).map_err(TransferError::Csv)?;
            let columns = reader.columns().to_owned();
            if send(ImportPart::Header(columns.clone())).is_err() {
                return Ok(());
            }
            while let Some(row) = reader.read_row().map_err(TransferError::Csv)? {
                let fields = columns
                    .iter()
                    .cloned()
                    .zip(
                        row.into_iter()
                            .map(|cell| cell.map_or(Value::Null, Value::Text)),
                    )
                    .collect();
                if send(ImportPart::Row(fields)).is_err() {
                    return Ok(());
                }
            }
        }
        TransferFormat::Json => {
            for row in read_json(input).map_err(TransferError::Json)? {
                if send(ImportPart::Row(row)).is_err() {
                    return Ok(());
                }
            }
        }
    }
    let _ = send(ImportPart::End);
    Ok(())
}

struct Relation {
    oid: u32,
    name: String,
}

async fn resolve_table(
    client: &impl GenericClient,
    table: &str,
    for_import: bool,
) -> Result<Relation, TransferError> {
    let row = client
        .query_opt(
            "
        SELECT c.oid, n.nspname::text, c.relname::text, c.relkind::text
        FROM pg_catalog.pg_class c
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE c.oid = pg_catalog.to_regclass($1)::oid
        ",
            &[&table],
        )
        .await
        .map_err(transfer_query)?
        .ok_or(TransferError::MissingTable)?;
    let kind: &str = row.try_get(3).map_err(transfer_query)?;
    if !(matches!(kind, "r" | "p") || !for_import && matches!(kind, "f" | "v" | "m")) {
        return Err(TransferError::MissingTable);
    }
    Ok(Relation {
        oid: row.try_get(0).map_err(transfer_query)?,
        name: qualified(
            row.try_get(1).map_err(transfer_query)?,
            row.try_get(2).map_err(transfer_query)?,
        )
        .map_err(TransferError::Query)?,
    })
}

struct ImportColumn {
    name: String,
    sql_name: String,
    sql_type: String,
    binary: bool,
}

async fn insert_input(
    transaction: &Transaction<'_>,
    table: &str,
    mut rows: mpsc::Receiver<ImportPart>,
) -> Result<usize, TransferError> {
    let relation = resolve_table(transaction, table, true).await?;
    let columns = import_columns(transaction, relation.oid).await?;
    let by_name: HashMap<_, _> = columns
        .iter()
        .enumerate()
        .map(|(index, column)| (column.name.as_str(), index))
        .collect();
    let column_index = |name: &str| {
        by_name
            .get(name)
            .copied()
            .ok_or_else(|| TransferError::UnknownColumn(name.into()))
    };
    let mut prepared = HashMap::new();
    let mut number = 0;
    let mut count = 0;
    while let Some(part) = rows.recv().await {
        match part {
            ImportPart::End => return Ok(count),
            ImportPart::Header(header) => {
                for name in header {
                    column_index(&name)?;
                }
            }
            ImportPart::Row(row) => {
                number += 1;
                let mut fields = row
                    .into_iter()
                    .map(|(name, value)| Ok((column_index(&name)?, value)))
                    .collect::<Result<Vec<_>, TransferError>>()?;
                fields.sort_unstable_by_key(|(column, _)| *column);
                let (layout, values): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
                let parameters = layout
                    .iter()
                    .zip(values)
                    .map(|(&column, value)| import_parameter(&columns[column], value, number))
                    .collect::<Result<Vec<_>, _>>()?;
                let statement = match prepared.entry(layout) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        let statement =
                            prepare_insert(transaction, &relation.name, &columns, entry.key())
                                .await
                                .map_err(|error| TransferError::Insert {
                                    row: number,
                                    error: query_error(error),
                                })?;
                        entry.insert(statement)
                    }
                };
                count += transaction
                    .execute_raw(&*statement, &parameters)
                    .await
                    .map_err(|error| TransferError::Insert {
                        row: number,
                        error: query_error(error),
                    })? as usize;
            }
        }
    }
    // A producer that failed or unwound never sends End.
    Err(TransferError::Connection(Error::SessionClosed))
}

async fn import_columns(
    transaction: &Transaction<'_>,
    oid: u32,
) -> Result<Vec<ImportColumn>, TransferError> {
    const BINARY_TYPES: &str = "
        WITH RECURSIVE binary_types(oid) AS (
            SELECT 'pg_catalog.bytea'::pg_catalog.regtype::oid
            UNION ALL
            SELECT t.oid FROM pg_catalog.pg_type t JOIN binary_types b ON t.typbasetype = b.oid
        )
        SELECT oid FROM binary_types";
    let binary_types: HashSet<u32> = transaction
        .query(BINARY_TYPES, &[])
        .await
        .map_err(transfer_query)?
        .iter()
        .map(|row| row.try_get(0))
        .collect::<Result<_, _>>()
        .map_err(transfer_query)?;
    let rows = transaction
        .query(ATTRIBUTES, &[&[oid].as_slice()])
        .await
        .map_err(transfer_query)?;
    rows.into_iter()
        .map(|row| {
            let name: String = row.try_get(2).map_err(transfer_query)?;
            let sql_name = quote_identifier(&name, crate::Dialect::Postgres)
                .map_err(|_| TransferError::Query(QueryError::Postgres(None)))?;
            Ok(ImportColumn {
                name,
                sql_name,
                sql_type: cast_type(&row).map_err(TransferError::Query)?,
                binary: binary_types.contains(&row.try_get(8).map_err(transfer_query)?),
            })
        })
        .collect()
}

fn import_parameter(
    column: &ImportColumn,
    value: Value,
    row: usize,
) -> Result<Option<String>, TransferError> {
    let invalid_binary = || TransferError::InvalidBinary {
        row,
        column: column.name.clone(),
    };
    let value = match value {
        Value::Text(encoded) if column.binary => {
            Value::Bytes(STANDARD.decode(encoded).map_err(|_| invalid_binary())?)
        }
        Value::Int(_) | Value::Real(_) if column.binary => return Err(invalid_binary()),
        value => value,
    };
    Ok(text_parameter(&value))
}

async fn prepare_insert(
    transaction: &Transaction<'_>,
    qualified: &str,
    columns: &[ImportColumn],
    layout: &[usize],
) -> Result<Statement, tokio_postgres::Error> {
    let sql = if layout.is_empty() {
        format!("INSERT INTO {qualified} DEFAULT VALUES")
    } else {
        let names: Vec<_> = layout
            .iter()
            .map(|&column| columns[column].sql_name.as_str())
            .collect();
        let parameters: Vec<_> = layout
            .iter()
            .enumerate()
            .map(|(index, &column)| format!("${}::{}", index + 1, columns[column].sql_type))
            .collect();
        format!(
            "INSERT INTO {qualified} ({}) VALUES ({})",
            names.join(", "),
            parameters.join(", ")
        )
    };
    transaction
        .prepare_typed(&sql, &vec![Type::TEXT; layout.len()])
        .await
}

fn transfer_query(error: tokio_postgres::Error) -> TransferError {
    TransferError::Query(query_error(error))
}

pub(in crate::engine::postgres) fn decode_value(
    text: &str,
    ty: Option<&Type>,
) -> Result<Value, QueryError> {
    let Some(mut ty) = ty else {
        return Ok(Value::Text(text.into()));
    };
    while let Kind::Domain(base) = ty.kind() {
        ty = base;
    }
    match *ty {
        Type::INT2 | Type::INT4 | Type::INT8 => text
            .parse()
            .map(Value::Int)
            .map_err(|_| QueryError::InvalidText),
        Type::FLOAT4 | Type::FLOAT8 => text
            .parse()
            .map(Value::Real)
            .map_err(|_| QueryError::InvalidText),
        Type::BYTEA => decode_bytea(text)
            .map(Value::Bytes)
            .ok_or(QueryError::InvalidText),
        _ => Ok(Value::Text(text.into())),
    }
}

fn decode_bytea(text: &str) -> Option<Vec<u8>> {
    if let Some(hex) = text.strip_prefix("\\x") {
        if !hex.len().is_multiple_of(2) {
            return None;
        }
        return hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
            .collect();
    }
    let mut bytes = text.bytes();
    let mut decoded = Vec::new();
    while let Some(byte) = bytes.next() {
        match byte {
            b'\\' => match bytes.next()? {
                b'\\' => decoded.push(b'\\'),
                a @ b'0'..=b'3' => {
                    let b = bytes.next()?;
                    let c = bytes.next()?;
                    if !(b'0'..=b'7').contains(&b) || !(b'0'..=b'7').contains(&c) {
                        return None;
                    }
                    decoded.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
                }
                _ => return None,
            },
            byte => decoded.push(byte),
        }
    }
    Some(decoded)
}

#[cfg(test)]
#[test]
fn postgres_export_leaves_json_incomplete_if_the_producer_ends_early() {
    let (sender, rows) = mpsc::channel(2);
    sender
        .try_send(ExportPart::Columns(vec!["item".into()]))
        .ok()
        .unwrap();
    sender
        .try_send(ExportPart::Row(vec![Value::Int(1)]))
        .ok()
        .unwrap();
    // A database error drops the sender after the partial result.
    drop(sender);
    let mut output = Vec::new();
    let guard = crate::SafeMode::default().operation();
    let (done, outcome) = std::sync::mpsc::channel();
    let error = crate::QueryError::Postgres(Some(*b"22012"));
    done.send(Err(TransferError::Query(error))).unwrap();
    assert!(matches!(
        write_export(rows, TransferFormat::Json, &mut output, &guard, outcome),
        Err(TransferError::Query(actual)) if actual == error
    ));
    assert!(output.ends_with(b"1}"), "expected an incomplete JSON array");
}
