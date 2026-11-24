use std::fs;

use tempest_db::{Column, Error, Gate, Index, SafeMode, Schema, Table, TableKind, introspect};

use crate::support::Project;

fn schema(extra_sql: &str) -> Schema {
    let project = Project::sqlite();
    rusqlite::Connection::open(project.sqlite_path())
        .unwrap()
        .execute_batch(extra_sql)
        .unwrap();
    let gate = Gate::new(project.app_support.path(), SafeMode::default());
    introspect(&gate, project.root.path(), "sample").unwrap()
}

fn table<'a>(schema: &'a Schema, name: &str) -> &'a Table {
    schema
        .tables
        .iter()
        .find(|table| table.name == name)
        .unwrap()
}

#[test]
fn sqlite_reports_tables_and_views_with_their_kind() {
    let schema = schema("");
    assert_eq!(table(&schema, "authors").kind, TableKind::Table);
    let view = table(&schema, "catalog");
    assert_eq!(view.kind, TableKind::View);
    assert_eq!(view.schema.as_deref(), Some("main"));
    assert_eq!(view.columns[0].name, "title");
}

#[test]
fn sqlite_reports_columns_in_order_with_type_nullability_and_default() {
    let schema = schema(
        "CREATE TABLE sample (id INTEGER PRIMARY KEY, word TEXT NOT NULL DEFAULT 'new', raw BLOB);",
    );
    assert_eq!(
        table(&schema, "sample").columns,
        [
            Column {
                name: "id".into(),
                ordinal: 0,
                data_type: "INTEGER".into(),
                nullable: false,
                default: None,
            },
            Column {
                name: "word".into(),
                ordinal: 1,
                data_type: "TEXT".into(),
                nullable: false,
                default: Some("'new'".into()),
            },
            Column {
                name: "raw".into(),
                ordinal: 2,
                data_type: "BLOB".into(),
                nullable: true,
                default: None,
            },
        ]
    );
}

#[test]
fn sqlite_reports_single_and_composite_primary_keys() {
    let schema = schema("CREATE TABLE reversed (a INTEGER, b INTEGER, PRIMARY KEY (b, a));");
    assert_eq!(table(&schema, "authors").primary_key, ["id"]);
    assert_eq!(
        table(&schema, "books").primary_key,
        ["author_id", "edition"]
    );
    assert_eq!(table(&schema, "reversed").primary_key, ["b", "a"]);
}

#[test]
fn sqlite_reports_foreign_keys_with_their_actions() {
    let schema = schema(
        "CREATE TABLE copies (owner INTEGER, edition INTEGER,
           FOREIGN KEY (owner, edition) REFERENCES books (author_id, edition)
           ON UPDATE CASCADE ON DELETE SET NULL);",
    );
    let foreign_keys = &table(&schema, "copies").foreign_keys;
    assert_eq!(foreign_keys.len(), 1);
    let key = &foreign_keys[0];
    assert_eq!(key.columns, ["owner", "edition"]);
    assert_eq!(key.referenced.schema.as_deref(), Some("main"));
    assert_eq!(key.referenced.table, "books");
    assert_eq!(key.referenced.columns, ["author_id", "edition"]);
    assert_eq!(key.on_update, "CASCADE");
    assert_eq!(key.on_delete, "SET NULL");
}

#[test]
fn sqlite_reports_unique_and_plain_indexes() {
    let schema = schema("");
    let indexes = &table(&schema, "books").indexes;
    assert!(indexes.contains(&Index {
        name: "books_title_edition".into(),
        columns: vec![Some("title".into()), Some("edition".into())],
        unique: true,
    }));
    assert!(indexes.contains(&Index {
        name: "books_author".into(),
        columns: vec![Some("author_id".into())],
        unique: false,
    }));
}

#[test]
fn sqlite_internal_tables_are_skipped() {
    let schema = schema(
        "CREATE TABLE sample (id INTEGER PRIMARY KEY AUTOINCREMENT);
         CREATE TABLE sqlitevisible (id INTEGER);",
    );
    assert!(
        schema
            .tables
            .iter()
            .all(|table| table.name != "sqlite_sequence")
    );
    assert!(
        schema
            .tables
            .iter()
            .any(|table| table.name == "sqlitevisible")
    );
}

#[test]
fn every_foreign_key_points_at_a_table_in_the_model() {
    let schema = schema("");
    let resolved = schema
        .tables
        .iter()
        .flat_map(|table| &table.foreign_keys)
        .filter(|key| !key.dangling)
        .count();
    assert_eq!(resolved, 2);
    for key in schema.tables.iter().flat_map(|table| &table.foreign_keys) {
        if !key.dangling {
            assert!(schema.tables.iter().any(|table| {
                table.schema == key.referenced.schema && table.name == key.referenced.table
            }));
        }
    }
}

#[test]
fn sqlite_a_foreign_key_without_columns_targets_the_parent_key() {
    let schema = schema(
        "CREATE TABLE composite_child (a INTEGER, b INTEGER,
           FOREIGN KEY (a, b) REFERENCES BOOKS);",
    );
    let key = &table(&schema, "books").foreign_keys[0];
    assert_eq!(key.referenced.columns, ["id"]);
    assert!(!key.dangling);
    let key = &table(&schema, "composite_child").foreign_keys[0];
    assert_eq!(key.referenced.table, "books");
    assert_eq!(key.referenced.columns, ["author_id", "edition"]);
    assert!(!key.dangling);
}

#[test]
fn a_dangling_foreign_key_is_kept_and_marked() {
    let schema = schema("");
    let keys = &table(&schema, "pending_imports").foreign_keys;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].columns, ["publisher_id"]);
    assert_eq!(keys[0].referenced.table, "publishers");
    assert_eq!(keys[0].referenced.columns, ["id"]);
    assert!(keys[0].dangling);
}

#[test]
fn introspection_is_refused_in_safe_mode_and_when_untrusted() {
    let project = Project::sqlite();
    let safe_mode = SafeMode::default();
    let gate = Gate::new(project.app_support.path(), safe_mode.clone());
    let read = || introspect(&gate, project.root.path(), "sample");
    assert_eq!(table(&read().unwrap(), "authors").name, "authors");

    safe_mode.set_enabled(true);
    assert!(matches!(read(), Err(Error::SafeMode)));
    safe_mode.set_enabled(false);
    assert!(read().is_ok());

    fs::write(project.app_support.path().join("trust.json"), b"[]").unwrap();
    assert!(matches!(read(), Err(Error::Untrusted)));
}

#[test]
fn sqlite_reports_expression_and_unique_constraint_indexes() {
    let schema = schema(
        "CREATE TABLE tagged (id INTEGER PRIMARY KEY, tag TEXT, UNIQUE (tag, id));
         CREATE INDEX tagged_lower ON tagged (lower(tag), id);",
    );
    let indexes = &table(&schema, "tagged").indexes;
    assert!(indexes.contains(&Index {
        name: "tagged_lower".into(),
        columns: vec![None, Some("id".into())],
        unique: false,
    }));
    assert!(indexes.contains(&Index {
        name: "sqlite_autoindex_tagged_1".into(),
        columns: vec![Some("tag".into()), Some("id".into())],
        unique: true,
    }));
    assert!(
        table(&schema, "authors")
            .indexes
            .iter()
            .any(|index| index.unique && index.columns == [Some("name".into())])
    );
}

#[test]
fn sqlite_an_unresolved_view_preserves_the_other_relations() {
    let schema = schema("CREATE VIEW broken AS SELECT * FROM nonexistent;");
    let broken = table(&schema, "broken");
    assert_eq!(broken.kind, TableKind::View);
    assert!(broken.columns.is_empty());
    assert!(matches!(
        broken.unresolved,
        Some(tempest_db::QueryError::Sqlite(Some(1)))
    ));
    assert_eq!(table(&schema, "authors").unresolved, None);
    assert_eq!(table(&schema, "authors").columns[0].name, "id");
}
