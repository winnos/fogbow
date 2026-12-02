//! The Change Signature draft is independent of its input host.
use std::collections::HashSet;

use tempest_syntax::call_sites::{Kind, Signature};
use tempest_text::Buffer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Name,
    Type,
    Default,
    CallValue,
}

impl Column {
    pub const ALL: [Self; 4] = [Self::Name, Self::Type, Self::Default, Self::CallValue];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    Name,
    ReturnType,
    Param(usize, Column),
}

#[derive(Clone, Debug, Default)]
pub struct Param {
    pub name: String,
    pub ty: String,
    pub default: String,
    pub call_value: String,
    pub origin: Option<usize>,
    pub optional: bool,
}

#[derive(Clone, Debug)]
pub struct Form {
    pub name: String,
    pub return_type: String,
    pub rows: Vec<Param>,
    pub focus: Cell,
    pub typescript: bool,
    pub kind: Kind,
}

impl Form {
    pub fn from_signature(signature: &Signature, buffer: &Buffer, typescript: bool) -> Self {
        let text = |range: std::ops::Range<usize>| buffer.slice(range).unwrap().to_string();
        let return_type = signature
            .return_type
            .clone()
            .map(|range| text(range).trim_start_matches(':').trim().to_owned())
            .unwrap_or_default();
        Self {
            name: text(signature.name.clone()),
            return_type,
            rows: signature
                .parameters
                .iter()
                .enumerate()
                .map(|(origin, param)| Param {
                    name: param.name.as_ref().unwrap().text.clone(),
                    ty: param.annotation.clone().map(text).unwrap_or_default(),
                    default: param.initializer.clone().map(text).unwrap_or_default(),
                    call_value: String::new(),
                    origin: Some(origin),
                    optional: param.optional,
                })
                .collect(),
            focus: if signature.kind == Kind::Constructor {
                Cell::Param(0, Column::Name)
            } else {
                Cell::Name
            },
            typescript,
            kind: signature.kind,
        }
        .fix_focus()
    }

    fn fix_focus(mut self) -> Self {
        if self.kind == Kind::Constructor && self.rows.is_empty() {
            self.focus = Cell::Name;
        }
        self
    }

    pub fn text(&self, cell: Cell) -> &str {
        match cell {
            Cell::Name => &self.name,
            Cell::ReturnType => &self.return_type,
            Cell::Param(row, column) => match column {
                Column::Name => &self.rows[row].name,
                Column::Type => &self.rows[row].ty,
                Column::Default => &self.rows[row].default,
                Column::CallValue => &self.rows[row].call_value,
            },
        }
    }

    pub fn editable(&self, cell: Cell) -> bool {
        match cell {
            Cell::Name => self.kind != Kind::Constructor,
            Cell::ReturnType => self.typescript && self.kind != Kind::Constructor,
            Cell::Param(_, Column::Type) => self.typescript,
            Cell::Param(..) => true,
        }
    }

    pub fn set_text(&mut self, text: String) {
        if !self.editable(self.focus) {
            return;
        }
        *match self.focus {
            Cell::Name => &mut self.name,
            Cell::ReturnType => &mut self.return_type,
            Cell::Param(row, column) => {
                let row = &mut self.rows[row];
                match column {
                    Column::Name => &mut row.name,
                    Column::Type => &mut row.ty,
                    Column::Default => &mut row.default,
                    Column::CallValue => &mut row.call_value,
                }
            }
        } = text;
    }

    pub fn next(&self, backwards: bool) -> Cell {
        let cells: Vec<_> = [Cell::Name, Cell::ReturnType]
            .into_iter()
            .chain(
                (0..self.rows.len())
                    .flat_map(|row| Column::ALL.map(|column| Cell::Param(row, column))),
            )
            .filter(|&cell| self.editable(cell))
            .collect();
        if cells.is_empty() {
            return self.focus;
        }
        let current = cells
            .iter()
            .position(|&cell| cell == self.focus)
            .unwrap_or(0);
        cells[(current + if backwards { cells.len() - 1 } else { 1 }) % cells.len()]
    }

    pub fn row(&self) -> Option<usize> {
        match self.focus {
            Cell::Param(row, _) => Some(row),
            _ => None,
        }
    }

    pub fn add(&mut self) {
        self.focus = Cell::Param(self.rows.len(), Column::Name);
        self.rows.push(Param::default());
    }

    pub fn remove(&mut self) {
        if let Cell::Param(row, column) = self.focus {
            self.rows.remove(row);
            self.focus = if self.rows.is_empty() {
                Cell::Name
            } else {
                Cell::Param(row.min(self.rows.len() - 1), column)
            };
        }
    }

    pub fn move_row(&mut self, offset: isize) {
        if let Cell::Param(row, column) = self.focus
            && let Some(next) = row
                .checked_add_signed(offset)
                .filter(|&next| next < self.rows.len())
        {
            self.rows.swap(row, next);
            self.focus = Cell::Param(next, column);
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.kind != Kind::Constructor && !identifier(&self.name) {
            return Err("Enter a valid function name.");
        }
        let mut names = HashSet::new();
        for row in &self.rows {
            if !identifier(&row.name) {
                return Err("Enter a valid name for every parameter.");
            }
            if !names.insert(&row.name) {
                return Err("Parameter names must be unique.");
            }
            if row.origin.is_none()
                && row.default.trim().is_empty()
                && row.call_value.trim().is_empty()
            {
                return Err("Enter a default or call-site value for each new parameter.");
            }
        }
        Ok(())
    }

    pub fn warning(&self) -> Option<&'static str> {
        let mut optional = false;
        for row in &self.rows {
            if row.optional || !row.default.trim().is_empty() {
                optional = true;
            } else if optional {
                return Some("Required parameters should precede optional parameters.");
            }
        }
        None
    }

    pub fn preview_line(&self) -> String {
        let parameters = self
            .rows
            .iter()
            .map(|row| row.declaration(self.typescript))
            .collect::<Vec<_>>()
            .join(", ");
        let mut line = format!("{}({parameters})", self.name);
        if self.editable(Cell::ReturnType) && !self.return_type.trim().is_empty() {
            line.push_str(": ");
            line.push_str(self.return_type.trim());
        }
        line
    }
}

impl Param {
    pub fn declaration(&self, typescript: bool) -> String {
        let mut text = self.name.trim().to_owned();
        if typescript && self.optional && self.default.trim().is_empty() {
            text.push('?');
        }
        if typescript && !self.ty.trim().is_empty() {
            text.push_str(": ");
            text.push_str(self.ty.trim());
        }
        if !self.default.trim().is_empty() {
            text.push_str(" = ");
            text.push_str(self.default.trim());
        }
        text
    }
}

fn identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|ch| ch == '_' || ch == '$' || ch.is_alphabetic())
        && chars.all(|ch| ch == '_' || ch == '$' || ch.is_alphanumeric())
}
