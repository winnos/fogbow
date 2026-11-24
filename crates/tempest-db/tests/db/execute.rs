use std::time::Duration;

use tempest_db::{PageError, ResultSet, RunOutcome, StatementStatus, Value, live_threads};

use crate::support::{expect_rows, with_sqlite};

fn last_rows(outcome: RunOutcome) -> ResultSet {
    expect_rows(outcome.statements.into_iter().last().unwrap().status)
}

#[test]
fn statements_run_in_script_order() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let outcome = session.console().run(
            "CREATE TEMP TABLE batch (n); INSERT INTO batch VALUES (1); UPDATE batch SET n = 7; SELECT n FROM batch;",
        ).unwrap();
        assert_eq!(
            last_rows(outcome).next_page(10).unwrap().rows,
            [vec![Value::Int(7)]]
        );
    });
}

#[test]
fn each_outcome_carries_its_span_and_row_count() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let sql = "  CREATE TEMP TABLE batch (s);\n INSERT INTO batch VALUES ('雪'), ('');\n SELECT s FROM batch;";
        let outcome = session.console().run(sql).unwrap();
        assert_eq!(outcome.statements.len(), 3);
        for (item, text) in outcome.statements.iter().zip([
            "CREATE TEMP TABLE batch (s);",
            "INSERT INTO batch VALUES ('雪'), ('');",
            "SELECT s FROM batch;",
        ]) {
            assert_eq!(&sql[item.span.clone()], text);
        }
        assert!(matches!(
            outcome.statements[0].status,
            StatementStatus::Affected(0)
        ));
        assert!(matches!(
            outcome.statements[1].status,
            StatementStatus::Affected(2)
        ));
        let rows = last_rows(outcome);
        assert_eq!(rows.columns, ["s"]);
        assert_eq!(rows.next_page(10).unwrap().rows.len(), 2);
    });
}

#[test]
fn sqlite_values_arrive_natively_typed() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let outcome = session
            .console()
            .run("SELECT NULL, 42, 1.5, '雪', x'00fe', '';")
            .unwrap();
        assert_eq!(
            last_rows(outcome).next_page(10).unwrap().rows,
            [vec![
                Value::Null,
                Value::Int(42),
                Value::Real(1.5),
                Value::Text("雪".into()),
                Value::Bytes(vec![0, 254]),
                Value::Text(String::new()),
            ]]
        );
    });
}

#[test]
fn a_failing_statement_reports_its_error_and_the_rest_are_skipped() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        let sql = "CREATE TEMP TABLE batch (n); INSERT INTO missing VALUES (1); INSERT INTO batch VALUES (2); SELECT n FROM batch;";
        let outcome = console.run(sql).unwrap();
        assert!(!outcome.transaction_open);
        assert_eq!(outcome.statements.len(), 4);
        assert!(matches!(
            outcome.statements[0].status,
            StatementStatus::Affected(0)
        ));
        assert!(matches!(
            outcome.statements[1].status,
            StatementStatus::Failed(_)
        ));
        assert_eq!(
            &sql[outcome.statements[1].span.clone()],
            "INSERT INTO missing VALUES (1);"
        );
        assert!(matches!(
            outcome.statements[2].status,
            StatementStatus::Skipped
        ));
        assert!(matches!(
            outcome.statements[3].status,
            StatementStatus::Skipped
        ));
        assert!(
            last_rows(console.run("SELECT n FROM batch;").unwrap())
                .next_page(10)
                .unwrap()
                .rows
                .is_empty()
        );

        let mut run = console.start(
            "SELECT CASE n WHEN 1 THEN 1 ELSE abs(-9223372036854775808) END
             FROM (SELECT 1 AS n UNION ALL SELECT 2); INSERT INTO batch VALUES (3);",
        );
        let rows = expect_rows(run.next_statement().unwrap().unwrap().status);
        assert_eq!(rows.next_page(1).unwrap().rows, [vec![Value::Int(1)]]);
        assert!(matches!(rows.next_page(1), Err(PageError::Query(_))));
        let rest = run.finish().unwrap();
        assert!(matches!(
            rest.statements[0].status,
            StatementStatus::Skipped
        ));
        assert!(
            last_rows(console.run("SELECT n FROM batch;").unwrap())
                .next_page(10)
                .unwrap()
                .rows
                .is_empty()
        );
    });
}

#[test]
fn a_user_transaction_spans_statements() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        let outcome = console
            .run("CREATE TABLE batch (n); BEGIN; INSERT INTO batch VALUES (5);")
            .unwrap();
        assert!(outcome.transaction_open);
        let probe = rusqlite::Connection::open(project.sqlite_path()).unwrap();
        let count = || {
            probe
                .query_row("SELECT count(*) FROM batch", [], |row| row.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(count(), 0);
        assert!(!console.run("COMMIT;").unwrap().transaction_open);
        assert_eq!(count(), 1);
    });
}

#[test]
fn an_error_inside_a_transaction_leaves_it_open_and_says_so() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        let outcome = console
            .run("BEGIN; SELECT * FROM missing; ROLLBACK;")
            .unwrap();
        assert!(outcome.transaction_open);
        assert!(matches!(
            outcome.statements[1].status,
            StatementStatus::Failed(_)
        ));
        assert!(outcome.statements[1].transaction_open);
        assert!(matches!(
            outcome.statements[2].status,
            StatementStatus::Skipped
        ));
        assert!(console.run("/* no statements */").unwrap().transaction_open);
        assert!(!console.run("ROLLBACK;").unwrap().transaction_open);
    });
}

#[test]
fn dropping_a_session_mid_transaction_releases_the_lock() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        assert!(
            session
                .console()
                .run("BEGIN EXCLUSIVE;")
                .unwrap()
                .transaction_open
        );
        let probe = rusqlite::Connection::open(project.sqlite_path()).unwrap();
        probe.busy_timeout(Duration::ZERO).unwrap();
        assert!(matches!(
            probe.execute_batch("BEGIN EXCLUSIVE;"),
            Err(rusqlite::Error::SqliteFailure(error, _)) if error.code == rusqlite::ErrorCode::DatabaseBusy
        ));
        drop(session);
        probe.execute_batch("BEGIN EXCLUSIVE; ROLLBACK;").unwrap();
        assert_eq!(live_threads(), 1);
    });
}
