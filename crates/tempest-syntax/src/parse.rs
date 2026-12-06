use std::sync::{Arc, OnceLock};
use tempest_text::{AppliedTransaction, Buffer};
use tree_sitter::{InputEdit, Parser, Point, Tree};

use crate::{FoldCandidate, LanguageConfig};

type RegionCache = Arc<OnceLock<Arc<Vec<FoldCandidate>>>>;

/// Owned per-document parser and tree, movable to a background executor.
/// Apply every record in order (including undo/redo), then reparse the latest
/// immutable buffer snapshot. The tree between these calls has edited ranges
/// but must not be queried until reparse finishes.
pub struct SyntaxState {
    parser: Parser,
    tree: Tree,
    implicit_comment_invalidation: bool,
    reuse_after_error: bool,
    regions: RegionCache,
    html_tag_context: Option<Arc<OnceLock<bool>>>,
}

/// An immutable published tree. Its parser remains owned by the background job.
#[derive(Clone, Debug)]
pub struct TreeSnapshot(
    pub(crate) Tree,
    pub(crate) RegionCache,
    pub(crate) Option<Arc<OnceLock<bool>>>,
);

impl TreeSnapshot {
    /// Whether the published HTML tree can supply unchanged tag context.
    pub fn has_stable_tag_context(&self) -> bool {
        self.2.as_ref().and_then(|context| context.get()) == Some(&true)
            && !self.0.root_node().has_error()
    }

    /// Map the published node ranges through edits without reparsing.
    /// The resulting tree is usable only as context for the changed text.
    pub fn edited(&self, records: &[AppliedTransaction]) -> Self {
        let mut tree = self.0.clone();
        for record in records {
            edit_tree(&mut tree, record);
        }
        Self(tree, Arc::default(), self.2.clone())
    }

    /// Parse a command's post-edit buffer using the tree for its pre-edit version.
    pub fn reparse_after_edits(
        self,
        language: &LanguageConfig,
        buffer: &Buffer,
        records: &[AppliedTransaction],
    ) -> Result<Self, tree_sitter::LanguageError> {
        let mut parser = Parser::new();
        parser.set_language(&language.grammar)?;
        let mut state = SyntaxState {
            parser,
            tree: self.0,
            implicit_comment_invalidation: language.id == "javascript",
            reuse_after_error: language.id == "python",
            regions: Arc::default(),
            html_tag_context: None,
        };
        for record in records {
            state.apply(record);
        }
        Ok(Self(
            state.parse_incrementally(buffer),
            Arc::default(),
            None,
        ))
    }
}

impl SyntaxState {
    pub fn new(
        language: &LanguageConfig,
        buffer: &Buffer,
    ) -> Result<Self, tree_sitter::LanguageError> {
        let mut parser = Parser::new();
        parser.set_language(&language.grammar)?;
        let tree = parse_buffer(&mut parser, buffer, None);
        Ok(Self {
            parser,
            tree,
            // The JavaScript grammar's external ASI scanner can change the
            // ownership of a trailing comment after reusing an initializer.
            implicit_comment_invalidation: language.id == "javascript",
            reuse_after_error: language.id == "python",
            regions: Arc::default(),
            html_tag_context: (language.id == "html").then(Arc::default),
        })
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    pub fn snapshot(&self) -> TreeSnapshot {
        TreeSnapshot(
            self.tree.clone(),
            Arc::clone(&self.regions),
            self.html_tag_context.clone(),
        )
    }

    pub fn apply(&mut self, record: &AppliedTransaction) {
        edit_tree(&mut self.tree, record);
        if !record.edits.is_empty() {
            self.regions = Arc::default();
        }
    }

    pub fn reparse(&mut self, buffer: &Buffer) {
        self.regions = Arc::default();
        self.html_tag_context = self.html_tag_context.as_ref().map(|_| Arc::default());
        // Error recovery can choose a different structure when reusing subtrees.
        // Keep the canonical fresh-parse result while code is syntactically broken.
        // Python can reuse unaffected subtrees when an edit repairs a broken
        // clause. A result that still has errors uses the fresh parse below.
        if self.reuse_after_error || !self.tree.root_node().has_error() {
            let tree = self.parse_incrementally(buffer);
            if !tree.root_node().has_error() {
                self.tree = tree;
                return;
            }
        }
        self.tree = parse_buffer(&mut self.parser, buffer, None);
    }

    fn parse_incrementally(&mut self, buffer: &Buffer) -> Tree {
        let mut tree = parse_buffer(&mut self.parser, buffer, Some(&self.tree));
        if self.implicit_comment_invalidation
            && !self.tree.root_node().has_error()
            && !tree.root_node().has_error()
        {
            let invalidations = implicit_comment_invalidations(&self.tree, &tree);
            if !invalidations.is_empty() {
                for edit in invalidations {
                    self.tree.edit(&edit);
                }
                tree = parse_buffer(&mut self.parser, buffer, Some(&self.tree));
            }
        }
        tree
    }
}

fn edit_tree(tree: &mut Tree, record: &AppliedTransaction) {
    for edit in &record.edits {
        tree.edit(&InputEdit {
            start_byte: edit.old_range.start,
            old_end_byte: edit.old_range.end,
            new_end_byte: edit.new_range.end,
            start_position: Point::new(edit.start_position.row, edit.start_position.column),
            old_end_position: Point::new(edit.old_end_position.row, edit.old_end_position.column),
            new_end_position: Point::new(edit.new_end_position.row, edit.new_end_position.column),
        });
    }
}

fn implicit_comment_invalidations(old: &Tree, new: &Tree) -> Vec<InputEdit> {
    let mut invalidations = Vec::new();
    for changed in old.changed_ranges(new) {
        let Some(scope) = old
            .root_node()
            .named_descendant_for_byte_range(changed.start_byte, changed.end_byte)
        else {
            continue;
        };
        let mut pending = vec![(scope, true)];
        let mut ancestor = scope.parent();
        while let Some(node) = ancestor {
            pending.push((node, false));
            ancestor = node.parent();
        }
        // Only descend inside the changed scope, not its unaffected ancestors.
        while let Some((node, descend)) = pending.pop() {
            if node.end_byte() < changed.start_byte || node.start_byte() > changed.end_byte {
                continue;
            }
            if matches!(node.kind(), "lexical_declaration" | "variable_declaration")
                && let Some(comment) = node.child(node.child_count().saturating_sub(1))
                && comment.kind() == "comment"
                && comment.is_extra()
                && comment.start_byte() < changed.end_byte
                && changed.start_byte < comment.end_byte()
            {
                // Reused initializers can shift an implicit semicolon before its
                // comment. An identity edit invalidates that declaration alone,
                // preserving its bytes and every unrelated reusable subtree.
                invalidations.push(InputEdit {
                    start_byte: node.start_byte(),
                    old_end_byte: node.end_byte(),
                    new_end_byte: node.end_byte(),
                    start_position: node.start_position(),
                    old_end_position: node.end_position(),
                    new_end_position: node.end_position(),
                });
            }
            if descend {
                let mut cursor = node.walk();
                pending.extend(node.named_children(&mut cursor).map(|child| (child, true)));
            }
        }
    }
    invalidations.sort_unstable_by_key(|edit| (edit.start_byte, edit.old_end_byte));
    invalidations.dedup_by_key(|edit| (edit.start_byte, edit.old_end_byte));
    invalidations
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static BYTES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(any(test, feature = "test-support"))]
/// Bytes supplied to tree-sitter input callbacks on the calling thread.
pub fn parser_bytes_read() -> usize {
    BYTES_READ.with(std::cell::Cell::get)
}

pub(crate) fn parse_buffer(parser: &mut Parser, buffer: &Buffer, old_tree: Option<&Tree>) -> Tree {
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
                let (start, chunk) = chunks[index];
                let remaining = &chunk[byte - start..];
                #[cfg(any(test, feature = "test-support"))]
                BYTES_READ.with(|read| read.set(read.get() + remaining.len()));
                remaining
            },
            old_tree,
            None,
        )
        .expect("a parser without cancellation completes")
}
