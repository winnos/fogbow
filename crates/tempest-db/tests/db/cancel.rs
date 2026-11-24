use std::{
    panic::{self, AssertUnwindSafe},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use tempest_db::{
    Canceller, Error, PageError, Run, RunOutcome, SafeMode, Service, Session, StatementStatus,
    Value, live_threads,
};

use crate::support::{Project, expect_rows, with_sqlite, with_thread_check};

const TIMEOUT: Duration = Duration::from_secs(2);
const ENDLESS_SELECT: &str =
    "WITH RECURSIVE infinite(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM infinite)
     SELECT count(*) FROM authors CROSS JOIN infinite;";
const ENDLESS_WRITE: &str =
    "WITH RECURSIVE infinite(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM infinite)
     INSERT OR IGNORE INTO batch SELECT 1 FROM infinite;";

type RunReply = Result<RunOutcome, Error>;

fn with_running<T>(
    session: &Session,
    run: Run<'_, '_>,
    test: impl FnOnce(&Canceller, &Receiver<RunReply>) -> T,
) -> T {
    let canceller = run.canceller();
    thread::scope(|scope| {
        let (started, dispatching) = mpsc::sync_channel(1);
        let (send, receive) = mpsc::channel();
        let runner = scope.spawn(move || {
            let _ = started.send(());
            let _ = send.send(run.finish());
        });
        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            dispatching.recv_timeout(TIMEOUT).unwrap();
            test(&canceller, &receive)
        }));
        if result.is_err() {
            canceller.cancel();
            let _ = session.close();
        }
        runner.join().unwrap();
        result.unwrap_or_else(|failure| panic::resume_unwind(failure))
    })
}

fn probe(project: &Project) -> rusqlite::Connection {
    let connection = rusqlite::Connection::open(project.sqlite_path()).unwrap();
    connection.busy_timeout(Duration::ZERO).unwrap();
    connection
}

fn wait_until_busy(probe: &rusqlite::Connection) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match probe.execute_batch("BEGIN EXCLUSIVE; ROLLBACK;") {
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::DatabaseBusy =>
            {
                return;
            }
            other => other.unwrap(),
        }
        assert!(
            Instant::now() < deadline,
            "the statement did not acquire its database lock"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

fn cancel_while_busy(session: &Session, project: &Project, run: Run<'_, '_>) -> RunOutcome {
    let probe = probe(project);
    probe.execute_batch("BEGIN EXCLUSIVE; ROLLBACK;").unwrap();
    with_running(session, run, |canceller, finished| {
        wait_until_busy(&probe);
        canceller.cancel();
        finished
            .recv_timeout(TIMEOUT)
            .expect("cancel should stop the active statement")
            .unwrap()
    })
}

fn stop_service(canceller: &Canceller, stop: impl FnOnce() + Send) {
    thread::scope(|scope| {
        let (done, finished) = mpsc::channel();
        let worker = scope.spawn(move || {
            stop();
            let _ = done.send(());
        });
        let result = finished.recv_timeout(TIMEOUT);
        if result.is_err() {
            canceller.cancel();
        }
        worker.join().unwrap();
        result.expect("service shutdown should interrupt and join active work");
    });
}

#[test]
fn cancel_interrupts_a_statement_that_never_returns() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let run = session.console().start(ENDLESS_SELECT);
        let outcome = cancel_while_busy(&session, project, run);
        assert!(matches!(
            outcome.statements[0].status,
            StatementStatus::Cancelled
        ));
        assert!(!outcome.transaction_open);
    });
}

#[test]
fn statements_after_the_cancelled_one_are_skipped() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let script =
            format!("{ENDLESS_SELECT} INSERT INTO authors VALUES (999, 'added'); SELECT 1;");
        let run = session.console().start(&script);
        let outcome = cancel_while_busy(&session, project, run);
        assert!(matches!(
            outcome.statements[0].status,
            StatementStatus::Cancelled
        ));
        assert!(matches!(
            outcome.statements[1].status,
            StatementStatus::Skipped
        ));
        assert!(matches!(
            outcome.statements[2].status,
            StatementStatus::Skipped
        ));
        let count = probe(project)
            .query_row("SELECT count(*) FROM authors", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        assert_eq!(count, 2);
    });
}

#[test]
fn cancel_before_dispatch_runs_nothing() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let run = session
            .console()
            .start("INSERT INTO authors VALUES (999, 'added'); SELECT 1;");
        run.canceller().cancel();
        let outcome = run.finish().unwrap();
        assert!(matches!(
            outcome.statements[0].status,
            StatementStatus::Cancelled
        ));
        assert!(matches!(
            outcome.statements[1].status,
            StatementStatus::Skipped
        ));
        let count = probe(project)
            .query_row("SELECT count(*) FROM authors", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        assert_eq!(count, 2);
    });
}

#[test]
fn cancel_between_pages_stops_the_result() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let mut run = session
            .console()
            .start("SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3; SELECT 4;");
        let result = expect_rows(run.next_statement().unwrap().unwrap().status);
        assert_eq!(result.next_page(1).unwrap().rows, [vec![Value::Int(1)]]);
        run.canceller().cancel();
        // A zero-row pull does not step SQLite and still has to observe cancellation.
        assert!(matches!(
            result.next_page(0),
            Err(PageError::Cancelled {
                transaction_open: false,
                transaction_rolled_back: false
            })
        ));
        assert!(matches!(result.next_page(10), Err(PageError::Closed)));
        let rest = run.finish().unwrap();
        assert!(matches!(
            rest.statements[0].status,
            StatementStatus::Skipped
        ));
    });
}

#[test]
fn a_cancelled_write_inside_a_transaction_rolls_it_back() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        let setup = console
            .run(
                "CREATE TABLE batch (n INTEGER PRIMARY KEY); CREATE TEMP TABLE evidence (n);
             BEGIN; INSERT INTO evidence VALUES (7);",
            )
            .unwrap();
        assert!(setup.transaction_open);
        let outcome = cancel_while_busy(&session, project, console.start(ENDLESS_WRITE));
        assert!(matches!(
            outcome.statements[0].status,
            StatementStatus::Cancelled
        ));
        assert!(outcome.statements[0].transaction_rolled_back);
        assert!(outcome.transaction_rolled_back && !outcome.transaction_open);
        let result = console.run("SELECT count(*) FROM evidence;").unwrap();
        let rows = expect_rows(result.statements.into_iter().next().unwrap().status);
        assert_eq!(rows.next_page(2).unwrap().rows, [vec![Value::Int(0)]]);
    });
}

#[test]
fn a_cancelled_select_inside_a_transaction_leaves_it_open() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        assert!(console.run("BEGIN;").unwrap().transaction_open);
        let outcome = cancel_while_busy(&session, project, console.start(ENDLESS_SELECT));
        assert!(matches!(
            outcome.statements[0].status,
            StatementStatus::Cancelled
        ));
        assert!(outcome.statements[0].transaction_open);
        assert!(outcome.transaction_open && !outcome.transaction_rolled_back);
        assert!(console.run("").unwrap().transaction_open);
        assert!(!console.run("ROLLBACK;").unwrap().transaction_open);
    });
}

#[test]
fn the_session_runs_the_next_script_after_a_cancel() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        let cancelled = cancel_while_busy(&session, project, console.start(ENDLESS_SELECT));
        assert!(matches!(
            cancelled.statements[0].status,
            StatementStatus::Cancelled
        ));
        let next = console.run("SELECT 42;").unwrap();
        let rows = expect_rows(next.statements.into_iter().next().unwrap().status);
        assert_eq!(rows.next_page(2).unwrap().rows, [vec![Value::Int(42)]]);
    });
}

#[test]
fn safe_mode_ends_in_flight_work_with_safe_mode() {
    with_thread_check(|| {
        let project = Project::sqlite();
        let safe_mode = SafeMode::default();
        let service = Service::new(project.app_support.path(), safe_mode.clone()).unwrap();
        let session = project.open_sqlite(&service);
        let probe = probe(&project);
        let run = session.console().start(ENDLESS_SELECT);
        with_running(&session, run, |canceller, finished| {
            wait_until_busy(&probe);
            stop_service(canceller, || safe_mode.set_enabled(true));
            let outcome = finished.recv_timeout(TIMEOUT).unwrap().unwrap();
            assert!(matches!(
                outcome.statements[0].status,
                StatementStatus::SafeMode
            ));
            assert_eq!(live_threads(), 0);
        });
        assert!(matches!(
            service.open(project.root.path(), "sample"),
            Err(Error::SafeMode)
        ));
        safe_mode.set_enabled(false);
        assert!(matches!(
            session.console().run("SELECT 1;"),
            Err(Error::SafeMode)
        ));
        assert!(project.open_sqlite(&service).is_open());
    });
}

#[test]
fn a_stale_canceller_does_not_touch_the_next_run() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        let first = console.start("SELECT 1;");
        let stale = first.canceller();
        assert!(matches!(
            first.finish().unwrap().statements[0].status,
            StatementStatus::Rows(_)
        ));
        let probe = probe(project);
        with_running(
            &session,
            console.start(ENDLESS_SELECT),
            |current, finished| {
                wait_until_busy(&probe);
                stale.cancel();
                assert!(matches!(
                    finished.recv_timeout(Duration::from_millis(50)),
                    Err(RecvTimeoutError::Timeout)
                ));
                current.cancel();
                let outcome = finished.recv_timeout(TIMEOUT).unwrap().unwrap();
                assert!(matches!(
                    outcome.statements[0].status,
                    StatementStatus::Cancelled
                ));
            },
        );
    });
}

#[test]
fn cancel_racing_dispatch_still_stops_an_endless_statement() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        for iteration in 0..200 {
            with_running(
                &session,
                console.start(ENDLESS_SELECT),
                |canceller, finished| {
                    match iteration % 3 {
                        0 => thread::yield_now(),
                        1 => thread::sleep(Duration::from_micros(50)),
                        _ => thread::sleep(Duration::from_millis(1)),
                    }
                    canceller.cancel();
                    let outcome = finished
                        .recv_timeout(TIMEOUT)
                        .expect("cancel got lost at dispatch")
                        .unwrap();
                    assert!(matches!(
                        outcome.statements[0].status,
                        StatementStatus::Cancelled
                    ));
                },
            );
        }
    });
}

#[test]
fn dropping_the_service_during_an_endless_statement_returns_and_leaves_no_thread() {
    with_thread_check(|| {
        let project = Project::sqlite();
        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        let session = project.open_sqlite(&service);
        let probe = probe(&project);
        let run = session.console().start(ENDLESS_SELECT);
        with_running(&session, run, |canceller, finished| {
            wait_until_busy(&probe);
            assert_eq!(live_threads(), 2);
            stop_service(canceller, move || drop(service));
            assert_eq!(live_threads(), 0);
            assert!(matches!(
                finished.recv_timeout(TIMEOUT).unwrap(),
                Err(Error::SessionClosed)
            ));
        });
    });
}
