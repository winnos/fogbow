use std::path::Path;

use crate::{
    EngineKind, Error, Gate,
    engine::{mysql::Mysql, postgres::Postgres, sqlite::Sqlite},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Schema {
    pub tables: Vec<Table>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Table {
    pub schema: Option<String>,
    pub name: String,
    pub kind: TableKind,
    /// Query error from a relation whose columns could not be resolved.
    pub unresolved: Option<crate::QueryError>,
    pub columns: Vec<Column>,
    pub primary_key: Vec<String>,
    pub foreign_keys: Vec<ForeignKey>,
    pub indexes: Vec<Index>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TableKind {
    Table,
    View,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Column {
    pub name: String,
    /// Zero-based position in the table.
    pub ordinal: u32,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForeignKey {
    /// Engine-provided constraint name, when available.
    pub name: Option<String>,
    pub columns: Vec<String>,
    pub referenced: ForeignKeyTarget,
    pub on_update: String,
    pub on_delete: String,
    /// The referenced table or key columns could not be resolved.
    pub dangling: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForeignKeyTarget {
    pub schema: Option<String>,
    pub table: String,
    pub columns: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Index {
    pub name: String,
    /// Key columns in index order. Expression positions have no column name.
    pub columns: Vec<Option<String>>,
    pub unique: bool,
}

/// Read the schema on a dedicated connection admitted for this operation.
pub fn introspect(gate: &Gate, project_root: &Path, source_id: &str) -> Result<Schema, Error> {
    let admission = gate.admit(project_root, source_id)?;
    match admission.source().engine {
        EngineKind::Sqlite => Sqlite::introspect(&admission),
        EngineKind::Postgres => Postgres::introspect(admission),
        EngineKind::Mysql => Mysql::introspect(admission),
    }
}
