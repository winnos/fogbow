use std::{sync::mpsc, thread, time::Duration};

use tempest_db::{Console, PageError, ResultSet, StatementStatus, Value, live_threads};

use crate::support::{expect_rows, with_sqlite};

fn select(console: &Console<'_>, sql: &str) -> ResultSet {
    let mut run = console.start(sql);
    expect_rows(run.next_statement().unwrap().unwrap().status)
}

#[test]
fn pages_arrive_in_order_and_the_last_is_short() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let result = select(
            &session.console(),
            "SELECT 1 AS n UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5;",
        );
        let mut next = 1;
        for (count, exhausted) in [(2, false), (2, false), (1, true)] {
            let page = result.next_page(2).unwrap();
            assert_eq!(page.exhausted, exhausted);
            assert_eq!(
                page.rows,
                (next..next + count)
                    .map(|n| vec![Value::Int(n)])
                    .collect::<Vec<_>>()
            );
            next += count;
        }
    });
}

#[test]
fn an_endless_query_returns_its_first_page() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        thread::scope(|scope| {
            let (send, receive) = mpsc::channel();
            let session = &session;
            let reader = scope.spawn(move || {
                let console = session.console();
                let mut run = console.start(
                    "WITH RECURSIVE infinite(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM infinite)
                    SELECT n FROM infinite;",
                );
                let page = run.next_statement().ok().flatten().and_then(|statement| {
                    let StatementStatus::Rows(result) = statement.status else {
                        return None;
                    };
                    Some(result.next_page(100))
                });
                let _ = send.send(page);
            });
            let page = receive.recv_timeout(Duration::from_secs(2));
            session.close().unwrap();
            reader.join().unwrap();
            let page = page
                .expect("the first page should arrive while the query can still produce rows")
                .expect("the endless SELECT should return a result")
                .unwrap();
            assert_eq!(page.rows.len(), 100);
            assert_eq!(page.rows[0], [Value::Int(1)]);
            assert_eq!(page.rows[99], [Value::Int(100)]);
            assert!(!page.exhausted);
            assert_eq!(live_threads(), 1);
        });
    });
}

#[test]
fn the_next_statement_closes_the_open_result() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        let mut run = console.start("SELECT 1 UNION ALL SELECT 2; CREATE TEMP TABLE batch (n);");
        let result = expect_rows(run.next_statement().unwrap().unwrap().status);
        assert!(!result.next_page(1).unwrap().exhausted);
        assert!(matches!(
            run.next_statement().unwrap().unwrap().status,
            StatementStatus::Affected(0)
        ));
        assert!(matches!(result.next_page(1), Err(PageError::Closed)));
        let current = select(&console, "SELECT 3;");
        drop(result);
        assert_eq!(current.next_page(5).unwrap().rows, [vec![Value::Int(3)]]);
    });
}

#[test]
fn a_closed_result_refuses_further_pages() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let result = select(&session.console(), "SELECT 1 UNION ALL SELECT 2;");
        assert_eq!(result.next_page(1).unwrap().rows, [vec![Value::Int(1)]]);
        result.close().unwrap();
        assert!(matches!(result.next_page(1), Err(PageError::Closed)));
    });
}

#[test]
fn an_empty_result_still_reports_its_columns() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let result = select(
            &session.console(),
            "SELECT 1 AS first, 2 AS second WHERE 0;",
        );
        assert_eq!(result.columns, ["first", "second"]);
        let page = result.next_page(100).unwrap();
        assert!(page.rows.is_empty() && page.exhausted);
    });
}

#[test]
fn a_returning_statement_runs_once_across_pages() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        console.run("CREATE TEMP TABLE batch (n);").unwrap();
        let rows = select(&console, "
            WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM numbers WHERE n < 250)
            INSERT INTO batch SELECT n FROM numbers RETURNING n;
        ");
        for expected in [100, 100, 50] {
            let page = rows.next_page(100).unwrap();
            assert_eq!(page.rows.len(), expected);
        }
        let total = select(&console, "SELECT count(*) FROM batch;");
        assert_eq!(total.next_page(2).unwrap().rows, [vec![Value::Int(250)]]);
    });
}

#[test]
fn an_exact_multiple_ends_with_an_empty_page_then_closes() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let result = select(
            &session.console(),
            "SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4;",
        );
        let empty = result.next_page(0).unwrap();
        assert!(empty.rows.is_empty() && !empty.exhausted);
        let mut rows = Vec::new();
        loop {
            let page = result.next_page(2).unwrap();
            assert!(page.rows.len() <= 2);
            rows.extend(page.rows);
            if page.exhausted {
                break;
            }
        }
        assert_eq!(
            rows,
            (1..=4).map(|n| vec![Value::Int(n)]).collect::<Vec<_>>()
        );
        assert!(matches!(result.next_page(2), Err(PageError::Closed)));
    });
}
