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
            b'/' if rest.starts_with(b"/*") => block_comment(rest),
            b'\'' | b'"' | b'`' | b'['
                if matches!(byte, b'\'' | b'"') || dialect == Dialect::Sqlite =>
            {
                has_sql = true;
                body.token(dialect, &[]);
                quoted(rest, if byte == b'[' { b']' } else { byte })
            }
            _ if byte.is_ascii_whitespace() => 1,
            _ if word_byte(byte) => {
                let len = rest.iter().take_while(|&&byte| word_byte(byte)).count();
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

fn block_comment(rest: &[u8]) -> usize {
    rest[2..]
        .windows(2)
        .position(|pair| pair == b"*/")
        .map_or(rest.len(), |pos| pos + 4)
}

fn quoted(rest: &[u8], close: u8) -> usize {
    let mut pos = 1;
    while let Some(&byte) = rest.get(pos) {
        pos += 1;
        if byte == close {
            if close == b']' || rest.get(pos) != Some(&close) {
                break;
            }
            pos += 1;
        }
    }
    pos
}

fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii()
}

#[derive(Clone, Copy)]
enum Body {
    Start,
    Create,
    Temporary,
    Trigger,
    Open(usize),
    Plain,
}

impl Body {
    fn token(&mut self, dialect: Dialect, word: &[u8]) {
        if dialect != Dialect::Sqlite {
            return;
        }
        let is = |keyword: &[u8]| word.eq_ignore_ascii_case(keyword);
        *self = match *self {
            Self::Start if is(b"CREATE") => Self::Create,
            Self::Create if is(b"TEMP") || is(b"TEMPORARY") => Self::Temporary,
            Self::Create | Self::Temporary if is(b"TRIGGER") => Self::Trigger,
            Self::Trigger if is(b"BEGIN") => Self::Open(0),
            Self::Trigger => Self::Trigger,
            Self::Open(depth) if is(b"CASE") => Self::Open(depth + 1),
            Self::Open(0) if is(b"END") => Self::Plain,
            Self::Open(depth) if is(b"END") => Self::Open(depth - 1),
            Self::Open(depth) => Self::Open(depth),
            _ => Self::Plain,
        };
    }
}
