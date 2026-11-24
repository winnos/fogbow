use std::collections::HashMap;
use std::ops::Range;

use crate::{Class, ClassMode, Dialect, Location};

pub(crate) fn classes(text: &str, _dialect: Dialect) -> Vec<Class> {
    let lines: Vec<_> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(index, _)| index + 1))
        .collect();
    let mut classes: Vec<Class> = Vec::new();
    let mut by_name: HashMap<(String, ClassMode), usize> = HashMap::new();
    let mut blocks = Vec::new();
    let mut prelude = Vec::new();
    let mut parentheses = 0usize;
    let mut lexer = Lexer::new(text);
    while let Some(token) = lexer.next() {
        match token.kind {
            Kind::Punct('(') => parentheses += 1,
            Kind::Punct(')') => parentheses = parentheses.saturating_sub(1),
            Kind::Punct('{') if parentheses == 0 => {
                let scanned = if blocks.last() == Some(&false) {
                    false
                } else if let Some(name) = at_rule(&prelude) {
                    matches!(
                        name,
                        "media" | "supports" | "container" | "layer" | "document"
                    )
                } else {
                    for (name, mode, range) in selector_classes(&prelude) {
                        let line = lines.partition_point(|&start| start <= range.start) - 1;
                        let location = Location {
                            column: range.start - lines[line],
                            range,
                            line,
                        };
                        let index = *by_name.entry((name.to_owned(), mode)).or_insert_with(|| {
                            let index = classes.len();
                            classes.push(Class {
                                name: name.to_owned(),
                                mode,
                                locations: Vec::new(),
                            });
                            index
                        });
                        classes[index].locations.push(location);
                    }
                    true
                };
                blocks.push(scanned);
                prelude.clear();
                continue;
            }
            Kind::Punct('}') if parentheses == 0 => {
                blocks.pop();
                prelude.clear();
                continue;
            }
            Kind::Punct(';') if parentheses == 0 => {
                prelude.clear();
                continue;
            }
            _ => {}
        }
        prelude.push(token);
    }
    classes
}

fn at_rule(tokens: &[Token]) -> Option<&str> {
    let first = tokens.iter().position(|token| token.kind != Kind::Space)?;
    match tokens.get(first..first + 2)? {
        [at, name] if at.kind == Kind::Punct('@') && at.range.end == name.range.start => {
            name.ident()
        }
        _ => None,
    }
}

fn selector_classes(tokens: &[Token]) -> Vec<(&str, ClassMode, Range<usize>)> {
    let mut classes = Vec::new();
    let mut scopes = vec![Some((ClassMode::Local, ClassMode::Local))];
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            Kind::Punct('(') => {
                let scope = scopes.last().copied().flatten().and_then(|(_, mode)| {
                    let colon = index.checked_sub(2)?;
                    let name = pseudo_name(tokens, colon)?;
                    if tokens[index - 1].range.end != token.range.start {
                        return None;
                    }
                    let mode = match name {
                        "not" | "is" | "where" | "has" => mode,
                        name => scope_mode(name)?,
                    };
                    Some((mode, mode))
                });
                scopes.push(scope);
            }
            Kind::Punct(')') if scopes.len() > 1 => {
                scopes.pop();
            }
            _ => {
                let Some(Some((initial, mode))) = scopes.last_mut() else {
                    continue;
                };
                match token.kind {
                    Kind::Punct(',') => *mode = *initial,
                    Kind::Punct(':') => {
                        if let Some(new_mode) = pseudo_name(tokens, index).and_then(scope_mode)
                            && !tokens.get(index + 2).is_some_and(|next| {
                                next.kind == Kind::Punct('(')
                                    && tokens[index + 1].range.end == next.range.start
                            })
                        {
                            *mode = new_mode;
                        }
                    }
                    Kind::Punct('.') => {
                        if let Some(name) = tokens.get(index + 1)
                            && token.range.end == name.range.start
                            && let Some(decoded) = name.ident()
                        {
                            classes.push((decoded, *mode, token.range.start..name.range.end));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    classes
}

fn pseudo_name(tokens: &[Token], colon: usize) -> Option<&str> {
    let [prefix, name] = tokens.get(colon..colon + 2)? else {
        return None;
    };
    if prefix.kind != Kind::Punct(':') || prefix.range.end != name.range.start {
        return None;
    }
    name.ident()
}

fn scope_mode(name: &str) -> Option<ClassMode> {
    match name {
        "global" => Some(ClassMode::Global),
        "local" => Some(ClassMode::Local),
        _ => None,
    }
}

#[derive(PartialEq)]
enum Kind {
    Ident(String),
    Punct(char),
    Space,
    Opaque,
}

struct Token {
    kind: Kind,
    range: Range<usize>,
}

impl Token {
    fn ident(&self) -> Option<&str> {
        match &self.kind {
            Kind::Ident(name) => Some(name),
            _ => None,
        }
    }
}

struct Lexer<'a> {
    text: &'a str,
    offset: usize,
}

impl<'a> Lexer<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            offset: if text.starts_with('\u{feff}') {
                '\u{feff}'.len_utf8()
            } else {
                0
            },
        }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.offset..]
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.rest().chars().next()?;
        self.offset += ch.len_utf8();
        Some(ch)
    }

    fn next(&mut self) -> Option<Token> {
        let start = self.offset;
        let rest = self.rest();
        let ch = self.bump()?;
        let kind = if let Some(comment) = rest.strip_prefix("/*") {
            self.offset = start + 2 + comment.find("*/").map_or(comment.len(), |end| end + 2);
            Kind::Space
        } else if css_space(ch) {
            Kind::Space
        } else if matches!(ch, '\'' | '"') {
            self.quoted(ch);
            Kind::Opaque
        } else if ch == '[' {
            self.group(']');
            Kind::Opaque
        } else if starts_ident(rest) {
            self.offset = start;
            let name = self.ident();
            if name.eq_ignore_ascii_case("url") && self.rest().starts_with('(') {
                self.bump();
                self.group(')');
                Kind::Opaque
            } else {
                Kind::Ident(name)
            }
        } else {
            Kind::Punct(ch)
        };
        Some(Token {
            kind,
            range: start..self.offset,
        })
    }

    fn quoted(&mut self, quote: char) {
        while let Some(ch) = self.rest().chars().next() {
            match ch {
                '\n' | '\r' | '\x0c' => break,
                '\\' => {
                    self.bump();
                    if self.bump() == Some('\r') && self.rest().starts_with('\n') {
                        self.bump();
                    }
                }
                ch => {
                    self.bump();
                    if ch == quote {
                        break;
                    }
                }
            }
        }
    }

    fn group(&mut self, end: char) {
        while let Some(ch) = self.bump() {
            match ch {
                ch if ch == end => break,
                '\'' | '"' => self.quoted(ch),
                '\\' => {
                    self.bump();
                }
                '/' if self.rest().starts_with('*') => {
                    let comment = &self.rest()[1..];
                    self.offset += 1 + comment.find("*/").map_or(comment.len(), |end| end + 2);
                }
                _ => {}
            }
        }
    }

    fn ident(&mut self) -> String {
        let mut name = String::new();
        while let Some(ch) = self.rest().chars().next() {
            if ch == '\\' && valid_escape(self.rest()) {
                self.bump();
                name.push(self.escape());
            } else if name_start(ch) || ch == '-' || ch.is_ascii_digit() {
                name.push(ch);
                self.bump();
            } else {
                break;
            }
        }
        name
    }

    fn escape(&mut self) -> char {
        let mut value = 0;
        let mut digits = 0;
        while digits < 6 {
            let Some(digit) = self.rest().chars().next().and_then(|ch| ch.to_digit(16)) else {
                break;
            };
            self.bump();
            value = value * 16 + digit;
            digits += 1;
        }
        if digits == 0 {
            return self.bump().unwrap_or('\u{fffd}');
        }
        if self.rest().starts_with(css_space)
            && self.bump() == Some('\r')
            && self.rest().starts_with('\n')
        {
            self.bump();
        }
        char::from_u32(value)
            .filter(|&ch| ch != '\0')
            .unwrap_or('\u{fffd}')
    }
}

fn css_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

fn name_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || !ch.is_ascii()
}

fn valid_escape(text: &str) -> bool {
    text.starts_with('\\')
        && text[1..]
            .chars()
            .next()
            .is_some_and(|ch| !matches!(ch, '\n' | '\r' | '\x0c'))
}

fn starts_ident(text: &str) -> bool {
    let name = text.strip_prefix('-').unwrap_or(text);
    valid_escape(name)
        || name
            .chars()
            .next()
            .is_some_and(|ch| name_start(ch) || ch == '-')
}
