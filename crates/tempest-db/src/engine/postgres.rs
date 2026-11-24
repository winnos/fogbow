use std::{
    collections::VecDeque,
    future::Future,
    net::SocketAddr,
    path::PathBuf,
    pin::{Pin, pin},
    sync::mpsc,
    time::Duration,
};

use futures_util::{
    StreamExt,
    future::{Either, select},
};
use tokio::{
    io,
    net::{TcpStream, lookup_host},
    sync::mpsc::UnboundedReceiver,
    task::JoinSet,
    time::timeout,
};
use tokio_postgres::{
    CancelToken, Client, Config, SimpleQueryMessage, SimpleQueryStream, config::SslMode,
    tls::MakeTlsConnect, types::Type,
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
const QUERY_CANCELLED: QueryError = QueryError::Postgres(Some(*b"57014"));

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
    peer: SocketAddr,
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
        let port = source.port.unwrap_or(5432);
        let require_tls = source.effective_tls() == Tls::Require;
        let tls = MakeRustlsConnect::new(tls::client_config(require_tls)?);
        let mut config = Config::new();
        config
            .host(host)
            .port(port)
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
        // Keep the address that actually accepted the primary connection.
        // The cancel connection must dial that address and verify the same hostname.
        timeout(CONNECT_TIMEOUT, async {
            let peers = lookup_host((host, port))
                .await
                .map_err(|_| Error::PostgresConnect(None))?;
            let mut last_error = Error::PostgresConnect(None);
            for address in peers {
                let peer = SocketAddr::new(address.ip(), port);
                let mut config = config.clone();
                config.hostaddr(peer.ip());
                admission.operation().check()?;
                match config.connect(tls.clone()).await {
                    Ok((client, connection)) => {
                        return Ok((Self { client, tls, peer }, connection));
                    }
                    Err(error) => last_error = Error::PostgresConnect(server_code(&error)),
                }
            }
            Err(last_error)
        })
        .await
        .map_err(|_| Error::PostgresConnect(None))?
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
                            let result = cursor.as_mut().expect("open PostgreSQL result");
                            let (outcome, connected) =
                                self.cancel_cursor(result, source, reason, true).await;
                            update_after_stop(&mut transaction, connected);
                            if let Err(error) = outcome {
                                result.signal.record_page_stop(transaction);
                                stopped_page = Some((result.id, page_error(error, transaction)));
                                cursor = None;
                            }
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
                    if let Some(mut result) = cursor.take() {
                        let (outcome, connected) = self
                            .discard_cursor(&mut result, source, control, control.closing())
                            .await;
                        if let Err(error) = outcome {
                            update_after_stop(&mut transaction, connected);
                            let _ = run.reply.send((execution_error(error), transaction));
                            if !connected || control.closing().is_some() {
                                break;
                            }
                            continue;
                        }
                    }

                    id += 1;
                    let mut stream = None;
                    let (outcome, connected) = self
                        .run_statement(&run.sql, &mut stream, control, &run.signal, source)
                        .await;
                    let execution = match outcome {
                        Ok(Start::Affected(count)) => {
                            transaction.open = transaction_after(&run.sql, transaction.open);
                            Execution::Affected(count)
                        }
                        Ok(Start::Rows(rows)) => {
                            cursor = Some(Cursor {
                                id,
                                signal: run.signal,
                                stream,
                                buffered: rows.buffered,
                                types: rows.types,
                                read_only: read_only(&run.sql),
                            });
                            Execution::Rows {
                                id,
                                columns: rows.columns,
                                editability: rows.editability,
                            }
                        }
                        Err(error) => execution_error(error),
                    };
                    update_after_stop(&mut transaction, connected);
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
                    let (outcome, connected) =
                        self.read_page(current, limit, source, control).await;
                    update_after_stop(&mut transaction, connected);
                    match outcome {
                        Ok(rows) => {
                            let exhausted = current.stream.is_none() && current.buffered.is_empty();
                            if exhausted {
                                cursor = None;
                            }
                            let _ = reply.send(Ok(Page {
                                rows,
                                exhausted,
                                transaction_open: transaction.open,
                            }));
                        }
                        Err(error) => {
                            cursor = None;
                            signal.record_page_stop(transaction);
                            let _ = reply.send(Err(page_error(error, transaction)));
                        }
                    }
                    if !connected || control.closing().is_some() {
                        break;
                    }
                }
                Some(Command::CloseResult(id))
                    if cursor.as_ref().is_some_and(|result| result.id == id) =>
                {
                    let mut result = cursor.take().expect("open PostgreSQL result");
                    let (outcome, connected) = self
                        .discard_cursor(&mut result, source, control, control.closing())
                        .await;
                    update_after_stop(&mut transaction, connected);
                    if let Err(OperationError::Query(error)) = outcome {
                        result.signal.record_page_stop(transaction);
                        stopped_page = Some((result.id, PageError::Query(error)));
                    }
                    if !connected {
                        break;
                    }
                }
                Some(Command::CloseResult(_)) => {}
                Some(Command::TransactionOpen(reply)) => {
                    let _ = reply.send(transaction.open);
                }
                Some(Command::Close) | None => {
                    if let Some(mut result) = cursor {
                        let reason = control.closing().unwrap_or(StopReason::Closed);
                        let _ = self
                            .discard_cursor(&mut result, source, control, Some(reason))
                            .await;
                    }
                    break;
                }
            }
        }
    }

    async fn run_statement(
        &self,
        sql: &str,
        stream: &mut Option<Stream>,
        control: &CancelControl,
        signal: &RunSignal,
        source: &SessionSource,
    ) -> (Result<Start, OperationError>, bool) {
        if let Some(reason) = control.stop(signal) {
            return (
                Err(OperationError::Stopped(reason)),
                !self.client.is_closed(),
            );
        }
        let description = match select(
            pin!(control.wait_for_stop(signal)),
            pin!(self.describe(sql)),
        )
        .await
        {
            Either::Right((Ok(description), _)) => description,
            Either::Right((Err(error), _)) => {
                return (Err(OperationError::Query(error)), !self.client.is_closed());
            }
            Either::Left((reason, _)) => {
                // The user statement has not started. Let the outstanding
                // prepare/metadata request finish, or close the connection.
                let connected =
                    matches!(reason, StopReason::Cancelled) && self.check_connection().await;
                return (Err(OperationError::Stopped(reason)), connected);
            }
        };
        if let Some(reason) = control.stop(signal) {
            return (
                Err(OperationError::Stopped(reason)),
                !self.client.is_closed(),
            );
        }
        match self.client.simple_query_raw(sql).await {
            Ok(raw) => *stream = Some(Box::pin(raw)),
            Err(error) => {
                return (
                    Err(OperationError::Query(query_error(error))),
                    !self.client.is_closed(),
                );
            }
        }
        let (outcome, cancelled) = self
            .interruptible(control, signal, source, read_start(stream, description))
            .await;
        match (outcome, cancelled) {
            (Ok(mut start), Some(reason)) => {
                let mut capture = match &mut start {
                    Start::Rows(rows) => Some((&rows.types[..], &mut rows.buffered)),
                    Start::Affected(_) => None,
                };
                let terminal = timeout(CANCEL_TIMEOUT, drain_stream(stream, &mut capture)).await;
                self.after_cancel(terminal.map(|result| result.map(|()| start)), reason)
                    .await
            }
            (Err(OperationError::Query(error)), Some(reason)) => {
                self.after_query_error(stream, reason, error).await
            }
            (Err(OperationError::Stopped(reason)), _) => {
                (Err(OperationError::Stopped(reason)), false)
            }
            (outcome, None) => (outcome, !self.client.is_closed()),
        }
    }

    async fn describe(&self, sql: &str) -> Result<ResultStart, QueryError> {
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
        Ok(ResultStart {
            columns,
            types,
            editability,
            buffered: VecDeque::new(),
        })
    }

    async fn read_page(
        &self,
        cursor: &mut Cursor,
        limit: usize,
        source: &SessionSource,
        control: &CancelControl,
    ) -> (Result<Vec<Vec<Value>>, OperationError>, bool) {
        if cursor.stream.is_none() {
            return (
                cursor.read_page(limit).await.map_err(OperationError::Query),
                true,
            );
        }
        let signal = cursor.signal.clone();
        let (outcome, cancelled) = self
            .interruptible(control, &signal, source, cursor.read_page(limit))
            .await;
        match (outcome, cancelled) {
            (Ok(page), Some(reason)) => {
                let terminal = cursor.drain(true).await;
                self.after_cancel(terminal.map(|result| result.map(|()| page)), reason)
                    .await
            }
            (Err(OperationError::Query(error)), Some(reason)) => {
                self.after_query_error(&mut cursor.stream, reason, error)
                    .await
            }
            (Err(OperationError::Stopped(reason)), _) => {
                (Err(OperationError::Stopped(reason)), false)
            }
            (outcome, None) => (outcome, !self.client.is_closed()),
        }
    }

    async fn discard_cursor(
        &self,
        cursor: &mut Cursor,
        source: &SessionSource,
        control: &CancelControl,
        closing: Option<StopReason>,
    ) -> (Result<(), OperationError>, bool) {
        if cursor.stream.is_none() {
            return (Ok(()), !self.client.is_closed());
        }
        let reason = if !cursor.read_only && closing.is_none() {
            // Returning rows do not mean the write has committed.
            let signal = cursor.signal.clone();
            match select(
                pin!(control.wait_for_stop(&signal)),
                pin!(drain_stream(&mut cursor.stream, &mut None)),
            )
            .await
            {
                Either::Left((reason, _)) => reason,
                Either::Right((outcome, _)) => {
                    return (
                        outcome.map_err(OperationError::Query),
                        !self.client.is_closed(),
                    );
                }
            }
        } else {
            closing.unwrap_or(StopReason::Cancelled)
        };
        let (outcome, connected) = self.cancel_cursor(cursor, source, reason, false).await;
        // Cancellation of a discarded result is expected.
        if connected && matches!(outcome, Err(OperationError::Stopped(StopReason::Cancelled))) {
            (Ok(()), true)
        } else {
            (outcome, connected)
        }
    }

    async fn cancel_cursor(
        &self,
        cursor: &mut Cursor,
        source: &SessionSource,
        reason: StopReason,
        keep_rows: bool,
    ) -> (Result<(), OperationError>, bool) {
        if let Err(refusal) = self.send_cancel(source).await {
            return (Err(OperationError::Stopped(refusal)), false);
        }
        let terminal = cursor
            .drain(keep_rows && matches!(reason, StopReason::Cancelled))
            .await;
        self.after_cancel(terminal, reason).await
    }

    async fn interruptible<T>(
        &self,
        control: &CancelControl,
        signal: &RunSignal,
        source: &SessionSource,
        work: impl Future<Output = Result<T, QueryError>>,
    ) -> (Result<T, OperationError>, Option<StopReason>) {
        match select(pin!(control.wait_for_stop(signal)), pin!(work)).await {
            Either::Right((outcome, _)) => (outcome.map_err(OperationError::Query), None),
            Either::Left((reason, pending)) => {
                if let Err(refusal) = self.send_cancel(source).await {
                    return (Err(OperationError::Stopped(refusal)), None);
                }
                let outcome = match timeout(CANCEL_TIMEOUT, pending).await {
                    Ok(outcome) => outcome.map_err(OperationError::Query),
                    Err(_) => Err(OperationError::Stopped(reason)),
                };
                (outcome, Some(reason))
            }
        }
    }

    async fn after_query_error<T>(
        &self,
        stream: &mut Option<Stream>,
        reason: StopReason,
        error: QueryError,
    ) -> (Result<T, OperationError>, bool) {
        let drained = timeout(CANCEL_TIMEOUT, drain_stream(stream, &mut None)).await;
        self.after_cancel(drained.map(|terminal| terminal.and(Err(error))), reason)
            .await
    }

    async fn after_cancel<T>(
        &self,
        terminal: Result<Result<T, QueryError>, tokio::time::error::Elapsed>,
        reason: StopReason,
    ) -> (Result<T, OperationError>, bool) {
        let Ok(terminal) = terminal else {
            return (Err(OperationError::Stopped(reason)), false);
        };
        let killed = terminal.as_ref().err() == Some(&QUERY_CANCELLED);
        let connected = if killed {
            // ReadyForQuery has been consumed. Keep the existing connection check.
            self.check_connection().await
        } else {
            self.cancel_barrier().await
        };
        let outcome = match terminal {
            _ if !matches!(reason, StopReason::Cancelled) || killed => {
                Err(OperationError::Stopped(reason))
            }
            outcome => outcome.map_err(OperationError::Query),
        };
        (outcome, connected)
    }

    async fn check_connection(&self) -> bool {
        matches!(
            timeout(CANCEL_TIMEOUT, self.client.check_connection()).await,
            Ok(Ok(()))
        )
    }

    async fn cancel_barrier(&self) -> bool {
        // A late CancelRequest can interrupt the next query even after a Sync.
        for attempt in 0..2 {
            let barrier = async {
                let stream = self
                    .client
                    .simple_query_raw("SELECT 1")
                    .await
                    .map_err(query_error)?;
                drain_stream(&mut Some(Box::pin(stream)), &mut None).await
            };
            match timeout(CANCEL_TIMEOUT, barrier).await {
                Ok(Err(error)) if error == QUERY_CANCELLED => {
                    if attempt == 0 {
                        continue;
                    }
                    return false;
                }
                // An aborted transaction can reject the barrier with 25P02.
                Ok(Ok(()) | Err(QueryError::Postgres(Some(_)))) => return !self.client.is_closed(),
                _ => return false,
            }
        }
        false
    }

    async fn send_cancel(&self, source: &SessionSource) -> Result<(), StopReason> {
        let admission = match source.gate.admit(&source.root, &source.id) {
            Ok(admission) if admission.source() == &source.source => admission,
            Err(Error::SafeMode) => return Err(StopReason::SafeMode),
            _ => return Err(StopReason::Cancelled),
        };
        let host = admission.source().host.as_deref().unwrap_or("localhost");
        admission
            .operation()
            .check()
            .map_err(|_| StopReason::SafeMode)?;
        let exchange = interrupt(
            self.peer,
            host,
            self.client.cancel_token(),
            self.tls.clone(),
        );
        match admission
            .operation()
            .run(timeout(CANCEL_TIMEOUT, exchange))
            .await
        {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => Err(StopReason::Cancelled),
            Err(_) => Err(StopReason::SafeMode),
        }
    }
}

async fn read_start(
    stream: &mut Option<Stream>,
    mut start: ResultStart,
) -> Result<Start, QueryError> {
    let raw = stream.as_mut().expect("open PostgreSQL query");
    match raw.next().await.transpose().map_err(query_error)? {
        Some(SimpleQueryMessage::RowDescription(description)) => {
            if start.columns.len() != description.len() {
                start.columns = description
                    .iter()
                    .map(|column| column.name().to_owned())
                    .collect();
                start.types.clear();
            }
            if let Some(first) = next_row(stream, &start.types).await? {
                start.buffered.push_back(first);
            }
            Ok(Start::Rows(start))
        }
        Some(SimpleQueryMessage::CommandComplete(count)) => {
            finish_response(stream).await?;
            Ok(Start::Affected(count))
        }
        _ => Err(QueryError::Postgres(None)),
    }
}

struct SessionSource {
    gate: Gate,
    root: PathBuf,
    id: String,
    source: DataSource,
}

async fn interrupt(
    peer: SocketAddr,
    host: &str,
    token: CancelToken,
    mut tls: MakeRustlsConnect,
) -> Result<(), StopReason> {
    let connection_error = |_| StopReason::Cancelled;
    let socket = TcpStream::connect(peer).await.map_err(connection_error)?;
    socket.set_nodelay(true).map_err(connection_error)?;
    let socket = socket.into_std().map_err(connection_error)?;
    let readback = socket.try_clone().map_err(connection_error)?;
    let socket = TcpStream::from_std(socket).map_err(connection_error)?;
    let tls = <MakeRustlsConnect as MakeTlsConnect<TcpStream>>::make_tls_connect(&mut tls, host)
        .expect("infallible TLS connector");
    token
        .cancel_query_raw(socket, tls)
        .await
        .map_err(|_| StopReason::Cancelled)?;

    // The driver completes after sending, before the server has handled the
    // request. PostgreSQL closes the side socket after processing it.
    let mut readback = TcpStream::from_std(readback).map_err(connection_error)?;
    match io::copy(&mut readback, &mut io::sink()).await {
        Ok(_) => Ok(()),
        // A TLS server can tear down the socket without reading close_notify.
        Err(error) if error.kind() == io::ErrorKind::ConnectionReset => Ok(()),
        Err(_) => Err(StopReason::Cancelled),
    }
}

enum OperationError {
    Query(QueryError),
    Stopped(StopReason),
}

fn execution_error(error: OperationError) -> Execution {
    match error {
        OperationError::Query(error) => Execution::Failed(error),
        OperationError::Stopped(reason) => Execution::Stopped(reason),
    }
}

fn page_error(error: OperationError, transaction: TransactionState) -> PageError {
    match error {
        OperationError::Query(error) => PageError::Query(error),
        OperationError::Stopped(reason) => page_stop(reason, transaction),
    }
}

fn read_only(sql: &str) -> bool {
    matches!(
        top_level_tokens(sql, Dialect::Postgres)
            .next()
            .map(str::to_ascii_uppercase)
            .as_deref(),
        Some("SELECT" | "VALUES" | "TABLE" | "SHOW" | "EXPLAIN")
    )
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
    buffered: VecDeque<Vec<Value>>,
}

struct Cursor {
    id: u64,
    signal: RunSignal,
    stream: Option<Stream>,
    buffered: VecDeque<Vec<Value>>,
    types: Vec<Type>,
    read_only: bool,
}

impl Cursor {
    async fn drain(
        &mut self,
        keep_rows: bool,
    ) -> Result<Result<(), QueryError>, tokio::time::error::Elapsed> {
        let mut capture = keep_rows.then_some((&self.types[..], &mut self.buffered));
        timeout(CANCEL_TIMEOUT, drain_stream(&mut self.stream, &mut capture)).await
    }

    async fn read_page(&mut self, limit: usize) -> Result<Vec<Vec<Value>>, QueryError> {
        let mut page = Vec::new();
        while page.len() < limit {
            let row = match self.buffered.pop_front() {
                Some(first) => Some(first),
                None => next_row(&mut self.stream, &self.types).await?,
            };
            let Some(row) = row else { break };
            page.push(row);
        }
        Ok(page)
    }
}

type RowCapture<'a> = Option<(&'a [Type], &'a mut VecDeque<Vec<Value>>)>;

async fn drain_stream(
    stream: &mut Option<Stream>,
    capture: &mut RowCapture<'_>,
) -> Result<(), QueryError> {
    let mut outcome = Ok(());
    if let Some(raw) = stream.as_mut() {
        while let Some(message) = raw.next().await {
            match message {
                Ok(SimpleQueryMessage::Row(row)) => {
                    if let Some((types, rows)) = capture {
                        match decode_row(row, types) {
                            Ok(row) => rows.push_back(row),
                            Err(error) => outcome = Err(error),
                        }
                    }
                }
                Ok(_) => {}
                Err(error) if error.code().is_some() => outcome = Err(query_error(error)),
                Err(error) => return Err(query_error(error)),
            }
        }
    }
    *stream = None;
    outcome
}

async fn next_row(
    stream: &mut Option<Stream>,
    types: &[Type],
) -> Result<Option<Vec<Value>>, QueryError> {
    let Some(raw) = stream.as_mut() else {
        return Ok(None);
    };
    match raw.next().await.transpose().map_err(query_error)? {
        Some(SimpleQueryMessage::Row(row)) => decode_row(row, types).map(Some),
        Some(SimpleQueryMessage::CommandComplete(_)) => {
            finish_response(stream).await?;
            Ok(None)
        }
        _ => Err(QueryError::Postgres(None)),
    }
}

fn decode_row(
    row: tokio_postgres::SimpleQueryRow,
    types: &[Type],
) -> Result<Vec<Value>, QueryError> {
    (0..row.len())
        .map(|index| match row.try_get(index).map_err(query_error)? {
            None => Ok(Value::Null),
            Some(text) => data::decode_value(text, types.get(index)),
        })
        .collect()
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
