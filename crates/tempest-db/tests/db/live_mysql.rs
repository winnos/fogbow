use std::{
    env, thread,
    time::{Duration, Instant},
};

use tempest_db::{
    Dialect, EditFailure, EngineKind, Error, Gate, Grid, PageError, PrivateStore, ReadOnlyReason,
    ResultSet, SafeMode, Secret, Service, Session, StatementStatus, SubmitError, Tls,
    TransferError, TransferFormat, Value, export_table, import_table, introspect,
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
        // A standalone SELECT SLEEP can return a successful row on interruption.
        // Using it in an expression gives the console the server's interruption error.
        let mut run = session
            .console()
            .start("SELECT 1 WHERE SLEEP(6) = 0; SELECT 0;");
        let canceller = run.canceller();
        let status = thread::scope(|scope| {
            let worker = scope.spawn(move || {
                thread::sleep(Duration::from_millis(200));
                canceller.cancel();
            });
            let status = run.next_statement().unwrap().unwrap().status;
            match status {
                StatementStatus::Rows(result) => {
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
        store
            .save(SOURCE_ID, &project.source(), &credentials)
            .unwrap();
        let error = service.open(project.root.path(), SOURCE_ID).unwrap_err();
        assert!(matches!(error, Error::MysqlConnect(_)));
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

#[test]
#[ignore = "requires TEMPEST_DB_MYSQL_LIVE=1 and a MySQL or MariaDB server"]
fn data_schema_reports_tables_keys_and_indexes() {
    with_mysql(|project, service, safe_mode| {
        let mut fixture = Tables::new(project, service);
        let parent = fixture.table("parent");
        let child = fixture.table("child");
        execute(
            &fixture.session,
            &format!(
                "CREATE TABLE {parent} (tenant INT NOT NULL, id INT NOT NULL,
                 PRIMARY KEY (tenant, id)) ENGINE=InnoDB;
             CREATE TABLE {child} (id INT PRIMARY KEY, tenant INT NOT NULL, parent_id INT NOT NULL,
                 label VARCHAR(64) DEFAULT 'new',
                 UNIQUE INDEX by_label (label, tenant),
                 FOREIGN KEY (tenant, parent_id) REFERENCES {parent}(tenant, id)
                     ON DELETE CASCADE ON UPDATE RESTRICT) ENGINE=InnoDB;"
            ),
        );

        let gate = Gate::new(project.app_support.path(), safe_mode.clone());
        let schema = introspect(&gate, project.root.path(), SOURCE_ID).unwrap();
        let parent = schema
            .tables
            .iter()
            .find(|table| table.name == parent)
            .unwrap();
        let child = schema
            .tables
            .iter()
            .find(|table| table.name == child)
            .unwrap();
        assert_eq!(parent.primary_key, ["tenant", "id"]);
        assert_eq!(child.primary_key, ["id"]);
        assert_eq!(child.schema, parent.schema);
        assert!(child.schema.is_some());
        assert_eq!(child.columns[3].name, "label");
        assert_eq!(child.columns[3].ordinal, 3);
        assert_eq!(child.columns[3].data_type, "varchar(64)");
        assert!(child.columns[3].nullable);
        assert!(
            child.columns[3]
                .default
                .as_deref()
                .is_some_and(|value| value.contains("new"))
        );
        let key = &child.foreign_keys[0];
        assert_eq!(key.columns, ["tenant", "parent_id"]);
        assert_eq!(key.referenced.columns, ["tenant", "id"]);
        assert_eq!(key.referenced.table, parent.name);
        assert_eq!(key.referenced.schema, parent.schema);
        assert_eq!(key.on_delete, "CASCADE");
        assert_eq!(key.on_update, "RESTRICT");
        assert!(!key.dangling);
        let index = child
            .indexes
            .iter()
            .find(|index| index.name == "by_label")
            .unwrap();
        assert!(index.unique);
        assert_eq!(index.columns, [Some("label".into()), Some("tenant".into())]);
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_MYSQL_LIVE=1 and a MySQL or MariaDB server"]
fn data_grid_edits_commit_and_a_failure_rolls_back() {
    with_mysql(|project, service, safe_mode| {
        let mut fixture = Tables::new(project, service);
        let table = fixture.table("grid");
        execute(
            &fixture.session,
            &format!(
                "CREATE TABLE {table} (tenant INT NOT NULL, id INT NOT NULL, label VARCHAR(100),
                 PRIMARY KEY (tenant, id)) ENGINE=InnoDB;
             INSERT INTO {table} VALUES (1, 2, 'two'), (1, 3, 'three');"
            ),
        );
        let partial = query(&fixture.session, &format!("SELECT id FROM {table}"));
        assert_eq!(
            partial.editability(),
            Err(ReadOnlyReason::MissingPrimaryKey)
        );
        assert!(partial.next_page(10).unwrap().exhausted);
        let query_sql =
            format!("SELECT label AS shown, id AS row_id, tenant FROM {table} ORDER BY id");
        let result = query(&fixture.session, &query_sql);
        let editable = result.editability().unwrap();
        assert_eq!(editable.table(), table);
        assert_eq!(editable.columns()[0].name, "label");
        assert_eq!(editable.key_columns(), [2, 1]);
        let rows = result.next_page(10).unwrap().rows;
        let mut grid = Grid::new(editable);
        let gate = Gate::new(project.app_support.path(), safe_mode.clone());
        let changed = Value::Text("updated '?; value".into());
        grid.update(&rows[0], 0, changed.clone()).unwrap();
        grid.delete(&rows[1]).unwrap();
        grid.insert(vec![
            (0, Value::Text("four".into())),
            (1, Value::Int(4)),
            (2, Value::Int(1)),
        ])
        .unwrap();
        let preview = grid.preview(Dialect::Mysql).unwrap();
        let update = &preview.statements()[0];
        assert!(
            update
                .sql()
                .ends_with("SET `label` = ? WHERE `tenant` = ? AND `id` = ?")
        );
        assert_eq!(
            update.parameters(),
            [changed.clone(), Value::Int(1), Value::Int(2)]
        );
        grid.submit(&gate, project.root.path(), SOURCE_ID, &preview)
            .unwrap();
        assert!(grid.pending().is_empty());
        let expected = [
            vec![changed, Value::Int(2), Value::Int(1)],
            vec![Value::Text("four".into()), Value::Int(4), Value::Int(1)],
        ];
        assert_eq!(
            query(&fixture.session, &query_sql)
                .next_page(10)
                .unwrap()
                .rows,
            expected
        );

        grid.update(&expected[0], 0, Value::Text("rolled back".into()))
            .unwrap();
        grid.insert(vec![(1, Value::Int(4)), (2, Value::Int(1))])
            .unwrap();
        let preview = grid.preview(Dialect::Mysql).unwrap();
        assert!(matches!(
            grid.submit(&gate, project.root.path(), SOURCE_ID, &preview),
            Err(SubmitError::Edit {
                index: 1,
                failure: EditFailure::Query(_)
            })
        ));
        assert_eq!(grid.pending().len(), 2);
        assert_eq!(
            query(&fixture.session, &query_sql)
                .next_page(10)
                .unwrap()
                .rows,
            expected
        );
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_MYSQL_LIVE=1 and a MySQL or MariaDB server"]
fn data_csv_and_json_round_trip_a_table() {
    with_mysql(|project, service, safe_mode| {
        let mut fixture = Tables::new(project, service);
        let source = fixture.table("source");
        let target = fixture.table("target");
        execute(
            &fixture.session,
            &format!(
                "CREATE TABLE {source} (id INT PRIMARY KEY, label VARCHAR(200),
                 payload VARBINARY(20), amount DOUBLE) ENGINE=InnoDB;
             INSERT INTO {source} VALUES
                 (1, '', X'000a5c', 1.25), (2, NULL, NULL, NULL),
                 (3, CONCAT('comma, quote '' and', CHAR(10), 'newline'), X'', -2.5);
             CREATE TABLE {target} LIKE {source};"
            ),
        );
        let gate = Gate::new(project.app_support.path(), safe_mode.clone());
        let expected = query(
            &fixture.session,
            &format!("SELECT * FROM {source} ORDER BY id"),
        )
        .next_page(10)
        .unwrap()
        .rows;
        assert_eq!(
            expected[0],
            [
                Value::Int(1),
                Value::Text(String::new()),
                Value::Bytes(vec![0, 10, 92]),
                Value::Real(1.25)
            ]
        );
        for format in [TransferFormat::Csv, TransferFormat::Json] {
            let mut encoded = Vec::new();
            export_table(
                &gate,
                project.root.path(),
                SOURCE_ID,
                &source,
                format,
                &mut encoded,
            )
            .unwrap();
            assert_eq!(
                import_table(
                    &gate,
                    project.root.path(),
                    SOURCE_ID,
                    &target,
                    format,
                    encoded.as_slice()
                )
                .unwrap(),
                3
            );
            assert_eq!(
                query(
                    &fixture.session,
                    &format!("SELECT * FROM {target} ORDER BY id")
                )
                .next_page(10)
                .unwrap()
                .rows,
                expected
            );
            execute(&fixture.session, &format!("DELETE FROM {target};"));
        }
        let malformed = b"id,label\n1,valid\n2,\"unfinished";
        assert!(matches!(
            import_table(
                &gate,
                project.root.path(),
                SOURCE_ID,
                &target,
                TransferFormat::Csv,
                malformed.as_slice()
            ),
            Err(TransferError::Csv(_))
        ));
        assert!(
            query(&fixture.session, &format!("SELECT id FROM {target}"))
                .next_page(10)
                .unwrap()
                .rows
                .is_empty()
        );
    });
}

struct Tables {
    session: Session,
    prefix: String,
    names: Vec<String>,
}

impl Tables {
    fn new(project: &Project, service: &Service) -> Self {
        let suffix = project.root.path().file_name().unwrap().to_string_lossy();
        let suffix: String = suffix.chars().filter(char::is_ascii_alphanumeric).collect();
        Self {
            session: service.open(project.root.path(), SOURCE_ID).unwrap(),
            prefix: format!("tempest_{}", suffix.to_ascii_lowercase()),
            names: Vec::new(),
        }
    }

    fn table(&mut self, suffix: &str) -> String {
        let name = format!("{}_{suffix}", self.prefix);
        self.names.push(name.clone());
        name
    }
}

impl Drop for Tables {
    fn drop(&mut self) {
        let cleanup: String = self
            .names
            .iter()
            .rev()
            .map(|name| format!("DROP TABLE IF EXISTS {name};"))
            .collect();
        if thread::panicking() {
            let _ = self.session.console().run(&cleanup);
        } else {
            execute(&self.session, &cleanup);
        }
    }
}

fn execute(session: &Session, sql: &str) {
    let outcome = session.console().run(sql).unwrap();
    assert!(
        outcome
            .statements
            .iter()
            .all(|statement| matches!(statement.status, StatementStatus::Affected(_))),
        "{outcome:?}"
    );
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
        eprintln!(
            "Set TEMPEST_DB_MYSQL_LIVE=1 and the MySQL or MariaDB connection variables to run this test"
        );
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
        store
            .save(SOURCE_ID, &project.source(), &credentials)
            .unwrap();
        let safe_mode = SafeMode::default();
        let service = Service::new(project.app_support.path(), safe_mode.clone()).unwrap();
        test(&project, &service, &safe_mode);
    });
}

#[test]
fn mysql_live_flag_unset_prints_skip_notice() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "live_mysql::console_runs_a_script_in_order",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env_remove("TEMPEST_DB_MYSQL_LIVE")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        String::from_utf8(output.stderr).unwrap().contains(
            "Set TEMPEST_DB_MYSQL_LIVE=1 and the MySQL or MariaDB connection variables to run this test"
        ),
        "the ignored test should explain how to enable it"
    );
}
