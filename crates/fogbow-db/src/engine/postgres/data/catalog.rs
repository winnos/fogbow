use std::collections::HashMap;

use tokio_postgres::{Client, Column as ResultColumn, IsolationLevel, Row, Transaction};

use crate::{
    Admission, Column, Dialect, Error, ForeignKey, ForeignKeyTarget, GridColumn, Index, QueryError,
    ReadOnlyReason, Schema, Table, TableKind, grid::GridMetadata, service::RuntimeThread,
    split::top_level_tokens,
};

use super::{Postgres, complete_transaction, qualified, query_error, receive, start_operation};

// PostgreSQL reserves the pg_ prefix for system and temporary schemas.
const RELATIONS: &str = "
    SELECT c.oid, n.nspname::text, c.relname::text, c.relkind::text
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE c.relkind IN ('r', 'p', 'f', 'v', 'm')
      AND left(n.nspname, 3) <> 'pg_' AND n.nspname <> 'information_schema'
    ORDER BY n.nspname, c.relname";

pub(super) const ATTRIBUTES: &str = "
    SELECT a.attrelid, a.attnum, a.attname::text,
           pg_catalog.format_type(a.atttypid, a.atttypmod),
           NOT a.attnotnull, pg_catalog.pg_get_expr(d.adbin, d.adrelid),
           n.nspname::text, t.typname::text, t.oid
    FROM pg_catalog.pg_attribute a
    JOIN pg_catalog.pg_type t ON t.oid = a.atttypid
    JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace
    LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
    WHERE a.attrelid = ANY($1) AND a.attnum > 0 AND NOT a.attisdropped
    ORDER BY a.attrelid, a.attnum";

const CONSTRAINTS: &str = "
    SELECT k.conrelid, k.contype::text, k.conname::text,
           ARRAY(SELECT a.attname::text
                 FROM unnest(k.conkey) WITH ORDINALITY AS key(attnum, pos)
                 JOIN pg_catalog.pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = key.attnum
                 ORDER BY key.pos),
           k.confrelid, target_ns.nspname::text, target.relname::text,
           ARRAY(SELECT a.attname::text
                 FROM unnest(k.confkey) WITH ORDINALITY AS key(attnum, pos)
                 JOIN pg_catalog.pg_attribute a ON a.attrelid = k.confrelid AND a.attnum = key.attnum
                 ORDER BY key.pos),
           k.confupdtype::text, k.confdeltype::text
    FROM pg_catalog.pg_constraint k
    LEFT JOIN pg_catalog.pg_class target ON target.oid = k.confrelid
    LEFT JOIN pg_catalog.pg_namespace target_ns ON target_ns.oid = target.relnamespace
    WHERE k.conrelid = ANY($1) AND k.contype IN ('p', 'f')
    ORDER BY k.conrelid, k.conname";

const INDEXES: &str = "
    SELECT i.indrelid, idx.relname::text, i.indisunique,
           ARRAY(SELECT a.attname::text
                 FROM unnest(i.indkey::smallint[]) WITH ORDINALITY AS key(attnum, pos)
                 LEFT JOIN pg_catalog.pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = key.attnum
                 WHERE key.pos <= i.indnkeyatts
                 ORDER BY key.pos)
    FROM pg_catalog.pg_index i
    JOIN pg_catalog.pg_class idx ON idx.oid = i.indexrelid
    WHERE i.indrelid = ANY($1)
    ORDER BY i.indrelid, idx.relname";

impl Postgres {
    pub(crate) fn introspect(admission: Admission) -> Result<Schema, Error> {
        let runtime = RuntimeThread::start()?;
        let outcome = start_operation(
            &runtime,
            admission,
            |error| error,
            |mut client| async move {
                let transaction = client
                    .build_transaction()
                    .isolation_level(IsolationLevel::RepeatableRead)
                    .read_only(true)
                    .start()
                    .await
                    .map_err(catalog_error)?;
                let schema = read_schema(&transaction).await.map_err(catalog_error);
                complete_transaction(transaction, schema, catalog_error).await
            },
        )?;
        receive(outcome, |error| error)
    }
}

async fn read_schema(transaction: &Transaction<'_>) -> Result<Schema, tokio_postgres::Error> {
    let mut tables = Vec::new();
    let mut table_indexes = HashMap::new();
    for row in transaction.query(RELATIONS, &[]).await? {
        let oid: u32 = row.try_get(0)?;
        let kind: &str = row.try_get(3)?;
        table_indexes.insert(oid, tables.len());
        tables.push(Table {
            schema: Some(row.try_get(1)?),
            name: row.try_get(2)?,
            kind: if matches!(kind, "v" | "m") {
                TableKind::View
            } else {
                TableKind::Table
            },
            unresolved: None,
            columns: Vec::new(),
            primary_key: Vec::new(),
            foreign_keys: Vec::new(),
            indexes: Vec::new(),
        });
    }
    let oids: Vec<_> = table_indexes.keys().copied().collect();
    for row in transaction.query(ATTRIBUTES, &[&oids]).await? {
        let table = &mut tables[table_indexes[&row.try_get::<_, u32>(0)?]];
        table.columns.push(Column {
            name: row.try_get(2)?,
            ordinal: table.columns.len() as u32,
            data_type: row.try_get(3)?,
            nullable: row.try_get(4)?,
            default: row.try_get(5)?,
        });
    }
    for row in transaction.query(CONSTRAINTS, &[&oids]).await? {
        let table = &mut tables[table_indexes[&row.try_get::<_, u32>(0)?]];
        let columns = row.try_get(3)?;
        let kind: &str = row.try_get(1)?;
        if kind == "p" {
            table.primary_key = columns;
        } else {
            let target: u32 = row.try_get(4)?;
            table.foreign_keys.push(ForeignKey {
                name: Some(row.try_get(2)?),
                columns,
                referenced: ForeignKeyTarget {
                    schema: row.try_get(5)?,
                    table: row.try_get(6)?,
                    columns: row.try_get(7)?,
                },
                on_update: action(row.try_get(8)?).into(),
                on_delete: action(row.try_get(9)?).into(),
                dangling: !table_indexes.contains_key(&target),
            });
        }
    }
    for row in transaction.query(INDEXES, &[&oids]).await? {
        tables[table_indexes[&row.try_get::<_, u32>(0)?]]
            .indexes
            .push(Index {
                name: row.try_get(1)?,
                unique: row.try_get(2)?,
                columns: row.try_get(3)?,
            });
    }
    Ok(Schema { tables })
}

fn action(code: &str) -> &'static str {
    match code {
        "r" => "RESTRICT",
        "c" => "CASCADE",
        "n" => "SET NULL",
        "d" => "SET DEFAULT",
        _ => "NO ACTION",
    }
}

pub(in crate::engine::postgres) async fn editability(
    client: &Client,
    sql: &str,
    result_columns: &[ResultColumn],
) -> Result<GridMetadata, ReadOnlyReason> {
    use ReadOnlyReason::*;
    let first = result_columns.first().ok_or(MetadataUnavailable)?;
    let oid = first.table_oid().ok_or(ExpressionColumn)?;
    let mut attributes = Vec::with_capacity(result_columns.len());
    for column in result_columns {
        match column.table_oid() {
            None => return Err(ExpressionColumn),
            Some(table) if table != oid => return Err(SeveralTables),
            Some(_) => attributes.push(column.column_id().ok_or(ExpressionColumn)?),
        }
    }
    single_source(sql)?;
    let metadata = client
        .query_opt(
            "
        SELECT n.nspname::text, c.relname::text, c.relkind::text,
               (SELECT k.conkey FROM pg_catalog.pg_constraint k
                WHERE k.conrelid = c.oid AND k.contype = 'p')
        FROM pg_catalog.pg_class c
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE c.oid = $1
        ",
            &[&oid],
        )
        .await
        .map_err(|_| MetadataUnavailable)?
        .ok_or(MetadataUnavailable)?;
    let schema: String = metadata.try_get(0).map_err(|_| MetadataUnavailable)?;
    let kind: &str = metadata.try_get(2).map_err(|_| MetadataUnavailable)?;
    if matches!(kind, "v" | "m") {
        return Err(View);
    }
    if !matches!(kind, "r" | "p") || schema.starts_with("pg_") || schema == "information_schema" {
        return Err(NotBaseTable);
    }
    let key: Vec<i16> = metadata
        .try_get::<_, Option<_>>(3)
        .map_err(|_| MetadataUnavailable)?
        .ok_or(NoPrimaryKey)?;
    let key_columns = key
        .iter()
        .map(|attribute| {
            attributes
                .iter()
                .position(|candidate| candidate == attribute)
                .ok_or(MissingPrimaryKey)
        })
        .collect::<Result<_, _>>()?;
    let catalog = client
        .query(ATTRIBUTES, &[&[oid].as_slice()])
        .await
        .map_err(|_| MetadataUnavailable)?;
    let by_number: HashMap<_, _> = catalog
        .iter()
        .map(|row| row.try_get::<_, i16>(1).map(|number| (number, row)))
        .collect::<Result<_, _>>()
        .map_err(|_| MetadataUnavailable)?;
    let columns = attributes
        .iter()
        .map(|id| {
            let column = by_number.get(id).ok_or(MetadataUnavailable)?;
            Ok(GridColumn {
                name: column.try_get(2).map_err(|_| MetadataUnavailable)?,
                data_type: cast_type(column).map_err(|_| MetadataUnavailable)?,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(GridMetadata {
        schema: Some(schema),
        table: metadata.try_get(1).map_err(|_| MetadataUnavailable)?,
        columns,
        key_columns,
    })
}

// Provenance identifies the originating columns. Reject joins and compound queries
// even when their projection happens to contain only columns from one relation.
fn single_source(sql: &str) -> Result<(), ReadOnlyReason> {
    let mut tokens = top_level_tokens(sql, Dialect::Postgres);
    if !tokens
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("select"))
    {
        return Err(ReadOnlyReason::NotBaseTable);
    }
    if !tokens.any(|word| word.eq_ignore_ascii_case("from")) {
        return Err(ReadOnlyReason::ExpressionColumn);
    }
    let mut in_from = true;
    for token in tokens {
        let keyword = |word| token.eq_ignore_ascii_case(word);
        if ["union", "intersect", "except", "join"]
            .into_iter()
            .any(keyword)
            || (in_from && token == ",")
        {
            return Err(ReadOnlyReason::SeveralTables);
        }
        if [
            "where", "group", "having", "window", "order", "limit", "offset", "fetch", "for",
        ]
        .into_iter()
        .any(keyword)
        {
            in_from = false;
        }
    }
    Ok(())
}

pub(super) fn cast_type(column: &Row) -> Result<String, QueryError> {
    qualified(
        column.try_get(6).map_err(query_error)?,
        column.try_get(7).map_err(query_error)?,
    )
}

fn catalog_error(error: tokio_postgres::Error) -> Error {
    Error::Query(query_error(error))
}
