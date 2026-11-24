use std::{env, thread, time::Duration};

use tempest_db::{
    Dialect, EditFailure, Error, Gate, Grid, PrivateStore, ReadOnlyReason, ResultSet, SafeMode,
    Secret, Service, Session, StatementStatus, SubmitError, TableKind, Tls, TransferFormat, Value,
    export_table, import_table, introspect,
};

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
                assert_eq!(row, [Value::Int(next as i64)]);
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
        store
            .save(SOURCE_ID, &project.source(), &credentials)
            .unwrap();
        let error = service.open(project.root.path(), SOURCE_ID).unwrap_err();
        assert!(matches!(error, Error::PostgresConnect(_)));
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

#[test]
#[ignore = "requires TEMPEST_DB_PG_LIVE=1 and a PostgreSQL server"]
fn data_schema_reports_tables_keys_and_indexes() {
    with_postgres(|project, service, safe_mode| {
        let fixture = Schemas::new(project, service);
        let (main, other) = (&fixture.main, &fixture.other);
        execute(
            &fixture.session,
            &format!(
                "CREATE TABLE {other}.parent (
                 a integer NOT NULL, b text NOT NULL, PRIMARY KEY (b, a));
             CREATE TABLE {main}.parent (id integer PRIMARY KEY);
             CREATE TABLE {main}.child (
                 ref_a integer, ref_b text DEFAULT 'fallback', id integer PRIMARY KEY,
                 CONSTRAINT cross_schema FOREIGN KEY (ref_b, ref_a)
                    REFERENCES {other}.parent (b, a) ON DELETE CASCADE ON UPDATE RESTRICT);
             CREATE UNIQUE INDEX child_lookup ON {main}.child (ref_b, (ref_a + 1)) INCLUDE (id);
             CREATE VIEW {main}.child_view AS SELECT id FROM {main}.child;"
            ),
        );

        let gate = Gate::new(project.app_support.path(), safe_mode.clone());
        let schema = introspect(&gate, project.root.path(), SOURCE_ID).unwrap();
        let find = |namespace: &str, name| {
            schema
                .tables
                .iter()
                .find(|table| table.schema.as_deref() == Some(namespace) && table.name == name)
                .unwrap()
        };
        assert_eq!(find(main, "parent").primary_key, ["id"]);
        assert_eq!(find(other, "parent").primary_key, ["b", "a"]);
        assert_eq!(find(main, "child_view").kind, TableKind::View);
        let child = find(main, "child");
        assert_eq!(child.kind, TableKind::Table);
        assert_eq!(child.primary_key, ["id"]);
        assert_eq!(
            child
                .columns
                .iter()
                .map(|column| (&*column.name, column.ordinal))
                .collect::<Vec<_>>(),
            [("ref_a", 0), ("ref_b", 1), ("id", 2)]
        );
        assert_eq!(child.columns[0].data_type, "integer");
        assert!(child.columns[0].nullable);
        assert!(!child.columns[2].nullable);
        assert!(
            child.columns[1]
                .default
                .as_deref()
                .is_some_and(|value| value.contains("fallback"))
        );
        let [key] = child.foreign_keys.as_slice() else {
            panic!("expected one foreign key")
        };
        assert_eq!(key.name.as_deref(), Some("cross_schema"));
        assert_eq!(key.columns, ["ref_b", "ref_a"]);
        assert_eq!(key.referenced.schema.as_deref(), Some(other.as_str()));
        assert_eq!(key.referenced.table, "parent");
        assert_eq!(key.referenced.columns, ["b", "a"]);
        assert_eq!(key.on_update, "RESTRICT");
        assert_eq!(key.on_delete, "CASCADE");
        assert!(!key.dangling);
        let lookup = child
            .indexes
            .iter()
            .find(|index| index.name == "child_lookup")
            .unwrap();
        assert!(lookup.unique);
        assert_eq!(lookup.columns, [Some("ref_b".into()), None]);
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_PG_LIVE=1 and a PostgreSQL server"]
fn data_grid_edits_commit_and_a_failure_rolls_back() {
    with_postgres(|project, service, safe_mode| {
        let fixture = Schemas::new(project, service);
        let table = format!("{}.entry", fixture.main);
        execute(
            &fixture.session,
            &format!(
            "CREATE TABLE {table} (id bigint PRIMARY KEY, label text CHECK (label <> 'invalid'));
             INSERT INTO {table} VALUES (1, 'first'), (2, 'second');"
        ),
        );

        let select =
            format!("SELECT id AS key_alias, label AS label_alias FROM {table} ORDER BY id");
        let result = query(&fixture.session, &select);
        let target = result.editability().unwrap();
        assert_eq!(target.schema(), Some(fixture.main.as_str()));
        assert_eq!(target.table(), "entry");
        assert_eq!(target.key_columns(), [0]);
        assert_eq!(target.columns()[1].name, "label");
        let mut grid = Grid::new(target);
        let rows = result.next_page(10).unwrap().rows;
        grid.update(&rows[0], 1, Value::Text("new 'label'".into()))
            .unwrap();
        grid.delete(&rows[1]).unwrap();
        grid.insert(vec![(0, Value::Int(3)), (1, Value::Text("third".into()))])
            .unwrap();
        let gate = Gate::new(project.app_support.path(), safe_mode.clone());
        let preview = grid.preview(Dialect::Postgres).unwrap();
        let update = &preview.statements()[0];
        assert!(
            update
                .sql()
                .contains(r#""label" = $1::"pg_catalog"."text""#)
        );
        assert!(update.sql().contains(r#""id" = $2::"pg_catalog"."int8""#));
        assert_eq!(
            update.parameters(),
            [Value::Text("new 'label'".into()), Value::Int(1)]
        );
        grid.submit(&gate, project.root.path(), SOURCE_ID, &preview)
            .unwrap();
        assert!(grid.pending().is_empty());

        let result = query(&fixture.session, &select);
        let saved = result.next_page(10).unwrap().rows;
        assert_eq!(
            saved,
            [
                vec![Value::Int(1), Value::Text("new 'label'".into())],
                vec![Value::Int(3), Value::Text("third".into())],
            ]
        );
        grid.update(&saved[0], 1, Value::Text("must roll back".into()))
            .unwrap();
        grid.update(&saved[1], 1, Value::Text("invalid".into()))
            .unwrap();
        let preview = grid.preview(Dialect::Postgres).unwrap();
        assert!(matches!(
            grid.submit(&gate, project.root.path(), SOURCE_ID, &preview),
            Err(SubmitError::Edit {
                index: 1,
                failure: EditFailure::Query(_)
            })
        ));
        assert_eq!(grid.pending().len(), 2);
        assert_eq!(
            query(&fixture.session, &select).next_page(10).unwrap().rows,
            saved
        );

        let missing = query(&fixture.session, &format!("SELECT label FROM {table}"));
        assert!(matches!(
            missing.editability(),
            Err(ReadOnlyReason::MissingPrimaryKey)
        ));
    });
}

#[test]
#[ignore = "requires TEMPEST_DB_PG_LIVE=1 and a PostgreSQL server"]
fn data_csv_and_json_round_trip_a_table() {
    with_postgres(|project, service, safe_mode| {
        let fixture = Schemas::new(project, service);
        let source = format!("{}.source_data", fixture.main);
        let target = format!("{}.target_data", fixture.other);
        execute(&fixture.session, &format!(
            "CREATE DOMAIN {}.payload_bytes AS bytea;
             CREATE TABLE {source} (id integer PRIMARY KEY, label text, payload {}.payload_bytes, amount double precision);
             INSERT INTO {source} VALUES
                  (1, '', decode('000a5c', 'hex'), 1.25),
                  (2, NULL, NULL, NULL),
                  (3, 'comma, quote '' and' || chr(10) || 'newline', decode('', 'hex'), -2.5);
             CREATE TABLE {target} (LIKE {source} INCLUDING ALL);", fixture.main, fixture.main
        ));

        let gate = Gate::new(project.app_support.path(), safe_mode.clone());
        let expected = query(
            &fixture.session,
            &format!("SELECT * FROM {source} ORDER BY id"),
        )
        .next_page(10)
        .unwrap()
        .rows;
        assert_eq!(expected[0][2], Value::Bytes(vec![0, 10, 92]));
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
            execute(&fixture.session, &format!("TRUNCATE {target}"));
        }
    });
}

struct Schemas {
    session: Session,
    main: String,
    other: String,
}

impl Schemas {
    fn new(project: &Project, service: &Service) -> Self {
        let prefix = project.root.path().file_name().unwrap().to_string_lossy();
        let prefix: String = prefix.chars().filter(char::is_ascii_alphanumeric).collect();
        let schema = format!("tempest_{prefix}").to_ascii_lowercase();
        let fixture = Self {
            session: service.open(project.root.path(), SOURCE_ID).unwrap(),
            main: format!("{schema}_a"),
            other: format!("{schema}_b"),
        };
        execute(
            &fixture.session,
            &format!(
                "CREATE SCHEMA {}; CREATE SCHEMA {};",
                fixture.main, fixture.other
            ),
        );
        fixture
    }
}

impl Drop for Schemas {
    fn drop(&mut self) {
        let cleanup = format!(
            "DROP SCHEMA IF EXISTS {} CASCADE; DROP SCHEMA IF EXISTS {} CASCADE;",
            self.main, self.other
        );
        if std::thread::panicking() {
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

fn query(session: &Session, sql: &str) -> ResultSet {
    let mut run = session.console().start(sql);
    expect_rows(run.next_statement().unwrap().unwrap().status)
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
                &project.source(),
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
