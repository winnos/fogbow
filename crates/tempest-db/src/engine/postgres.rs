use std::{
    future::Future,
    path::PathBuf,
    pin::{Pin, pin},
    sync::mpsc,
    time::Duration,
};

use futures_util::{
    StreamExt,
    future::{Either, select},
};
use tokio::{sync::mpsc::UnboundedReceiver, task::JoinSet, time::timeout};
use tokio_postgres::{
    CancelToken, Client, Config, SimpleQueryMessage, SimpleQueryStream, config::SslMode,
    types::Type,
};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::{
    Admission, DataSource, Dialect, Error, Gate, Page, PageError, QueryError, ReadOnlyReason, Tls,
    Value,
    cancel::{CancelControl, RunSignal, StopReason},
    console::{Command, Execution, TransactionState},
    grid::GridMetadata,
    split::top_level_tokens,
    tls,
};

mod data;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) async fn serve(
    gate: Gate,
    admission: Admission,
    source_id: String,
    commands: UnboundedReceiver<Command>,
    control: &CancelControl,
    ready: mpsc::SyncSender<Result<(), Error>>,
) {
    let (engine, connection) = match admission
        .operation()
        .run(Postgres::open(&admission))
        .await
        .and_then(|result| result)
    {
        Ok(open) => open,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let source = SessionSource {
        gate,
        root: admission.project_root().to_owned(),
        id: source_id,
        source: admission.source().clone(),
    };
    drop(admission);
    let mut connections = JoinSet::new();
    connections.spawn(connection);
    if ready.send(Ok(())).is_ok() {
        engine.serve(commands, control, &source).await;
    }
    connections.shutdown().await;
    assert!(connections.is_empty());
}

pub(crate) struct Postgres {
    client: Client,
    tls: MakeRustlsConnect,
}

impl Postgres {
    async fn open(
        admission: &Admission,
    ) -> Result<
        (
            Self,
            impl Future<Output = Result<(), tokio_postgres::Error>> + Send + use<>,
        ),
        Error,
    > {
        let source = admission.source();
        let credentials = admission.credentials();
        let host = source.host.as_deref().unwrap_or("localhost");
        if host.starts_with('/') {
            return Err(Error::PostgresConnect(None));
        }
        let require_tls = source.effective_tls() == Tls::Require;
        let tls = MakeRustlsConnect::new(tls::client_config(require_tls)?);
        let mut config = Config::new();
        config
            .host(host)
            .port(source.port.unwrap_or(5432))
            .ssl_mode(if require_tls {
                SslMode::Require
            } else {
                SslMode::Disable
            })
            .connect_timeout(CONNECT_TIMEOUT);
        if let Some(user) = credentials.user.as_ref().or(source.user.as_ref()) {
            config.user(user);
        }
        if let Some(database) = &source.database {
            config.dbname(database);
        }
        if let Some(password) = &credentials.password {
            config.password(password.expose());
        }
        admission.operation().check()?;
        let (client, connection) = timeout(CONNECT_TIMEOUT, config.connect(tls.clone()))
            .await
            .map_err(|_| Error::PostgresConnect(None))?
            .map_err(|error| Error::PostgresConnect(server_code(&error)))?;
        Ok((Self { client, tls }, connection))
    }

    async fn serve(
        &self,
        mut commands: UnboundedReceiver<Command>,
        control: &CancelControl,
        source: &SessionSource,
    ) {
        let mut cursor: Option<Cursor> = None;
        let mut stopped_page = None;
        let mut id = 0;
        let mut transaction = TransactionState {
            open: false,
            rolled_back: false,
        };
        loop {
            let signal = cursor
                .as_ref()
                .filter(|result| result.stream.is_some())
                .map(|result| result.signal.clone());
            let command = match signal {
                Some(signal) => {
                    match select(pin!(control.wait_for_stop(&signal)), pin!(commands.recv())).await
                    {
                        Either::Left((reason, _)) => {
                            let result = cursor.take().expect("open PostgreSQL result");
                            let (reason, connected) =
                                self.stop(result.stream, true, source, reason).await;
                            update_after_stop(&mut transaction, connected);
                            result.signal.record_page_stop(transaction);
                            stopped_page = Some((result.id, page_stop(reason, transaction)));
                            if !connected || control.closing().is_some() {
                                break;
                            }
                            continue;
                        }
                        Either::Right((command, _)) => command,
                    }
                }
                _ => commands.recv().await,
            };
            transaction.rolled_back = false;
            match command {
                Some(Command::Run(run)) => {
                    if let Some(result) = cursor.take()
                        && result.stream.is_some()
                    {
                        let reason = control.closing().unwrap_or(StopReason::Cancelled);
                        let (reason, connected) =
                            self.stop(result.stream, true, source, reason).await;
                        if !connected {
                            update_after_stop(&mut transaction, false);
                            let _ = run.reply.send((Execution::Stopped(reason), transaction));
                            break;
                        }
                    }

                    id += 1;
                    let mut stream = None;
                    let mut active = false;
                    let outcome = guarded(
                        control,
                        &run.signal,
                        self.start(&run.sql, &mut stream, &mut active),
                    )
                    .await;
                    let (execution, connected) = match outcome {
                        Ok(Start::Affected(count)) => {
                            transaction.open = transaction_after(&run.sql, transaction.open);
                            (Execution::Affected(count), true)
                        }
                        Ok(Start::Rows(rows)) => {
                            cursor = Some(Cursor {
                                id,
                                signal: run.signal,
                                stream,
                                first: rows.first,
                                types: rows.types,
                            });
                            (
                                Execution::Rows {
                                    id,
                                    columns: rows.columns,
                                    editability: rows.editability,
                                },
                                true,
                            )
                        }
                        Err(OperationError::Query(error)) => {
                            (Execution::Failed(error), !self.client.is_closed())
                        }
                        Err(OperationError::Stopped(reason)) => {
                            let (reason, connected) =
                                self.stop(stream, active, source, reason).await;
                            update_after_stop(&mut transaction, connected);
                            (Execution::Stopped(reason), connected)
                        }
                    };
                    let _ = run.reply.send((execution, transaction));
                    if !connected || control.closing().is_some() {
                        break;
                    }
                }
                Some(Command::NextPage { id, limit, reply }) => {
                    if stopped_page
                        .as_ref()
                        .is_some_and(|(stopped_id, _)| *stopped_id == id)
                    {
                        let (_, error) = stopped_page.take().expect("stopped PostgreSQL result");
                        let _ = reply.send(Err(error));
                        continue;
                    }
                    let Some(current) = cursor.as_mut().filter(|result| result.id == id) else {
                        let _ = reply.send(Err(PageError::Closed));
                        continue;
                    };
                    let signal = current.signal.clone();
                    let outcome = guarded(control, &signal, current.read_page(limit)).await;
                    match outcome {
                        Ok(rows) => {
                            let exhausted = current.stream.is_none() && current.first.is_none();
                            if exhausted {
                                cursor = None;
                            }
                            let _ = reply.send(Ok(Page {
                                rows,
                                exhausted,
                                transaction_open: transaction.open,
                            }));
                        }
                        Err(OperationError::Query(error)) => {
                            cursor = None;
                            signal.record_page_stop(transaction);
                            let _ = reply.send(Err(PageError::Query(error)));
                        }
                        Err(OperationError::Stopped(reason)) => {
                            let result = cursor.take().expect("open PostgreSQL result");
                            let active = result.stream.is_some();
                            let (reason, connected) =
                                self.stop(result.stream, active, source, reason).await;
                            update_after_stop(&mut transaction, connected);
                            signal.record_page_stop(transaction);
                            let _ = reply.send(Err(page_stop(reason, transaction)));
                            if !connected || control.closing().is_some() {
                                break;
                            }
                        }
                    }
                }
                Some(Command::CloseResult(id))
                    if cursor.as_ref().is_some_and(|result| result.id == id) =>
                {
                    let result = cursor.take().expect("open PostgreSQL result");
                    let reason = control.closing().unwrap_or(StopReason::Cancelled);
                    let active = result.stream.is_some();
                    if !self.stop(result.stream, active, source, reason).await.1 {
                        break;
                    }
                }
                Some(Command::CloseResult(_)) => {}
                Some(Command::TransactionOpen(reply)) => {
                    let _ = reply.send(transaction.open);
                }
                Some(Command::Close) | None => {
                    if let Some(result) = cursor {
                        let reason = control.closing().unwrap_or(StopReason::Closed);
                        let active = result.stream.is_some();
                        self.stop(result.stream, active, source, reason).await;
                    }
                    break;
                }
            }
        }
    }

    async fn start(
        &self,
        sql: &str,
        stream: &mut Option<Stream>,
        active: &mut bool,
    ) -> Result<Start, QueryError> {
        *active = true;
        let statement = self.client.prepare(sql).await.map_err(query_error)?;
        let columns: Vec<_> = statement
            .columns()
            .iter()
            .map(|column| column.name().to_owned())
            .collect();
        let types: Vec<_> = statement
            .columns()
            .iter()
            .map(|column| column.type_().clone())
            .collect();
        let editability = data::editability(&self.client, sql, statement.columns()).await;
        drop(statement);
        *stream = Some(Box::pin(
            self.client
                .simple_query_raw(sql)
                .await
                .map_err(query_error)?,
        ));
        let raw = stream.as_mut().expect("open PostgreSQL query");
        match raw.next().await.transpose().map_err(query_error)? {
            Some(SimpleQueryMessage::RowDescription(description)) => {
                let (columns, types) = if columns.len() == description.len() {
                    (columns, types)
                } else {
                    (
                        description
                            .iter()
                            .map(|column| column.name().to_owned())
                            .collect(),
                        Vec::new(),
                    )
                };
                let first = next_row(stream, &types).await?;
                Ok(Start::Rows(ResultStart {
                    columns,
                    types,
                    editability,
                    first,
                }))
            }
            Some(SimpleQueryMessage::CommandComplete(count)) => {
                finish_response(stream).await?;
                Ok(Start::Affected(count))
            }
            _ => Err(QueryError::Postgres(None)),
        }
    }

    async fn stop(
        &self,
        stream: Option<Stream>,
        active: bool,
        source: &SessionSource,
        reason: StopReason,
    ) -> (StopReason, bool) {
        if !active {
            return (reason, !self.client.is_closed());
        }
        let admission = match source.gate.admit(&source.root, &source.id) {
            Ok(admission) if admission.source() == &source.source => admission,
            Err(Error::SafeMode) => return (StopReason::SafeMode, false),
            _ => return (StopReason::Cancelled, false),
        };
        match interrupt(&admission, self.client.cancel_token(), self.tls.clone()).await {
            Ok(()) => {}
            Err(reason) => return (reason, false),
        }
        drop(stream);
        // A Sync queues behind the cancelled query. Wait for its ReadyForQuery
        // before accepting another statement on this connection.
        let ready = timeout(CANCEL_TIMEOUT, self.client.check_connection()).await;
        (reason, matches!(ready, Ok(Ok(()))))
    }
}

struct SessionSource {
    gate: Gate,
    root: PathBuf,
    id: String,
    source: DataSource,
}

async fn interrupt(
    admission: &Admission,
    token: CancelToken,
    tls: MakeRustlsConnect,
) -> Result<(), StopReason> {
    if admission.safe_mode().is_enabled() {
        return Err(StopReason::SafeMode);
    }
    match timeout(CANCEL_TIMEOUT, token.cancel_query(tls)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(StopReason::Cancelled),
    }
}

enum OperationError {
    Query(QueryError),
    Stopped(StopReason),
}

async fn guarded<T>(
    control: &CancelControl,
    signal: &RunSignal,
    work: impl Future<Output = Result<T, QueryError>>,
) -> Result<T, OperationError> {
    if let Some(reason) = control.stop(signal) {
        return Err(OperationError::Stopped(reason));
    }
    match select(pin!(control.wait_for_stop(signal)), pin!(work)).await {
        Either::Left((reason, _)) => Err(OperationError::Stopped(reason)),
        Either::Right((outcome, _)) => outcome.map_err(OperationError::Query),
    }
}

fn update_after_stop(transaction: &mut TransactionState, connected: bool) {
    if !connected {
        transaction.rolled_back = transaction.open;
        transaction.open = false;
    }
}

fn page_stop(reason: StopReason, transaction: TransactionState) -> PageError {
    match reason {
        StopReason::Cancelled => PageError::Cancelled {
            transaction_open: transaction.open,
            transaction_rolled_back: transaction.rolled_back,
        },
        _ => PageError::Session(reason.close_error()),
    }
}

fn transaction_after(sql: &str, was_open: bool) -> bool {
    let mut words = top_level_tokens(sql, Dialect::Postgres).map(str::to_ascii_uppercase);
    match words.next().as_deref() {
        Some("BEGIN" | "START") => true,
        Some("PREPARE") if words.next().as_deref() == Some("TRANSACTION") => false,
        Some("COMMIT" | "END" | "ROLLBACK" | "ABORT") => {
            let mut words = words.filter(|word| word != "WORK" && word != "TRANSACTION");
            match words.next().as_deref() {
                Some("TO" | "PREPARED") => was_open,
                Some("AND") => words.next().as_deref() == Some("CHAIN"),
                _ => false,
            }
        }
        _ => was_open,
    }
}

type Stream = Pin<Box<SimpleQueryStream>>;

enum Start {
    Affected(u64),
    Rows(ResultStart),
}

struct ResultStart {
    columns: Vec<String>,
    types: Vec<Type>,
    editability: Result<GridMetadata, ReadOnlyReason>,
    first: Option<Vec<Value>>,
}

struct Cursor {
    id: u64,
    signal: RunSignal,
    stream: Option<Stream>,
    first: Option<Vec<Value>>,
    types: Vec<Type>,
}

impl Cursor {
    async fn read_page(&mut self, limit: usize) -> Result<Vec<Vec<Value>>, QueryError> {
        let mut page = Vec::new();
        while page.len() < limit {
            let row = match self.first.take() {
                Some(first) => Some(first),
                None => next_row(&mut self.stream, &self.types).await?,
            };
            let Some(row) = row else { break };
            page.push(row);
        }
        Ok(page)
    }
}

async fn next_row(
    stream: &mut Option<Stream>,
    types: &[Type],
) -> Result<Option<Vec<Value>>, QueryError> {
    let Some(raw) = stream.as_mut() else {
        return Ok(None);
    };
    match raw.next().await.transpose().map_err(query_error)? {
        Some(SimpleQueryMessage::Row(row)) => (0..row.len())
            .map(|index| match row.try_get(index).map_err(query_error)? {
                None => Ok(Value::Null),
                Some(text) => data::decode_value(text, types.get(index)),
            })
            .collect::<Result<_, _>>()
            .map(Some),
        Some(SimpleQueryMessage::CommandComplete(_)) => {
            finish_response(stream).await?;
            Ok(None)
        }
        _ => Err(QueryError::Postgres(None)),
    }
}

async fn finish_response(stream: &mut Option<Stream>) -> Result<(), QueryError> {
    let raw = stream.as_mut().expect("open PostgreSQL query");
    match raw.next().await.transpose().map_err(query_error)? {
        None => {
            *stream = None;
            Ok(())
        }
        Some(_) => Err(QueryError::Postgres(None)),
    }
}

fn query_error(error: tokio_postgres::Error) -> QueryError {
    QueryError::Postgres(server_code(&error))
}

fn server_code(error: &tokio_postgres::Error) -> Option<[u8; 5]> {
    // Server-provided messages may repeat secrets. Keep only a valid SQLSTATE.
    error
        .code()
        .and_then(|code| <[u8; 5]>::try_from(code.code().as_bytes()).ok())
        .filter(|code| {
            code.iter()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        })
}
