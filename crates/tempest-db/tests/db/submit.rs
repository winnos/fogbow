use std::{
    cell::RefCell,
    ffi::{c_char, c_int},
    fs,
    panic::UnwindSafe,
    path::Path,
    sync::mpsc,
    time::Duration,
};

use rusqlite::{
    Connection, auto_extension, ffi,
    trace::{TraceEvent, TraceEventCodes},
};
use tempest_db::{
    Dialect, EditFailure, Error, Gate, Grid, QueryError, SafeMode, Service, Sources, SubmitError,
    Value,
};
use tempest_project::TrustStore;

use crate::support::{Project, expect_rows, with_sqlite};

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

fn with_entry_grid(test: impl FnOnce(&Project, &Service, Grid, Vec<Vec<Value>>) + UnwindSafe) {
    with_sqlite(|project, service| {
        Connection::open(project.sqlite_path())
            .unwrap()
            .execute_batch(
                "CREATE TABLE entries (id INTEGER PRIMARY KEY, label TEXT NOT NULL UNIQUE);
                 INSERT INTO entries VALUES (1, 'One'), (2, 'Two');",
            )
            .unwrap();
        let session = project.open_sqlite(service);
        let mut outcome = session
            .console()
            .run("SELECT id, label FROM entries ORDER BY id")
            .unwrap();
        let result = expect_rows(outcome.statements.pop().unwrap().status);
        let grid = Grid::new(result.editability().unwrap());
        let rows = result.next_page(16).unwrap().rows;
        drop(result);
        drop(session);
        test(project, service, grid, rows);
    });
}

fn entries(project: &Project) -> Vec<(i64, String)> {
    entries_at(&project.sqlite_path())
}

fn entries_at(path: &Path) -> Vec<(i64, String)> {
    let connection = Connection::open(path).unwrap();
    let mut statement = connection
        .prepare("SELECT id, label FROM entries ORDER BY id, label")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn grid_submission_refuses_a_different_source_id() {
    assert_grid_submit_cannot_retarget("other", false);
}

#[test]
fn grid_submission_refuses_a_changed_endpoint_for_the_same_id() {
    assert_grid_submit_cannot_retarget("sample", true);
}

fn assert_grid_submit_cannot_retarget(submit_id: &str, change_endpoint: bool) {
    with_entry_grid(|project, _, mut grid, rows| {
        let mut config = project.source();
        let other = if change_endpoint {
            let other = project.root.path().join("other.sqlite");
            fs::copy(project.sqlite_path(), &other).unwrap();
            config.path = Some("other.sqlite".into());
            other
        } else {
            project.sqlite_path()
        };
        Sources::new(project.root.path())
            .save(project.app_support.path(), submit_id, &config)
            .unwrap();
        let before = entries_at(&other);
        grid.update(&rows[0], 1, text("Changed")).unwrap();
        let preview = grid.preview(Dialect::Sqlite).unwrap();
        let gate = Gate::new(project.app_support.path(), SafeMode::default());
        let result = grid.submit(&gate, project.root.path(), submit_id, &preview);
        assert_eq!(
            entries_at(&other),
            before,
            "a grid must not edit the replacement endpoint"
        );
        assert!(matches!(result, Err(SubmitError::SourceChanged)));
        assert_eq!(grid.pending().len(), 1);
    });
}

fn submit(project: &Project, grid: &mut Grid) -> Result<(), SubmitError> {
    let gate = Gate::new(project.app_support.path(), SafeMode::default());
    let preview = grid.preview(Dialect::Sqlite).unwrap();
    grid.submit(&gate, project.root.path(), "sample", &preview)
}

fn mixed_edits(grid: &mut Grid, rows: &[Vec<Value>]) {
    grid.update(&rows[0], 1, text("Revised 'one'")).unwrap();
    grid.insert(vec![(0, Value::Int(3)), (1, text("Three"))])
        .unwrap();
    grid.delete(&rows[1]).unwrap();
}

#[test]
fn updates_inserts_and_deletes_commit_together() {
    with_entry_grid(|project, _, mut grid, rows| {
        mixed_edits(&mut grid, &rows);
        submit(project, &mut grid).unwrap();
        assert_eq!(
            entries(project),
            [(1, "Revised 'one'".into()), (3, "Three".into())]
        );
        assert!(grid.pending().is_empty());
    });
}

thread_local! {
    static TRACE_SENDER: RefCell<Option<mpsc::Sender<String>>> = const { RefCell::new(None) };
}

unsafe extern "C" fn trace_submit_connection(
    connection: *mut ffi::sqlite3,
    error: *mut *mut c_char,
    _api: *const ffi::sqlite3_api_routines,
) -> c_int {
    if TRACE_SENDER.with(|slot| slot.borrow().is_none()) {
        return ffi::SQLITE_OK;
    }
    // SQLite owns the handle. The initializer only registers a trace and
    // neither opens nor closes any connection.
    unsafe {
        auto_extension::init_auto_extension(connection, error, |mut connection| {
            let sender = TRACE_SENDER.with(|slot| slot.borrow().as_ref().unwrap().clone());
            connection.trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(move |event: TraceEvent<'_>| {
                    if let TraceEvent::Stmt(statement, _) = event {
                        let _ = sender.send(statement.sql().into_owned());
                    }
                }),
            )
        })
    }
}

struct TraceRegistration;

impl TraceRegistration {
    fn start() -> (Self, mpsc::Receiver<String>) {
        // Only connections opened by this test thread during submit install the trace.
        // The callback has no effect on other test threads or SQLite session workers.
        unsafe { auto_extension::register_auto_extension(trace_submit_connection) }.unwrap();
        let (send, receive) = mpsc::channel();
        TRACE_SENDER.with(|slot| slot.replace(Some(send)));
        (Self, receive)
    }
}

impl Drop for TraceRegistration {
    fn drop(&mut self) {
        TRACE_SENDER.with(|slot| slot.take());
        auto_extension::cancel_auto_extension(trace_submit_connection);
    }
}

#[test]
fn the_executed_statements_equal_the_preview() {
    with_entry_grid(|project, _, mut grid, rows| {
        mixed_edits(&mut grid, &rows);
        let gate = Gate::new(project.app_support.path(), SafeMode::default());
        let preview = grid.preview(Dialect::Sqlite).unwrap();
        let (registration, trace) = TraceRegistration::start();
        grid.submit(&gate, project.root.path(), "sample", &preview)
            .unwrap();
        drop(registration);

        let mut expected = vec!["BEGIN DEFERRED"];
        expected.extend(preview.statements().iter().map(|statement| statement.sql()));
        expected.push("COMMIT");
        assert_eq!(trace.try_iter().collect::<Vec<_>>(), expected);
        assert_eq!(
            entries(project),
            [(1, "Revised 'one'".into()), (3, "Three".into())]
        );
    });
}

fn stage_constraint_violation(grid: &mut Grid, rows: &[Vec<Value>]) {
    grid.update(&rows[0], 1, text("Changed")).unwrap();
    grid.insert(vec![(0, Value::Int(3)), (1, text("Two"))])
        .unwrap();
}

#[test]
fn a_constraint_failure_rolls_back_every_edit() {
    with_entry_grid(|project, _, mut grid, rows| {
        stage_constraint_violation(&mut grid, &rows);
        assert!(matches!(
            submit(project, &mut grid),
            Err(SubmitError::Edit {
                failure: EditFailure::Query(QueryError::Sqlite(Some(
                    ffi::SQLITE_CONSTRAINT_UNIQUE
                ))),
                ..
            })
        ));
        assert_eq!(entries(project), [(1, "One".into()), (2, "Two".into())]);
    });
}

#[test]
fn an_edit_that_matches_no_row_rolls_back_every_edit() {
    with_entry_grid(|project, _, mut grid, rows| {
        grid.update(&rows[0], 1, text("Changed")).unwrap();
        grid.delete(&rows[1]).unwrap();
        Connection::open(project.sqlite_path())
            .unwrap()
            .execute("DELETE FROM entries WHERE id = 2", [])
            .unwrap();
        assert!(matches!(
            submit(project, &mut grid),
            Err(SubmitError::Edit {
                index: 1,
                failure: EditFailure::AffectedRows(0)
            })
        ));
        assert_eq!(entries(project), [(1, "One".into())]);
    });
}

#[test]
fn an_edit_that_matches_multiple_rows_rolls_back_every_edit() {
    with_entry_grid(|project, _, mut grid, rows| {
        grid.update(&rows[0], 1, text("Changed")).unwrap();
        grid.delete(&rows[1]).unwrap();
        Connection::open(project.sqlite_path())
            .unwrap()
            .execute_batch(
                "ALTER TABLE entries RENAME TO previous_entries;
                 CREATE TABLE entries (id INTEGER, label TEXT NOT NULL);
                 INSERT INTO entries SELECT * FROM previous_entries;
                 INSERT INTO entries VALUES (2, 'Duplicate');",
            )
            .unwrap();
        assert!(matches!(
            submit(project, &mut grid),
            Err(SubmitError::Edit {
                index: 1,
                failure: EditFailure::AffectedRows(2)
            })
        ));
        assert_eq!(
            entries(project),
            [
                (1, "One".into()),
                (2, "Duplicate".into()),
                (2, "Two".into())
            ]
        );
    });
}

#[test]
fn a_failed_submit_keeps_the_pending_edits_and_names_the_failing_one() {
    with_entry_grid(|project, _, mut grid, rows| {
        stage_constraint_violation(&mut grid, &rows);
        let pending = grid.pending().to_vec();
        let error = submit(project, &mut grid).unwrap_err();
        assert!(matches!(error, SubmitError::Edit { index: 1, .. }));
        assert_eq!(grid.pending(), pending);
    });
}

#[test]
fn a_lock_held_by_the_console_surfaces_as_an_error() {
    with_entry_grid(|project, service, mut grid, rows| {
        let session = project.open_sqlite(service);
        assert!(
            session
                .console()
                .run("BEGIN IMMEDIATE")
                .unwrap()
                .transaction_open
        );

        let probe = Connection::open(project.sqlite_path()).unwrap();
        probe.busy_timeout(Duration::ZERO).unwrap();
        let error = probe.execute_batch("BEGIN IMMEDIATE").unwrap_err();
        assert_eq!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy)
        );

        grid.update(&rows[0], 1, text("Changed")).unwrap();
        assert!(matches!(
            submit(project, &mut grid),
            Err(SubmitError::Edit {
                failure: EditFailure::Query(QueryError::Sqlite(Some(ffi::SQLITE_BUSY))),
                ..
            })
        ));
        session.console().run("ROLLBACK").unwrap();
        submit(project, &mut grid).unwrap();
        assert_eq!(entries(project)[0].1, "Changed");
    });
}

#[test]
fn submit_is_refused_in_safe_mode_and_when_untrusted() {
    with_entry_grid(|project, _, mut grid, rows| {
        let safe_mode = SafeMode::default();
        let gate = Gate::new(project.app_support.path(), safe_mode.clone());
        grid.update(&rows[0], 1, text("Allowed")).unwrap();
        let preview = grid.preview(Dialect::Sqlite).unwrap();
        safe_mode.set_enabled(true);
        assert!(matches!(
            grid.submit(&gate, project.root.path(), "sample", &preview),
            Err(SubmitError::Connection(Error::SafeMode))
        ));
        safe_mode.set_enabled(false);
        grid.submit(&gate, project.root.path(), "sample", &preview)
            .unwrap();

        grid.update(&rows[0], 1, text("Refused")).unwrap();
        let preview = grid.preview(Dialect::Sqlite).unwrap();
        fs::write(project.app_support.path().join("trust.json"), b"[]").unwrap();
        assert!(matches!(
            grid.submit(&gate, project.root.path(), "sample", &preview),
            Err(SubmitError::Connection(Error::Untrusted))
        ));
        assert_eq!(entries(project)[0].1, "Allowed");
    });
}

#[test]
fn trust_revoked_before_submit_is_refused() {
    with_entry_grid(|project, _, mut grid, rows| {
        let gate = Gate::new(project.app_support.path(), SafeMode::default());
        assert!(gate.admit(project.root.path(), "sample").is_ok());
        grid.update(&rows[0], 1, text("Changed")).unwrap();
        let preview = grid.preview(Dialect::Sqlite).unwrap();
        fs::write(project.app_support.path().join("trust.json"), b"[]").unwrap();
        assert!(matches!(
            grid.submit(&gate, project.root.path(), "sample", &preview),
            Err(SubmitError::Connection(Error::Untrusted))
        ));
        assert_eq!(entries(project)[0].1, "One");
        TrustStore::load(project.app_support.path())
            .trust(project.root.path())
            .unwrap();
        grid.submit(&gate, project.root.path(), "sample", &preview)
            .unwrap();
        assert_eq!(entries(project)[0].1, "Changed");
    });
}

#[test]
fn a_rowid_table_update_commits() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let mut outcome = session
            .console()
            .run(
                "CREATE TABLE notes (body TEXT NOT NULL);
             INSERT INTO notes VALUES ('Original'), ('Second');
             SELECT rowid, body FROM notes ORDER BY rowid;",
            )
            .unwrap();
        let result = expect_rows(outcome.statements.pop().unwrap().status);
        let mut grid = Grid::new(result.editability().unwrap());
        let rows = result.next_page(8).unwrap().rows;
        grid.update(&rows[1], 1, text("Revised")).unwrap();
        submit(project, &mut grid).unwrap();
        let connection = Connection::open(project.sqlite_path()).unwrap();
        let body: String = connection
            .query_row("SELECT body FROM notes WHERE rowid = 2", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(body, "Revised");
    });
}

#[test]
fn a_stale_preview_is_refused() {
    with_entry_grid(|project, _, mut grid, rows| {
        let gate = Gate::new(project.app_support.path(), SafeMode::default());
        grid.update(&rows[0], 1, text("First")).unwrap();
        let preview = grid.preview(Dialect::Sqlite).unwrap();
        grid.update(&rows[0], 1, text("Latest")).unwrap();
        assert!(matches!(
            grid.submit(&gate, project.root.path(), "sample", &preview),
            Err(SubmitError::StalePreview)
        ));
        assert_eq!(entries(project)[0].1, "One");
        submit(project, &mut grid).unwrap();
        assert_eq!(entries(project)[0].1, "Latest");
    });
}
