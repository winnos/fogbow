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
    while let Some(&byte) = bytes.get(pos) {
        let rest = &bytes[pos..];
        pos += match byte {
            b';' if !matches!(body, Body::Open(_)) => {
                if has_sql {
                    emit(&mut statements, input, start, pos + 1);
                }
                start = pos + 1;
                has_sql = false;
                body = Body::Start;
                1
            }
            b'-' if rest.starts_with(b"--") => line_comment(rest),
            b'/' if rest.starts_with(b"/*") => block_comment(rest, dialect == Dialect::Postgres),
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
                if matches!(byte, b'\'' | b'"') || dialect == Dialect::Sqlite =>
            {
                has_sql = true;
                body.token(dialect, &[]);
                quoted(rest, if byte == b'[' { b']' } else { byte }, false)
            }
            _ if byte.is_ascii_whitespace() => 1,
            _ if word_byte(byte) => {
                let postgres_identifier = dialect == Dialect::Postgres && !byte.is_ascii_digit();
                let len = rest
                    .iter()
                    .take_while(|&&byte| word_byte(byte) || (postgres_identifier && byte == b'$'))
                    .count();
                has_sql = true;
                body.token(dialect, &rest[..len]);
                len
            }
            _ => {
                has_sql = true;
                body.token(dialect, &[]);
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

fn line_comment(rest: &[u8]) -> usize {
    rest.iter()
        .position(|&byte| byte == b'\n')
        .unwrap_or(rest.len())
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

#[derive(Clone, Copy)]
enum Body {
    Start,
    Create,
    Or,
    Temporary,
    Trigger,
    Routine,
    Begin,
    Open(usize),
    Plain,
}

impl Body {
    fn token(&mut self, dialect: Dialect, word: &[u8]) {
        let is = |keyword: &[u8]| word.eq_ignore_ascii_case(keyword);
        *self = match (dialect, *self) {
            (_, Self::Start) if is(b"CREATE") => Self::Create,
            (Dialect::Sqlite, Self::Create) if is(b"TEMP") || is(b"TEMPORARY") => Self::Temporary,
            (Dialect::Sqlite, Self::Create | Self::Temporary) if is(b"TRIGGER") => Self::Trigger,
            (Dialect::Postgres, Self::Create) if is(b"OR") => Self::Or,
            (Dialect::Postgres, Self::Or) if is(b"REPLACE") => Self::Create,
            (Dialect::Postgres, Self::Create) if is(b"FUNCTION") || is(b"PROCEDURE") => {
                Self::Routine
            }
            (Dialect::Postgres, Self::Routine | Self::Begin) if is(b"BEGIN") => Self::Begin,
            (Dialect::Postgres, Self::Begin) if is(b"ATOMIC") => Self::Open(0),
            (Dialect::Postgres, Self::Routine | Self::Begin) => Self::Routine,
            (_, Self::Trigger) if is(b"BEGIN") => Self::Open(0),
            (_, Self::Trigger) => Self::Trigger,
            (_, Self::Open(depth)) if is(b"CASE") => Self::Open(depth + 1),
            (_, Self::Open(0)) if is(b"END") => Self::Plain,
            (_, Self::Open(depth)) if is(b"END") => Self::Open(depth - 1),
            (_, Self::Open(depth)) => Self::Open(depth),
            _ => Self::Plain,
        };
    }
}
