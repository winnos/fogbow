use std::{borrow::Cow, fmt, ops::Range};

use ropey::{Rope, RopeSlice};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TextError {
    InvalidRange {
        start: usize,
        end: usize,
        len: usize,
    },
    NotCharBoundary {
        offset: usize,
    },
}

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRange { start, end, len } => {
                write!(f, "invalid byte range {start}..{end} for {len} bytes")
            }
            Self::NotCharBoundary { offset } => {
                write!(f, "byte offset {offset} is inside a UTF-8 character")
            }
        }
    }
}

impl std::error::Error for TextError {}

/// Text is always LF-normalised. Cloning (including `snapshot`) shares storage
/// until either copy is edited; ropey types never cross this crate's API.
#[derive(Clone, Debug, Default)]
pub struct Buffer {
    pub(crate) rope: Rope,
    line_ending: LineEnding,
}

impl Buffer {
    /// The first newline selects the on-disk style; lone CRs remain text.
    pub fn new(text: &str) -> Self {
        let line_ending = match text.as_bytes().iter().position(|byte| *byte == b'\n') {
            Some(index) if index > 0 && text.as_bytes()[index - 1] == b'\r' => LineEnding::Crlf,
            _ => LineEnding::Lf,
        };
        Self {
            rope: Rope::from_str(&normalize_line_endings(text)),
            line_ending,
        }
    }

    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.len_bytes() == 0
    }

    /// Includes the final empty line when the text ends in LF.
    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    /// Reload can adopt the disk format after applying its text transaction.
    pub fn set_line_ending(&mut self, line_ending: LineEnding) {
        self.line_ending = line_ending;
    }

    pub fn snapshot(&self) -> Self {
        self.clone()
    }

    pub fn serialize(&self) -> String {
        let text = self.to_string();
        match self.line_ending {
            LineEnding::Lf => text,
            LineEnding::Crlf => text.replace('\n', "\r\n"),
        }
    }

    /// Zero-based line index, clamped to the end of the text.
    pub fn line_to_byte(&self, line: usize) -> usize {
        self.rope.line_to_byte(line.min(self.line_count()))
    }

    /// Zero-based line containing the byte, clamped to the end of the text.
    pub fn byte_to_line(&self, byte: usize) -> usize {
        self.rope.byte_to_line(byte.min(self.len_bytes()))
    }

    /// Includes the line's LF, if present. No whole-document allocation.
    pub fn line(&self, line: usize) -> Option<TextSlice<'_>> {
        (line < self.line_count()).then(|| TextSlice(self.rope.line(line)))
    }

    pub fn slice(&self, range: Range<usize>) -> Result<TextSlice<'_>, TextError> {
        self.validate_range(&range)?;
        Ok(TextSlice(self.rope.byte_slice(range)))
    }

    /// Borrow only the requested text chunks, without flattening the rope.
    pub fn chunks(&self, range: Range<usize>) -> Result<impl Iterator<Item = &str>, TextError> {
        Ok(self.slice(range)?.0.chunks())
    }

    pub fn insert(&mut self, byte: usize, text: &str) -> Result<(), TextError> {
        self.validate_range(&(byte..byte))?;
        self.rope
            .insert(self.rope.byte_to_char(byte), &normalize_line_endings(text));
        Ok(())
    }

    pub fn delete(&mut self, range: Range<usize>) -> Result<(), TextError> {
        self.validate_range(&range)?;
        let chars = self.rope.byte_to_char(range.start)..self.rope.byte_to_char(range.end);
        self.rope.remove(chars);
        Ok(())
    }

    pub fn is_char_boundary(&self, byte: usize) -> bool {
        byte <= self.len_bytes() && self.rope.char_to_byte(self.rope.byte_to_char(byte)) == byte
    }

    pub(crate) fn validate_range(&self, range: &Range<usize>) -> Result<(), TextError> {
        if range.start > range.end || range.end > self.len_bytes() {
            return Err(TextError::InvalidRange {
                start: range.start,
                end: range.end,
                len: self.len_bytes(),
            });
        }
        for offset in [range.start, range.end] {
            if !self.is_char_boundary(offset) {
                return Err(TextError::NotCharBoundary { offset });
            }
        }
        Ok(())
    }
}

impl fmt::Display for Buffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.rope.fmt(f)
    }
}

/// A borrowed view whose offsets and lengths are in UTF-8 bytes.
pub struct TextSlice<'a>(RopeSlice<'a>);

impl TextSlice<'_> {
    pub fn len_bytes(&self) -> usize {
        self.0.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.0.len_bytes() == 0
    }

    pub fn chunks(&self) -> impl Iterator<Item = &str> {
        self.0.chunks()
    }
}

impl fmt::Display for TextSlice<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

pub(crate) fn normalize_line_endings(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}
