//! Symbol metadata stays beside the shared picker items, addressed by original index.
use super::{documents::Documents, lsp::DefinitionTarget, navigation::Request};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolList {
    Structure,
    Workspace,
    Targets,
}
#[derive(Clone)]
pub struct Row {
    pub name: String,
    pub secondary: String,
    pub kind: Option<u32>,
    pub depth: u16,
    pub target: DefinitionTarget,
}
pub struct SymbolSession {
    pub kind: SymbolList,
    pub rows: Vec<Row>,
    pub origin: Request,
    pub slot: super::requests::Slot,
    pub ticket: Option<super::requests::Ticket>,
}
pub fn relative_line(target: &DefinitionTarget, root: &Path) -> String {
    format!(
        "{}:{}",
        target
            .key
            .path()
            .strip_prefix(root)
            .unwrap_or(target.key.path())
            .display(),
        target.position.line as usize + 1
    )
}
impl SymbolSession {
    pub fn targets(
        targets: Vec<DefinitionTarget>,
        origin: Request,
        docs: &Documents,
        root: &Path,
    ) -> Self {
        let mut rows: Vec<Row> = Vec::new();
        for target in targets {
            if rows.iter().any(|row| {
                row.target.key == target.key
                    && row.target.position == target.position
                    && row.target.encoding == target.encoding
            }) {
                continue;
            }
            let secondary = docs
                .tabs
                .iter()
                .find(|doc| doc.key() == Some(&target.key))
                .and_then(|doc| doc.buffer.as_ref())
                .and_then(|buffer| buffer.line(target.position.line as usize))
                .map_or_else(String::new, |line| line.to_string().trim().to_owned());
            rows.push(Row {
                name: relative_line(&target, root),
                secondary,
                kind: None,
                depth: 0,
                target,
            });
        }
        Self {
            kind: SymbolList::Targets,
            rows,
            origin,
            slot: Default::default(),
            ticket: None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Type,
    Keyword,
    Function,
    Property,
    Constant,
    Variable,
}
pub fn glyph(kind: u32) -> (&'static str, Ink) {
    match kind {
        1..=4 => ("icons/symbol-module.svg", Ink::Keyword),
        5 => ("icons/symbol-class.svg", Ink::Type),
        6 | 9 => ("icons/symbol-method.svg", Ink::Function),
        7 | 8 => ("icons/symbol-property.svg", Ink::Property),
        10 => ("icons/symbol-enum.svg", Ink::Type),
        11 => ("icons/symbol-interface.svg", Ink::Type),
        12 => ("icons/symbol-function.svg", Ink::Function),
        14 | 22 => ("icons/symbol-constant.svg", Ink::Constant),
        23 | 26 => ("icons/symbol-type.svg", Ink::Type),
        _ => ("icons/symbol-variable.svg", Ink::Variable),
    }
}
