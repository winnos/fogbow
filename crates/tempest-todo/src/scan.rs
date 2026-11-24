use crate::{
    Patterns,
    language::Language,
    lexer::{self, Kind},
};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TodoItem {
    /// Path relative to the project root.
    pub path: PathBuf,
    /// Zero-based line of the match.
    pub line: usize,
    /// Zero-based byte column of the match.
    pub column: usize,
    /// Zero-based last line of the item, including continuations.
    pub end_line: usize,
    pub pattern: String,
    pub text: String,
}

/// Scan comment text without filesystem access. Unsupported file types return `None`.
pub fn scan_text(path: &Path, source: &str, patterns: &Patterns) -> Option<Vec<TodoItem>> {
    let language = Language::for_path(path)?;
    Some(scan(path, source, language, patterns))
}

pub(crate) fn scan(
    path: &Path,
    source: &str,
    language: Language,
    patterns: &Patterns,
) -> Vec<TodoItem> {
    let mut items: Vec<TodoItem> = Vec::new();
    let mut line = 0;
    let mut line_start = 0;
    let mut last_position = 0;
    let mut last_line_comment_end = None;
    let mut match_indent = None;

    lexer::comments(source, language, |comment| {
        let adjacent = comment.kind == Kind::Line
            && last_line_comment_end
                .is_some_and(|end| source[end..comment.start].trim().is_empty());
        if !adjacent {
            match_indent = None;
        }
        last_line_comment_end = (comment.kind == Kind::Line).then_some(comment.body.end);

        let mut position = comment.body.start;
        for (index, fragment) in source[comment.body].split('\n').enumerate() {
            for (newline, _) in source[last_position..position].match_indices('\n') {
                line += 1;
                line_start = last_position + newline + 1;
            }
            last_position = position;
            let text = if comment.kind == Kind::CBlock && index > 0 {
                // A conventional leading `*` is the margin for a decorated block line.
                fragment.trim_start().strip_prefix('*').unwrap_or(fragment)
            } else {
                fragment
            };
            let column = position - line_start + fragment.len() - text.len();
            position += fragment.len() + 1;
            let text = text.strip_suffix('\r').unwrap_or(text);

            if text.trim_start().is_empty() {
                match_indent = None;
            } else if let Some((offset, name)) = patterns.first_match(text) {
                if items.last().is_none_or(|item| item.line != line) {
                    items.push(TodoItem {
                        path: path.to_owned(),
                        line,
                        column: column + offset,
                        end_line: line,
                        pattern: name.to_owned(),
                        text: text[offset..].trim_end().to_owned(),
                    });
                    match_indent = Some(offset);
                }
            } else if let (Some(indent), Some(item)) = (match_indent, items.last_mut()) {
                let trimmed = text.trim_start();
                if item.end_line + 1 == line && text.len() - trimmed.len() > indent {
                    item.text.push(' ');
                    item.text.push_str(trimmed.trim_end());
                    item.end_line = line;
                } else {
                    match_indent = None;
                }
            }
        }
    });
    items
}
