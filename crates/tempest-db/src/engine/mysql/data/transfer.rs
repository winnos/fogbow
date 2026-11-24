use std::{
    collections::HashMap,
    io::{BufReader, Read, Write},
};

use tokio::sync::mpsc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mysql_async::{
    Conn, Params, Statement, Transaction, TxOpts, Value as MysqlValue, prelude::Queryable,
};

use crate::{
    Admission, CsvReader, Error, JsonRow, TransferError, TransferFormat, Value, read_json,
    service::{Operation, RuntimeThread},
    transfer::{RowWriter, wait_for_channel},
};

use super::super::decode_row;
use super::catalog::{current_database, write_target};
use super::{
    Mysql, complete, identifier, parameter, qualified, query_error, receive, start_operation,
};

impl Mysql {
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
        let outcome = start_operation(
            &runtime,
            admission,
            super::ConnectionPurpose::Query,
            TransferError::Connection,
            move |conn| Box::pin(read_export(conn, table, send)),
        )?;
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
            super::ConnectionPurpose::Query,
            TransferError::Connection,
            move |conn| {
                Box::pin(async move {
                    let mut transaction = conn
                        .start_transaction(TxOpts::default())
                        .await
                        .map_err(transfer_query)?;
                    let result = insert_input(&mut transaction, &table, rows).await;
                    complete(transaction, result, transfer_query).await
                })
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
    conn: &mut Conn,
    name: String,
    send: mpsc::Sender<ExportPart>,
) -> Result<(), TransferError> {
    let (schema, name) = resolve_table(conn, &name).await?;
    let table = qualified(&schema, &name).map_err(TransferError::Query)?;
    let mut rows = conn
        .query_iter(format!("SELECT * FROM {table}"))
        .await
        .map_err(transfer_query)?;
    let columns = rows
        .columns_ref()
        .iter()
        .map(|column| column.name_str().into_owned())
        .collect();
    if send.send(ExportPart::Columns(columns)).await.is_err() {
        return Ok(());
    }
    while let Some(row) = rows.next().await.map_err(transfer_query)? {
        if send.send(ExportPart::Row(decode_row(row))).await.is_err() {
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

async fn resolve_table(
    conn: &mut impl Queryable,
    name: &str,
) -> Result<(String, String), TransferError> {
    let schema = current_database(conn)
        .await
        .map_err(transfer_query)?
        .ok_or(TransferError::MissingTable)?;
    let exact_name: Option<String> = conn
        .exec_first(
            "SELECT TABLE_NAME FROM information_schema.TABLES
         WHERE TABLE_SCHEMA = DATABASE() AND CAST(TABLE_NAME AS BINARY) = CAST(? AS BINARY)
           AND TABLE_TYPE IN ('BASE TABLE', 'VIEW')",
            (name,),
        )
        .await
        .map_err(transfer_query)?;
    Ok((schema, exact_name.ok_or(TransferError::MissingTable)?))
}

struct ImportColumn {
    name: String,
    sql_name: String,
    binary: bool,
}

async fn insert_input(
    transaction: &mut Transaction<'_>,
    name: &str,
    mut rows: mpsc::Receiver<ImportPart>,
) -> Result<usize, TransferError> {
    let (schema, name) = resolve_table(transaction, name).await?;
    let table = qualified(&schema, &name).map_err(TransferError::Query)?;
    if !write_target(transaction, &schema, &name, &table)
        .await
        .map_err(transfer_query)?
    {
        return Err(TransferError::Connection(Error::Unsupported));
    }
    let columns = import_columns(transaction, &name).await?;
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
    let mut prepared: Option<(Vec<usize>, Statement)> = None;
    let mut number = 0;
    while let Some(part) = rows.recv().await {
        match part {
            ImportPart::End => return Ok(number),
            ImportPart::Header(header) => {
                for name in header {
                    column_index(&name)?;
                }
            }
            ImportPart::Row(row) => {
                number += 1;
                let insert_error = |error| TransferError::Insert {
                    row: number,
                    error: query_error(error),
                };
                let mut fields = row
                    .into_iter()
                    .map(|(name, value)| Ok((column_index(&name)?, value)))
                    .collect::<Result<Vec<_>, TransferError>>()?;
                fields.sort_unstable_by_key(|(index, _)| *index);
                let (layout, values): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
                let values = layout
                    .iter()
                    .zip(values)
                    .map(|(&index, value)| import_parameter(&columns[index], value, number))
                    .collect::<Result<_, _>>()?;
                if !prepared
                    .as_ref()
                    .is_some_and(|(previous, _)| *previous == layout)
                {
                    let sql = insert_sql(&table, &columns, &layout);
                    let statement = transaction.prep(sql).await.map_err(insert_error)?;
                    prepared = Some((layout, statement));
                }
                let (_, statement) = prepared.as_ref().expect("insert prepared");
                transaction
                    .exec_drop(statement, Params::Positional(values))
                    .await
                    .map_err(insert_error)?;
            }
        }
    }
    // Parsing failure or unwinding drops the channel before End, causing rollback.
    Err(TransferError::Connection(Error::SessionClosed))
}

async fn import_columns(
    transaction: &mut Transaction<'_>,
    name: &str,
) -> Result<Vec<ImportColumn>, TransferError> {
    let columns: Vec<(String, String)> = transaction
        .exec(
            "SELECT COLUMN_NAME, DATA_TYPE FROM information_schema.COLUMNS
         WHERE TABLE_SCHEMA = DATABASE() AND CAST(TABLE_NAME AS BINARY) = CAST(? AS BINARY)
         ORDER BY ORDINAL_POSITION",
            (name,),
        )
        .await
        .map_err(transfer_query)?;
    columns
        .into_iter()
        .map(|(name, data_type)| {
            Ok(ImportColumn {
                sql_name: identifier(&name).map_err(TransferError::Query)?,
                name,
                binary: matches!(
                    data_type.as_str(),
                    "bit"
                        | "binary"
                        | "varbinary"
                        | "tinyblob"
                        | "blob"
                        | "mediumblob"
                        | "longblob"
                ),
            })
        })
        .collect()
}

fn insert_sql(table: &str, columns: &[ImportColumn], layout: &[usize]) -> String {
    let names = layout
        .iter()
        .map(|&index| columns[index].sql_name.as_str())
        .collect::<Vec<_>>();
    let placeholders = vec!["?"; layout.len()];
    format!(
        "INSERT INTO {table} ({}) VALUES ({})",
        names.join(", "),
        placeholders.join(", ")
    )
}

fn import_parameter(
    column: &ImportColumn,
    value: Value,
    row: usize,
) -> Result<MysqlValue, TransferError> {
    if column.binary
        && let Value::Text(encoded) = &value
    {
        return STANDARD
            .decode(encoded)
            .map(MysqlValue::Bytes)
            .map_err(|_| TransferError::InvalidBinary {
                row,
                column: column.name.clone(),
            });
    }
    Ok(parameter(&value))
}

fn transfer_query(error: mysql_async::Error) -> TransferError {
    TransferError::Query(query_error(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysql_import_binds_decoded_bytes_and_preserves_empty_text() {
        let column = |binary| ImportColumn {
            name: "payload".into(),
            sql_name: "`payload`".into(),
            binary,
        };
        assert_eq!(
            import_parameter(&column(true), Value::Text("AApc".into()), 1).unwrap(),
            MysqlValue::Bytes(vec![0, 10, 92])
        );
        assert_eq!(
            import_parameter(&column(false), Value::Text(String::new()), 1).unwrap(),
            MysqlValue::Bytes(Vec::new())
        );
        assert_eq!(
            import_parameter(&column(true), Value::Null, 2).unwrap(),
            MysqlValue::NULL
        );
        assert!(matches!(
            import_parameter(&column(true), Value::Text("!".into()), 3),
            Err(TransferError::InvalidBinary { row: 3, .. })
        ));
    }
}

#[cfg(test)]
#[test]
fn mysql_export_leaves_json_incomplete_if_the_producer_ends_early() {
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
    let error = crate::QueryError::Mysql(Some(1317));
    done.send(Err(TransferError::Query(error))).unwrap();
    assert!(matches!(
        write_export(rows, TransferFormat::Json, &mut output, &guard, outcome),
        Err(TransferError::Query(actual)) if actual == error
    ));
    assert!(output.ends_with(b"1}"), "expected an incomplete JSON array");
}
