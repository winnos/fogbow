//! Byte ranges for recoverable tree-sitter parse errors.

use crate::{SyntaxState, TreeSnapshot};
use std::ops::Range;
use tempest_text::Buffer;
use tree_sitter::{Node, TreeCursor};

#[derive(Debug, PartialEq, Eq)]
pub struct SyntaxError {
    pub range: Range<usize>,
    pub message: String,
}

#[cfg(test)]
thread_local! {
    static WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn syntax_errors(tree: &TreeSnapshot, buffer: &Buffer, limit: usize) -> Vec<SyntaxError> {
    collect(tree.0.root_node(), buffer, limit)
}

impl SyntaxState {
    /// Use the worker's own tree when there is no need to take a snapshot.
    pub fn syntax_errors(&self, buffer: &Buffer, limit: usize) -> Vec<SyntaxError> {
        collect(self.tree().root_node(), buffer, limit)
    }
}

fn collect(root: Node<'_>, buffer: &Buffer, limit: usize) -> Vec<SyntaxError> {
    let mut errors = Vec::new();
    if limit == 0 || !root.has_error() {
        return errors;
    }

    #[cfg(test)]
    WALKS.set(WALKS.get() + 1);
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.has_error() {
            if node.is_missing() {
                errors.push(SyntaxError {
                    range: missing_range(buffer, node.start_byte(), preceding_leaf(&cursor)),
                    message: format!("`{}` expected", node.kind()),
                });
            } else if node.is_error() {
                errors.push(unexpected(node, buffer));
            }
            if errors.len() == limit {
                break;
            }
            if cursor.goto_first_child() {
                continue;
            }
        }
        if !advance(&mut cursor) {
            break;
        }
    }
    errors
}

fn advance(cursor: &mut TreeCursor<'_>) -> bool {
    while !cursor.goto_next_sibling() {
        if !cursor.goto_parent() {
            return false;
        }
    }
    true
}

fn preceding_leaf<'tree>(cursor: &TreeCursor<'tree>) -> Option<Node<'tree>> {
    let mut previous = cursor.clone();
    loop {
        while !previous.goto_previous_sibling() {
            if !previous.goto_parent() {
                return None;
            }
        }
        loop {
            let node = previous.node();
            if (node.is_extra() && !node.is_error()) || node.is_missing() {
                break;
            }
            if !previous.goto_last_child() {
                if !node.is_extra() && !node.byte_range().is_empty() {
                    return Some(node);
                }
                break;
            }
        }
    }
}

fn missing_range(buffer: &Buffer, at: usize, preceding: Option<Node<'_>>) -> Range<usize> {
    let line_start = buffer.line_to_byte(buffer.byte_to_line(at));
    if let Some(leaf) = preceding {
        let end = leaf.end_byte();
        if end > line_start && end <= at {
            let mut start = end - 1;
            while !buffer.is_char_boundary(start) {
                start -= 1;
            }
            return start..end;
        }
    }
    at..at
}

fn first_leaf(root: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        // Recovery nodes can be flagged extra even when their children are not.
        if (node.is_error() || !node.is_extra()) && !node.is_missing() {
            if cursor.goto_first_child() {
                continue;
            }
            if (node == root || !node.is_extra()) && !node.byte_range().is_empty() {
                return Some(node);
            }
        }
        if !advance(&mut cursor) {
            return None;
        }
    }
}

fn unexpected(node: Node<'_>, buffer: &Buffer) -> SyntaxError {
    let Some(leaf) = first_leaf(node) else {
        let at = node.start_byte();
        return SyntaxError {
            range: at..at,
            message: "Unexpected token".into(),
        };
    };
    let row = buffer.byte_to_line(leaf.start_byte());
    let line_end = if row + 1 < buffer.line_count() {
        buffer.line_to_byte(row + 1) - 1
    } else {
        buffer.len_bytes()
    };
    let range = leaf.start_byte()..leaf.end_byte().min(line_end);
    let token: String = buffer
        .chunks(range.clone())
        .expect("tree and buffer share byte coordinates")
        .flat_map(str::chars)
        .take(24)
        .collect();
    SyntaxError {
        range,
        message: format!("Unexpected `{token}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyntaxState, language_for_path};
    use std::path::Path;
    use tempest_text::Buffer;

    fn errors(path: &str, source: &str, limit: usize) -> Vec<SyntaxError> {
        let language = language_for_path(Path::new(path)).unwrap();
        let buffer = Buffer::new(source);
        let state = SyntaxState::new(language, &buffer).unwrap();
        syntax_errors(&state.snapshot(), &buffer, limit)
    }

    #[test]
    fn a_missing_semicolon_or_bracket_is_reported_on_the_previous_token() {
        let source = "const café = (café;";
        let end = source.rfind(';').unwrap();
        assert_eq!(
            errors("file.ts", source, 100),
            [SyntaxError {
                range: end - 'é'.len_utf8()..end,
                message: "`)` expected".into(),
            }]
        );
    }

    #[test]
    fn an_unexpected_token_is_reported_once_per_error_node() {
        let source = "const x = @;\nconst y = @;";
        let errors = errors("file.ts", source, 100);
        assert_eq!(errors.len(), 2);
        // The grammar groups each assignment recovery under an ERROR that starts at `=`.
        for (error, (byte, _)) in errors.iter().zip(source.match_indices('=')) {
            assert_eq!(error.range, byte..byte + 1);
            assert_eq!(error.message, "Unexpected `=`");
        }
    }

    #[test]
    fn unexpected_token_text_is_limited_to_twenty_four_characters() {
        let identifier = "é".repeat(30);
        let source = format!("{identifier}(");
        assert_eq!(
            errors("file.ts", &source, 100),
            [SyntaxError {
                range: 0..identifier.len(),
                message: format!("Unexpected `{}`", "é".repeat(24)),
            }]
        );
    }

    #[test]
    fn a_missing_token_at_line_start_gets_a_zero_width_range() {
        let source = "const x = 1;\n";
        let buffer = Buffer::new(source);
        let language = language_for_path(Path::new("file.ts")).unwrap();
        let state = SyntaxState::new(language, &buffer).unwrap();
        let mut preceding = state.tree().root_node().walk();
        assert!(preceding.goto_first_child());
        assert!(preceding.goto_last_child());
        assert_eq!(preceding.node().kind(), ";");
        assert_eq!(
            missing_range(&buffer, source.len(), Some(preceding.node())),
            source.len()..source.len()
        );
    }

    #[test]
    fn a_clean_tree_reports_nothing_without_walking() {
        let before = WALKS.get();
        assert!(errors("file.ts", "const value = { x: 1 };", 100).is_empty());
        assert_eq!(WALKS.get(), before);
    }

    #[test]
    fn reports_stop_at_the_limit() {
        let source = "const x = @;\n".repeat(101);
        assert_eq!(errors("file.ts", &source, 100).len(), 100);
        assert!(errors("file.ts", &source, 0).is_empty());
    }

    #[test]
    fn jsx_and_tsx_are_covered() {
        for file in ["file.jsx", "file.tsx"] {
            assert!(errors(file, "const x = <div />;", 100).is_empty());
            assert!(!errors(file, "const x = <div>text;", 100).is_empty());
        }
    }

    #[test]
    fn ts_sample_sources_are_syntactically_clean() {
        fn check(dir: &Path, count: &mut usize, recursive: bool) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if recursive {
                        check(&path, count, recursive);
                    }
                } else if crate::language_for_path(&path).is_some_and(|language| {
                    matches!(language.id, "typescript" | "tsx" | "javascript")
                }) {
                    let bytes = std::fs::read(&path).unwrap();
                    let errors = errors(
                        path.to_str().unwrap(),
                        &String::from_utf8_lossy(&bytes),
                        100,
                    );
                    assert!(errors.is_empty(), "{}: {errors:?}", path.display());
                    *count += 1;
                }
            }
        }

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
        let mut count = 0;
        check(&root, &mut count, false);
        check(&root.join("src"), &mut count, true);
        assert!(count > 0);
        eprintln!("Tree-sitter: {count} ts-sample script sources, zero syntax errors");
    }
}
