use std::{cmp::Reverse, collections::BTreeSet, ops::Range};
use tempest_json::TokenKind;
use tempest_text::{AppliedTransaction, Buffer};
use tree_sitter::{Node, Query, QueryCursor, StreamingIterator, Tree};

use crate::LanguageConfig;

macro_rules! tokens {
    ($($variant:ident => $capture:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Token { $($variant),+ }
        impl Token {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub fn capture(self) -> &'static str {
                match self { $(Self::$variant => $capture),+ }
            }
            pub fn from_capture(capture: &str) -> Self {
                let mut capture = capture.trim_start_matches('@');
                loop {
                    match capture { $($capture => return Self::$variant,)+ _ => {} }
                    match capture.rsplit_once('.') {
                        Some((prefix, _)) => capture = prefix,
                        None => return Self::Variable,
                    }
                }
            }
        }
    };
}
tokens! {
    Keyword => "keyword", String => "string", StringSpecial => "string.special",
    Escape => "escape", Number => "number", Constant => "constant",
    ConstantBuiltin => "constant.builtin", Comment => "comment", Function => "function",
    FunctionMethod => "function.method", FunctionBuiltin => "function.builtin",
    Constructor => "constructor", Type => "type", TypeBuiltin => "type.builtin",
    Variable => "variable", VariableParameter => "variable.parameter",
    VariableBuiltin => "variable.builtin", Property => "property", Operator => "operator",
    PunctuationBracket => "punctuation.bracket", PunctuationDelimiter => "punctuation.delimiter",
    PunctuationSpecial => "punctuation.special", Tag => "tag", Attribute => "attribute",
    StringSpecialKey => "string.special.key", Label => "label", Embedded => "embedded",
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub token: Token,
}

pub struct Highlighter {
    query: Option<Query>,
    cursor: QueryCursor,
}
impl Highlighter {
    pub fn new(language: &LanguageConfig) -> Result<Self, tree_sitter::QueryError> {
        Ok(Self {
            query: (language.id != "json5")
                .then(|| Query::new(&language.grammar, &language.highlight_query))
                .transpose()?,
            cursor: QueryCursor::new(),
        })
    }

    /// Query only the requested viewport/overscan. Captures intersecting its
    /// edges (e.g. a multi-line comment) are clipped to that byte range.
    pub fn spans(&mut self, tree: &Tree, buffer: &Buffer, range: Range<usize>) -> Vec<Span> {
        let range = range.start.min(buffer.len_bytes())..range.end.min(buffer.len_bytes());
        if range.is_empty() {
            return Vec::new();
        }
        let Some(query) = &self.query else {
            return json5_spans(buffer, range);
        };
        self.cursor.set_byte_range(range.clone());
        let mut captures = self.cursor.captures(query, tree.root_node(), |node: Node| {
            buffer
                .chunks(node.byte_range())
                .expect("parsed node bounds")
                .map(str::as_bytes)
        });
        let mut raw = Vec::new();
        let mut events = Vec::new();
        while let Some((matched, index)) = captures.next() {
            let capture = matched.captures()[*index];
            let node_range = capture.node.byte_range();
            let clipped = node_range.start.max(range.start)..node_range.end.min(range.end);
            if clipped.is_empty() {
                continue;
            }
            let name = query.capture_names()[capture.index as usize];
            let priority = (
                Reverse(node_range.len()),
                name.matches('.').count(),
                matched.pattern_index,
                raw.len(),
            );
            events.push((clipped.start, true, priority));
            events.push((clipped.end, false, priority));
            raw.push(Token::from_capture(name));
        }
        if let Some(start) = unfinished_comment(tree.root_node(), buffer) {
            let start = start.max(range.start);
            if start < range.end {
                let priority = (Reverse(0), usize::MAX, usize::MAX, raw.len());
                events.push((start, true, priority));
                events.push((range.end, false, priority));
                raw.push(Token::Comment);
            }
        }
        // Narrow captures override enclosing ones (escapes inside strings).
        // For equal ranges later query patterns win (tags/types over identifiers).
        events.sort_unstable();
        let mut active = BTreeSet::new();
        let mut spans: Vec<Span> = Vec::new();
        let mut previous = range.start;
        for (byte, entering, priority) in events {
            if byte > previous {
                if let Some((_, _, _, index)) = active.last() {
                    let token = raw[*index];
                    if let Some(last) = spans
                        .last_mut()
                        .filter(|last| last.token == token && last.range.end == previous)
                    {
                        last.range.end = byte;
                    } else {
                        spans.push(Span {
                            range: previous..byte,
                            token,
                        });
                    }
                }
                previous = byte;
            }
            if entering {
                active.insert(priority);
            } else {
                active.remove(&priority);
            }
        }
        spans
    }
}

fn json5_spans(buffer: &Buffer, range: Range<usize>) -> Vec<Span> {
    use TokenKind::*;

    let source = buffer.to_string();
    let (tokens, _) = tempest_json::tokenize(&source);
    let mut spans = Vec::new();
    let first = tokens.partition_point(|token| token.range.end <= range.start);
    for (index, token) in tokens.iter().enumerate().skip(first) {
        if token.range.start >= range.end {
            break;
        }
        let can_be_key = match token.kind {
            String | Identifier | True | False | Null => true,
            Number => matches!(&source[token.range.clone()], "Infinity" | "NaN"),
            _ => false,
        };
        let is_key = can_be_key
            && tokens[index + 1..]
                .iter()
                .find(|next| !matches!(next.kind, Whitespace | LineComment | BlockComment))
                .is_some_and(|next| next.kind == Colon);
        let colour = if is_key {
            Token::StringSpecialKey
        } else {
            match token.kind {
                String => Token::String,
                Number => Token::Number,
                True | False | Null => Token::ConstantBuiltin,
                LineComment | BlockComment => Token::Comment,
                LBrace | RBrace | LBracket | RBracket => Token::PunctuationBracket,
                Colon | Comma => Token::PunctuationDelimiter,
                Identifier | Whitespace | Unknown => continue,
            }
        };
        spans.push(Span {
            range: token.range.start.max(range.start)..token.range.end.min(range.end),
            token: colour,
        });
    }
    spans
}

/// Keep old colours attached to their bytes while the new tree is parsing.
/// Insertions inside a token inherit it; deleted tokens disappear. New syntax
/// is decided only by the next background highlight result.
pub fn shift_spans(spans: &mut Vec<Span>, record: &AppliedTransaction) {
    for edit in &record.edits {
        for span in spans.iter_mut() {
            let shift = |position: usize| edit.new_range.end + (position - edit.old_range.end);
            if span.range.end <= edit.old_range.start {
                continue;
            }
            if span.range.start >= edit.old_range.end {
                span.range = shift(span.range.start)..shift(span.range.end);
                continue;
            }
            // Retain only surviving source bytes. A token surrounding the
            // whole edit can safely carry its old colour across the insertion.
            if span.range.start >= edit.old_range.start {
                span.range.start = edit.new_range.end;
            }
            span.range.end = if span.range.end > edit.old_range.end {
                shift(span.range.end)
            } else {
                edit.old_range.start
            };
        }
        spans.retain(|span| !span.range.is_empty());
    }
}

// The grammars tokenize an unfinished /* as an error containing a slash,
// rather than a comment. Inspect only error branches and actual slash tokens;
// strings, regex bodies and complete comments are not scanned as source code.
fn unfinished_comment(node: Node<'_>, buffer: &Buffer) -> Option<usize> {
    if node.kind() == "/" {
        let start = node.start_byte();
        if buffer
            .slice(start..(start + 2).min(buffer.len_bytes()))
            .ok()?
            .to_string()
            == "/*"
        {
            let mut previous = 0;
            for chunk in buffer.chunks(start + 2..buffer.len_bytes()).ok()? {
                for byte in chunk.bytes() {
                    if previous == b'*' && byte == b'/' {
                        return None;
                    }
                    previous = byte;
                }
            }
            return Some(start);
        }
    }
    if node.has_error() {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if let Some(start) = unfinished_comment(child, buffer) {
                return Some(start);
            }
        }
    }
    None
}
