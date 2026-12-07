use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::{Diagnostic, Severity};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Colon,
    Comma,
    String,
    Number,
    True,
    False,
    Null,
    Identifier,
    LineComment,
    BlockComment,
    Whitespace,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    /// UTF-8 byte offsets into the original source.
    pub range: Range<usize>,
}

static IDENTIFIER_START: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[\p{L}\p{Nl}]\z").unwrap());
static IDENTIFIER_CONTINUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[\p{Mn}\p{Mc}\p{Nd}\p{Pc}\u{200c}\u{200d}]\z").unwrap());
static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A[+-]?(?:Infinity|NaN|0[xX][0-9a-fA-F]+|(?:0|[1-9][0-9]*)(?:\.[0-9]*)?(?:[eE][+-]?[0-9]+)?|\.[0-9]+(?:[eE][+-]?[0-9]+)?)\z").unwrap()
});

/// Lexes the JSON5 superset. The tokens tile the original source, including
/// comments, whitespace and malformed input.
pub fn tokenize(source: &str) -> (Vec<Token>, Vec<Diagnostic>) {
    let mut tokens = Vec::new();
    let mut diagnostics = Vec::new();
    let mut start = 0;
    while start < source.len() {
        let rest = &source[start..];
        let first = rest.chars().next().unwrap();
        let mut problem = None;
        let (kind, len) = match first {
            '{' => (TokenKind::LBrace, 1),
            '}' => (TokenKind::RBrace, 1),
            '[' => (TokenKind::LBracket, 1),
            ']' => (TokenKind::RBracket, 1),
            ':' => (TokenKind::Colon, 1),
            ',' => (TokenKind::Comma, 1),
            '/' if rest.starts_with("//") => (
                TokenKind::LineComment,
                rest.find(is_line_break).unwrap_or(rest.len()),
            ),
            '/' if rest.starts_with("/*") => {
                let len = rest[2..].find("*/").map_or_else(
                    || {
                        problem = Some("Unterminated block comment");
                        rest.len()
                    },
                    |end| end + 4,
                );
                (TokenKind::BlockComment, len)
            }
            '\'' | '"' => {
                let (len, closed, valid) = scan_string(rest);
                if !closed {
                    problem = Some("Unterminated string");
                } else if !valid {
                    problem = Some("Invalid string escape");
                }
                (TokenKind::String, len)
            }
            '+' | '-' | '.' | '0'..='9' => {
                let len = prefix_len(rest, |c| matches!(c, '+' | '-' | '.') || identifier_part(c));
                if !NUMBER.is_match(&rest[..len]) {
                    problem = Some("Invalid number");
                }
                (TokenKind::Number, len)
            }
            _ if is_whitespace(first) => (TokenKind::Whitespace, prefix_len(rest, is_whitespace)),
            _ if identifier_start(first) || rest.starts_with("\\u") => {
                let (len, valid) = scan_identifier(rest);
                if !valid {
                    problem = Some("Invalid identifier escape");
                }
                let kind = match &rest[..len] {
                    "true" => TokenKind::True,
                    "false" => TokenKind::False,
                    "null" => TokenKind::Null,
                    "Infinity" | "NaN" => TokenKind::Number,
                    _ => TokenKind::Identifier,
                };
                (kind, len)
            }
            _ => {
                problem = Some("Unexpected character");
                (TokenKind::Unknown, first.len_utf8())
            }
        };
        let end = start + len;
        if let Some(message) = problem {
            diagnostics.push(Diagnostic {
                range: start..end,
                severity: Severity::Error,
                message: message.into(),
                keyword: None,
                schema_path: None,
            });
        }
        tokens.push(Token {
            kind,
            range: start..end,
        });
        start = end;
    }
    (tokens, diagnostics)
}

fn prefix_len(source: &str, mut predicate: impl FnMut(char) -> bool) -> usize {
    source.find(|c| !predicate(c)).unwrap_or(source.len())
}

fn is_whitespace(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\u{b}' | '\u{c}' | '\u{a0}' | '\u{feff}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    ) || is_line_break(c)
}

pub(super) fn is_line_break(c: char) -> bool {
    matches!(c, '\r' | '\n' | '\u{2028}' | '\u{2029}')
}

fn identifier_start(c: char) -> bool {
    match c {
        'a'..='z' | 'A'..='Z' | '$' | '_' => true,
        c if c.is_ascii() => false,
        c => IDENTIFIER_START.is_match(c.encode_utf8(&mut [0; 4])),
    }
}

fn identifier_part(c: char) -> bool {
    identifier_start(c)
        || c.is_ascii_digit()
        || (!c.is_ascii() && IDENTIFIER_CONTINUE.is_match(c.encode_utf8(&mut [0; 4])))
}

fn scan_identifier(source: &str) -> (usize, bool) {
    let mut offset = 0;
    let mut valid = true;
    while let Some(c) = source[offset..].chars().next() {
        let accepts = if offset == 0 {
            identifier_start
        } else {
            identifier_part
        };
        if source[offset..].starts_with("\\u") {
            let digits = &source[offset + 2..];
            let (len, value) = hex_digits(digits, 4);
            valid &= value
                .and_then(|value| char::from_u32(value.into()))
                .is_some_and(accepts);
            offset += 2 + len;
        } else if accepts(c) {
            offset += c.len_utf8();
        } else {
            break;
        }
    }
    (offset, valid)
}

/// Returns the consumed bytes, whether a closing quote was found, and whether
/// each escape was valid in the superset.
pub(crate) fn scan_string(source: &str) -> (usize, bool, bool) {
    let quote = source.as_bytes()[0];
    let mut offset = 1;
    let mut valid = true;
    while let Some(c) = source[offset..].chars().next() {
        if c as u32 == u32::from(quote) {
            return (offset + 1, true, valid);
        }
        // JSON5 permits unescaped U+2028 and U+2029 in strings.
        match c {
            '\r' | '\n' => break,
            '\\' => {
                let escape = read_escape(&source[offset + 1..]);
                offset += 1 + escape.len;
                valid &= escape.value.is_ok();
            }
            _ => offset += c.len_utf8(),
        }
    }
    (offset, false, valid)
}

pub(super) struct Escape {
    /// Bytes after the backslash.
    pub len: usize,
    pub value: Result<Option<u32>, ()>,
}

pub(super) fn read_escape(source: &str) -> Escape {
    let Some(c) = source.chars().next() else {
        return Escape {
            len: 0,
            value: Err(()),
        };
    };
    let (len, value) = match c {
        'u' | 'x' => {
            let (digits, value) = hex_digits(&source[1..], if c == 'u' { 4 } else { 2 });
            (1 + digits, value.map(u32::from))
        }
        'b' => (1, Some(8)),
        'f' => (1, Some(12)),
        'n' => (1, Some(10)),
        'r' => (1, Some(13)),
        't' => (1, Some(9)),
        'v' => (1, Some(11)),
        '0' if !source.as_bytes().get(1).is_some_and(u8::is_ascii_digit) => (1, Some(0)),
        '0'..='9' => (1, None),
        '\r' if source.starts_with("\r\n") => {
            return Escape {
                len: 2,
                value: Ok(None),
            };
        }
        c if is_line_break(c) => {
            return Escape {
                len: c.len_utf8(),
                value: Ok(None),
            };
        }
        c => (c.len_utf8(), Some(c as u32)),
    };
    Escape {
        len,
        value: value.map(Some).ok_or(()),
    }
}

pub(super) fn hex_digits(source: &str, count: usize) -> (usize, Option<u16>) {
    let mut value = 0;
    for (index, byte) in source.bytes().take(count).enumerate() {
        let Some(digit) = char::from(byte).to_digit(16) else {
            return (index, None);
        };
        value = value * 16 + digit as u16;
    }
    let len = source.len().min(count);
    (len, (len == count).then_some(value))
}
