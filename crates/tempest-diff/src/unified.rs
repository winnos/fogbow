use std::{fmt, iter::Peekable, slice::SplitInclusive};

use crate::{Hunk, Line, LineKind};

const FILE_PREFIX: &[u8] = b"diff --git ";
pub(crate) const NO_NEWLINE: &[u8] = b"\\ No newline at end of file";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileChange {
    Modified,
    Added,
    Deleted,
    Renamed,
    ModeOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    pub old_path: Option<Vec<u8>>,
    pub new_path: Option<Vec<u8>>,
    pub change: FileChange,
    pub binary: bool,
    pub mode_changed: bool,
    /// The original file header, including git metadata and its line endings.
    pub header: Vec<u8>,
    pub hunks: Vec<Hunk>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    reason: &'static str,
}

impl ParseError {
    fn new(line: usize, reason: &'static str) -> Self {
        Self { line, reason }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unified diff line {}: {}", self.line, self.reason)
    }
}

impl std::error::Error for ParseError {}

type Lines<'a> = Peekable<std::iter::Enumerate<SplitInclusive<'a, u8, fn(&u8) -> bool>>>;

fn is_newline(byte: &u8) -> bool {
    *byte == b'\n'
}

fn without_lf(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\n").unwrap_or(line)
}

/// Parse the byte-oriented, per-file unified diff emitted by git.
pub fn parse_unified(bytes: &[u8]) -> Result<Vec<FileDiff>, ParseError> {
    let mut lines: Lines<'_> = bytes
        .split_inclusive(is_newline as fn(&u8) -> bool)
        .enumerate()
        .peekable();
    let mut files = Vec::new();
    while let Some((index, line)) = lines.next() {
        files.push(parse_file(index + 1, line, &mut lines)?);
    }
    Ok(files)
}

#[derive(Default)]
struct FileMetadata<'a> {
    old: Option<(usize, &'a [u8])>,
    new: Option<(usize, &'a [u8])>,
    rename_from: Option<(usize, &'a [u8])>,
    rename_to: Option<(usize, &'a [u8])>,
    change: Option<FileChange>,
    mode_changed: bool,
    binary: bool,
}

impl<'a> FileMetadata<'a> {
    fn read(&mut self, number: usize, line: &'a [u8]) {
        if let Some(path) = line.strip_prefix(b"--- ") {
            self.old = Some((number, path));
        } else if let Some(path) = line.strip_prefix(b"+++ ") {
            self.new = Some((number, path));
        } else if let Some(path) = line.strip_prefix(b"rename from ") {
            self.rename_from = Some((number, path));
        } else if let Some(path) = line.strip_prefix(b"rename to ") {
            self.rename_to = Some((number, path));
        } else if line.starts_with(b"new file mode ") {
            self.change = Some(FileChange::Added);
        } else if line.starts_with(b"deleted file mode ") {
            self.change = Some(FileChange::Deleted);
        } else if line.starts_with(b"old mode ") || line.starts_with(b"new mode ") {
            self.mode_changed = true;
        } else if line.starts_with(b"Binary files ") || line == b"GIT binary patch" {
            self.binary = true;
        }
    }
}

fn parse_file(number: usize, line: &[u8], lines: &mut Lines<'_>) -> Result<FileDiff, ParseError> {
    let paths = without_lf(line)
        .strip_prefix(FILE_PREFIX)
        .ok_or_else(|| ParseError::new(number, "expected a diff --git header"))?;
    let mut header = line.to_vec();
    let mut metadata = FileMetadata::default();
    while let Some((_, line)) = lines.peek() {
        if line.starts_with(FILE_PREFIX) || line.starts_with(b"@@") {
            break;
        }
        let (index, line) = lines.next().unwrap();
        metadata.read(index + 1, without_lf(line));
        header.extend_from_slice(line);
    }

    let mut hunks = Vec::new();
    while let Some((index, line)) = lines.peek().copied() {
        if line.starts_with(FILE_PREFIX) {
            break;
        }
        if !line.starts_with(b"@@") {
            return Err(ParseError::new(index + 1, "unexpected line after hunk"));
        }
        lines.next();
        hunks.push(parse_hunk(index + 1, line, lines)?);
    }

    let (mut old_path, mut new_path) = if let (Some(old), Some(new)) = (metadata.old, metadata.new)
    {
        (marker_path(old, b"a/")?, marker_path(new, b"b/")?)
    } else if let (Some(old), Some(new)) = (metadata.rename_from, metadata.rename_to) {
        (Some(decoded_path(old)?), Some(decoded_path(new)?))
    } else {
        let path = fallback_path(paths, number)?;
        (Some(path.clone()), Some(path))
    };
    let change = if metadata.change == Some(FileChange::Added) || old_path.is_none() {
        old_path = None;
        FileChange::Added
    } else if metadata.change == Some(FileChange::Deleted) || new_path.is_none() {
        new_path = None;
        FileChange::Deleted
    } else if metadata.rename_from.is_some() && metadata.rename_to.is_some() {
        FileChange::Renamed
    } else if metadata.mode_changed && hunks.is_empty() && !metadata.binary {
        FileChange::ModeOnly
    } else {
        FileChange::Modified
    };
    Ok(FileDiff {
        old_path,
        new_path,
        change,
        binary: metadata.binary,
        mode_changed: metadata.mode_changed,
        header,
        hunks,
    })
}

fn parse_hunk(number: usize, line: &[u8], lines: &mut Lines<'_>) -> Result<Hunk, ParseError> {
    let (old, new, section) = hunk_header(without_lf(line))
        .ok_or_else(|| ParseError::new(number, "invalid hunk header"))?;
    let mut hunk = Hunk {
        old_start: old.0,
        old_lines: old.1,
        new_start: new.0,
        new_lines: new.1,
        section: section.to_vec(),
        lines: Vec::new(),
    };
    let (mut old_remaining, mut new_remaining) = (hunk.old_lines, hunk.new_lines);
    let mut last_line = number;
    while old_remaining != 0 || new_remaining != 0 {
        let (index, line) = lines
            .next()
            .ok_or_else(|| ParseError::new(last_line + 1, "truncated hunk"))?;
        last_line = index + 1;
        let (kind, content) = match line {
            [b' ', content @ ..] if old_remaining != 0 && new_remaining != 0 => {
                old_remaining -= 1;
                new_remaining -= 1;
                (LineKind::Context, content)
            }
            [b'-', content @ ..] if old_remaining != 0 => {
                old_remaining -= 1;
                (LineKind::Removed, content)
            }
            [b'+', content @ ..] if new_remaining != 0 => {
                new_remaining -= 1;
                (LineKind::Added, content)
            }
            _ => {
                return Err(ParseError::new(
                    last_line,
                    "line does not match hunk counts",
                ));
            }
        };
        if !content.ends_with(b"\n") {
            return Err(ParseError::new(last_line, "unterminated hunk line"));
        }
        let no_newline = lines
            .peek()
            .is_some_and(|(_, line)| without_lf(line) == NO_NEWLINE);
        let content = if no_newline {
            let (index, _) = lines.next().unwrap();
            last_line = index + 1;
            without_lf(content)
        } else {
            content
        };
        hunk.lines.push(Line {
            kind,
            content: content.to_vec(),
            no_newline,
        });
    }
    Ok(hunk)
}

type HunkHeader<'a> = ((u32, u32), (u32, u32), &'a [u8]);

fn hunk_header(line: &[u8]) -> Option<HunkHeader<'_>> {
    let (old, rest) = split_at_byte(line.strip_prefix(b"@@ -")?, b' ')?;
    let (new, rest) = split_at_byte(rest.strip_prefix(b"+")?, b' ')?;
    let section = rest.strip_prefix(b"@@")?;
    if !section.is_empty() && !section.starts_with(b" ") {
        return None;
    }
    Some((parse_range(old)?, parse_range(new)?, section))
}

fn parse_range(range: &[u8]) -> Option<(u32, u32)> {
    let (start, count) = match split_at_byte(range, b',') {
        Some((start, count)) => (parse_number(start)?, parse_number(count)?),
        None => (parse_number(range)?, 1),
    };
    (count == 0 || start != 0).then_some((start, count))
}

fn parse_number(bytes: &[u8]) -> Option<u32> {
    if !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

fn split_at_byte(bytes: &[u8], separator: u8) -> Option<(&[u8], &[u8])> {
    let position = bytes.iter().position(|&byte| byte == separator)?;
    Some((&bytes[..position], &bytes[position + 1..]))
}

fn marker_path(
    (number, path): (usize, &[u8]),
    prefix: &[u8],
) -> Result<Option<Vec<u8>>, ParseError> {
    // Git marks unquoted paths containing spaces with a trailing tab.
    let path = split_at_byte(path, b'\t').map_or(path, |(path, _)| path);
    if path == b"/dev/null" {
        return Ok(None);
    }
    let mut path = decoded_path((number, path))?;
    if !path.starts_with(prefix) || path.len() == prefix.len() {
        return Err(ParseError::new(
            number,
            "missing git path prefix or file name",
        ));
    }
    path.drain(..prefix.len());
    Ok(Some(path))
}

fn fallback_path(paths: &[u8], number: usize) -> Result<Vec<u8>, ParseError> {
    // Without path or rename markers, git repeats the same path with equal-length
    // a/ and b/ prefixes. Split at the midpoint so spaces in a path survive.
    let midpoint = paths.len() / 2;
    let invalid = || ParseError::new(number, "invalid paths in diff --git header");
    if paths.get(midpoint) != Some(&b' ') {
        return Err(invalid());
    }
    let old = decoded_path((number, &paths[..midpoint]))?;
    let new = decoded_path((number, &paths[midpoint + 1..]))?;
    match (old.strip_prefix(b"a/"), new.strip_prefix(b"b/")) {
        (Some(old), Some(new)) if !old.is_empty() && old == new => Ok(old.to_vec()),
        _ => Err(invalid()),
    }
}

fn decoded_path((number, path): (usize, &[u8])) -> Result<Vec<u8>, ParseError> {
    unquote_path(path).ok_or_else(|| ParseError::new(number, "invalid quoted path"))
}

fn unquote_path(path: &[u8]) -> Option<Vec<u8>> {
    let Some(quoted) = path.strip_prefix(b"\"") else {
        return Some(path.to_vec());
    };
    let mut bytes = quoted.strip_suffix(b"\"")?.iter().copied();
    let mut decoded = Vec::new();
    while let Some(byte) = bytes.next() {
        let value = match byte {
            b'"' => return None,
            b'\\' => match bytes.next()? {
                b'a' => 7,
                b'b' => 8,
                b't' => b'\t',
                b'n' => b'\n',
                b'v' => 11,
                b'f' => 12,
                b'r' => b'\r',
                byte @ (b'"' | b'\\') => byte,
                first @ b'0'..=b'3' => {
                    let second = bytes.next()?;
                    let third = bytes.next()?;
                    if !(b'0'..=b'7').contains(&second) || !(b'0'..=b'7').contains(&third) {
                        return None;
                    }
                    (first - b'0') * 64 + (second - b'0') * 8 + (third - b'0')
                }
                _ => return None,
            },
            byte => byte,
        };
        decoded.push(value);
    }
    Some(decoded)
}
