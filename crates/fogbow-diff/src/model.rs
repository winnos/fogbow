#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    /// Content includes the original line terminator, when present.
    pub content: Vec<u8>,
    pub no_newline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// The first old line (one-based), or the preceding line for an empty range.
    pub old_start: u32,
    pub old_lines: u32,
    /// The first new line (one-based), or the preceding line for an empty range.
    pub new_start: u32,
    pub new_lines: u32,
    /// Bytes after the closing `@@`, including any leading space.
    pub section: Vec<u8>,
    pub lines: Vec<Line>,
}
