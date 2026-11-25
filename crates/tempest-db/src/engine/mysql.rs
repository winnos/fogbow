use std::{future::Future, path::PathBuf, pin::pin, sync::mpsc, time::Duration};

use futures_util::{
    FutureExt,
    future::{Either, select},
};
use mysql_async::{
    Conn, Opts, OptsBuilder, QueryResult, Row, SslOpts, TextProtocol, Value as MysqlValue,
    consts::ColumnType, prelude::Queryable,
};
use tokio::{
    sync::mpsc::UnboundedReceiver,
    time::{Instant, timeout, timeout_at},
};

use crate::{
    Admission, Credentials, DataSource, Dialect, Error, Gate, Page, PageError, QueryError, Tls,
    Value,
    cancel::{CancelControl, RunSignal, StopReason},
    console::{Command, Execution, RunCommand, TransactionState},
    split::top_level_tokens,
};

mod data;
pub(crate) use data::Mysql;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(2);
const QUERY_INTERRUPTED: u16 = 1317;

type Cursor<'a> = QueryResult<'a, 'static, TextProtocol>;

// The driver's Opts Debug includes its password.
struct ConnectionOptions(Opts);

#[derive(Clone, Copy)]
enum ConnectionPurpose {
    Query,
    Submit,
}

fn connection_options(
    source: &DataSource,
    credentials: &Credentials,
    purpose: ConnectionPurpose,
) -> ConnectionOptions {
    let ssl = (source.effective_tls() == Tls::Require).then(|| {
        let mut valid = rustls::RootCertStore::empty();
        let roots = rustls_native_certs::load_native_certs()
            .certs
            .into_iter()
            .filter(|cert| valid.add(cert.clone()).is_ok())
            .map(|cert| cert.to_vec().into())
            .collect();
        SslOpts::default()
            .with_disable_built_in_roots(true)
            .with_root_certs(roots)
    });
    ConnectionOptions(
        OptsBuilder::default()
            .ip_or_hostname(source.host.as_deref().unwrap_or("localhost"))
            .tcp_port(source.port.unwrap_or(3306))
            .user(credentials.user.as_ref().or(source.user.as_ref()).cloned())
            .pass(credentials.password.as_ref().map(|secret| secret.expose()))
            .db_name(source.database.clone())
            .ssl_opts(ssl)
            // A server-supplied @@socket must never redirect an admitted TCP connection.
            .prefer_socket(false)
            .client_found_rows(matches!(purpose, ConnectionPurpose::Submit))
            .into(),
    )
}

async fn connect(admission: &Admission) -> Result<Conn, Error> {
    connect_for(admission, ConnectionPurpose::Query).await
}

async fn connect_for(admission: &Admission, purpose: ConnectionPurpose) -> Result<Conn, Error> {
    let options = connection_options(admission.source(), admission.credentials(), purpose);
    admission.operation().check()?;
    timeout(CONNECT_TIMEOUT, Conn::new(options.0))
        .await
        .map_err(|_| Error::MysqlConnect(None))?
        .map_err(|error| Error::MysqlConnect(server_code(&error)))
}

pub(crate) async fn serve(
    gate: Gate,
    admission: Admission,
    source_id: String,
    mut commands: UnboundedReceiver<Command>,
    control: &CancelControl,
    ready: mpsc::SyncSender<Result<(), Error>>,
) {
    let mut conn = match admission
        .operation()
        .run(connect(&admission))
        .await
        .and_then(|result| result)
    {
        Ok(conn) => conn,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let target = Target {
        gate,
        root: admission.project_root().to_owned(),
        source_id,
        source: admission.source().clone(),
        connection_id: conn.id(),
    };
    drop(admission);
    if ready.send(Ok(())).is_ok() {
        let mut state = ConsoleState {
            target,
            control,
            result_id: 0,
            transaction: TransactionState {
                open: false,
                rolled_back: false,
            },
            stopped_page: None,
        };
        state.serve(&mut conn, &mut commands).await;
    }
    // Conn::drop schedules a drain on the runtime. Polling disconnect marks it
    // disconnected first, so dropping the future closes even a stalled socket.
    let _ = conn.disconnect().now_or_never();
}

struct Target {
    gate: Gate,
    root: PathBuf,
    source_id: String,
    source: DataSource,
    connection_id: u32,
}

impl Target {
    async fn interrupt(&self) -> Result<(), StopReason> {
        let admission = match self.gate.admit(&self.root, &self.source_id) {
            Ok(admission) if admission.source() == &self.source => admission,
            Err(Error::SafeMode) => return Err(StopReason::SafeMode),
            _ => return Err(StopReason::Cancelled),
        };
        interrupt(&admission, self.connection_id).await
    }
}

async fn interrupt(admission: &Admission, connection_id: u32) -> Result<(), StopReason> {
    let deadline = Instant::now() + CANCEL_TIMEOUT;
    let mut side = timeout_at(deadline, connect(admission))
        .await
        .map_err(|_| StopReason::Cancelled)?
        .map_err(|error| match error {
            Error::SafeMode => StopReason::SafeMode,
            _ => StopReason::Cancelled,
        })?;
    let killed = timeout_at(
        deadline,
        side.query_drop(format!("KILL QUERY {connection_id}")),
    )
    .await;
    let _ = side.disconnect().now_or_never();
    killed
        .map_err(|_| StopReason::Cancelled)?
        .map_err(|_| StopReason::Cancelled)
}

struct ConsoleState<'a> {
    target: Target,
    control: &'a CancelControl,
    result_id: u64,
    transaction: TransactionState,
    stopped_page: Option<(u64, PageError)>,
}

enum Completion<T> {
    /// Result and whether the side connection sent KILL QUERY.
    Finished(mysql_async::Result<T>, bool),
    Stopped(StopReason, Option<mysql_async::Result<T>>),
}

impl ConsoleState<'_> {
    async fn serve(&mut self, conn: &mut Conn, commands: &mut UnboundedReceiver<Command>) {
        let mut command = commands.recv().await;
        while let Some(next) = command {
            self.transaction.rolled_back = false;
            command = match next {
                Command::Run(run) => self.run(conn, run, commands).await,
                Command::NextPage { id, reply, .. } => {
                    let page = self.take_stopped_page(id).unwrap_or(PageError::Closed);
                    let _ = reply.send(Err(page));
                    commands.recv().await
                }
                Command::TransactionOpen(reply) => {
                    let _ = reply.send(self.transaction.open);
                    commands.recv().await
                }
                Command::CloseResult(_) => commands.recv().await,
                Command::Close => None,
            };
        }
    }

    fn take_stopped_page(&mut self, id: u64) -> Option<PageError> {
        self.stopped_page
            .take_if(|(stopped_id, _)| *stopped_id == id)
            .map(|(_, error)| error)
    }

    async fn run(
        &mut self,
        conn: &mut Conn,
        run: RunCommand,
        commands: &mut UnboundedReceiver<Command>,
    ) -> Option<Command> {
        if let Some(reason) = self.control.stop(&run.signal) {
            let _ = run
                .reply
                .send((Execution::Stopped(reason), self.transaction));
            return self.next_if_open(commands, true).await;
        }
        self.result_id += 1;
        let metadata = match self
            .active(&run.signal, false, data::edit_metadata(conn, &run.sql))
            .await
        {
            Completion::Finished(Ok(metadata), _) => metadata,
            Completion::Finished(Err(error), _) => {
                self.update_connection(false);
                let _ = run
                    .reply
                    .send((Execution::Failed(query_error(error)), self.transaction));
                return None;
            }
            Completion::Stopped(reason, outcome) => {
                let connected = outcome.is_some_and(|result| result.is_ok_or_server_error());
                self.update_connection(connected);
                let _ = run
                    .reply
                    .send((Execution::Stopped(reason), self.transaction));
                return self.next_if_open(commands, connected).await;
            }
        };
        if let Some(reason) = self.control.stop(&run.signal) {
            let _ = run
                .reply
                .send((Execution::Stopped(reason), self.transaction));
            return self.next_if_open(commands, true).await;
        }

        let (result, cancel_sent) = match self
            .active(&run.signal, false, conn.query_iter(&run.sql))
            .await
        {
            Completion::Finished(Ok(result), cancel_sent) => (result, cancel_sent),
            Completion::Finished(Err(error), _) => {
                let connected = !error.is_fatal();
                self.update_connection(connected);
                let _ = run
                    .reply
                    .send((Execution::Failed(query_error(error)), self.transaction));
                return self.next_if_open(commands, connected).await;
            }
            Completion::Stopped(reason, result) => {
                let connected = match result {
                    Some(Ok(result)) => drain(result).await,
                    Some(Err(error)) => !error.is_fatal(),
                    None => false,
                };
                self.update_connection(connected);
                let _ = run
                    .reply
                    .send((Execution::Stopped(reason), self.transaction));
                return self.next_if_open(commands, connected).await;
            }
        };
        if result.columns_ref().is_empty() {
            let affected = result.affected_rows();
            let completion = self
                .active(&run.signal, cancel_sent, result.drop_result())
                .await;
            let (execution, connected) = match completion {
                Completion::Finished(Ok(()), _) => {
                    self.transaction.open = transaction_after(&run.sql, self.transaction.open);
                    (Execution::Affected(affected), true)
                }
                Completion::Finished(Err(error), _) => {
                    let connected = !error.is_fatal();
                    (Execution::Failed(query_error(error)), connected)
                }
                Completion::Stopped(reason, result) => (
                    Execution::Stopped(reason),
                    result.is_some_and(|result| result.is_ok_or_server_error()),
                ),
            };
            self.update_connection(connected);
            let _ = run.reply.send((execution, self.transaction));
            return self.next_if_open(commands, connected).await;
        }

        let columns = result
            .columns_ref()
            .iter()
            .map(|column| column.name_str().into_owned())
            .collect();
        let _ = run.reply.send((
            Execution::Rows {
                id: self.result_id,
                columns,
                editability: data::editability(metadata, result.columns_ref()),
            },
            self.transaction,
        ));
        self.page(result, &run.signal, commands, cancel_sent).await
    }

    async fn page(
        &mut self,
        mut result: Cursor<'_>,
        signal: &RunSignal,
        commands: &mut UnboundedReceiver<Command>,
        mut cancel_sent: bool,
    ) -> Option<Command> {
        let id = self.result_id;
        loop {
            let received = if cancel_sent {
                Ok(commands.recv().await)
            } else {
                match select(
                    pin!(self.control.wait_for_stop(signal)),
                    pin!(commands.recv()),
                )
                .await
                {
                    Either::Left((reason, _)) => Err(reason),
                    Either::Right((command, _)) => Ok(command),
                }
            };
            let command = match received {
                Err(StopReason::Cancelled) => match self.target.interrupt().await {
                    Ok(()) => {
                        cancel_sent = true;
                        continue;
                    }
                    Err(refusal) => {
                        self.update_connection(false);
                        self.record_page_stop(id, signal, refusal);
                        return None;
                    }
                },
                Err(reason) => {
                    let (reason, connected) = self.close_result(result, reason, false).await;
                    self.record_page_stop(id, signal, reason);
                    return self.next_if_open(commands, connected).await;
                }
                Ok(command) => command,
            };
            match command {
                Some(Command::NextPage {
                    id: requested,
                    limit,
                    reply,
                }) if requested == id => {
                    let completion = self
                        .active(signal, cancel_sent, read_page(&mut result, limit))
                        .await;
                    match completion {
                        Completion::Finished(Ok((rows, exhausted)), killed) => {
                            cancel_sent |= killed;
                            let _ = reply.send(Ok(Page {
                                rows,
                                exhausted,
                                transaction_open: self.transaction.open,
                            }));
                            if exhausted {
                                return commands.recv().await;
                            }
                        }
                        Completion::Finished(Err(error), _) => {
                            let connected = !error.is_fatal();
                            self.update_connection(connected);
                            signal.record_page_stop(self.transaction);
                            let _ = reply.send(Err(PageError::Query(query_error(error))));
                            return self.next_if_open(commands, connected).await;
                        }
                        Completion::Stopped(reason, outcome) => {
                            let connected = outcome
                                .is_some_and(|result| result.is_ok_or_server_error())
                                && drain(result).await;
                            self.update_connection(connected);
                            signal.record_page_stop(self.transaction);
                            let _ = reply.send(Err(self.page_stop(reason)));
                            return self.next_if_open(commands, connected).await;
                        }
                    }
                }
                Some(Command::NextPage { id, reply, .. }) => {
                    let page = self.take_stopped_page(id).unwrap_or(PageError::Closed);
                    let _ = reply.send(Err(page));
                }
                Some(Command::TransactionOpen(reply)) => {
                    let _ = reply.send(self.transaction.open);
                }
                Some(Command::CloseResult(requested)) if requested != id => {}
                Some(Command::CloseResult(_)) => {
                    let (_, connected) = self
                        .close_result(result, StopReason::Cancelled, cancel_sent)
                        .await;
                    return self.next_if_open(commands, connected).await;
                }
                Some(command @ Command::Run(_)) => {
                    let (reason, connected) = self
                        .close_result(result, StopReason::Closed, cancel_sent)
                        .await;
                    if !connected {
                        if let Command::Run(run) = command {
                            let _ = run
                                .reply
                                .send((Execution::Stopped(reason), self.transaction));
                        }
                        return None;
                    }
                    return Some(command);
                }
                Some(Command::Close) | None => {
                    self.close_result(result, StopReason::Closed, cancel_sent)
                        .await;
                    return None;
                }
            }
        }
    }

    async fn active<T>(
        &self,
        signal: &RunSignal,
        cancel_sent: bool,
        work: impl Future<Output = mysql_async::Result<T>>,
    ) -> Completion<T> {
        if cancel_sent {
            after_kill(
                StopReason::Cancelled,
                timeout(CANCEL_TIMEOUT, work).await.ok(),
            )
        } else {
            active(self.control, signal, work, self.target.interrupt()).await
        }
    }

    async fn close_result(
        &mut self,
        result: Cursor<'_>,
        reason: StopReason,
        cancel_sent: bool,
    ) -> (StopReason, bool) {
        let (reason, connected) = if matches!(self.control.closing(), Some(StopReason::SafeMode)) {
            (StopReason::SafeMode, false)
        } else if result.is_empty() {
            (reason, true)
        } else if cancel_sent {
            (reason, drain(result).await)
        } else {
            match self.target.interrupt().await {
                Ok(()) => (reason, drain(result).await),
                Err(refusal) => (prefer_safe_mode(reason, refusal), false),
            }
        };
        self.update_connection(connected);
        (reason, connected)
    }

    async fn next_if_open(
        &self,
        commands: &mut UnboundedReceiver<Command>,
        connected: bool,
    ) -> Option<Command> {
        if connected && self.control.closing().is_none() {
            commands.recv().await
        } else {
            None
        }
    }

    fn update_connection(&mut self, connected: bool) {
        if !connected {
            self.transaction.rolled_back = self.transaction.open;
            self.transaction.open = false;
        }
    }

    fn record_page_stop(&mut self, id: u64, signal: &RunSignal, reason: StopReason) {
        signal.record_page_stop(self.transaction);
        self.stopped_page = Some((id, self.page_stop(reason)));
    }

    fn page_stop(&self, reason: StopReason) -> PageError {
        match reason {
            StopReason::Cancelled => PageError::Cancelled {
                transaction_open: self.transaction.open,
                transaction_rolled_back: self.transaction.rolled_back,
            },
            _ => PageError::Session(reason.close_error()),
        }
    }
}

async fn active<T>(
    control: &CancelControl,
    signal: &RunSignal,
    work: impl Future<Output = mysql_async::Result<T>>,
    interrupt: impl Future<Output = Result<(), StopReason>>,
) -> Completion<T> {
    let mut work = pin!(work);
    match select(pin!(control.wait_for_stop(signal)), work.as_mut()).await {
        Either::Left((reason, _)) => match interrupt.await {
            Ok(()) => after_kill(reason, timeout(CANCEL_TIMEOUT, work).await.ok()),
            Err(refusal) => Completion::Stopped(prefer_safe_mode(reason, refusal), None),
        },
        Either::Right((outcome, _)) => match control.closing() {
            Some(reason) => Completion::Stopped(reason, Some(outcome)),
            None => Completion::Finished(outcome, false),
        },
    }
}

fn after_kill<T>(reason: StopReason, outcome: Option<mysql_async::Result<T>>) -> Completion<T> {
    match outcome {
        Some(outcome)
            if matches!(reason, StopReason::Cancelled)
                && !matches!(
                    outcome.as_ref().err().and_then(server_code),
                    Some(QUERY_INTERRUPTED)
                ) =>
        {
            Completion::Finished(outcome, true)
        }
        outcome => Completion::Stopped(reason, outcome),
    }
}

fn prefer_safe_mode(reason: StopReason, refusal: StopReason) -> StopReason {
    if matches!(refusal, StopReason::SafeMode) {
        refusal
    } else {
        reason
    }
}

trait MysqlResultExt {
    fn is_ok_or_server_error(&self) -> bool;
}

impl<T> MysqlResultExt for mysql_async::Result<T> {
    fn is_ok_or_server_error(&self) -> bool {
        self.as_ref().err().is_none_or(|error| !error.is_fatal())
    }
}

async fn drain(result: Cursor<'_>) -> bool {
    timeout(CANCEL_TIMEOUT, result.drop_result())
        .await
        .is_ok_and(|result| result.is_ok_or_server_error())
}

async fn read_page(
    result: &mut Cursor<'_>,
    limit: usize,
) -> mysql_async::Result<(Vec<Vec<Value>>, bool)> {
    let mut rows = Vec::new();
    while rows.len() < limit {
        let Some(row) = result.next().await? else {
            // The public result handle describes only the first rowset.
            while !result.is_empty() {
                let _ = result.next().await?;
            }
            return Ok((rows, true));
        };
        rows.push(decode_row(row));
    }
    Ok((rows, false))
}

fn decode_row(row: Row) -> Vec<Value> {
    let columns = row.columns();
    row.unwrap()
        .into_iter()
        .zip(columns.iter())
        .map(|(value, column)| match value {
            MysqlValue::NULL => Value::Null,
            MysqlValue::Int(value) => Value::Int(value),
            MysqlValue::UInt(value) => i64::try_from(value)
                .map(Value::Int)
                .unwrap_or_else(|_| Value::Text(value.to_string())),
            MysqlValue::Float(value) => Value::Real(f64::from(value)),
            MysqlValue::Double(value) => Value::Real(value),
            MysqlValue::Bytes(bytes) => {
                let kind = column.column_type();
                if kind == ColumnType::MYSQL_TYPE_BIT
                    || (column.character_set() == 63
                        && matches!(
                            kind,
                            ColumnType::MYSQL_TYPE_TINY_BLOB
                                | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
                                | ColumnType::MYSQL_TYPE_LONG_BLOB
                                | ColumnType::MYSQL_TYPE_BLOB
                                | ColumnType::MYSQL_TYPE_STRING
                                | ColumnType::MYSQL_TYPE_VAR_STRING
                                | ColumnType::MYSQL_TYPE_VARCHAR
                                | ColumnType::MYSQL_TYPE_GEOMETRY
                        ))
                {
                    return Value::Bytes(bytes);
                }
                let text = match String::from_utf8(bytes) {
                    Ok(text) => text,
                    Err(error) => return Value::Bytes(error.into_bytes()),
                };
                if matches!(
                    kind,
                    ColumnType::MYSQL_TYPE_TINY
                        | ColumnType::MYSQL_TYPE_SHORT
                        | ColumnType::MYSQL_TYPE_INT24
                        | ColumnType::MYSQL_TYPE_LONG
                        | ColumnType::MYSQL_TYPE_LONGLONG
                        | ColumnType::MYSQL_TYPE_YEAR
                ) {
                    if let Ok(value) = text.parse() {
                        return Value::Int(value);
                    }
                } else if matches!(
                    kind,
                    ColumnType::MYSQL_TYPE_FLOAT | ColumnType::MYSQL_TYPE_DOUBLE
                ) && let Ok(value) = text.parse()
                {
                    return Value::Real(value);
                }
                Value::Text(text)
            }
            MysqlValue::Date(year, month, day, hour, minute, second, micros) => {
                let date = format!("{year:04}-{month:02}-{day:02}");
                if column.column_type() == ColumnType::MYSQL_TYPE_DATE {
                    Value::Text(date)
                } else {
                    Value::Text(format!(
                        "{date} {hour:02}:{minute:02}:{second:02}.{micros:06}"
                    ))
                }
            }
            MysqlValue::Time(negative, days, hour, minute, second, micros) => {
                let sign = if negative { "-" } else { "" };
                let hours = u64::from(days) * 24 + u64::from(hour);
                Value::Text(format!(
                    "{sign}{hours:02}:{minute:02}:{second:02}.{micros:06}"
                ))
            }
        })
        .collect()
}

fn query_error(error: mysql_async::Error) -> QueryError {
    QueryError::Mysql(server_code(&error))
}

fn server_code(error: &mysql_async::Error) -> Option<u16> {
    match error {
        mysql_async::Error::Server(error) => Some(error.code),
        _ => None,
    }
}

fn transaction_after(sql: &str, was_open: bool) -> bool {
    let mut words = top_level_tokens(sql, Dialect::Mysql).map(str::to_ascii_uppercase);
    match words.next().as_deref() {
        Some("BEGIN") => !was_open,
        Some("START") if words.next().as_deref() == Some("TRANSACTION") => !was_open,
        Some("CREATE" | "DROP") => words.next().as_deref() == Some("TEMPORARY") && was_open,
        Some("ALTER" | "RENAME" | "TRUNCATE" | "GRANT" | "REVOKE") => false,
        Some("LOCK" | "UNLOCK") if words.next().as_deref() == Some("TABLES") => false,
        Some("SET") if words.next().as_deref() == Some("PASSWORD") => false,
        Some("ANALYZE" | "OPTIMIZE" | "REPAIR") if words.next().as_deref() == Some("TABLE") => {
            false
        }
        Some("LOAD") if words.next().as_deref() == Some("DATA") => false,
        Some("COMMIT" | "ROLLBACK") => {
            let mut words = words.filter(|word| word != "WORK");
            match words.next().as_deref() {
                Some("TO") => was_open,
                Some("AND") => words.next().as_deref() == Some("CHAIN"),
                _ => false,
            }
        }
        _ => was_open,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EngineKind;

    #[test]
    fn mysql_kill_before_dispatch_reports_the_completed_query() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let control = std::sync::Arc::new(CancelControl::new(None, crate::SafeMode::default()));
        let run = control.new_run();
        run.cancel();
        let killed = std::cell::Cell::new(false);
        let outcome = runtime.block_on(active(
            &control,
            &run.signal,
            async {
                assert!(killed.get(), "the kill must precede query dispatch");
                mysql_async::Result::Ok(1)
            },
            async {
                killed.set(true);
                Ok(())
            },
        ));
        assert!(
            matches!(outcome, Completion::Finished(Ok(1), true)),
            "a completed query must report its result"
        );
    }

    #[test]
    fn mysql_kill_reports_the_server_interruption_and_other_errors_separately() {
        let server_error = |code| {
            mysql_async::Error::Server(mysql_async::ServerError {
                code,
                state: String::new(),
                message: String::new(),
            })
        };
        assert!(matches!(
            after_kill(
                StopReason::Cancelled,
                Some(Err::<(), _>(server_error(1317)))
            ),
            Completion::Stopped(StopReason::Cancelled, Some(Err(_)))
        ));
        assert!(matches!(
            after_kill(
                StopReason::Cancelled,
                Some(Err::<(), _>(server_error(1064)))
            ),
            Completion::Finished(Err(_), true)
        ));
    }

    #[test]
    fn mysql_submit_requests_found_rows_only_for_its_connection() {
        let source = DataSource {
            name: "Submit".into(),
            engine: EngineKind::Mysql,
            path: None,
            host: Some("127.0.0.1".into()),
            port: None,
            database: None,
            user: None,
            tls: Some(Tls::Disable),
        };
        let credentials = Credentials::default();
        assert!(
            connection_options(&source, &credentials, ConnectionPurpose::Submit)
                .0
                .client_found_rows()
        );
        assert!(
            !connection_options(&source, &credentials, ConnectionPurpose::Query)
                .0
                .client_found_rows()
        );
    }

    #[test]
    fn mysql_implicit_commit_clears_transaction_state() {
        for sql in [
            "CREATE TABLE t (id INT)",
            "ALTER TABLE t ADD c INT",
            "DROP TABLE t",
            "RENAME TABLE t TO u",
            "TRUNCATE TABLE t",
            "LOCK TABLES t WRITE",
            "UNLOCK TABLES",
            "GRANT SELECT ON t TO u",
            "REVOKE SELECT ON t FROM u",
            "SET PASSWORD = 'example'",
            "CREATE USER u",
            "ALTER USER u",
            "DROP USER u",
            "ANALYZE TABLE t",
            "OPTIMIZE TABLE t",
            "REPAIR TABLE t",
            "LOAD DATA INFILE 'input' INTO TABLE t",
            "START TRANSACTION",
            "BEGIN",
        ] {
            assert!(
                !transaction_after(sql, true),
                "{sql} must end the open transaction"
            );
        }
        for sql in [
            "INSERT INTO t VALUES (1)",
            "SET @x = 1",
            "CREATE TEMPORARY TABLE t (id INT)",
            "DROP TEMPORARY TABLE t",
            "ROLLBACK TO SAVEPOINT p",
        ] {
            assert!(
                transaction_after(sql, true),
                "{sql} must preserve the open transaction"
            );
        }
        assert!(transaction_after("START TRANSACTION", false));
        assert!(transaction_after("BEGIN", false));
    }

    #[test]
    fn mysql_options_keep_tls_connections_on_tcp() {
        let source = DataSource {
            name: "TLS".into(),
            engine: EngineKind::Mysql,
            path: None,
            host: Some("127.0.0.1".into()),
            port: None,
            database: None,
            user: None,
            tls: Some(Tls::Require),
        };
        let ConnectionOptions(options) =
            connection_options(&source, &Credentials::default(), ConnectionPurpose::Query);
        assert!(!options.prefer_socket());
        assert!(options.socket().is_none());
        assert!(options.local_infile_handler().is_none());
        assert!(options.ssl_opts().unwrap().disable_built_in_roots());
    }
}
