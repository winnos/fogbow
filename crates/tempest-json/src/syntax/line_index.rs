/// A zero-based line and its UTF-8 byte and UTF-16 code unit columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub line: u32,
    pub utf8_column: u32,
    pub utf16_column: u32,
}

struct Line {
    start: usize,
    end: usize,
}

/// Converts positions while retaining the byte offsets of the original source.
pub struct LineIndex<'s> {
    source: &'s str,
    lines: Vec<Line>,
}

impl<'s> LineIndex<'s> {
    /// Recognizes LF, CRLF and lone CR. A leading BOM contributes zero columns.
    pub fn new(source: &'s str) -> Self {
        let bytes = source.as_bytes();
        let mut start = if source.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        };
        let mut cursor = start;
        let mut lines = Vec::new();
        while cursor < bytes.len() {
            let newline = match bytes[cursor] {
                b'\r' if bytes.get(cursor + 1) == Some(&b'\n') => 2,
                b'\r' | b'\n' => 1,
                _ => {
                    cursor += 1;
                    continue;
                }
            };
            lines.push(Line { start, end: cursor });
            cursor += newline;
            start = cursor;
        }
        lines.push(Line {
            start,
            end: source.len(),
        });
        Self { source, lines }
    }

    /// Clamps past EOF and rounds down an offset inside a UTF-8 code point.
    /// Offsets within CRLF share the end-of-line position. Offsets within a
    /// leading BOM share the first column.
    pub fn position(&self, offset: usize) -> Position {
        let offset = offset.min(self.source.len());
        let line = self
            .lines
            .partition_point(|line| line.start <= offset)
            .saturating_sub(1);
        let bounds = &self.lines[line];
        let mut end = offset.clamp(bounds.start, bounds.end);
        while !self.source.is_char_boundary(end) {
            end -= 1;
        }
        let column = &self.source[bounds.start..end];
        Position {
            line: u32::try_from(line).unwrap_or(u32::MAX),
            utf8_column: u32::try_from(column.len()).unwrap_or(u32::MAX),
            utf16_column: u32::try_from(column.encode_utf16().count()).unwrap_or(u32::MAX),
        }
    }

    /// Returns `None` for a missing line, a column past the line end, or a
    /// column inside a surrogate pair. An LSP caller can clamp out-of-range
    /// positions according to its protocol rules.
    ///
    /// Column zero on the first line starts after a leading BOM. An end-of-line
    /// column maps to the first byte of its line ending.
    pub fn offset(&self, line: u32, utf16_column: u32) -> Option<usize> {
        let bounds = self.lines.get(line as usize)?;
        let mut column = utf16_column;
        for (offset, character) in self.source[bounds.start..bounds.end].char_indices() {
            if column == 0 {
                return Some(bounds.start + offset);
            }
            column = column.checked_sub(character.len_utf16() as u32)?;
        }
        (column == 0).then_some(bounds.end)
    }
}
