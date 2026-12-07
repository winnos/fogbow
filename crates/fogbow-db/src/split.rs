use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dialect {
    Sqlite,
    Postgres,
    Mysql,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Statement<'a> {
    pub text: &'a str,
    pub span: Range<usize>,
}

/// Split a script into SQL statements with byte ranges into the original input.
/// Leave malformed or incomplete SQL for the database to diagnose.
pub fn split(input: &str, dialect: Dialect) -> Vec<Statement<'_>> {
    let bytes = input.as_bytes();
    let mut statements = Vec::new();
    let mut start = 0;
    let mut pos = 0;
    let mut has_sql = false;
    let mut body = Body::Start;
    let mut delimiter: &[u8] = b";";
    let mysql = dialect == Dialect::Mysql;
    while let Some(&byte) = bytes.get(pos) {
        let rest = &bytes[pos..];
        if mysql
            && !has_sql
            && matches!(byte, b'd' | b'D')
            && let Some((next, len)) = delimiter_directive(bytes, pos)
        {
            delimiter = next;
            pos += len;
            start = pos;
            continue;
        }
        if rest.starts_with(delimiter) {
            if !body.consume_inner_separator() {
                if has_sql {
                    let end = if delimiter == b";" { pos + 1 } else { pos };
                    emit(&mut statements, input, start, end);
                }
                start = pos + delimiter.len();
                has_sql = false;
                body = Body::Start;
            }
            pos += delimiter.len();
            continue;
        }
        pos += match byte {
            b'-' if rest.starts_with(b"--")
                && (!mysql || rest.get(2).is_some_and(u8::is_ascii_whitespace)) =>
            {
                line_comment(rest, dialect)
            }
            b'#' if mysql => line_comment(rest, dialect),
            b'/' if rest.starts_with(b"/*") => {
                if mysql && (rest.starts_with(b"/*!") || rest.starts_with(b"/*M!")) {
                    has_sql = true;
                }
                block_comment(rest, dialect == Dialect::Postgres)
            }
            b'e' | b'E' if dialect == Dialect::Postgres && rest.get(1) == Some(&b'\'') => {
                has_sql = true;
                body.token(dialect, &[]);
                1 + quoted(&rest[1..], b'\'', true)
            }
            b'$' if dialect == Dialect::Postgres => {
                has_sql = true;
                body.token(dialect, &[]);
                dollar_quote(rest).unwrap_or(1)
            }
            b'\'' | b'"' | b'`' | b'['
                if matches!(byte, b'\'' | b'"')
                    || dialect == Dialect::Sqlite
                    || (mysql && byte == b'`') =>
            {
                has_sql = true;
                body.token(dialect, &[]);
                quoted(
                    rest,
                    if byte == b'[' { b']' } else { byte },
                    mysql && byte != b'`',
                )
            }
            _ if byte.is_ascii_whitespace() => 1,
            _ if word_byte(byte) || (mysql && byte == b'$') => {
                let permits_dollar = dialect != Dialect::Postgres || !byte.is_ascii_digit();
                let mut len = 1;
                while let Some(&next) = rest.get(len) {
                    if !(word_byte(next) || (permits_dollar && next == b'$'))
                        || (delimiter != b";" && rest[len..].starts_with(delimiter))
                    {
                        break;
                    }
                    len += 1;
                }
                has_sql = true;
                body.token(dialect, &rest[..len]);
                len
            }
            _ => {
                has_sql = true;
                body.token(dialect, &rest[..1]);
                1
            }
        };
    }
    if has_sql {
        emit(&mut statements, input, start, input.len());
    }
    statements
}

fn emit<'a>(statements: &mut Vec<Statement<'a>>, input: &'a str, start: usize, end: usize) {
    let trimmed = input[start..end].trim_start_matches(|c: char| c.is_ascii_whitespace());
    let start = end - trimmed.len();
    let text = trimmed.trim_end_matches(|c: char| c.is_ascii_whitespace());
    statements.push(Statement {
        text,
        span: start..start + text.len(),
    });
}

fn line_comment(rest: &[u8], dialect: Dialect) -> usize {
    rest.iter()
        .position(|&byte| byte == b'\n' || (byte == b'\r' && dialect != Dialect::Sqlite))
        .unwrap_or(rest.len())
}

fn delimiter_directive(bytes: &[u8], pos: usize) -> Option<(&[u8], usize)> {
    let rest = &bytes[pos..];
    if !rest.get(..9)?.eq_ignore_ascii_case(b"DELIMITER") || !rest.get(9)?.is_ascii_whitespace() {
        return None;
    }
    let line_start = bytes[..pos]
        .iter()
        .rposition(|&byte| matches!(byte, b'\r' | b'\n'));
    if !bytes[line_start.map_or(0, |start| start + 1)..pos]
        .iter()
        .all(u8::is_ascii_whitespace)
    {
        return None;
    }
    let len = line_comment(rest, Dialect::Mysql);
    let mut arguments = rest[9..len]
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty());
    let delimiter = arguments.next()?;
    (arguments.next().is_none() && !delimiter.contains(&b'\\')).then_some((delimiter, len))
}

fn block_comment(rest: &[u8], nested: bool) -> usize {
    let mut pos = 2;
    let mut depth = 1;
    while let Some(pair) = rest.get(pos..pos + 2) {
        match pair {
            b"/*" if nested => {
                depth += 1;
                pos += 2;
            }
            b"*/" => {
                depth -= 1;
                pos += 2;
                if depth == 0 {
                    return pos;
                }
            }
            _ => pos += 1,
        }
    }
    rest.len()
}

fn quoted(rest: &[u8], close: u8, backslashes: bool) -> usize {
    let mut pos = 1;
    while let Some(&byte) = rest.get(pos) {
        pos += 1;
        if backslashes && byte == b'\\' {
            pos += usize::from(pos < rest.len());
        } else if byte == close {
            if close == b']' || rest.get(pos) != Some(&close) {
                break;
            }
            pos += 1;
        }
    }
    pos
}

fn dollar_quote(rest: &[u8]) -> Option<usize> {
    let tag = &rest[1..];
    if tag.first()?.is_ascii_digit() {
        return None;
    }
    let tag_end = 1 + tag.iter().take_while(|&&byte| word_byte(byte)).count();
    if rest.get(tag_end) != Some(&b'$') {
        return None;
    }
    let marker = &rest[..=tag_end];
    Some(
        rest[marker.len()..]
            .windows(marker.len())
            .position(|window| window == marker)
            .map_or(rest.len(), |pos| pos + 2 * marker.len()),
    )
}

fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii()
}

/// SQLite tokens outside comments and parentheses. A parenthesized region
/// appears as an opening token so callers can distinguish a nested source.
pub(crate) fn sqlite_top_level_tokens(sql: &str) -> impl Iterator<Item = &str> {
    top_level_tokens(sql, Dialect::Sqlite)
}

pub(crate) fn top_level_tokens(sql: &str, dialect: Dialect) -> impl Iterator<Item = &str> {
    let mut rest = sql.trim_start_matches('\u{feff}');
    let mut depth = 0usize;
    std::iter::from_fn(move || {
        while let Some(&byte) = rest.as_bytes().first() {
            let bytes = rest.as_bytes();
            let (length, skip) = match byte {
                b'-' if bytes.starts_with(b"--")
                    && (dialect != Dialect::Mysql
                        || bytes.get(2).is_some_and(u8::is_ascii_whitespace)) =>
                {
                    (line_comment(bytes, dialect), true)
                }
                b'#' if dialect == Dialect::Mysql => (line_comment(bytes, dialect), true),
                b'/' if bytes.starts_with(b"/*") => {
                    (block_comment(bytes, dialect == Dialect::Postgres), true)
                }
                b'\'' | b'"' | b'`' | b'[' => (
                    quoted(
                        bytes,
                        if byte == b'[' { b']' } else { byte },
                        dialect == Dialect::Mysql && matches!(byte, b'\'' | b'"'),
                    ),
                    false,
                ),
                b'(' => {
                    depth += 1;
                    (1, depth != 1)
                }
                b')' => {
                    depth = depth.saturating_sub(1);
                    (1, true)
                }
                byte if byte.is_ascii_whitespace() => (1, true),
                byte if word_byte(byte) => (
                    bytes
                        .iter()
                        .take_while(|&&byte| word_byte(byte) || byte == b'$')
                        .count(),
                    false,
                ),
                _ => (1, false),
            };
            let (token, remainder) = rest.split_at(length);
            rest = remainder;
            if !skip && (depth == 0 || token == "(") {
                return Some(token);
            }
        }
        None
    })
}

#[derive(Clone, Copy)]
enum Body {
    Start,
    Create,
    Or,
    Temporary,
    Trigger,
    Routine(usize),
    Begin,
    Open { cases: usize, at_boundary: bool },
    Plain,
}

impl Body {
    fn consume_inner_separator(&mut self) -> bool {
        let Self::Open { cases, at_boundary } = self else {
            return false;
        };
        *at_boundary = *cases == 0;
        true
    }

    fn token(&mut self, dialect: Dialect, word: &[u8]) {
        let is = |keyword: &[u8]| word.eq_ignore_ascii_case(keyword);
        let open = |cases| Self::Open {
            cases,
            at_boundary: false,
        };
        *self = match (dialect, *self) {
            (_, Self::Start) if is(b"CREATE") => Self::Create,
            (Dialect::Sqlite, Self::Create) if is(b"TEMP") || is(b"TEMPORARY") => Self::Temporary,
            (Dialect::Sqlite, Self::Create | Self::Temporary) if is(b"TRIGGER") => Self::Trigger,
            (Dialect::Postgres, Self::Create) if is(b"OR") => Self::Or,
            (Dialect::Postgres, Self::Or) if is(b"REPLACE") => Self::Create,
            (Dialect::Postgres, Self::Create) if is(b"FUNCTION") || is(b"PROCEDURE") => {
                Self::Routine(0)
            }
            (Dialect::Postgres, Self::Routine(0) | Self::Begin) if is(b"BEGIN") => Self::Begin,
            (Dialect::Postgres, Self::Begin) if is(b"ATOMIC") => open(0),
            (Dialect::Postgres, Self::Begin) => Self::Routine(usize::from(word == b"(")),
            (Dialect::Postgres, Self::Routine(depth)) if word == b"(" => Self::Routine(depth + 1),
            (Dialect::Postgres, Self::Routine(depth)) if word == b")" => {
                Self::Routine(depth.saturating_sub(1))
            }
            (Dialect::Postgres, Self::Routine(depth)) => Self::Routine(depth),
            (_, Self::Trigger) if is(b"BEGIN") => open(0),
            (_, Self::Trigger) => Self::Trigger,
            (_, Self::Open { cases, .. }) if is(b"CASE") => open(cases + 1),
            (
                _,
                Self::Open {
                    at_boundary: true, ..
                },
            ) if is(b"END") => Self::Plain,
            (_, Self::Open { cases, .. }) if is(b"END") => open(cases.saturating_sub(1)),
            (_, Self::Open { cases, .. }) => open(cases),
            _ => Self::Plain,
        };
    }
}
