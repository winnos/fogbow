use tempest_db::{Dialect, Grid, Value};

use crate::support::{expect_rows, with_sqlite};

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

fn books() -> (Grid, Vec<Value>) {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let mut outcome = session
            .console()
            .run("SELECT author_id, edition, title, note, cover FROM books ORDER BY author_id, edition")
            .unwrap();
        let result = expect_rows(outcome.statements.pop().unwrap().status);
        let mut page = result.next_page(1).unwrap();
        (
            Grid::new(result.editability().unwrap()),
            page.rows.remove(0),
        )
    })
}

#[test]
fn an_update_binds_the_new_value_then_the_original_key() {
    let (mut grid, row) = books();
    let new_title = text("Today's edition ?");
    grid.update(&row, 2, new_title.clone()).unwrap();
    let preview = grid.preview(Dialect::Sqlite).unwrap();
    let [statement] = preview.statements() else {
        panic!("expected a single update")
    };
    assert_eq!(
        statement.sql(),
        r#"UPDATE "main"."books" SET "title" = ? WHERE "author_id" = ? AND "edition" = ?"#
    );
    assert_eq!(
        statement.parameters(),
        [new_title, Value::Int(1), Value::Int(1)]
    );
}

#[test]
fn editing_a_key_column_filters_on_the_original_key() {
    let (mut grid, row) = books();
    grid.update(&row, 1, Value::Int(9)).unwrap();
    let preview = grid.preview(Dialect::Sqlite).unwrap();
    let statement = &preview.statements()[0];
    assert_eq!(
        statement.sql(),
        r#"UPDATE "main"."books" SET "edition" = ? WHERE "author_id" = ? AND "edition" = ?"#
    );
    assert_eq!(
        statement.parameters(),
        [Value::Int(9), Value::Int(1), Value::Int(1)]
    );
}

#[test]
fn an_insert_lists_only_the_supplied_columns() {
    let (mut grid, _) = books();
    grid.insert(vec![(2, text("A new book")), (0, Value::Int(2))])
        .unwrap();
    let preview = grid.preview(Dialect::Sqlite).unwrap();
    let statement = &preview.statements()[0];
    assert_eq!(
        statement.sql(),
        r#"INSERT INTO "main"."books" ("title", "author_id") VALUES (?, ?)"#
    );
    assert_eq!(statement.parameters(), [text("A new book"), Value::Int(2)]);
}

#[test]
fn a_delete_filters_on_every_key_column() {
    let (mut grid, mut row) = books();
    row[1] = Value::Int(2);
    grid.delete(&row).unwrap();
    let preview = grid.preview(Dialect::Sqlite).unwrap();
    let statement = &preview.statements()[0];
    assert_eq!(
        statement.sql(),
        r#"DELETE FROM "main"."books" WHERE "author_id" = ? AND "edition" = ?"#
    );
    assert_eq!(statement.parameters(), [Value::Int(1), Value::Int(2)]);
}

#[test]
fn sqlite_and_postgres_quote_identifiers_with_double_quotes() {
    let (mut grid, _) = books();
    grid.insert(vec![(2, text("Title"))]).unwrap();
    for (dialect, placeholder) in [(Dialect::Sqlite, "?"), (Dialect::Postgres, "$1::TEXT")] {
        let preview = grid.preview(dialect).unwrap();
        assert_eq!(
            preview.statements()[0].sql(),
            format!(r#"INSERT INTO "main"."books" ("title") VALUES ({placeholder})"#)
        );
    }
}

#[test]
fn mysql_quotes_identifiers_with_backticks() {
    let (mut grid, row) = books();
    grid.delete(&row).unwrap();
    let preview = grid.preview(Dialect::Mysql).unwrap();
    assert_eq!(
        preview.statements()[0].sql(),
        "DELETE FROM `main`.`books` WHERE `author_id` = ? AND `edition` = ?"
    );
}

#[test]
fn postgres_placeholders_cast_to_the_column_type() {
    let (mut grid, row) = books();
    grid.update(&row, 2, text("Title")).unwrap();
    grid.update(&row, 1, Value::Int(9)).unwrap();
    let preview = grid.preview(Dialect::Postgres).unwrap();
    let statement = &preview.statements()[0];
    assert_eq!(
        statement.sql(),
        r#"UPDATE "main"."books" SET "title" = $1::TEXT, "edition" = $2::INTEGER WHERE "author_id" = $3::INTEGER AND "edition" = $4::INTEGER"#
    );
    assert_eq!(
        statement.parameters(),
        [text("Title"), Value::Int(9), Value::Int(1), Value::Int(1)]
    );
}

#[test]
fn an_identifier_containing_a_quote_is_escaped() {
    with_sqlite(|project, service| {
        let session = project.open_sqlite(service);
        let mut outcome = session
            .console()
            .run(
                r#"CREATE TABLE "a""`table" (id INTEGER PRIMARY KEY, "a""`column" TEXT);
                    SELECT id, "a""`column" FROM "a""`table";"#,
            )
            .unwrap();
        let result = expect_rows(outcome.statements.pop().unwrap().status);
        let mut grid = Grid::new(result.editability().unwrap());
        grid.insert(vec![(1, text("value"))]).unwrap();
        let sqlite = grid.preview(Dialect::Sqlite).unwrap();
        let mysql = grid.preview(Dialect::Mysql).unwrap();
        assert_eq!(
            sqlite.statements()[0].sql(),
            r#"INSERT INTO "main"."a""`table" ("a""`column") VALUES (?)"#
        );
        assert_eq!(
            mysql.statements()[0].sql(),
            r#"INSERT INTO `main`.`a"``table` (`a"``column`) VALUES (?)"#
        );
    });
}

#[test]
fn null_shows_as_null_and_bytes_as_base64() {
    let (mut grid, _) = books();
    grid.insert(vec![
        (3, Value::Null),
        (4, Value::Bytes(vec![0, 1, 2, 255])),
    ])
    .unwrap();
    let preview = grid.preview(Dialect::Sqlite).unwrap();
    let statement = &preview.statements()[0];
    assert_eq!(
        statement.parameters(),
        [Value::Null, Value::Bytes(vec![0, 1, 2, 255])]
    );
    assert_eq!(
        statement.display_parameters().collect::<Vec<_>>(),
        ["NULL", "AAEC/w=="]
    );
}

#[test]
fn several_edits_to_one_cell_collapse_to_the_last_value() {
    let (mut grid, row) = books();
    grid.update(&row, 2, text("First")).unwrap();
    grid.update(&row, 2, text("Second")).unwrap();
    let preview = grid.preview(Dialect::Sqlite).unwrap();
    let [statement] = preview.statements() else {
        panic!("expected a single update")
    };
    assert_eq!(
        statement.sql(),
        r#"UPDATE "main"."books" SET "title" = ? WHERE "author_id" = ? AND "edition" = ?"#
    );
    assert_eq!(
        statement.parameters(),
        [text("Second"), Value::Int(1), Value::Int(1)]
    );
}

#[test]
fn text_null_and_sql_null_have_different_display_values() {
    let (mut grid, _) = books();
    grid.insert(vec![(2, text("NULL")), (3, Value::Null)])
        .unwrap();
    let preview = grid.preview(Dialect::Sqlite).unwrap();
    assert_eq!(
        preview.statements()[0]
            .display_parameters()
            .collect::<Vec<_>>(),
        ["\"NULL\"", "NULL"]
    );
}

#[test]
fn postgres_preview_equality_accepts_the_same_nan_parameter() {
    let (mut grid, _) = books();
    grid.insert(vec![(2, Value::Real(f64::NAN))]).unwrap();
    let left = grid.preview(Dialect::Postgres).unwrap();
    let right = grid.preview(Dialect::Postgres).unwrap();
    assert!(left == right, "unchanged NaN parameters must match");
}
