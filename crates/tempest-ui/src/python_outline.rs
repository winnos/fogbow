use crate::state::{lsp::SymbolNode, outline::OutlineData};
use std::path::Path;
use tempest_syntax::python_symbols::{self, Kind};

pub(crate) fn supports(path: &Path) -> bool {
    tempest_syntax::language_for_path(path).is_some_and(|language| language.id == "python")
}

pub(crate) fn build(source: &str) -> OutlineData {
    let (symbols, truncated) = python_symbols::outline(source);
    OutlineData::new(
        symbols
            .into_iter()
            .map(|symbol| SymbolNode {
                name: symbol.name,
                detail: None,
                kind: match symbol.kind {
                    Kind::Class => 5,
                    Kind::Method => 6,
                    Kind::Function => 12,
                    Kind::Variable => 13,
                },
                deprecated: false,
                range: symbol.range,
                selection: symbol.selection,
                depth: symbol.depth,
            })
            .collect(),
        truncated,
    )
}
