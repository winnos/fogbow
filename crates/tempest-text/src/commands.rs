use std::ops::Range;

use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

use crate::{Buffer, Change, Selection, SelectionSet, TextError, Transaction};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Movement {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    LineEnd,
    WordLeft,
    WordRight,
    DocumentStart,
    DocumentEnd,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MovedSelection {
    pub selection: Selection,
    /// Logical grapheme column, retained through short lines on vertical moves.
    /// Non-vertical moves clear it. Tabs count as one column here.
    pub goal_column: Option<usize>,
}

/// Move a single selection without changing the buffer. Left/right without
/// extension first collapse a nonempty selection to its respective edge.
pub fn move_selection(
    buffer: &Buffer,
    selection: Selection,
    movement: Movement,
    extend: bool,
    goal_column: Option<usize>,
) -> Result<MovedSelection, TextError> {
    buffer.validate_range(&selection.range())?;
    let byte = selection.head;
    let row = buffer.byte_to_line(byte);
    let mut goal = None;
    let target = if !extend && !selection.is_empty() && movement == Movement::Left {
        selection.range().start
    } else if !extend && !selection.is_empty() && movement == Movement::Right {
        selection.range().end
    } else {
        match movement {
            Movement::Left => boundary(buffer, byte, false),
            Movement::Right => boundary(buffer, byte, true),
            Movement::LineStart => buffer.line_to_byte(row),
            Movement::LineEnd => line_end(buffer, row),
            Movement::DocumentStart => 0,
            Movement::DocumentEnd => buffer.len_bytes(),
            Movement::WordLeft => word_boundary(buffer, byte, false),
            Movement::WordRight => word_boundary(buffer, byte, true),
            Movement::Up | Movement::Down => {
                let column = goal_column.unwrap_or_else(|| {
                    let mut cursor = buffer.line_to_byte(row);
                    let mut column = 0;
                    while cursor < byte {
                        cursor = boundary(buffer, cursor, true);
                        column += 1;
                    }
                    column
                });
                goal = Some(column);
                let target_row = if movement == Movement::Up {
                    row.saturating_sub(1)
                } else {
                    (row + 1).min(buffer.line_count() - 1)
                };
                let end = line_end(buffer, target_row);
                let mut cursor = buffer.line_to_byte(target_row);
                for _ in 0..column {
                    if cursor >= end {
                        break;
                    }
                    cursor = boundary(buffer, cursor, true);
                }
                cursor
            }
        }
    };
    Ok(MovedSelection {
        selection: Selection {
            anchor: if extend { selection.anchor } else { target },
            head: target,
        },
        goal_column: goal,
    })
}

pub fn select_all(buffer: &Buffer) -> Selection {
    Selection {
        anchor: 0,
        head: buffer.len_bytes(),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditCommand<'a> {
    Insert(&'a str),
    Newline,
    Backspace,
    Delete,
    DeleteWordLeft,
    DeleteToLineStart,
}

/// Build a transaction; applying it (and enforcing read-only) is the document's
/// responsibility. Selected text is replaced/deleted before any caret operation.
pub fn edit_transaction(
    buffer: &Buffer,
    selection: Selection,
    command: EditCommand<'_>,
) -> Result<Transaction, TextError> {
    buffer.validate_range(&selection.range())?;
    let byte = selection.head;
    let mut range = selection.range();
    let text = match command {
        EditCommand::Insert(text) => text,
        EditCommand::Newline => "\n",
        _ => {
            if selection.is_empty() {
                range = match command {
                    EditCommand::Backspace => {
                        let start = boundary(buffer, byte, false);
                        start..if byte == 0 {
                            0
                        } else {
                            boundary(buffer, start, true)
                        }
                    }
                    EditCommand::Delete => {
                        let end = boundary(buffer, byte, true);
                        (if byte == buffer.len_bytes() {
                            byte
                        } else {
                            boundary(buffer, end, false)
                        })..end
                    }
                    EditCommand::DeleteWordLeft => word_boundary(buffer, byte, false)..byte,
                    EditCommand::DeleteToLineStart => {
                        let start = buffer.line_to_byte(buffer.byte_to_line(byte));
                        if start == byte {
                            boundary(buffer, byte, false)..byte
                        } else {
                            start..byte
                        }
                    }
                    _ => unreachable!(),
                };
            }
            ""
        }
    };
    let change = Change::new(range.clone(), text);
    let after = SelectionSet::caret(range.start + change.text().len());
    let changes = if range.is_empty() && change.text().is_empty() {
        Vec::new()
    } else {
        vec![change]
    };
    Ok(Transaction::new(
        changes,
        SelectionSet {
            selections: vec![selection],
        },
        after,
    ))
}

/// The run under the offset. Identifiers include Unicode letters/numbers and
/// underscores; whitespace and punctuation form separate runs. EOF selects the
/// preceding run, and an empty buffer returns an empty range.
pub fn word_range_at_offset(buffer: &Buffer, byte: usize) -> Result<Range<usize>, TextError> {
    buffer.validate_range(&(byte..byte))?;
    if buffer.is_empty() {
        return Ok(0..0);
    }
    let mut start = if byte == buffer.len_bytes() {
        boundary(buffer, byte, false)
    } else {
        // Moving back from the next boundary also handles an offset within a cluster.
        boundary(buffer, boundary(buffer, byte, true), false)
    };
    let mut end = boundary(buffer, start, true);
    let class = classify(buffer, start..end);
    while start > 0 {
        let previous = boundary(buffer, start, false);
        if classify(buffer, previous..start) != class {
            break;
        }
        start = previous;
    }
    while end < buffer.len_bytes() {
        let next = boundary(buffer, end, true);
        if classify(buffer, end..next) != class {
            break;
        }
        end = next;
    }
    Ok(start..end)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Class {
    Word,
    Space,
    Punctuation,
}

fn classify(buffer: &Buffer, range: Range<usize>) -> Class {
    let slice = buffer.slice(range).expect("grapheme boundaries are valid");
    let mut whitespace = true;
    for ch in slice.chunks().flat_map(str::chars) {
        if ch.is_alphanumeric() || ch == '_' {
            return Class::Word;
        }
        whitespace &= ch.is_whitespace();
    }
    if whitespace {
        Class::Space
    } else {
        Class::Punctuation
    }
}

fn word_boundary(buffer: &Buffer, byte: usize, forward: bool) -> usize {
    let limit = if forward { buffer.len_bytes() } else { 0 };
    let mut cursor = byte;
    // Skip whitespace, then consume one identifier or punctuation run.
    while cursor != limit {
        let next = boundary(buffer, cursor, forward);
        let range = cursor.min(next)..cursor.max(next);
        if classify(buffer, range) != Class::Space {
            break;
        }
        cursor = next;
    }
    if cursor == limit {
        return cursor;
    }
    let next = boundary(buffer, cursor, forward);
    let class = classify(buffer, cursor.min(next)..cursor.max(next));
    while cursor != limit {
        let next = boundary(buffer, cursor, forward);
        if classify(buffer, cursor.min(next)..cursor.max(next)) != class {
            break;
        }
        cursor = next;
    }
    cursor
}

fn line_end(buffer: &Buffer, row: usize) -> usize {
    let end = buffer.line_to_byte(row + 1);
    if row + 1 < buffer.line_count() {
        end - 1
    } else {
        end
    }
}

/// The Unicode cursor asks for rope chunks and prior context as needed. No
/// command flattens the document or assumes a rope chunk ends at a grapheme.
fn boundary(buffer: &Buffer, byte: usize, forward: bool) -> usize {
    let mut cursor = GraphemeCursor::new(byte, buffer.len_bytes(), true);
    let (mut chunk, mut start, _, _) = buffer.rope.chunk_at_byte(byte);
    loop {
        let result = if forward {
            cursor.next_boundary(chunk, start)
        } else {
            cursor.prev_boundary(chunk, start)
        };
        match result {
            Ok(Some(byte)) => return byte,
            Ok(None) => return if forward { buffer.len_bytes() } else { 0 },
            Err(GraphemeIncomplete::NextChunk) => {
                (chunk, start, _, _) = buffer.rope.chunk_at_byte(start + chunk.len());
            }
            Err(GraphemeIncomplete::PrevChunk) => {
                (chunk, start, _, _) = buffer.rope.chunk_at_byte(start - 1);
            }
            Err(GraphemeIncomplete::PreContext(end)) => {
                let (context, context_start, _, _) = buffer.rope.chunk_at_byte(end - 1);
                cursor.provide_context(&context[..end - context_start], context_start);
            }
            Err(GraphemeIncomplete::InvalidOffset) => {
                unreachable!("cursor and chunk offsets follow the rope")
            }
        }
    }
}
