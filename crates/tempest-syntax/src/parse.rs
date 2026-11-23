use tempest_text::{AppliedTransaction, Buffer};
use tree_sitter::{InputEdit, Parser, Point, Tree};

use crate::LanguageConfig;

/// Owned per-document parser and tree, movable to a background executor.
/// Apply every record in order (including undo/redo), then reparse the latest
/// immutable buffer snapshot. The tree between these calls has edited ranges
/// but must not be queried until reparse finishes.
pub struct SyntaxState {
    parser: Parser,
    tree: Tree,
}

/// An immutable published tree. Its parser remains owned by the background job.
#[derive(Clone)]
pub struct TreeSnapshot(pub(crate) Tree);

impl SyntaxState {
    pub fn new(
        language: &LanguageConfig,
        buffer: &Buffer,
    ) -> Result<Self, tree_sitter::LanguageError> {
        let mut parser = Parser::new();
        parser.set_language(&language.grammar)?;
        let tree = parse_buffer(&mut parser, buffer, None);
        Ok(Self { parser, tree })
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    pub fn snapshot(&self) -> TreeSnapshot {
        TreeSnapshot(self.tree.clone())
    }

    pub fn apply(&mut self, record: &AppliedTransaction) {
        for edit in &record.edits {
            self.tree.edit(&InputEdit {
                start_byte: edit.old_range.start,
                old_end_byte: edit.old_range.end,
                new_end_byte: edit.new_range.end,
                start_position: Point::new(edit.start_position.row, edit.start_position.column),
                old_end_position: Point::new(
                    edit.old_end_position.row,
                    edit.old_end_position.column,
                ),
                new_end_position: Point::new(
                    edit.new_end_position.row,
                    edit.new_end_position.column,
                ),
            });
        }
    }

    pub fn reparse(&mut self, buffer: &Buffer) {
        // Error recovery can choose a different structure when reusing subtrees.
        // Keep the canonical fresh-parse result while code is syntactically broken.
        let old_tree = (!self.tree.root_node().has_error()).then_some(&self.tree);
        let tree = parse_buffer(&mut self.parser, buffer, old_tree);
        self.tree = if old_tree.is_some() && tree.root_node().has_error() {
            parse_buffer(&mut self.parser, buffer, None)
        } else {
            tree
        };
    }
}

fn parse_buffer(parser: &mut Parser, buffer: &Buffer, old_tree: Option<&Tree>) -> Tree {
    // Retain borrowed rope chunks, not a flattened document. Tree-sitter may
    // request a byte inside a UTF-8 codepoint, so slice bytes rather than str.
    let mut offset = 0;
    let chunks: Vec<_> = buffer
        .chunks(0..buffer.len_bytes())
        .expect("the whole buffer is a valid range")
        .map(|text| {
            let start = offset;
            offset += text.len();
            (start, text.as_bytes())
        })
        .collect();
    parser
        .parse_with_options(
            &mut |byte, _| {
                if byte >= buffer.len_bytes() {
                    return &[][..];
                }
                let index = chunks.partition_point(|(start, _)| *start <= byte) - 1;
                &chunks[index].1[byte - chunks[index].0..]
            },
            old_tree,
            None,
        )
        .expect("a parser without cancellation completes")
}
