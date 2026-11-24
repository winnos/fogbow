use crate::language::{CSS, Code, JS, Language, SCSS};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Line,
    Block,
    CBlock,
}

pub(crate) struct Comment {
    pub start: usize,
    pub body: Range<usize>,
    pub kind: Kind,
}

pub(crate) fn comments(source: &str, language: Language, mut emit: impl FnMut(Comment)) {
    match language {
        Language::Code(dialect) => code(source, 0, dialect, &mut emit),
        Language::Markdown => {
            let mut position = 0;
            while let Some(start) = source[position..].find("<!--") {
                position = block(source, position + start, 4, "-->", Kind::Block, &mut emit);
            }
        }
        Language::Container => container(source, &mut emit),
    }
}

enum Frame {
    Template,
    Interpolation(usize),
}

fn code(source: &str, start: usize, dialect: Code, emit: &mut impl FnMut(Comment)) {
    let bytes = source.as_bytes();
    let mut position = start;
    let mut frames = Vec::new();
    while let Some(&byte) = bytes.get(position) {
        if matches!(frames.last(), Some(Frame::Template)) {
            match byte {
                b'\\' => position += 2,
                b'`' => {
                    frames.pop();
                    position += 1;
                }
                b'$' if bytes.get(position + 1) == Some(&b'{') => {
                    frames.push(Frame::Interpolation(1));
                    position += 2;
                }
                _ => position += 1,
            }
        } else if dialect.quotes.contains(&byte) {
            position = quoted_end(bytes, position, dialect.templates);
        } else if dialect.templates && byte == b'`' {
            frames.push(Frame::Template);
            position += 1;
        } else if let Some(marker) = dialect
            .line_comment
            .filter(|marker| bytes[position..].starts_with(marker.as_bytes()))
        {
            let body_start = position + marker.len();
            let end = source[body_start..]
                .find('\n')
                .map_or(source.len(), |newline| body_start + newline);
            emit(Comment {
                start: position,
                body: body_start..end,
                kind: Kind::Line,
            });
            position = end;
        } else if dialect.block_comments && bytes[position..].starts_with(b"/*") {
            position = block(source, position, 2, "*/", Kind::CBlock, emit);
        } else {
            if let Some(Frame::Interpolation(depth)) = frames.last_mut() {
                match byte {
                    b'{' => *depth += 1,
                    b'}' => {
                        *depth -= 1;
                        if *depth == 0 {
                            frames.pop();
                        }
                    }
                    _ => {}
                }
            }
            position += 1;
        }
    }
}

fn quoted_end(bytes: &[u8], start: usize, single_line: bool) -> usize {
    let quote = bytes[start];
    let mut position = start + 1;
    while let Some(&byte) = bytes.get(position) {
        match byte {
            b'\\' if bytes[position..].starts_with(b"\\\r\n") => position += 3,
            b'\\' => position += 2,
            byte if byte == quote => return position + 1,
            b'\n' | b'\r' if single_line => return position,
            _ => position += 1,
        }
    }
    bytes.len()
}

fn block(
    source: &str,
    start: usize,
    marker_len: usize,
    close: &str,
    kind: Kind,
    emit: &mut impl FnMut(Comment),
) -> usize {
    let body_start = start + marker_len;
    let end = source[body_start..].find(close).map(|end| body_start + end);
    emit(Comment {
        start,
        body: body_start..end.unwrap_or(source.len()),
        kind,
    });
    end.map_or(source.len(), |end| end + close.len())
}

fn container(source: &str, emit: &mut impl FnMut(Comment)) {
    let mut position = 0;
    while let Some(start) = source[position..].find('<') {
        let start = position + start;
        let head = &source[start + 1..];
        position = start + 1;
        if head.starts_with("!--") {
            position = block(source, start, 4, "-->", Kind::Block, emit);
            continue;
        }
        let (name, attrs) = tag_head(head.strip_prefix('/').unwrap_or(head));
        if !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
            continue;
        }
        let Some(end) = tag_end(attrs) else {
            continue;
        };
        position = source.len() - attrs.len() + end + 1;
        let attrs = &attrs[..end];
        if head.starts_with('/') || attrs.trim_ascii_end().ends_with('/') {
            continue;
        }
        let dialect = if name.eq_ignore_ascii_case("script") {
            JS
        } else if name.eq_ignore_ascii_case("style") {
            style_dialect(attrs)
        } else {
            continue;
        };
        let tail = &source[position..];
        let close = tail.match_indices("</").find_map(|(offset, _)| {
            let (closing, rest) = tag_head(&tail[offset + 2..]);
            (closing.eq_ignore_ascii_case(name) && rest.trim_ascii_start().starts_with('>'))
                .then_some(position + offset)
        });
        let end = close.unwrap_or(source.len());
        code(&source[..end], position, dialect, emit);
        position = end;
    }
}

fn tag_head(head: &str) -> (&str, &str) {
    let end = head
        .find(|character: char| {
            character.is_ascii_whitespace() || matches!(character, '/' | '<' | '>')
        })
        .unwrap_or(head.len());
    head.split_at(end)
}

fn tag_end(attrs: &str) -> Option<usize> {
    let bytes = attrs.as_bytes();
    let mut position = 0;
    while let Some(&byte) = bytes.get(position) {
        position = match byte {
            b'>' => return Some(position),
            b'<' => return None,
            b'"' | b'\'' => markup_quote_end(bytes, position)?,
            _ => position + 1,
        };
    }
    None
}

fn markup_quote_end(bytes: &[u8], start: usize) -> Option<usize> {
    bytes[start + 1..]
        .iter()
        .position(|&byte| byte == bytes[start])
        .map(|end| start + end + 2)
}

fn style_dialect(mut attrs: &str) -> Code {
    while !attrs.is_empty() {
        attrs = attrs.trim_ascii_start();
        let name_end = attrs
            .find(|character: char| character.is_ascii_whitespace() || character == '=')
            .unwrap_or(attrs.len());
        let (name, rest) = attrs.split_at(name_end);
        attrs = rest.trim_ascii_start();
        let Some(value) = attrs.strip_prefix('=') else {
            continue;
        };
        let value = value.trim_ascii_start();
        let (value, rest) = match value.as_bytes().first() {
            Some(b'"' | b'\'') => {
                let Some(end) = markup_quote_end(value.as_bytes(), 0) else {
                    return CSS;
                };
                let (quoted, rest) = value.split_at(end);
                (&quoted[1..quoted.len() - 1], rest)
            }
            _ => value.split_at(
                value
                    .find(|character: char| character.is_ascii_whitespace())
                    .unwrap_or(value.len()),
            ),
        };
        if name.eq_ignore_ascii_case("lang") {
            return if value.eq_ignore_ascii_case("scss") || value.eq_ignore_ascii_case("less") {
                SCSS
            } else {
                CSS
            };
        }
        attrs = rest;
    }
    CSS
}
