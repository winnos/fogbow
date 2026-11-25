use std::{collections::HashMap, str};

use mysql_async::{
    Column as ResultColumn, Conn, Transaction, TxOpts, consts::ColumnFlags, prelude::Queryable,
};

use crate::{
    Admission, Column, Dialect, Error, ForeignKey, ForeignKeyTarget, GridColumn, Index,
    ReadOnlyReason, Schema, Table, TableKind, grid::GridMetadata, service::RuntimeThread,
    split::top_level_tokens,
};

use super::{Mysql, complete, qualified, query_error, receive, start_operation};

const TABLES: &str = "
    SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES
    WHERE TABLE_SCHEMA = DATABASE() AND TABLE_TYPE IN ('BASE TABLE', 'VIEW')
    ORDER BY TABLE_NAME";

const COLUMNS: &str = "
    SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT
    FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE()
    ORDER BY TABLE_NAME, ORDINAL_POSITION";

const INDEXES: &str = "
    SELECT TABLE_NAME, INDEX_NAME, NON_UNIQUE, COLUMN_NAME
    FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = DATABASE()
    ORDER BY TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX";

const FOREIGN_KEYS: &str = "
    SELECT k.TABLE_NAME, k.CONSTRAINT_NAME, k.COLUMN_NAME, k.REFERENCED_TABLE_SCHEMA,
           k.REFERENCED_TABLE_NAME, k.REFERENCED_COLUMN_NAME, r.UPDATE_RULE, r.DELETE_RULE
    FROM information_schema.KEY_COLUMN_USAGE k
    JOIN information_schema.REFERENTIAL_CONSTRAINTS r
      ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.TABLE_NAME = k.TABLE_NAME
         AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME
    WHERE k.TABLE_SCHEMA = DATABASE() AND k.REFERENCED_TABLE_NAME IS NOT NULL
    ORDER BY k.TABLE_NAME, k.CONSTRAINT_NAME, k.ORDINAL_POSITION";

impl Mysql {
    pub(crate) fn introspect(admission: Admission) -> Result<Schema, Error> {
        let runtime = RuntimeThread::start()?;
        let outcome = start_operation(
            &runtime,
            admission,
            super::ConnectionPurpose::Query,
            |error| error,
            |conn| {
                Box::pin(async {
                    let mut transaction = conn
                        .start_transaction(TxOpts::default())
                        .await
                        .map_err(catalog_error)?;
                    let schema = read_schema(&mut transaction).await.map_err(catalog_error);
                    complete(transaction, schema, catalog_error).await
                })
            },
        )?;
        receive(outcome, |error| error)
    }
}

async fn read_schema(transaction: &mut Transaction<'_>) -> mysql_async::Result<Schema> {
    let schema = current_database(transaction).await?;
    let mut model = Schema { tables: Vec::new() };
    let mut positions = HashMap::new();
    let Some(schema) = schema else {
        return Ok(model);
    };
    let tables: Vec<(String, String)> = transaction.query(TABLES).await?;
    for (name, kind) in tables {
        positions.insert(name.clone(), model.tables.len());
        model.tables.push(Table {
            schema: Some(schema.clone()),
            name,
            kind: if kind == "VIEW" {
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
    type ColumnRow = (String, String, String, String, Option<String>);
    for (table, name, data_type, nullable, default) in
        transaction.query::<ColumnRow, _>(COLUMNS).await?
    {
        if let Some(&position) = positions.get(&table) {
            let columns = &mut model.tables[position].columns;
            columns.push(Column {
                name,
                ordinal: columns.len() as u32,
                data_type,
                nullable: nullable == "YES",
                default,
            });
        }
    }
    type IndexRow = (String, String, u8, Option<String>);
    for (table, name, non_unique, column) in transaction.query::<IndexRow, _>(INDEXES).await? {
        if let Some(&position) = positions.get(&table) {
            let table = &mut model.tables[position];
            if name == "PRIMARY"
                && let Some(column) = &column
            {
                table.primary_key.push(column.clone());
            }
            if !table.indexes.last().is_some_and(|index| index.name == name) {
                table.indexes.push(Index {
                    name,
                    columns: Vec::new(),
                    unique: non_unique == 0,
                });
            }
            table
                .indexes
                .last_mut()
                .expect("index added")
                .columns
                .push(column);
        }
    }
    type KeyRow = (
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
    );
    for (table, name, column, target_schema, target_table, target_column, on_update, on_delete) in
        transaction.query::<KeyRow, _>(FOREIGN_KEYS).await?
    {
        if let Some(&position) = positions.get(&table) {
            let keys = &mut model.tables[position].foreign_keys;
            if !keys
                .last()
                .is_some_and(|key| key.name.as_deref() == Some(name.as_str()))
            {
                let dangling = target_schema != schema || !positions.contains_key(&target_table);
                keys.push(ForeignKey {
                    name: Some(name),
                    columns: Vec::new(),
                    referenced: ForeignKeyTarget {
                        schema: Some(target_schema),
                        table: target_table,
                        columns: Vec::new(),
                    },
                    on_update,
                    on_delete,
                    dangling,
                });
            }
            let key = keys.last_mut().expect("foreign key added");
            key.columns.push(column);
            key.referenced.columns.push(target_column);
        }
    }
    Ok(model)
}

pub(super) async fn current_database(
    conn: &mut impl Queryable,
) -> mysql_async::Result<Option<String>> {
    Ok(conn
        .query_first::<Option<String>, _>("SELECT DATABASE()")
        .await?
        .flatten())
}

// Pin the target with a metadata lock before checking that its storage engine
// can roll back. The lock prevents a concurrent ALTER from moving it to MyISAM.
pub(super) async fn write_target(
    transaction: &mut Transaction<'_>,
    schema: &str,
    table: &str,
    qualified: &str,
) -> mysql_async::Result<bool> {
    transaction
        .query_drop(format!("SELECT 1 FROM {qualified} LIMIT 0"))
        .await?;
    Ok(transaction
        .exec_first::<u8, _, _>(
            "SELECT 1 FROM information_schema.TABLES t
         JOIN information_schema.ENGINES e ON e.ENGINE = t.ENGINE
         WHERE CAST(t.TABLE_SCHEMA AS BINARY) = CAST(? AS BINARY)
           AND CAST(t.TABLE_NAME AS BINARY) = CAST(? AS BINARY)
           AND t.TABLE_TYPE = 'BASE TABLE' AND e.TRANSACTIONS = 'YES'",
            (schema, table),
        )
        .await?
        .is_some())
}

pub(in crate::engine::mysql) struct EditMetadata {
    schema: String,
    table: String,
    columns: HashMap<String, String>,
    primary_key: Vec<String>,
}

type EditTarget = Result<EditMetadata, ReadOnlyReason>;

pub(in crate::engine::mysql) async fn edit_metadata(
    conn: &mut Conn,
    sql: &str,
) -> mysql_async::Result<EditTarget> {
    use ReadOnlyReason::*;
    let (schema, table) = match single_relation(sql) {
        Ok(relation) => relation,
        Err(reason) => return Ok(Err(reason)),
    };
    match load_edit_metadata(conn, schema.as_deref(), &table).await {
        Err(error) if !error.is_fatal() => Ok(Err(MetadataUnavailable)),
        result => result,
    }
}

async fn load_edit_metadata(
    conn: &mut Conn,
    schema: Option<&str>,
    table: &str,
) -> mysql_async::Result<EditTarget> {
    use ReadOnlyReason::*;
    let relation: Option<(String, String, String)> = conn
        .exec_first(
            "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES
         WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) AND TABLE_NAME = ?",
            (schema, table),
        )
        .await?;
    let Some((schema, table, kind)) = relation else {
        return Ok(Err(NotBaseTable));
    };
    if kind == "VIEW" {
        return Ok(Err(View));
    }
    if kind != "BASE TABLE" {
        return Ok(Err(NotBaseTable));
    }
    let Ok(qualified) = qualified(&schema, &table) else {
        return Ok(Err(MetadataUnavailable));
    };
    // information_schema omits temporary tables. An unqualified or qualified
    // name can resolve to a temporary table that shadows the catalog entry.
    let definition: Option<(String, String)> = conn
        .query_first(format!("SHOW CREATE TABLE {qualified}"))
        .await?;
    if !definition.is_some_and(|(_, ddl)| ddl.starts_with("CREATE TABLE ")) {
        return Ok(Err(NotBaseTable));
    }
    let columns: Vec<(String, String)> = conn
        .exec(
            "SELECT COLUMN_NAME, COLUMN_TYPE FROM information_schema.COLUMNS
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
            (&schema, &table),
        )
        .await?;
    let primary_key: Vec<String> = conn
        .exec(
            "SELECT COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND CONSTRAINT_NAME = 'PRIMARY'
         ORDER BY ORDINAL_POSITION",
            (&schema, &table),
        )
        .await?;
    Ok(Ok(EditMetadata {
        schema,
        table,
        columns: columns.into_iter().collect(),
        primary_key,
    }))
}

pub(in crate::engine::mysql) fn editability(
    metadata: EditTarget,
    result: &[ResultColumn],
) -> Result<GridMetadata, ReadOnlyReason> {
    use ReadOnlyReason::*;
    let first = result.first().ok_or(MetadataUnavailable)?;
    for column in result {
        if column.org_table_ref().is_empty() || column.org_name_ref().is_empty() {
            return Err(ExpressionColumn);
        }
        if column.schema_ref() != first.schema_ref()
            || column.org_table_ref() != first.org_table_ref()
            || column.table_ref() != first.table_ref()
        {
            return Err(SeveralTables);
        }
    }
    let metadata = metadata?;
    if first.schema_ref() != metadata.schema.as_bytes()
        || first.org_table_ref() != metadata.table.as_bytes()
    {
        return Err(NotBaseTable);
    }
    if metadata.primary_key.is_empty() {
        return Err(NoPrimaryKey);
    }
    let key_columns = metadata
        .primary_key
        .iter()
        .map(|name| {
            result
                .iter()
                .position(|column| {
                    column.org_name_ref() == name.as_bytes()
                        && column.flags().contains(ColumnFlags::PRI_KEY_FLAG)
                })
                .ok_or(MissingPrimaryKey)
        })
        .collect::<Result<_, _>>()?;
    let columns = result
        .iter()
        .map(|column| {
            let name = str::from_utf8(column.org_name_ref()).map_err(|_| MetadataUnavailable)?;
            let data_type = metadata.columns.get(name).ok_or(MetadataUnavailable)?;
            Ok(GridColumn {
                name: name.into(),
                data_type: data_type.clone(),
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(GridMetadata {
        schema: Some(metadata.schema),
        table: metadata.table,
        columns,
        key_columns,
    })
}

fn single_relation(sql: &str) -> Result<(Option<String>, String), ReadOnlyReason> {
    use ReadOnlyReason::*;
    if sql.contains("/*!") || sql.contains("/*M!") {
        return Err(NotBaseTable);
    }
    let mut tokens = top_level_tokens(sql, Dialect::Mysql).peekable();
    if !tokens
        .next()
        .is_some_and(|token| token.eq_ignore_ascii_case("SELECT"))
    {
        return Err(NotBaseTable);
    }
    if !tokens.any(|token| token.eq_ignore_ascii_case("FROM")) {
        return Err(ExpressionColumn);
    }
    let identifier = |token: &str| {
        if let Some(quoted) = token
            .strip_prefix('`')
            .and_then(|token| token.strip_suffix('`'))
        {
            return Some(quoted.replace("``", "`"));
        }
        token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_$".contains(&byte))
            .then(|| token.to_owned())
    };
    let first = tokens.next().and_then(identifier).ok_or(NotBaseTable)?;
    let (schema, table) = if tokens.next_if_eq(&".").is_some() {
        (
            Some(first),
            tokens.next().and_then(identifier).ok_or(NotBaseTable)?,
        )
    } else {
        (None, first)
    };
    let mut in_from = true;
    for token in tokens {
        let is = |word| token.eq_ignore_ascii_case(word);
        if ["UNION", "INTERSECT", "EXCEPT", "JOIN", "STRAIGHT_JOIN"]
            .into_iter()
            .any(is)
            || (in_from && token == ",")
        {
            return Err(SeveralTables);
        }
        if [
            "WHERE", "GROUP", "HAVING", "WINDOW", "ORDER", "LIMIT", "FOR", "LOCK",
        ]
        .into_iter()
        .any(is)
        {
            in_from = false;
        }
    }
    Ok((schema, table))
}

fn catalog_error(error: mysql_async::Error) -> Error {
    Error::Query(query_error(error))
}

#[cfg(test)]
mod tests {
    use mysql_async::consts::ColumnType;

    use super::*;

    #[test]
    fn mysql_grid_requires_every_physical_primary_key_column() {
        let metadata = || {
            Ok(EditMetadata {
                schema: "sample".into(),
                table: "items".into(),
                columns: HashMap::from([
                    ("tenant".into(), "int".into()),
                    ("id".into(), "int".into()),
                    ("label".into(), "text".into()),
                ]),
                primary_key: vec!["tenant".into(), "id".into()],
            })
        };
        let column = |original: &[u8], alias: &[u8], flags| {
            ResultColumn::new(ColumnType::MYSQL_TYPE_LONG)
                .with_schema(b"sample")
                .with_table(b"listing")
                .with_org_table(b"items")
                .with_name(alias)
                .with_org_name(original)
                .with_flags(flags)
        };
        let label = column(b"label", b"label", ColumnFlags::empty());
        let id = column(b"id", b"item_id", ColumnFlags::PRI_KEY_FLAG);
        let tenant = column(b"tenant", b"tenant_id", ColumnFlags::PRI_KEY_FLAG);
        let result = [label, id, tenant];
        let grid = editability(metadata(), &result).unwrap();
        assert_eq!(grid.key_columns, [2, 1]);
        assert_eq!(grid.columns[1].name, "id");
        assert_eq!(
            editability(metadata(), &result[..2]),
            Err(ReadOnlyReason::MissingPrimaryKey)
        );
        let mut changed = result;
        changed[2] = column(b"tenant", b"tenant_id", ColumnFlags::empty());
        assert_eq!(
            editability(metadata(), &changed),
            Err(ReadOnlyReason::MissingPrimaryKey)
        );
    }
}
