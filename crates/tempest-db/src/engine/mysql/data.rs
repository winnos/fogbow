use std::{future::Future, pin::Pin, sync::mpsc};

use futures_util::FutureExt;
use mysql_async::{Conn, Params, Transaction, TxOpts, Value as MysqlValue, prelude::Queryable};

use crate::{
    Admission, Dialect, EditFailure, EditableGrid, Error, Preview, QueryError, SubmitError, Value,
    service::RuntimeThread, sqlgen::quote_identifier,
};

use super::{ConnectionPurpose, connect_for, query_error};

mod catalog;
mod transfer;

pub(super) use catalog::{edit_metadata, editability};

pub(crate) struct Mysql;

impl Mysql {
    pub(crate) fn submit(
        admission: Admission,
        target: EditableGrid,
        preview: Preview,
    ) -> Result<(), SubmitError> {
        let runtime = RuntimeThread::start().map_err(SubmitError::Connection)?;
        let outcome = start_operation(
            &runtime,
            admission,
            ConnectionPurpose::Submit,
            SubmitError::Connection,
            move |conn| Box::pin(submit(conn, target, preview)),
        )?;
        receive(outcome, SubmitError::Connection)
    }
}

async fn submit(
    conn: &mut Conn,
    target: EditableGrid,
    preview: Preview,
) -> Result<(), SubmitError> {
    if preview.statements().is_empty() {
        return Ok(());
    }
    let mut transaction = conn
        .start_transaction(TxOpts::default())
        .await
        .map_err(submit_error)?;
    let result = submit_edits(&mut transaction, &target, &preview).await;
    complete(transaction, result, submit_error).await
}

async fn submit_edits(
    transaction: &mut Transaction<'_>,
    target: &EditableGrid,
    preview: &Preview,
) -> Result<(), SubmitError> {
    let schema = target
        .schema()
        .ok_or(SubmitError::Transaction(QueryError::Mysql(None)))?;
    let table = qualified(schema, target.table()).map_err(SubmitError::Transaction)?;
    if !catalog::write_target(transaction, schema, target.table(), &table)
        .await
        .map_err(submit_error)?
    {
        return Err(SubmitError::Connection(Error::Unsupported));
    }
    for (index, edit) in preview.statements().iter().enumerate() {
        let parameters = Params::Positional(edit.parameters().iter().map(parameter).collect());
        transaction
            .exec_drop(edit.sql(), parameters)
            .await
            .map_err(|error| SubmitError::Edit {
                index,
                failure: EditFailure::Query(query_error(error)),
            })?;
        let affected = transaction.affected_rows();
        if affected != 1 {
            return Err(SubmitError::Edit {
                index,
                failure: EditFailure::AffectedRows(usize::try_from(affected).unwrap_or(usize::MAX)),
            });
        }
    }
    Ok(())
}

fn submit_error(error: mysql_async::Error) -> SubmitError {
    SubmitError::Transaction(query_error(error))
}

type Operation<'a, T, E> = Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'a>>;

fn start_operation<T: Send + 'static, E: Send + 'static>(
    runtime: &RuntimeThread,
    admission: Admission,
    purpose: ConnectionPurpose,
    connection_error: fn(Error) -> E,
    operation: impl FnOnce(&mut Conn) -> Operation<'_, T, E> + Send + 'static,
) -> Result<mpsc::Receiver<Result<T, E>>, E> {
    let (send, receive) = mpsc::sync_channel(1);
    runtime
        .spawn(async move {
            let guard = admission.operation().clone();
            let outcome = match guard
                .run(connect_for(&admission, purpose))
                .await
                .and_then(|result| result)
            {
                Ok(mut conn) => {
                    drop(admission);
                    let result = guard.run(operation(&mut conn)).await;
                    let _ = conn.disconnect().now_or_never();
                    result.map_err(connection_error).and_then(|result| result)
                }
                Err(error) => Err(connection_error(error)),
            };
            let _ = send.send(outcome);
        })
        .map_err(connection_error)?;
    Ok(receive)
}

fn receive<T, E>(
    outcome: mpsc::Receiver<Result<T, E>>,
    connection_error: fn(Error) -> E,
) -> Result<T, E> {
    outcome
        .recv()
        .map_err(|_| connection_error(Error::SessionThreadPanicked))?
}

async fn complete<T, E>(
    transaction: Transaction<'_>,
    result: Result<T, E>,
    error: fn(mysql_async::Error) -> E,
) -> Result<T, E> {
    match result {
        Ok(result) => {
            transaction.commit().await.map_err(error)?;
            Ok(result)
        }
        Err(error) => {
            let _ = transaction.rollback().await;
            Err(error)
        }
    }
}

fn identifier(name: &str) -> Result<String, QueryError> {
    quote_identifier(name, Dialect::Mysql).map_err(|_| QueryError::Mysql(None))
}

fn qualified(schema: &str, table: &str) -> Result<String, QueryError> {
    Ok(format!("{}.{}", identifier(schema)?, identifier(table)?))
}

fn parameter(value: &Value) -> MysqlValue {
    match value {
        Value::Null => MysqlValue::NULL,
        Value::Int(value) => MysqlValue::Int(*value),
        Value::Real(value) => MysqlValue::Double(*value),
        Value::Text(value) => MysqlValue::Bytes(value.as_bytes().to_vec()),
        Value::Bytes(value) => MysqlValue::Bytes(value.clone()),
    }
}
