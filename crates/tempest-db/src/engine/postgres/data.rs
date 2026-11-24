use std::{future::Future, sync::mpsc};

use tokio::task::JoinSet;
use tokio_postgres::{Client, Transaction, types::Type};

use crate::{
    Admission, Dialect, EditFailure, Error, Preview, QueryError, SubmitError, Value,
    service::RuntimeThread, sqlgen::quote_identifier,
};

use super::{Postgres, query_error};

mod catalog;
mod transfer;
pub(super) use catalog::editability;
pub(super) use transfer::decode_value;

impl Postgres {
    pub(crate) fn submit(admission: Admission, preview: Preview) -> Result<(), SubmitError> {
        let runtime = RuntimeThread::start().map_err(SubmitError::Connection)?;
        let outcome = start_operation(
            &runtime,
            admission,
            SubmitError::Connection,
            |mut client| async move {
                let transaction = client
                    .transaction()
                    .await
                    .map_err(submit_transaction_error)?;
                let result = submit_edits(&transaction, &preview).await;
                complete_transaction(transaction, result, submit_transaction_error).await
            },
        )?;
        receive(outcome, SubmitError::Connection)
    }
}

async fn submit_edits(transaction: &Transaction<'_>, preview: &Preview) -> Result<(), SubmitError> {
    for (index, edit) in preview.statements().iter().enumerate() {
        let query_failed = |error| SubmitError::Edit {
            index,
            failure: EditFailure::Query(query_error(error)),
        };
        let values: Vec<_> = edit.parameters().iter().map(text_parameter).collect();
        // Declare every parameter as text so PostgreSQL applies the explicit cast
        // in the preview to the supplied text value.
        let types = vec![Type::TEXT; values.len()];
        let statement = transaction
            .prepare_typed(edit.sql(), &types)
            .await
            .map_err(query_failed)?;
        let affected = transaction
            .execute_raw(&statement, &values)
            .await
            .map_err(query_failed)?;
        if affected != 1 {
            return Err(SubmitError::Edit {
                index,
                failure: EditFailure::AffectedRows(usize::try_from(affected).unwrap_or(usize::MAX)),
            });
        }
    }
    Ok(())
}

pub(super) fn start_operation<T, E, F>(
    runtime: &RuntimeThread,
    admission: Admission,
    connection_error: fn(Error) -> E,
    operation: impl FnOnce(Client) -> F + Send + 'static,
) -> Result<mpsc::Receiver<Result<T, E>>, E>
where
    T: Send + 'static,
    E: Send + 'static,
    F: Future<Output = Result<T, E>> + Send + 'static,
{
    let (send, receive) = mpsc::sync_channel(1);
    runtime
        .spawn(async move {
            let guard = admission.operation().clone();
            let result = match guard
                .run(Postgres::open(&admission))
                .await
                .and_then(|result| result)
            {
                Ok((engine, connection)) => {
                    drop(admission);
                    let mut connections = JoinSet::new();
                    connections.spawn(connection);
                    let result = guard.run(operation(engine.client)).await;
                    connections.shutdown().await;
                    result.map_err(connection_error).and_then(|result| result)
                }
                Err(error) => Err(connection_error(error)),
            };
            let _ = send.send(result);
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

async fn complete_transaction<T, E>(
    transaction: Transaction<'_>,
    operation: Result<T, E>,
    commit_error: fn(tokio_postgres::Error) -> E,
) -> Result<T, E> {
    match operation {
        Ok(result) => {
            transaction.commit().await.map_err(commit_error)?;
            Ok(result)
        }
        Err(error) => {
            let _ = transaction.rollback().await;
            Err(error)
        }
    }
}

fn submit_transaction_error(error: tokio_postgres::Error) -> SubmitError {
    SubmitError::Transaction(query_error(error))
}

fn qualified(schema: &str, name: &str) -> Result<String, QueryError> {
    let identifier =
        |name| quote_identifier(name, Dialect::Postgres).map_err(|_| QueryError::Postgres(None));
    Ok(format!("{}.{}", identifier(schema)?, identifier(name)?))
}

fn text_parameter(value: &Value) -> Option<String> {
    Some(match value {
        Value::Null => return None,
        Value::Int(value) => value.to_string(),
        Value::Real(value) => value.to_string(),
        Value::Text(value) => value.clone(),
        Value::Bytes(bytes) => {
            use std::fmt::Write;
            let mut text = String::from("\\x");
            for byte in bytes {
                let _ = write!(text, "{byte:02x}");
            }
            text
        }
    })
}
