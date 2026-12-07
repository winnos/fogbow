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
    WordLeftHumps,
    WordRightHumps,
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
    move_selection_with(
        buffer,
        selection,
        movement,
        extend,
        goal_column,
        &adjacent_row,
    )
}

fn adjacent_row(row: usize, down: bool) -> Option<usize> {
    if down {
        row.checked_add(1)
    } else {
        row.checked_sub(1)
    }
}

/// Use the caller's row step for vertical movement and preserve the logical column.
pub fn move_selection_with(
    buffer: &Buffer,
    selection: Selection,
    movement: Movement,
    extend: bool,
    goal_column: Option<usize>,
    step: &dyn Fn(usize, bool) -> Option<usize>,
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
            Movement::WordLeft => word_boundary(buffer, byte, false, false),
            Movement::WordLeftHumps => word_boundary(buffer, byte, false, true),
            Movement::WordRight => word_boundary(buffer, byte, true, false),
            Movement::WordRightHumps => word_boundary(buffer, byte, true, true),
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
                let target_row = step(row, movement == Movement::Down)
                    .filter(|target| *target < buffer.line_count())
                    .unwrap_or(row);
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

/// Move every selection, retaining index-aligned logical goal columns. When
/// selections merge, the goal follows the same survivor as normalization.
/// A mismatched goal count is an invalid range in selection index space.
pub fn move_selections(
    buffer: &Buffer,
    selections: &SelectionSet,
    movement: Movement,
    extend: bool,
    goals: &[Option<usize>],
) -> Result<(SelectionSet, Vec<Option<usize>>), TextError> {
    move_selections_with(buffer, selections, movement, extend, goals, &adjacent_row)
}

pub fn move_selections_with(
    buffer: &Buffer,
    selections: &SelectionSet,
    movement: Movement,
    extend: bool,
    goals: &[Option<usize>],
    step: &dyn Fn(usize, bool) -> Option<usize>,
) -> Result<(SelectionSet, Vec<Option<usize>>), TextError> {
    if goals.len() != selections.selections.len() {
        return Err(TextError::InvalidRange {
            start: goals.len(),
            end: goals.len(),
            len: selections.selections.len(),
        });
    }
    let mut after = selections.clone();
    let mut next_goals = Vec::with_capacity(goals.len());
    for (index, selection) in after.selections.iter_mut().enumerate() {
        let moved = move_selection_with(buffer, *selection, movement, extend, goals[index], step)?;
        *selection = moved.selection;
        next_goals.push(moved.goal_column);
    }
    let origins = after.normalize_with_origins();
    let goals = origins.into_iter().map(|index| next_goals[index]).collect();
    Ok((after, goals))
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
    DeleteWordLeftHumps,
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
                    EditCommand::DeleteWordLeft => word_boundary(buffer, byte, false, false)..byte,
                    EditCommand::DeleteWordLeftHumps => {
                        word_boundary(buffer, byte, false, true)..byte
                    }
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

/// One index-aligned replacement. Selection offsets refer to the inserted,
/// LF-normalized text, and may select a range rather than just leave a caret.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Replacement {
    pub range: Range<usize>,
    pub text: String,
    pub selection_in_text: Selection,
}

/// Apply the single-selection command at every selection in one transaction.
pub fn edit_selections(
    buffer: &Buffer,
    selections: &SelectionSet,
    command: EditCommand<'_>,
) -> Result<Transaction, TextError> {
    let replacements = selections
        .selections
        .iter()
        .map(|&selection| {
            let transaction = edit_transaction(buffer, selection, command)?;
            let change = transaction
                .changes
                .into_iter()
                .next()
                .unwrap_or_else(|| Change::new(selection.range(), ""));
            Ok(Replacement {
                range: change.range.clone(),
                text: change.text().to_owned(),
                selection_in_text: Selection::caret(change.text().len()),
            })
        })
        .collect::<Result<Vec<_>, TextError>>()?;
    replace_each(buffer, selections, &replacements)
}

/// Build document-ordered changes even when the primary is later in the file.
/// Overlapping replacements share one union range and the primary's replacement
/// (otherwise the last supplied replacement). Adjacent deletions also coalesce.
/// The before-set is preserved exactly so transaction validation and undo retain
/// the caller's selections. A mismatched replacement count is an invalid range
/// in the index space of the selection set.
pub fn replace_each(
    buffer: &Buffer,
    selections: &SelectionSet,
    replacements: &[Replacement],
) -> Result<Transaction, TextError> {
    if replacements.len() != selections.selections.len() {
        return Err(TextError::InvalidRange {
            start: replacements.len(),
            end: replacements.len(),
            len: selections.selections.len(),
        });
    }
    struct Group {
        indices: Vec<usize>,
        survivor: usize,
        change: Change,
        selection: Selection,
    }
    let mut ordered = Vec::with_capacity(replacements.len());
    for (index, replacement) in replacements.iter().enumerate() {
        buffer.validate_range(&selections.selections[index].range())?;
        buffer.validate_range(&replacement.range)?;
        let change = Change::new(replacement.range.clone(), &replacement.text);
        Buffer::new(change.text()).validate_range(&replacement.selection_in_text.range())?;
        ordered.push(Group {
            indices: vec![index],
            survivor: index,
            change,
            selection: replacement.selection_in_text,
        });
    }
    ordered.sort_by_key(|group| (group.change.range.start, group.change.range.end));
    let mut groups: Vec<Group> = Vec::with_capacity(ordered.len());
    for group in ordered {
        if let Some(previous) = groups.last_mut() {
            let left = &previous.change.range;
            let right = &group.change.range;
            if right.start < left.end
                || (right.start == left.end
                    && (left.is_empty()
                        || right.is_empty()
                        || (previous.change.text().is_empty() && group.change.text().is_empty())))
            {
                let range = left.start..left.end.max(right.end);
                if previous.survivor != 0
                    && (group.survivor == 0 || group.survivor > previous.survivor)
                {
                    previous.survivor = group.survivor;
                    previous.change = group.change;
                    previous.selection = group.selection;
                }
                previous.change.range = range;
                previous.indices.extend(group.indices);
                continue;
            }
        }
        groups.push(group);
    }
    let mut after = selections.clone();
    let mut changes = Vec::with_capacity(groups.len());
    let (mut old_cursor, mut new_cursor) = (0, 0);
    for group in groups {
        let start = new_cursor + (group.change.range.start - old_cursor);
        for index in group.indices {
            after.selections[index] = Selection {
                anchor: start + group.selection.anchor,
                head: start + group.selection.head,
            };
        }
        old_cursor = group.change.range.end;
        new_cursor = start + group.change.text().len();
        if !group.change.range.is_empty() || !group.change.text().is_empty() {
            changes.push(group.change);
        }
    }
    after.normalize();
    Ok(Transaction::new(changes, selections.clone(), after))
}

/// The run under the offset. Identifiers include Unicode letters/numbers and
/// underscores; whitespace and punctuation form separate runs. EOF selects the
/// preceding run, and an empty buffer returns an empty range.
pub fn word_range_at_offset(buffer: &Buffer, byte: usize) -> Result<Range<usize>, TextError> {
    word_range_at_offset_with_humps(buffer, byte, false)
}

/// Optionally split identifier runs at camel-case, acronym, underscore and
/// letter/digit boundaries, using graphemes even across rope chunks.
pub fn word_range_at_offset_with_humps(
    buffer: &Buffer,
    byte: usize,
    humps: bool,
) -> Result<Range<usize>, TextError> {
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
        if classify(buffer, previous..start) != class
            || (humps && class == Class::Word && hump_boundary(buffer, start))
        {
            break;
        }
        start = previous;
    }
    while end < buffer.len_bytes() {
        let next = boundary(buffer, end, true);
        if classify(buffer, end..next) != class
            || (humps && class == Class::Word && hump_boundary(buffer, end))
        {
            break;
        }
        end = next;
    }
    Ok(start..end)
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Class {
    Word,
    Space,
    Punctuation,
}

pub(crate) fn classify(buffer: &Buffer, range: Range<usize>) -> Class {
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

fn word_boundary(buffer: &Buffer, byte: usize, forward: bool, humps: bool) -> usize {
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
    let start = cursor;
    while cursor != limit {
        let next = boundary(buffer, cursor, forward);
        if classify(buffer, cursor.min(next)..cursor.max(next)) != class
            || (humps && class == Class::Word && cursor != start && hump_boundary(buffer, cursor))
        {
            break;
        }
        cursor = next;
    }
    cursor
}

fn hump_boundary(buffer: &Buffer, byte: usize) -> bool {
    if byte == 0 || byte == buffer.len_bytes() {
        return true;
    }
    let previous = boundary(buffer, byte, false);
    let next = boundary(buffer, byte, true);
    let first = |range| {
        buffer
            .slice(range)
            .unwrap()
            .chunks()
            .flat_map(str::chars)
            .next()
            .unwrap()
    };
    let left = first(previous..byte);
    let right = first(byte..next);
    left == '_'
        || right == '_'
        || (left.is_lowercase() && right.is_uppercase())
        || (left.is_alphabetic() && right.is_numeric())
        || (left.is_numeric() && right.is_alphabetic())
        || (left.is_uppercase()
            && right.is_uppercase()
            && next < buffer.len_bytes()
            && first(next..boundary(buffer, next, true)).is_lowercase())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_step_moves_over_skipped_rows_keeping_the_goal_column() {
        let buffer = Buffer::new("abcd\nx\nskipped\nyzab");
        let from = SelectionSet::caret(buffer.line_to_byte(3) + 3);
        let step = |row, down| match (row, down) {
            (3, false) => Some(1),
            (1, true) => Some(3),
            (1, false) => Some(0),
            _ => None,
        };
        let (short, goal) =
            move_selections_with(&buffer, &from, Movement::Up, false, &[None], &step).unwrap();
        assert_eq!(short, SelectionSet::caret(buffer.line_to_byte(1) + 1));
        assert_eq!(goal, [Some(3)]);

        let (above, goal) =
            move_selections_with(&buffer, &short, Movement::Up, false, &goal, &step).unwrap();
        assert_eq!(above, SelectionSet::caret(3));
        assert_eq!(goal, [Some(3)]);
        let (below, _) =
            move_selections_with(&buffer, &short, Movement::Down, false, &goal, &step).unwrap();
        assert_eq!(below, from);
    }

    #[test]
    fn step_returning_none_stays_on_the_row() {
        let buffer = Buffer::new("abc\ndef\nghi");
        let selection = Selection::caret(5);
        for direction in [Movement::Up, Movement::Down] {
            let moved =
                move_selection_with(&buffer, selection, direction, false, None, &|_, _| None)
                    .unwrap();
            assert_eq!(moved.selection, selection);
            assert_eq!(moved.goal_column, Some(1));
        }
    }
}
