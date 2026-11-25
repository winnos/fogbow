use std::{
    fs,
    io::{self, Read, Write},
    sync::mpsc,
    thread,
    time::Duration,
};

use rusqlite::{Connection, ffi, types::Value as SqliteValue};
use tempest_db::{
    Error, Gate, QueryError, SafeMode, TransferError, TransferFormat, Value, export_result,
    export_table, import_table, read_json,
};

use crate::support::{Project, expect_rows, with_sqlite, with_thread_check};

#[test]
fn safe_mode_rolls_back_a_paused_sqlite_import() {
    with_thread_check(|| {
        let project = Project::sqlite();
        let safe_mode = SafeMode::default();
        let gate = Gate::new(project.app_support.path(), safe_mode.clone());
        let connection = Connection::open(project.sqlite_path()).unwrap();
        connection
            .execute("CREATE TABLE incoming (id INTEGER)", [])
            .unwrap();
        let result = pause_transfer(&safe_mode, |pause| {
            let mut prefix = b"id\n1\n".as_slice();
            let input = io::Read::by_ref(&mut prefix).chain(move_reader(pause));
            import_table(
                &gate,
                project.root.path(),
                "sample",
                "incoming",
                TransferFormat::Csv,
                input,
            )
        });
        assert!(
            read_rows(&connection, "SELECT * FROM incoming").is_empty(),
            "Safe Mode must roll back the first imported row"
        );
        assert!(matches!(
            result,
            Err(TransferError::Connection(Error::SafeMode))
        ));
    });
}

#[test]
fn safe_mode_stops_a_paused_sqlite_export() {
    with_thread_check(|| {
        let project = Project::sqlite();
        let safe_mode = SafeMode::default();
        let gate = Gate::new(project.app_support.path(), safe_mode.clone());
        let connection = Connection::open(project.sqlite_path()).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE outgoing (id INTEGER); INSERT INTO outgoing VALUES (1), (2)",
            )
            .unwrap();
        let mut output = Vec::new();
        let result = pause_transfer(&safe_mode, |pause| {
            let mut pause = Some(pause);
            let mut writer = PauseWriter(|buffer: &[u8]| {
                if output.ends_with(b"1}")
                    && let Some(pause) = pause.take()
                {
                    pause();
                }
                output.write(buffer)
            });
            export_table(
                &gate,
                project.root.path(),
                "sample",
                "outgoing",
                TransferFormat::Json,
                &mut writer,
            )
        });
        assert!(
            !output.ends_with(b"]"),
            "cancelled export must be incomplete"
        );
        assert!(matches!(
            result,
            Err(TransferError::Connection(Error::SafeMode))
        ));
    });
}

fn pause_transfer<T: Send>(
    safe_mode: &SafeMode,
    transfer: impl FnOnce(Box<dyn FnOnce()>) -> T + Send,
) -> T {
    thread::scope(|scope| {
        let (paused, wait) = mpsc::channel();
        let (resume, resumed) = mpsc::channel();
        let worker = scope.spawn(move || {
            transfer(Box::new(move || {
                paused.send(()).unwrap();
                resumed.recv_timeout(Duration::from_secs(5)).unwrap();
            }))
        });
        let reached_pause = wait.recv_timeout(Duration::from_secs(5));
        safe_mode.set_enabled(true);
        safe_mode.set_enabled(false);
        let _ = resume.send(());
        let result = worker.join().unwrap();
        reached_pause.expect("transfer reached the I/O pause");
        result
    })
}

fn move_reader(pause: Box<dyn FnOnce()>) -> impl Read {
    let mut pause = Some(pause);
    PauseReader(move |_: &mut [u8]| {
        if let Some(pause) = pause.take() {
            pause();
        }
        Ok(0)
    })
}

struct PauseReader<F>(F);

impl<F: FnMut(&mut [u8]) -> io::Result<usize>> Read for PauseReader<F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        (self.0)(buffer)
    }
}

struct PauseWriter<F>(F);

impl<F: FnMut(&[u8]) -> io::Result<usize>> Write for PauseWriter<F> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        (self.0)(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn read_rows(connection: &Connection, sql: &str) -> Vec<Vec<SqliteValue>> {
    let mut statement = connection.prepare(sql).unwrap();
    let width = statement.column_count();
    statement
        .query_map([], |row| (0..width).map(|index| row.get(index)).collect())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn round_trip(format: TransferFormat) {
    let project = Project::sqlite();
    let gate = Gate::new(project.app_support.path(), SafeMode::default());
    let connection = Connection::open(project.sqlite_path()).unwrap();
    connection
        .execute_batch(
            r#"CREATE TABLE original
                (id INTEGER PRIMARY KEY, label TEXT, raw BLOB, measurement REAL, "with""quote" TEXT);
               CREATE TABLE "copy""data"
                (id INTEGER PRIMARY KEY, label TEXT, raw BLOB, measurement REAL, "with""quote" TEXT);
               INSERT INTO original VALUES
                (1, NULL, x'00ff', 0.125, 'Hà Nội'),
                (2, '', x'', -3.75, '表'),
                (3, 'O''Reilly', NULL, NULL, NULL);"#,
        )
        .unwrap();
    let mut file = Vec::new();
    export_table(
        &gate,
        project.root.path(),
        "sample",
        "original",
        format,
        &mut file,
    )
    .unwrap();
    assert_eq!(
        import_table(
            &gate,
            project.root.path(),
            "sample",
            "copy\"data",
            format,
            file.as_slice(),
        )
        .unwrap(),
        3
    );
    assert_eq!(
        read_rows(&connection, r#"SELECT * FROM "copy""data" ORDER BY id"#),
        read_rows(&connection, "SELECT * FROM original ORDER BY id")
    );
}

#[test]
fn csv_export_then_import_round_trips_a_table() {
    round_trip(TransferFormat::Csv);
}

#[test]
fn json_export_then_import_round_trips_a_table() {
    round_trip(TransferFormat::Json);
}

#[test]
fn exporting_an_open_result_continues_from_its_cursor() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let mut outcome = session
            .console()
            .run("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<260) SELECT i FROM n")
            .unwrap();
        let result = expect_rows(outcome.statements.pop().unwrap().status);
        assert_eq!(
            result.next_page(2).unwrap().rows,
            [[Value::Int(1)], [Value::Int(2)]]
        );
        let mut file = Vec::new();
        export_result(&result, TransferFormat::Json, &mut file).unwrap();
        let expected: Vec<_> = (3..=260)
            .map(|i| vec![("i".into(), Value::Int(i))])
            .collect();
        assert_eq!(read_json(file.as_slice()).unwrap(), expected);
    });
}

#[test]
fn an_unknown_column_name_is_an_error() {
    let project = Project::sqlite();
    let gate = Gate::new(project.app_support.path(), SafeMode::default());
    let connection = Connection::open(project.sqlite_path()).unwrap();
    connection
        .execute("CREATE TABLE incoming (id INTEGER)", [])
        .unwrap();
    for (format, file) in [
        (TransferFormat::Csv, b"unrecognized\n2\n".as_slice()),
        (TransferFormat::Json, br#"[{"unrecognized":2}]"#),
    ] {
        assert!(matches!(
            import_table(&gate, project.root.path(), "sample", "incoming", format, file),
            Err(TransferError::UnknownColumn(name)) if name == "unrecognized"
        ));
    }
    assert!(read_rows(&connection, "SELECT * FROM incoming").is_empty());
}

#[test]
fn a_missing_column_takes_its_default() {
    let project = Project::sqlite();
    let gate = Gate::new(project.app_support.path(), SafeMode::default());
    let connection = Connection::open(project.sqlite_path()).unwrap();
    connection
        .execute(
            "CREATE TABLE incoming (id INTEGER PRIMARY KEY, label TEXT DEFAULT 'default label')",
            [],
        )
        .unwrap();
    for (format, file, expected) in [
        (TransferFormat::Csv, b"id\n1\n".as_slice(), 1),
        (
            TransferFormat::Json,
            br#"[{"label":"set","id":2},{"id":3},{},{"id":5,"label":"again"}]"#,
            4,
        ),
    ] {
        assert_eq!(
            import_table(
                &gate,
                project.root.path(),
                "sample",
                "incoming",
                format,
                file
            )
            .unwrap(),
            expected,
        );
    }
    assert_eq!(
        read_rows(&connection, "SELECT label FROM incoming ORDER BY id"),
        [
            "default label",
            "set",
            "default label",
            "default label",
            "again"
        ]
        .map(|label| vec![SqliteValue::Text(label.into())]),
    );
}

#[test]
fn a_bad_row_rolls_back_the_whole_import() {
    let project = Project::sqlite();
    let gate = Gate::new(project.app_support.path(), SafeMode::default());
    let connection = Connection::open(project.sqlite_path()).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE incoming (id INTEGER UNIQUE); INSERT INTO incoming VALUES (3);",
        )
        .unwrap();
    for (format, file) in [
        (TransferFormat::Csv, b"id\n2\n3\n".as_slice()),
        (TransferFormat::Json, br#"[{"id":2},{"id":3}]"#),
    ] {
        assert!(matches!(
            import_table(
                &gate,
                project.root.path(),
                "sample",
                "incoming",
                format,
                file
            ),
            Err(TransferError::Insert {
                row: 2,
                error: QueryError::Sqlite(Some(ffi::SQLITE_CONSTRAINT_UNIQUE))
            })
        ));
        assert_eq!(
            read_rows(&connection, "SELECT id FROM incoming"),
            [[SqliteValue::Integer(3)]]
        );
    }
}

#[test]
fn base64_is_decoded_only_for_binary_columns() {
    let project = Project::sqlite();
    let gate = Gate::new(project.app_support.path(), SafeMode::default());
    let connection = Connection::open(project.sqlite_path()).unwrap();
    connection
        .execute("CREATE TABLE incoming (payload BLOB, label TEXT)", [])
        .unwrap();
    for (format, file) in [
        (
            TransferFormat::Csv,
            b"label,payload\nAP8=,AP8=\n".as_slice(),
        ),
        (
            TransferFormat::Json,
            br#"[{"label":"AP8=","payload":"AP8="}]"#,
        ),
    ] {
        assert_eq!(
            import_table(
                &gate,
                project.root.path(),
                "sample",
                "incoming",
                format,
                file
            )
            .unwrap(),
            1
        );
    }
    let expected = vec![
        SqliteValue::Blob(vec![0, 255]),
        SqliteValue::Text("AP8=".into()),
    ];
    assert_eq!(
        read_rows(&connection, "SELECT payload, label FROM incoming"),
        [expected.clone(), expected]
    );
    assert!(matches!(
        import_table(
            &gate, project.root.path(), "sample", "incoming", TransferFormat::Csv,
            b"payload\n?\n".as_slice(),
        ),
        Err(TransferError::InvalidBinary { row: 1, column }) if column == "payload"
    ));
}

#[test]
fn export_and_import_are_refused_in_safe_mode_and_when_untrusted() {
    let project = Project::sqlite();
    let safe_mode = SafeMode::default();
    let gate = Gate::new(project.app_support.path(), safe_mode.clone());
    let connection = Connection::open(project.sqlite_path()).unwrap();
    connection
        .execute("CREATE TABLE incoming (id INTEGER)", [])
        .unwrap();
    let transfer = || {
        let mut file = Vec::new();
        let export = export_table(
            &gate,
            project.root.path(),
            "sample",
            "incoming",
            TransferFormat::Csv,
            &mut file,
        );
        let import = import_table(
            &gate,
            project.root.path(),
            "sample",
            "incoming",
            TransferFormat::Csv,
            b"id\n1\n".as_slice(),
        );
        (file, export, import)
    };
    safe_mode.set_enabled(true);
    let (file, export, import) = transfer();
    assert!(matches!(
        export,
        Err(TransferError::Connection(Error::SafeMode))
    ));
    assert!(matches!(
        import,
        Err(TransferError::Connection(Error::SafeMode))
    ));
    assert!(file.is_empty());

    safe_mode.set_enabled(false);
    let (file, export, import) = transfer();
    export.unwrap();
    assert_eq!(file, b"id\r\n");
    assert_eq!(import.unwrap(), 1);

    fs::write(project.app_support.path().join("trust.json"), b"[]").unwrap();
    let (file, export, import) = transfer();
    assert!(matches!(
        export,
        Err(TransferError::Connection(Error::Untrusted))
    ));
    assert!(matches!(
        import,
        Err(TransferError::Connection(Error::Untrusted))
    ));
    assert!(file.is_empty());
    assert_eq!(
        read_rows(&connection, "SELECT id FROM incoming"),
        [[SqliteValue::Integer(1)]]
    );
}

#[test]
fn sqlite_strict_any_preserves_numeric_looking_text() {
    let project = Project::sqlite();
    let gate = Gate::new(project.app_support.path(), SafeMode::default());
    let connection = Connection::open(project.sqlite_path()).unwrap();
    connection
        .execute_batch("CREATE TABLE incoming (payload ANY) STRICT;")
        .unwrap();
    for (format, input) in [
        (
            TransferFormat::Json,
            br#"[{"payload":"000123"}]"#.as_slice(),
        ),
        (TransferFormat::Csv, b"payload\n000123\n".as_slice()),
    ] {
        import_table(
            &gate,
            project.root.path(),
            "sample",
            "incoming",
            format,
            input,
        )
        .unwrap();
    }
    assert_eq!(
        read_rows(&connection, "SELECT payload FROM incoming"),
        vec![vec![SqliteValue::Text("000123".into())]; 2]
    );
}

#[test]
fn sqlite_generated_columns_round_trip_without_being_inserted() {
    let project = Project::sqlite();
    let gate = Gate::new(project.app_support.path(), SafeMode::default());
    let connection = Connection::open(project.sqlite_path()).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE original (a INT, b INT AS (a+1) VIRTUAL, c INT AS (a+2) STORED);
         CREATE TABLE copied (a INT, b INT AS (a+1) VIRTUAL, c INT AS (a+2) STORED);
         INSERT INTO original (a) VALUES (42);",
        )
        .unwrap();
    for format in [TransferFormat::Csv, TransferFormat::Json] {
        let mut output = Vec::new();
        export_table(
            &gate,
            project.root.path(),
            "sample",
            "original",
            format,
            &mut output,
        )
        .unwrap();
        assert_eq!(
            import_table(
                &gate,
                project.root.path(),
                "sample",
                "copied",
                format,
                output.as_slice()
            )
            .unwrap(),
            1
        );
    }
    assert_eq!(
        read_rows(&connection, "SELECT * FROM copied"),
        vec![
            vec![
                SqliteValue::Integer(42),
                SqliteValue::Integer(43),
                SqliteValue::Integer(44)
            ];
            2
        ]
    );
}
