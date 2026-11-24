use std::{
    env, thread,
    time::{Duration, Instant},
};

use tempest_db::{
    EngineKind, Error, PageError, PrivateStore, ResultSet, SafeMode, Secret, Service, Session,
    StatementStatus, Tls, Value,
};

use crate::support::{Project, SOURCE_ID, assert_no_live_threads, expect_rows, with_thread_check};

#[test]
#[ignore = "requires TEMPEST_DB_MYSQL_LIVE=1 and a MySQL or MariaDB server"]
fn console_runs_a_script_in_order() {
    with_mysql(|project, service, _| {
        let session = service.open(project.root.path(), SOURCE_ID).unwrap();
        let mut run = session.console().start(
            "CREATE TEMPORARY TABLE console_order (value TEXT);
             INSERT INTO console_order VALUES ('one; two');
             UPDATE console_order SET value = CONCAT(value, ' three');
             SELECT value FROM console_order;",
        );
        for expected in [0, 1, 1] {
            assert!(matches!(
                run.next_statement().unwrap().unwrap().status,
                StatementStatus::Affected(count) if count == expected
            ));
        }
        let result = expect_rows(run.next_statement().unwrap().unwrap().status);
        assert_eq!(result.columns, ["value"]);
        assert_eq!(
            result.next_page(10).unwrap().rows,
            [vec![Value::Text("one; two three".into())]]
        );
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_MYSQL_LIVE=1 and a MySQL or MariaDB server"]
fn console_pages_a_large_result() {
    with_mysql(|project, service, _| {
        let session = service.open(project.root.path(), SOURCE_ID).unwrap();
        let sql = format!(
            "{DIGITS} SELECT a.n + 10*b.n + 100*c.n + 1000*d.n AS n
             FROM digits a CROSS JOIN digits b CROSS JOIN digits c CROSS JOIN digits d
             ORDER BY n;"
        );
        let result = query(&session, &sql);
        let mut next = 0;
        loop {
            let page = result.next_page(127).unwrap();
            assert_eq!(page.rows.len(), (10000 - next).min(127) as usize);
            for row in page.rows {
                assert_eq!(row, [Value::Int(next)]);
                next += 1;
            }
            if page.exhausted {
                break;
            }
        }
        assert_eq!(next, 10000);
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_MYSQL_LIVE=1 and a MySQL or MariaDB server"]
fn console_cancels_sleep_and_stays_usable() {
    with_mysql(|project, service, _| {
        let session = service.open(project.root.path(), SOURCE_ID).unwrap();
        let mut run = session.console().start("SELECT SLEEP(6); SELECT 0;");
        let canceller = run.canceller();
        let status = thread::scope(|scope| {
            let worker = scope.spawn(move || {
                thread::sleep(Duration::from_millis(200));
                canceller.cancel();
            });
            let status = run.next_statement().unwrap().unwrap().status;
            match status {
                StatementStatus::Rows(result) => {
                    // MySQL can return a successful row containing 1 when SLEEP is killed.
                    assert!(matches!(
                        result.next_page(1),
                        Err(PageError::Cancelled { .. })
                    ));
                    worker.join().unwrap();
                    StatementStatus::Cancelled
                }
                status => {
                    worker.join().unwrap();
                    status
                }
            }
        });
        assert!(matches!(status, StatementStatus::Cancelled));
        assert!(matches!(
            run.next_statement().unwrap().unwrap().status,
            StatementStatus::Skipped
        ));
        let result = query(&session, "SELECT 'still usable';");
        assert_eq!(
            result.next_page(2).unwrap().rows,
            [vec![Value::Text("still usable".into())]]
        );
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_MYSQL_LIVE=1 and a MySQL or MariaDB server"]
fn console_a_wrong_password_error_hides_the_password() {
    with_mysql(|project, service, _| {
        drop(service.open(project.root.path(), SOURCE_ID).unwrap());
        let store = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
        let mut credentials = store.load(SOURCE_ID).unwrap();
        let marker = project.marker();
        credentials.password = Some(Secret::new(marker.clone()));
        store.save(SOURCE_ID, &credentials).unwrap();
        let error = service.open(project.root.path(), SOURCE_ID).unwrap_err();
        assert!(matches!(error, Error::MysqlConnect));
        assert!(!error.to_string().contains(&marker));
        assert!(!format!("{error:?}").contains(&marker));
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_MYSQL_LIVE=1 and a MySQL or MariaDB server"]
fn console_safe_mode_drops_the_connection() {
    with_mysql(|project, service, safe_mode| {
        let session = service.open(project.root.path(), SOURCE_ID).unwrap();
        let result = query(&session, &slow_result());
        assert_eq!(result.next_page(1).unwrap().rows.len(), 1);
        safe_mode.set_enabled(true);
        assert!(!session.is_open());
        assert!(matches!(
            service.open(project.root.path(), SOURCE_ID),
            Err(Error::SafeMode)
        ));
        assert!(matches!(
            result.next_page(1),
            Err(PageError::Session(Error::SafeMode))
        ));
        assert_no_live_threads();
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_MYSQL_LIVE=1 and a MySQL or MariaDB server"]
fn console_the_next_statement_after_an_endless_select_runs() {
    with_mysql(|project, service, _| {
        let session = service.open(project.root.path(), SOURCE_ID).unwrap();
        let sql = format!("{}; SELECT 42;", slow_result());
        let mut run = session.console().start(&sql);
        let first = expect_rows(run.next_statement().unwrap().unwrap().status);
        assert_eq!(first.next_page(1).unwrap().rows.len(), 1);
        let started = Instant::now();
        let second = expect_rows(run.next_statement().unwrap().unwrap().status);
        assert_eq!(second.next_page(2).unwrap().rows, [vec![Value::Int(42)]]);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(matches!(first.next_page(1), Err(PageError::Closed)));
    });
}

const DIGITS: &str = "WITH digits(n) AS (
    SELECT 0 UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4
    UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9
)";

fn slow_result() -> String {
    // The large first row flushes the server's write buffer. The remainder takes
    // about ten seconds to produce if the client drains without interrupting.
    format!(
        "{DIGITS} SELECT REPEAT('x', 32768), SLEEP(IF(a.n = 0 AND b.n = 0, 0, 0.1))
         FROM digits a CROSS JOIN digits b"
    )
}

fn query(session: &Session, sql: &str) -> ResultSet {
    expect_rows(
        session
            .console()
            .start(sql)
            .next_statement()
            .unwrap()
            .unwrap()
            .status,
    )
}

fn with_mysql(test: impl FnOnce(&Project, &Service, &SafeMode) + std::panic::UnwindSafe) {
    if env::var("TEMPEST_DB_MYSQL_LIVE").as_deref() != Ok("1") {
        return;
    }
    with_thread_check(|| {
        let project = Project::network(
            EngineKind::Mysql,
            &env::var("TEMPEST_DB_MYSQL_HOST").expect("set TEMPEST_DB_MYSQL_HOST"),
            env::var("TEMPEST_DB_MYSQL_PORT")
                .expect("set TEMPEST_DB_MYSQL_PORT")
                .parse()
                .expect("invalid TEMPEST_DB_MYSQL_PORT"),
            match env::var("TEMPEST_DB_MYSQL_TLS").as_deref() {
                Ok("disable") => Tls::Disable,
                Ok("require") => Tls::Require,
                _ => panic!("set TEMPEST_DB_MYSQL_TLS to disable or require"),
            },
            env::var("TEMPEST_DB_MYSQL_USER").expect("set TEMPEST_DB_MYSQL_USER"),
            Some(env::var("TEMPEST_DB_MYSQL_DATABASE").expect("set TEMPEST_DB_MYSQL_DATABASE")),
        );
        project.trust();
        let store = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
        let mut credentials = store.load(SOURCE_ID).unwrap();
        credentials.password = env::var("TEMPEST_DB_MYSQL_PASSWORD").ok().map(Secret::new);
        store.save(SOURCE_ID, &credentials).unwrap();
        let safe_mode = SafeMode::default();
        let service = Service::new(project.app_support.path(), safe_mode.clone()).unwrap();
        test(&project, &service, &safe_mode);
    });
}
