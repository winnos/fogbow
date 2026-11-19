use crate::Buffer;

/// Zero-based row and UTF-8 byte column, suitable for incremental parsers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BytePoint {
    pub row: usize,
    pub column: usize,
}

/// Zero-based row and UTF-16 code-unit column, as used by many language servers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Utf16Point {
    pub row: usize,
    pub column: usize,
}

/// Encoding conversions live here. Bytes inside a UTF-8 character, and UTF-16
/// offsets inside a surrogate pair, clamp to that character's start. Columns
/// past a line clamp before its LF; rows past the document clamp to EOF.
impl Buffer {
    /// One-based line and Unicode scalar column for the status bar. Rope indexes
    /// avoid scanning a long line just to count the prefix's characters.
    pub fn line_col(&self, byte: usize) -> (usize, usize) {
        let byte = self.clamp_byte(byte);
        let row = self.byte_to_line(byte);
        let column = self.rope.byte_to_char(byte) - self.rope.line_to_char(row);
        (row + 1, column + 1)
    }

    pub fn byte_to_utf8_position(&self, byte: usize) -> BytePoint {
        let byte = self.clamp_byte(byte);
        let row = self.byte_to_line(byte);
        BytePoint {
            row,
            column: byte - self.line_to_byte(row),
        }
    }

    pub fn utf8_position_to_byte(&self, position: BytePoint) -> usize {
        if position.row >= self.line_count() {
            return self.len_bytes();
        }
        let start = self.line_to_byte(position.row);
        let end = self.line_content_end(position.row);
        self.clamp_byte(start + position.column.min(end - start))
    }

    pub fn byte_to_utf16_position(&self, byte: usize) -> Utf16Point {
        let byte = self.clamp_byte(byte);
        let row = self.byte_to_line(byte);
        Utf16Point {
            row,
            column: self.byte_to_utf16_offset(byte)
                - self.byte_to_utf16_offset(self.line_to_byte(row)),
        }
    }

    pub fn utf16_position_to_byte(&self, position: Utf16Point) -> usize {
        if position.row >= self.line_count() {
            return self.len_bytes();
        }
        let start = self.byte_to_utf16_offset(self.line_to_byte(position.row));
        let end = self.byte_to_utf16_offset(self.line_content_end(position.row));
        self.utf16_offset_to_byte(start + position.column.min(end - start))
    }

    /// Document-global code units, including every LF; used for IME ranges.
    pub fn byte_to_utf16_offset(&self, byte: usize) -> usize {
        let character = self.rope.byte_to_char(byte.min(self.len_bytes()));
        self.rope.char_to_utf16_cu(character)
    }

    pub fn utf16_offset_to_byte(&self, offset: usize) -> usize {
        let character = self
            .rope
            .utf16_cu_to_char(offset.min(self.rope.len_utf16_cu()));
        self.rope.char_to_byte(character)
    }

    fn clamp_byte(&self, byte: usize) -> usize {
        self.rope
            .char_to_byte(self.rope.byte_to_char(byte.min(self.len_bytes())))
    }

    fn line_content_end(&self, row: usize) -> usize {
        let end = self.line_to_byte(row + 1);
        // With LF-only indexing every non-final line ends in exactly one LF.
        if row + 1 < self.line_count() {
            end - 1
        } else {
            end
        }
    }
}
