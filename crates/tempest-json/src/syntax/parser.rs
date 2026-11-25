use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;

use crate::{Diagnostic, Severity, Token, TokenKind as Kind, tokenize};

use super::lexer::{hex_digits, read_escape, scan_string};
use super::tree::{Data, Document, Entry, Member, Mode};

/// Bounds stack use in parsing and in consumers that recursively walk the tree.
const MAX_NESTING: usize = 128;

/// Parses the original text with recovery. Tree and diagnostic ranges use
/// UTF-8 bytes. For a UTF-16 LSP session, use [LineIndex::offset] for incoming
/// positions and [LineIndex::position] (its line and UTF-16 column) for each
/// outgoing range endpoint.
///
/// [LineIndex::offset]: super::LineIndex::offset
/// [LineIndex::position]: super::LineIndex::position
pub fn parse(source: &str, mode: Mode) -> Document<'_> {
    let (tokens, diagnostics) = tokenize(source);
    let mut parser = Parser {
        lexical_errors: diagnostics.len(),
        document: Document {
            source,
            mode,
            nodes: Vec::new(),
            diagnostics,
            tokens,
        },
        significant: Vec::new(),
        cursor: 0,
    };
    parser.prepare();
    if parser.peek().is_some() {
        parser.value(None, 0);
        if let Some(token) = parser.peek() {
            parser.report(
                token.range.start..source.len(),
                "Unexpected content after the root value",
            );
        }
    } else {
        parser.report(source.len()..source.len(), "Expected a root value");
    }
    parser
        .document
        .diagnostics
        .sort_by_key(|diagnostic| diagnostic.range.start);
    parser.document
}

struct Parser<'s> {
    document: Document<'s>,
    lexical_errors: usize,
    significant: Vec<usize>,
    cursor: usize,
}

impl<'s> Parser<'s> {
    fn prepare(&mut self) {
        for index in 0..self.document.tokens.len() {
            let token = &self.document.tokens[index];
            let range = token.range.clone();
            match token.kind {
                Kind::Whitespace if self.document.mode != Mode::Json5 => {
                    let text = &self.document.source[range.clone()];
                    let text = if range.start == 0 {
                        text.strip_prefix('\u{feff}').unwrap_or(text)
                    } else {
                        text
                    };
                    if !text
                        .bytes()
                        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
                    {
                        self.report(range, "JSON5 whitespace is not allowed in this mode");
                    }
                }
                Kind::Whitespace => {}
                Kind::LineComment | Kind::BlockComment => {
                    if self.document.mode == Mode::Json {
                        self.report(range, "Comments are not allowed in JSON");
                    }
                }
                _ => self.significant.push(index),
            }
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.significant
            .get(self.cursor)
            .map(|&index| &self.document.tokens[index])
    }

    fn kind(&self) -> Option<Kind> {
        self.peek().map(|token| token.kind)
    }

    fn offset(&self) -> usize {
        self.peek()
            .map_or(self.document.source.len(), |token| token.range.start)
    }

    fn take(&mut self) -> Token {
        let token = self.peek().unwrap().clone();
        self.cursor += 1;
        token
    }

    fn report(&mut self, range: Range<usize>, message: &str) {
        self.document.diagnostics.push(Diagnostic {
            range,
            severity: Severity::Error,
            message: message.into(),
            keyword: None,
            schema_path: None,
        });
    }

    fn lexical_error(&self, range: &Range<usize>) -> bool {
        self.document.diagnostics[..self.lexical_errors]
            .binary_search_by_key(&range.start, |diagnostic| diagnostic.range.start)
            .is_ok()
    }

    fn push(&mut self, parent: Option<usize>, range: Range<usize>, data: Data<'s>) -> usize {
        let id = self.document.nodes.len();
        self.document.nodes.push(Entry {
            parent,
            range,
            data,
            closed: false,
        });
        id
    }

    fn value(&mut self, parent: Option<usize>, depth: usize) -> usize {
        let Some(token) = self.peek() else {
            return self.missing(parent);
        };
        let range = token.range.clone();
        let kind = token.kind;
        if matches!(kind, Kind::LBrace | Kind::LBracket) {
            if depth >= MAX_NESTING {
                let end = self.skip_container();
                let range = range.start..end;
                self.report(range.clone(), "Container nesting limit exceeded");
                return self.push(parent, range, Data::Error);
            }
            self.take();
            let id = self.push(parent, range, Data::Error);
            let data = if kind == Kind::LBrace {
                Data::Object(self.object(id, depth + 1))
            } else {
                Data::Array(self.array(id, depth + 1))
            };
            let close = if kind == Kind::LBrace {
                Kind::RBrace
            } else {
                Kind::RBracket
            };
            let closed = self.kind() == Some(close);
            let end = if closed {
                self.take().range.end
            } else {
                let offset = self.offset();
                self.report(
                    offset..offset,
                    if kind == Kind::LBrace {
                        "Expected '}'"
                    } else {
                        "Expected ']'"
                    },
                );
                offset
            };
            let entry = &mut self.document.nodes[id];
            entry.range.end = end;
            entry.data = data;
            entry.closed = closed;
            return id;
        }
        let text = &self.document.source[range.clone()];
        let data = match kind {
            Kind::String => {
                let decoded = decode_string(text, self.document.mode == Mode::Json5);
                if self.document.mode != Mode::Json5
                    && !decoded.strict
                    && !self.lexical_error(&range)
                {
                    self.report(range.clone(), "Invalid JSON string");
                }
                match decoded.text.filter(|_| decoded.closed) {
                    Some(value) => Data::String(value),
                    None => Data::Error,
                }
            }
            Kind::Number if self.lexical_error(&range) => Data::Error,
            Kind::Number => {
                let number = number(text);
                if self.document.mode != Mode::Json5 && !is_json_number(text, number) {
                    self.report(range.clone(), "Invalid JSON number");
                }
                Data::Number(number)
            }
            Kind::True => Data::Bool(true),
            Kind::False => Data::Bool(false),
            Kind::Null => Data::Null,
            Kind::Comma | Kind::RBrace | Kind::RBracket if parent.is_some() => {
                return self.missing(parent);
            }
            Kind::Comma | Kind::RBrace | Kind::RBracket => {
                self.report(range.clone(), "Expected a JSON value");
                Data::Error
            }
            _ => return self.unexpected(parent, "Expected a JSON value"),
        };
        self.take();
        self.push(parent, range, data)
    }

    fn object(&mut self, parent: usize, depth: usize) -> Vec<Member<'s>> {
        let mut members = Vec::new();
        let mut keys = HashSet::new();
        while !self.at_container_end() {
            let key_token = self.peek().unwrap().clone();
            if !self.at_key() {
                if key_token.kind == Kind::Comma {
                    self.report(key_token.range.clone(), "Expected a property name");
                    self.take();
                } else {
                    self.unexpected(Some(parent), "Expected a property name");
                    self.separator(Kind::RBrace);
                }
                members.push(Member::Error);
                continue;
            }
            self.take();
            let range = key_token.range;
            let raw = &self.document.source[range.clone()];
            let (key, valid_key) = if key_token.kind == Kind::String {
                let decoded = decode_string(raw, self.document.mode == Mode::Json5);
                if self.document.mode != Mode::Json5
                    && !decoded.strict
                    && !self.lexical_error(&range)
                {
                    self.report(range.clone(), "Invalid JSON property name");
                }
                let valid = decoded.text.is_some() || !decoded.closed;
                (decoded.text.unwrap_or(Cow::Borrowed(raw)), valid)
            } else {
                if self.document.mode != Mode::Json5 {
                    self.report(
                        range.clone(),
                        "Property names must be double-quoted in this mode",
                    );
                }
                (
                    decode_identifier(raw).unwrap_or(Cow::Borrowed(raw)),
                    !self.lexical_error(&range),
                )
            };
            if valid_key && !keys.insert(key.clone()) {
                self.document.diagnostics.push(Diagnostic {
                    range: range.clone(),
                    severity: Severity::Warning,
                    message: format!("Duplicate property {key:?}"),
                    keyword: None,
                    schema_path: None,
                });
            }
            let missing_colon = self.kind() != Some(Kind::Colon);
            if missing_colon {
                let offset = self.offset();
                self.report(offset..offset, "Expected ':' after the property name");
            } else {
                self.take();
            }
            let value = if missing_colon
                && self.at_key()
                && self
                    .significant
                    .get(self.cursor + 1)
                    .is_some_and(|&index| self.document.tokens[index].kind == Kind::Colon)
            {
                self.missing(Some(parent))
            } else {
                self.value(Some(parent), depth)
            };
            if !valid_key {
                // Retain the value in the arena for node_at, but do not expose an invalid key.
                members.push(Member::Error);
            } else {
                members.push(Member::Property {
                    key,
                    key_range: range,
                    value,
                });
            }
            self.separator(Kind::RBrace);
        }
        members
    }

    fn array(&mut self, parent: usize, depth: usize) -> Vec<usize> {
        let mut items = Vec::new();
        while !self.at_container_end() {
            items.push(self.value(Some(parent), depth));
            self.separator(Kind::RBracket);
        }
        items
    }

    fn at_key(&self) -> bool {
        let Some(token) = self.peek() else {
            return false;
        };
        match token.kind {
            Kind::String | Kind::Identifier | Kind::True | Kind::False | Kind::Null => true,
            Kind::Number => matches!(
                &self.document.source[token.range.clone()],
                "Infinity" | "NaN"
            ),
            _ => false,
        }
    }

    fn at_container_end(&self) -> bool {
        matches!(self.kind(), None | Some(Kind::RBrace | Kind::RBracket))
    }

    fn separator(&mut self, close: Kind) {
        if self.kind() == Some(Kind::Comma) {
            let comma = self.take();
            if self.kind() == Some(close) && self.document.mode == Mode::Json {
                self.report(comma.range, "Trailing commas are not allowed in JSON");
            }
        } else if !self.at_container_end() {
            let offset = self.offset();
            self.report(offset..offset, "Expected ',' between entries");
        }
    }

    fn missing(&mut self, parent: Option<usize>) -> usize {
        let offset = self.offset();
        self.report(offset..offset, "Expected a value");
        self.push(parent, offset..offset, Data::Missing)
    }

    fn unexpected(&mut self, parent: Option<usize>, message: &str) -> usize {
        let first = self.take();
        let start = first.range.start;
        let mut end = first.range.end;
        while !self.at_container_end() && self.kind() != Some(Kind::Comma) {
            end = self.take().range.end;
        }
        let range = start..end;
        if end != first.range.end || !self.lexical_error(&range) {
            self.report(range.clone(), message);
        }
        self.push(parent, range, Data::Error)
    }

    fn skip_container(&mut self) -> usize {
        let mut nesting = 0;
        while self.peek().is_some() {
            let token = self.take();
            match token.kind {
                Kind::LBrace | Kind::LBracket => nesting += 1,
                Kind::RBrace | Kind::RBracket => {
                    nesting -= 1;
                    if nesting == 0 {
                        return token.range.end;
                    }
                }
                _ => {}
            }
        }
        self.document.source.len()
    }
}

struct Decoded<'s> {
    text: Option<Cow<'s, str>>,
    strict: bool,
    closed: bool,
}

fn decode_string(raw: &str, allow_lone_surrogates: bool) -> Decoded<'_> {
    let (_, closed, valid) = scan_string(raw);
    let body = &raw[1..raw.len() - usize::from(closed)];
    let mut strict = raw.starts_with('"');
    if !valid && closed {
        return Decoded {
            text: None,
            strict: false,
            closed,
        };
    }
    if !body.contains('\\') {
        strict &= !body.bytes().any(|byte| byte < 0x20);
        return Decoded {
            text: Some(Cow::Borrowed(body)),
            strict,
            closed,
        };
    }
    let mut decoded = String::new();
    let mut rest = body;
    while let Some(slash) = rest.find('\\') {
        let plain = &rest[..slash];
        strict &= !plain.bytes().any(|byte| byte < 0x20);
        decoded.push_str(plain);
        rest = &rest[slash + 1..];
        strict &= rest.starts_with(['"', '\\', '/', 'b', 'f', 'n', 'r', 't', 'u']);
        let escape = read_escape(rest);
        rest = &rest[escape.len..];
        let code = match escape.value {
            Ok(Some(code)) => code,
            Ok(None) => continue,
            Err(()) if !closed => break,
            Err(()) => {
                return Decoded {
                    text: None,
                    strict: false,
                    closed,
                };
            }
        };
        let scalar = decode_scalar(code, &mut rest);
        strict &= scalar.is_some();
        match scalar {
            Some(character) => decoded.push(character),
            None if allow_lone_surrogates || !closed => decoded.push(char::REPLACEMENT_CHARACTER),
            None => {
                return Decoded {
                    text: None,
                    strict: false,
                    closed,
                };
            }
        }
    }
    strict &= !rest.bytes().any(|byte| byte < 0x20);
    decoded.push_str(rest);
    Decoded {
        text: Some(Cow::Owned(decoded)),
        strict,
        closed,
    }
}

fn decode_scalar(code: u32, rest: &mut &str) -> Option<char> {
    if let Some(character) = char::from_u32(code) {
        return Some(character);
    }
    if !(0xd800..=0xdbff).contains(&code) {
        return None;
    }
    let (_, low) = hex_digits(rest.strip_prefix("\\u")?, 4);
    let low = u32::from(low?);
    if !(0xdc00..=0xdfff).contains(&low) {
        return None;
    }
    *rest = &rest[6..];
    char::from_u32(0x10000 + ((code - 0xd800) << 10) + low - 0xdc00)
}

fn decode_identifier(raw: &str) -> Option<Cow<'_, str>> {
    if !raw.contains('\\') {
        return Some(Cow::Borrowed(raw));
    }
    let mut decoded = String::new();
    let mut rest = raw;
    while let Some(slash) = rest.find("\\u") {
        decoded.push_str(&rest[..slash]);
        let (_, code) = hex_digits(&rest[slash + 2..], 4);
        decoded.push(char::from_u32(code?.into())?);
        rest = &rest[slash + 6..];
    }
    decoded.push_str(rest);
    Some(Cow::Owned(decoded))
}

fn number(raw: &str) -> f64 {
    let unsigned = raw.trim_start_matches(['+', '-']);
    let magnitude = match unsigned {
        "Infinity" => f64::INFINITY,
        "NaN" => f64::NAN,
        _ => {
            if let Some(hex) = unsigned
                .strip_prefix("0x")
                .or_else(|| unsigned.strip_prefix("0X"))
            {
                hex.chars().fold(0.0, |value, digit| {
                    value * 16.0 + f64::from(digit.to_digit(16).unwrap())
                })
            } else {
                unsigned
                    .parse::<f64>()
                    .expect("lexer checked the number syntax")
            }
        }
    };
    if raw.starts_with('-') {
        -magnitude
    } else {
        magnitude
    }
}

fn is_json_number(raw: &str, value: f64) -> bool {
    let unsigned = raw.strip_prefix('-').unwrap_or(raw);
    value.is_finite()
        && unsigned.starts_with(|c: char| c.is_ascii_digit())
        && unsigned
            .split_once('.')
            .is_none_or(|(_, fraction)| fraction.starts_with(|c: char| c.is_ascii_digit()))
        && !unsigned.starts_with("0x")
        && !unsigned.starts_with("0X")
}
