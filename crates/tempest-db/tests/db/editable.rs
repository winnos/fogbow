use tempest_db::{Console, ReadOnlyReason, ResultSet};

use crate::support::{expect_rows, with_sqlite};

fn select(console: &Console<'_>, sql: &str) -> ResultSet {
    let mut outcome = console.run(sql).unwrap();
    expect_rows(outcome.statements.pop().unwrap().status)
}

#[test]
fn a_single_table_result_with_its_key_is_editable() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let result = select(
            &session.console(),
            r#"SELECT b.edition, b.title AS caption, b.author_id
               FROM main./* comment */"books" AS b WHERE b.title <> 'from, join'"#,
        );
        let grid = result.editability().unwrap();
        assert_eq!(grid.table(), "books");
        assert_eq!(grid.schema(), Some("main"));
        assert_eq!(grid.key_columns(), [2, 0]);
        assert_eq!(result.columns[1], "caption");
        assert_eq!(grid.columns()[1].name, "title");
    });
}

#[test]
fn a_result_without_the_primary_key_is_read_only() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        for sql in [
            "SELECT title FROM books",
            "SELECT author_id, title FROM books",
        ] {
            assert_eq!(
                select(&console, sql).editability(),
                Err(ReadOnlyReason::MissingPrimaryKey)
            );
        }
    });
}

#[test]
fn a_join_is_read_only_with_the_several_tables_reason() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let console = session.console();
        for sql in [
            "SELECT authors.id, books.title FROM authors JOIN books ON books.author_id = authors.id",
            "SELECT a.id, b.name FROM authors a JOIN authors b ON a.id <> b.id",
            "SELECT authors.id, authors.name FROM authors, books",
            "SELECT id, name FROM authors UNION ALL SELECT id, name FROM authors",
        ] {
            assert_eq!(
                select(&console, sql).editability(),
                Err(ReadOnlyReason::SeveralTables)
            );
        }
    });
}

#[test]
fn an_expression_column_is_not_editable() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let result = select(
            &session.console(),
            "SELECT id, upper(name) AS name FROM authors",
        );
        assert_eq!(result.editability(), Err(ReadOnlyReason::ExpressionColumn));
    });
}

#[test]
fn a_view_is_read_only() {
    with_sqlite(|project, service| {
        rusqlite::Connection::open(project.sqlite_path())
            .unwrap()
            .execute_batch("CREATE VIEW author_view AS SELECT id, name FROM authors;")
            .unwrap();
        let session = project.open_sqlite(service);
        let result = select(&session.console(), "SELECT id, name FROM author_view");
        assert_eq!(result.editability(), Err(ReadOnlyReason::View));
    });
}

#[test]
fn a_table_without_a_primary_key_follows_the_rowid_rule() {
    with_sqlite(|project, service| {
        rusqlite::Connection::open(project.sqlite_path())
            .unwrap()
            .execute_batch(
                "CREATE TABLE notes (body TEXT);
                 CREATE TABLE shadow (rowid TEXT, body TEXT);",
            )
            .unwrap();
        let session = project.open_sqlite(service);
        let console = session.console();
        let result = select(&console, "SELECT body, rowid AS identity FROM notes");
        let grid = result.editability().unwrap();
        assert_eq!(grid.key_columns(), [1]);
        assert_eq!(grid.columns()[1].name, "rowid");
        for sql in ["SELECT body FROM notes", "SELECT rowid, body FROM shadow"] {
            assert_eq!(
                select(&console, sql).editability(),
                Err(ReadOnlyReason::NoPrimaryKey)
            );
        }
    });
}
