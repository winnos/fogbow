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
