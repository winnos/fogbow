use base64::{Engine, engine::general_purpose::STANDARD};

use crate::{Dialect, EditableGrid, GridColumn, GridError, PendingEdit, Value};

/// Parameterized SQL and ordered values to present for confirmation.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    pub(crate) dialect: Dialect,
    statements: Vec<PreviewStatement>,
}

impl Preview {
    pub fn statements(&self) -> &[PreviewStatement] {
        &self.statements
    }
}

#[derive(Clone, Debug)]
pub struct PreviewStatement {
    sql: String,
    parameters: Vec<Value>,
}

impl PartialEq for PreviewStatement {
    fn eq(&self, other: &Self) -> bool {
        self.sql == other.sql
            && self.parameters.len() == other.parameters.len()
            && self
                .parameters
                .iter()
                .zip(&other.parameters)
                .all(|(lhs, rhs)| match (lhs, rhs) {
                    (Value::Real(lhs), Value::Real(rhs)) if lhs.is_nan() => {
                        lhs.to_bits() == rhs.to_bits()
                    }
                    _ => lhs == rhs,
                })
    }
}

impl PreviewStatement {
    pub fn sql(&self) -> &str {
        &self.sql
    }

    pub fn parameters(&self) -> &[Value] {
        &self.parameters
    }

    /// Format each bound value separately for display.
    pub fn display_parameters(&self) -> impl Iterator<Item = String> + '_ {
        self.parameters.iter().map(|value| match value {
            Value::Null => "NULL".into(),
            Value::Int(value) => value.to_string(),
            Value::Real(value) => value.to_string(),
            Value::Text(value) => format!("{value:?}"),
            Value::Bytes(value) => STANDARD.encode(value),
        })
    }
}

pub(crate) fn preview(
    target: &EditableGrid,
    edits: &[PendingEdit],
    dialect: Dialect,
) -> Result<Preview, GridError> {
    let table = quote_identifier(target.table(), dialect)?;
    let table = match target.schema() {
        Some(schema) => format!("{}.{table}", quote_identifier(schema, dialect)?),
        None => table,
    };
    let statements = edits
        .iter()
        .map(|edit| statement(target, &table, edit, dialect))
        .collect::<Result<_, _>>()?;
    Ok(Preview {
        dialect,
        statements,
    })
}

fn statement(
    target: &EditableGrid,
    table: &str,
    edit: &PendingEdit,
    dialect: Dialect,
) -> Result<PreviewStatement, GridError> {
    let mut parameters = Vec::new();
    let mut bind = |column: &GridColumn, value: &Value| {
        if dialect == Dialect::Sqlite && matches!(value, Value::Real(value) if value.is_nan()) {
            return Err(GridError::InvalidSqliteValue);
        }
        parameters.push(value.clone());
        let name = quote_identifier(&column.name, dialect)?;
        let placeholder = if dialect == Dialect::Postgres {
            let data_type = postgres_type(&column.data_type)?;
            format!("${}::{data_type}", parameters.len())
        } else {
            "?".into()
        };
        Ok((name, placeholder))
    };

    let sql = match edit {
        PendingEdit::Update {
            original_key,
            cells,
        } => {
            let set = cells
                .iter()
                .map(|(index, value)| {
                    let (name, placeholder) = bind(&target.columns()[*index], value)?;
                    Ok(format!("{name} = {placeholder}"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let filter = key_filter(target, original_key, &mut bind)?;
            format!("UPDATE {table} SET {} WHERE {filter}", set.join(", "))
        }
        PendingEdit::Insert { cells } if cells.is_empty() => match dialect {
            Dialect::Mysql => format!("INSERT INTO {table} () VALUES ()"),
            _ => format!("INSERT INTO {table} DEFAULT VALUES"),
        },
        PendingEdit::Insert { cells } => {
            let (names, placeholders): (Vec<_>, Vec<_>) = cells
                .iter()
                .map(|(index, value)| bind(&target.columns()[*index], value))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .unzip();
            format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                names.join(", "),
                placeholders.join(", ")
            )
        }
        PendingEdit::Delete { original_key } => {
            let filter = key_filter(target, original_key, &mut bind)?;
            format!("DELETE FROM {table} WHERE {filter}")
        }
    };
    Ok(PreviewStatement { sql, parameters })
}

fn key_filter(
    target: &EditableGrid,
    original_key: &[Value],
    bind: &mut impl FnMut(&GridColumn, &Value) -> Result<(String, String), GridError>,
) -> Result<String, GridError> {
    let conditions = target
        .key_columns()
        .iter()
        .zip(original_key)
        .map(|(index, value)| {
            let (name, placeholder) = bind(&target.columns()[*index], value)?;
            Ok(format!("{name} = {placeholder}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(conditions.join(" AND "))
}

pub(crate) fn quote_identifier(name: &str, dialect: Dialect) -> Result<String, GridError> {
    if name.is_empty() || name.contains('\0') {
        return Err(GridError::InvalidIdentifier);
    }
    let quote = if dialect == Dialect::Mysql { '`' } else { '"' };
    let escaped = name.replace(quote, &format!("{quote}{quote}"));
    Ok(format!("{quote}{escaped}{quote}"))
}

fn postgres_type(data_type: &str) -> Result<&str, GridError> {
    let base = data_type.trim_end_matches("[]");
    // A cast type occupies SQL syntax, so accept only names and built-in aliases.
    let named_type = valid_type_name(base);
    let builtin_alias = matches!(
        base.to_ascii_lowercase().as_str(),
        "double precision"
            | "character varying"
            | "bit varying"
            | "time with time zone"
            | "time without time zone"
            | "timestamp with time zone"
            | "timestamp without time zone"
    );
    if named_type || builtin_alias {
        Ok(data_type)
    } else {
        Err(GridError::InvalidPostgresType)
    }
}

fn valid_type_name(mut name: &str) -> bool {
    while let Some(rest) = type_identifier(name) {
        if rest.is_empty() {
            return true;
        }
        let Some(next) = rest.strip_prefix('.') else {
            return false;
        };
        name = next;
    }
    false
}

fn type_identifier(name: &str) -> Option<&str> {
    if let Some(mut quoted) = name.strip_prefix('"') {
        loop {
            let (part, suffix) = quoted.split_once('"')?;
            if part.contains('\0') {
                return None;
            }
            match suffix.strip_prefix('"') {
                Some(escaped) => quoted = escaped,
                None => return Some(suffix),
            }
        }
    }
    let mut bytes = name.bytes();
    let first = bytes.next()?;
    if !first.is_ascii_alphabetic() && first != b'_' {
        return None;
    }
    let length = 1 + bytes
        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        .count();
    Some(&name[length..])
}
