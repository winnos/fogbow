use std::{env, thread, time::Duration};

use tempest_db::{Error, PrivateStore, SafeMode, Secret, Service, StatementStatus, Tls, Value};

use crate::support::{Project, SOURCE_ID, assert_no_live_threads, expect_rows, with_thread_check};

#[test]
#[ignore = "requires TEMPEST_DB_PG_LIVE=1 and a PostgreSQL server"]
fn console_runs_a_script_in_order() {
    with_postgres(|project, service, _| {
        let session = service.open(project.root.path(), SOURCE_ID).unwrap();
        let console = session.console();
        let mut run = console.start(
            "CREATE TEMP TABLE console_order (value text);
             INSERT INTO console_order VALUES ('one; two');
             UPDATE console_order SET value = value || ' three';
             SELECT value FROM console_order;",
        );
        for expected in [0, 1, 1] {
            let statement = run.next_statement().unwrap().unwrap();
            assert!(
                matches!(statement.status, StatementStatus::Affected(actual) if actual == expected)
            );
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
#[ignore = "requires TEMPEST_DB_PG_LIVE=1 and a PostgreSQL server"]
fn console_pages_a_large_result() {
    with_postgres(|project, service, _| {
        let session = service.open(project.root.path(), SOURCE_ID).unwrap();
        let mut run = session
            .console()
            .start("SELECT n FROM generate_series(1, 10003) AS n;");
        let result = expect_rows(run.next_statement().unwrap().unwrap().status);
        let mut next = 1;
        loop {
            let page = result.next_page(127).unwrap();
            let expected = (10004 - next).min(127);
            assert_eq!(page.rows.len(), expected);
            for row in page.rows {
                assert_eq!(row, [Value::Text(next.to_string())]);
                next += 1;
            }
            if page.exhausted {
                break;
            }
        }
        assert_eq!(next, 10004);
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_PG_LIVE=1 and a PostgreSQL server"]
fn console_cancels_pg_sleep_and_stays_usable() {
    with_postgres(|project, service, _| {
        let session = service.open(project.root.path(), SOURCE_ID).unwrap();
        let mut run = session.console().start("SELECT pg_sleep(4); SELECT 0;");
        let canceller = run.canceller();
        thread::scope(|scope| {
            let worker = scope.spawn(move || {
                thread::sleep(Duration::from_millis(150));
                canceller.cancel();
            });
            let outcome = run.next_statement().unwrap().unwrap();
            worker.join().unwrap();
            assert!(matches!(outcome.status, StatementStatus::Cancelled));
        });
        assert!(matches!(
            run.next_statement().unwrap().unwrap().status,
            StatementStatus::Skipped
        ));
        let mut run = session.console().start("SELECT 'still usable';");
        let result = expect_rows(run.next_statement().unwrap().unwrap().status);
        assert_eq!(
            result.next_page(2).unwrap().rows,
            [vec![Value::Text("still usable".into())]]
        );
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_PG_LIVE=1 and a PostgreSQL server"]
fn console_a_wrong_password_error_hides_the_password() {
    with_postgres(|project, service, _| {
        drop(service.open(project.root.path(), SOURCE_ID).unwrap());
        let store = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
        let mut credentials = store.load(SOURCE_ID).unwrap();
        let marker = project.marker();
        credentials.password = Some(Secret::new(marker.clone()));
        store.save(SOURCE_ID, &credentials).unwrap();
        let error = service.open(project.root.path(), SOURCE_ID).unwrap_err();
        assert!(matches!(error, Error::PostgresConnect));
        assert!(!error.to_string().contains(&marker));
        assert!(!format!("{error:?}").contains(&marker));
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_PG_LIVE=1 and a PostgreSQL server"]
fn console_safe_mode_drops_the_connection() {
    with_postgres(|project, service, safe_mode| {
        let session = service.open(project.root.path(), SOURCE_ID).unwrap();
        let mut run = session
            .console()
            .start("SELECT n FROM generate_series(1, 100000) AS n;");
        let result = expect_rows(run.next_statement().unwrap().unwrap().status);
        assert_eq!(result.next_page(1).unwrap().rows.len(), 1);
        safe_mode.set_enabled(true);
        assert!(!session.is_open());
        assert!(matches!(
            service.open(project.root.path(), SOURCE_ID),
            Err(Error::SafeMode)
        ));
        assert_no_live_threads();
    });
}

fn with_postgres(test: impl FnOnce(&Project, &Service, &SafeMode) + std::panic::UnwindSafe) {
    if env::var("TEMPEST_DB_PG_LIVE").as_deref() != Ok("1") {
        eprintln!(
            "Set TEMPEST_DB_PG_LIVE=1 and the PostgreSQL connection variables to run this test"
        );
        return;
    }
    with_thread_check(|| {
        let project = Project::postgres_with(
            &env::var("TEMPEST_DB_PG_HOST").expect("set TEMPEST_DB_PG_HOST"),
            env::var("TEMPEST_DB_PG_PORT")
                .expect("set TEMPEST_DB_PG_PORT")
                .parse()
                .expect("invalid TEMPEST_DB_PG_PORT"),
            match env::var("TEMPEST_DB_PG_TLS").as_deref() {
                Ok("disable") => Tls::Disable,
                Ok("require") => Tls::Require,
                _ => panic!("set TEMPEST_DB_PG_TLS to disable or require"),
            },
            env::var("TEMPEST_DB_PG_USER").expect("set TEMPEST_DB_PG_USER"),
            Some(env::var("TEMPEST_DB_PG_DATABASE").expect("set TEMPEST_DB_PG_DATABASE")),
        );
        PrivateStore::new(project.root.path(), project.app_support.path())
            .unwrap()
            .save(
                SOURCE_ID,
                &tempest_db::Credentials {
                    user: None,
                    password: env::var("TEMPEST_DB_PG_PASSWORD").ok().map(Secret::new),
                },
            )
            .unwrap();
        project.trust();
        let safe_mode = SafeMode::default();
        let service = Service::new(project.app_support.path(), safe_mode.clone()).unwrap();
        test(&project, &service, &safe_mode);
    });
}
