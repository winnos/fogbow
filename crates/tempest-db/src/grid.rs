use std::{fmt, path::Path};

use crate::{
    Dialect, EngineKind, Error, Gate, Preview, QueryError, Value,
    engine::{mysql::Mysql, postgres::Postgres, sqlite::Sqlite},
    sqlgen,
};

/// Why a result cannot be edited through the grid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadOnlyReason {
    ExpressionColumn,
    SeveralTables,
    View,
    NoPrimaryKey,
    MissingPrimaryKey,
    NotBaseTable,
    MetadataUnavailable,
}

/// Source columns are in result order. Keys are in primary-key order.
/// Result aliases are display labels and do not appear in these names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditableGrid {
    pub(crate) schema: Option<String>,
    pub(crate) table: String,
    pub(crate) columns: Vec<GridColumn>,
    pub(crate) key_columns: Vec<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GridColumn {
    pub name: String,
    pub data_type: String,
}

impl EditableGrid {
    pub fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }

    pub fn table(&self) -> &str {
        &self.table
    }

    pub fn columns(&self) -> &[GridColumn] {
        &self.columns
    }

    pub fn key_columns(&self) -> &[usize] {
        &self.key_columns
    }
}
/// Pending edits to one editable result.
#[derive(Debug)]
pub struct Grid {
    pub(crate) target: EditableGrid,
    pub(crate) edits: Vec<PendingEdit>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PendingEdit {
    Update {
        original_key: Vec<Value>,
        cells: Vec<(usize, Value)>,
    },
    Insert {
        cells: Vec<(usize, Value)>,
    },
    Delete {
        original_key: Vec<Value>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GridError {
    UnknownColumn(usize),
    DuplicateColumn(usize),
    InvalidOriginalKey,
    RowMarkedForDeletion,
    InvalidIdentifier,
    InvalidPostgresType,
    InvalidSqliteValue,
}

impl fmt::Display for GridError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownColumn(column) => write!(f, "Unknown result column {column}"),
            Self::DuplicateColumn(column) => write!(f, "Duplicate result column {column}"),
            Self::InvalidOriginalKey => f.write_str("The original row needs a complete key"),
            Self::RowMarkedForDeletion => f.write_str("The row is already marked for deletion"),
            Self::InvalidIdentifier => f.write_str("Invalid identifier in grid edit"),
            Self::InvalidPostgresType => f.write_str("Invalid PostgreSQL type in grid edit"),
            Self::InvalidSqliteValue => f.write_str("SQLite cannot store NaN as a real value"),
        }
    }
}

impl std::error::Error for GridError {}

#[derive(Debug)]
pub enum SubmitError {
    Connection(Error),
    StalePreview,
    Transaction(QueryError),
    /// The index is zero-based in both the pending edits and the preview.
    Edit {
        index: usize,
        failure: EditFailure,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditFailure {
    Query(QueryError),
    AffectedRows(usize),
}

impl fmt::Display for SubmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connection(error) => error.fmt(f),
            Self::StalePreview => f.write_str("The preview no longer matches the pending edits"),
            Self::Transaction(error) => write!(f, "Grid transaction failed: {error}"),
            Self::Edit {
                index,
                failure: EditFailure::Query(error),
            } => write!(f, "Grid edit {} failed: {error}", index + 1),
            Self::Edit {
                index,
                failure: EditFailure::AffectedRows(count),
            } => write!(
                f,
                "Grid edit {} affected {count} rows, expected one",
                index + 1
            ),
        }
    }
}

impl std::error::Error for SubmitError {}

impl Grid {
    pub fn new(target: &EditableGrid) -> Self {
        Self {
            target: target.clone(),
            edits: Vec::new(),
        }
    }

    pub fn pending(&self) -> &[PendingEdit] {
        &self.edits
    }

    /// Stage a cell edit using the original row as returned by the console.
    pub fn update(&mut self, row: &[Value], column: usize, value: Value) -> Result<(), GridError> {
        let column = self.column_index(column)?;
        let original_key = self.original_key(row)?;
        match self.row_edit(&original_key) {
            Some(PendingEdit::Update { cells, .. }) => {
                if let Some((_, previous)) = cells.iter_mut().find(|(index, _)| *index == column) {
                    *previous = value;
                } else {
                    cells.push((column, value));
                }
            }
            Some(_) => return Err(GridError::RowMarkedForDeletion),
            None => self.edits.push(PendingEdit::Update {
                original_key,
                cells: vec![(column, value)],
            }),
        }
        Ok(())
    }

    /// Stage an insert with the supplied result columns only. An empty list uses defaults.
    pub fn insert(&mut self, cells: Vec<(usize, Value)>) -> Result<(), GridError> {
        let mut unique_cells = Vec::with_capacity(cells.len());
        for (column, value) in cells {
            let column = self.column_index(column)?;
            if unique_cells.iter().any(|(index, _)| *index == column) {
                return Err(GridError::DuplicateColumn(column));
            }
            unique_cells.push((column, value));
        }
        self.edits.push(PendingEdit::Insert {
            cells: unique_cells,
        });
        Ok(())
    }

    /// Stage a delete using the original row as returned by the console.
    pub fn delete(&mut self, row: &[Value]) -> Result<(), GridError> {
        let original_key = self.original_key(row)?;
        if let Some(edit) = self.row_edit(&original_key) {
            *edit = PendingEdit::Delete { original_key };
        } else {
            self.edits.push(PendingEdit::Delete { original_key });
        }
        Ok(())
    }

    pub fn preview(&self, dialect: Dialect) -> Result<Preview, GridError> {
        sqlgen::preview(&self.target, &self.edits, dialect)
    }

    /// Apply the confirmed preview on a dedicated connection to the selected source.
    /// Pending edits are cleared only after the transaction commits.
    pub fn submit(
        &mut self,
        gate: &Gate,
        project_root: &Path,
        source_id: &str,
        preview: &Preview,
    ) -> Result<(), SubmitError> {
        let admission = gate
            .admit(project_root, source_id)
            .map_err(SubmitError::Connection)?;
        let dialect = match admission.source().engine {
            EngineKind::Sqlite => Dialect::Sqlite,
            EngineKind::Postgres => Dialect::Postgres,
            EngineKind::Mysql => Dialect::Mysql,
        };
        if self.preview(dialect).as_ref() != Ok(preview) {
            return Err(SubmitError::StalePreview);
        }
        match dialect {
            Dialect::Sqlite => Sqlite::submit(&admission, preview)?,
            Dialect::Postgres => Postgres::submit(admission, preview.clone())?,
            Dialect::Mysql => Mysql::submit(admission, self.target.clone(), preview.clone())?,
        }
        self.edits.clear();
        Ok(())
    }

    fn original_key(&self, row: &[Value]) -> Result<Vec<Value>, GridError> {
        if row.len() != self.target.columns.len() {
            return Err(GridError::InvalidOriginalKey);
        }
        self.target
            .key_columns
            .iter()
            .map(|&index| match &row[index] {
                Value::Null => Err(GridError::InvalidOriginalKey),
                value => Ok(value.clone()),
            })
            .collect()
    }

    fn column_index(&self, index: usize) -> Result<usize, GridError> {
        let column = self
            .target
            .columns
            .get(index)
            .ok_or(GridError::UnknownColumn(index))?;
        // Two result aliases can identify the same writable column.
        self.target
            .columns
            .iter()
            .position(|candidate| candidate.name == column.name)
            .ok_or(GridError::UnknownColumn(index))
    }

    fn row_edit(&mut self, key: &[Value]) -> Option<&mut PendingEdit> {
        self.edits.iter_mut().find(|edit| match edit {
            PendingEdit::Update { original_key, .. } | PendingEdit::Delete { original_key } => {
                original_key == key
            }
            PendingEdit::Insert { .. } => false,
        })
    }
}
