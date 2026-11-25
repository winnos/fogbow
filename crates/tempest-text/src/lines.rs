//! Whole-line edits build one ordered transaction for the selection set.
use std::ops::RangeInclusive;

use crate::{Buffer, Change, Selection, SelectionSet, TextError, Transaction};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineCommand {
    Duplicate,
    Delete,
    NewBelow,
    NewAbove,
    MoveUp,
    MoveDown,
}

struct Block {
    first: usize,
    last: usize,
    indices: Vec<usize>,
}

fn single_row(row: usize) -> RangeInclusive<usize> {
    row..=row
}

fn blocks(
    buffer: &Buffer,
    selections: &SelectionSet,
    adjacent: bool,
    unit: &dyn Fn(usize) -> RangeInclusive<usize>,
) -> Result<Vec<Block>, TextError> {
    let mut blocks = Vec::<Block>::new();
    for (index, selection) in selections.in_document_order() {
        let range = selection.range();
        buffer.validate_range(&range)?;
        let first = buffer.byte_to_line(range.start);
        let mut last = buffer.byte_to_line(range.end);
        if !range.is_empty() && range.end == buffer.line_to_byte(last) {
            last = last.saturating_sub(1);
        }
        let first_unit = unit(first);
        let last_unit = unit(last);
        let first = *first_unit.start();
        let last = *last_unit.end();
        if let Some(previous) = blocks.last_mut()
            && first <= previous.last + usize::from(adjacent)
        {
            previous.last = previous.last.max(last);
            previous.indices.push(index);
        } else {
            blocks.push(Block {
                first,
                last,
                indices: vec![index],
            });
        }
    }
    Ok(blocks)
}

pub fn line_transaction(
    buffer: &Buffer,
    selections: &SelectionSet,
    command: LineCommand,
) -> Result<Transaction, TextError> {
    let adjacent = matches!(
        command,
        LineCommand::Delete | LineCommand::MoveUp | LineCommand::MoveDown
    );
    line_transaction_for_units(buffer, selections, command, &single_row, adjacent)
}

/// Treat each endpoint and swap neighbour as one unit. Units partition the
/// buffer rows, and each returned inclusive range contains its requested row.
pub fn line_transaction_with(
    buffer: &Buffer,
    selections: &SelectionSet,
    command: LineCommand,
    unit: &dyn Fn(usize) -> RangeInclusive<usize>,
) -> Result<Transaction, TextError> {
    line_transaction_for_units(
        buffer,
        selections,
        command,
        unit,
        command != LineCommand::Duplicate,
    )
}

fn line_transaction_for_units(
    buffer: &Buffer,
    selections: &SelectionSet,
    command: LineCommand,
    unit: &dyn Fn(usize) -> RangeInclusive<usize>,
    adjacent: bool,
) -> Result<Transaction, TextError> {
    let mut changes = Vec::new();
    let mut after = selections.clone();
    let mut delta = 0isize;
    let mut deleted = Vec::new();
    for block in blocks(buffer, selections, adjacent, unit)? {
        let start = buffer.line_to_byte(block.first);
        let end = buffer.line_to_byte(block.last + 1);
        let source = buffer.slice(start..end)?.to_string();
        let change = match command {
            LineCommand::Duplicate => {
                let prefix = usize::from(!source.ends_with('\n'));
                let text = if prefix == 1 {
                    format!("\n{source}")
                } else {
                    source.clone()
                };
                let target = (end as isize + delta) as usize + prefix;
                for index in block.indices {
                    let selection = selections.selections[index];
                    after.selections[index] = Selection {
                        anchor: target + selection.anchor - start,
                        head: target + selection.head - start,
                    };
                }
                Change::new(end..end, text)
            }
            LineCommand::Delete => {
                let from = if end == buffer.len_bytes() && !source.ends_with('\n') && start > 0 {
                    start - 1
                } else {
                    start
                };
                let target = (from as isize + delta) as usize;
                for index in block.indices {
                    let head = selections.selections[index].head;
                    let line_start = buffer.line_to_byte(buffer.byte_to_line(head));
                    let column = buffer
                        .slice(line_start..head)?
                        .to_string()
                        .graphemes(true)
                        .count();
                    deleted.push((index, target, column));
                }
                Change::new(from..end, "")
            }
            LineCommand::MoveUp | LineCommand::MoveDown => {
                let down = command == LineCommand::MoveDown;
                // A final LF terminates the last content line; its virtual
                // empty row is not a neighbouring line to swap with.
                let last = buffer.line_count() - 1;
                let last = if last > 0 && buffer.line_to_byte(last) == buffer.len_bytes() {
                    last - 1
                } else {
                    last
                };
                if block.last > last || (!down && block.first == 0) || (down && block.last == last)
                {
                    continue;
                }
                let row = if down {
                    block.last + 1
                } else {
                    block.first - 1
                };
                let neighbour_rows = unit(row);
                let neighbour_start = buffer.line_to_byte(*neighbour_rows.start());
                let neighbour_end = buffer.line_to_byte(neighbour_rows.end() + 1);
                let neighbour = buffer.slice(neighbour_start..neighbour_end)?.to_string();
                let neighbour_body = neighbour.strip_suffix('\n').unwrap_or(&neighbour);
                let source_body = source.strip_suffix('\n').unwrap_or(&source);
                let (range, text, target, moved_len) = if down {
                    let suffix = if neighbour.ends_with('\n') { "\n" } else { "" };
                    (
                        start..neighbour_end,
                        format!("{neighbour_body}\n{source_body}{suffix}"),
                        start + neighbour_body.len() + 1,
                        source_body.len() + suffix.len(),
                    )
                } else {
                    let suffix = if source.ends_with('\n') { "\n" } else { "" };
                    (
                        neighbour_start..end,
                        format!("{source_body}\n{neighbour_body}{suffix}"),
                        neighbour_start,
                        source_body.len() + 1,
                    )
                };
                for index in block.indices {
                    let selection = selections.selections[index];
                    after.selections[index] = Selection {
                        anchor: target + (selection.anchor - start).min(moved_len),
                        head: target + (selection.head - start).min(moved_len),
                    };
                }
                Change::new(range, text)
            }
            LineCommand::NewAbove | LineCommand::NewBelow => {
                let below = command == LineCommand::NewBelow;
                let row = if below { block.last } else { block.first };
                let line = buffer.line(row).unwrap().to_string();
                let indent: String = line
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '\t'))
                    .collect();
                let prefix = below && !line.ends_with('\n');
                let at = if below { end } else { start };
                let text = if prefix {
                    format!("\n{indent}")
                } else {
                    format!("{indent}\n")
                };
                let target = (at as isize + delta) as usize + usize::from(prefix) + indent.len();
                for index in block.indices {
                    after.selections[index] = Selection::caret(target);
                }
                Change::new(at..at, text)
            }
        };
        delta += change.text().len() as isize - change.range.len() as isize;
        if !change.range.is_empty() || !change.text().is_empty() {
            changes.push(change);
        }
    }
    if !deleted.is_empty() {
        let mut staged = buffer.clone();
        for change in changes.iter().rev() {
            staged.delete(change.range.clone())?;
        }
        for (index, point, column) in deleted {
            let row = staged.byte_to_line(point.min(staged.len_bytes()));
            let line = staged.line(row).unwrap().to_string();
            let content = line.trim_end_matches('\n');
            let column = content
                .grapheme_indices(true)
                .nth(column)
                .map_or(content.len(), |(byte, _)| byte);
            after.selections[index] = Selection::caret(staged.line_to_byte(row) + column);
        }
    }
    after.normalize();
    Ok(Transaction::new(changes, selections.clone(), after))
}

/// Multiline selections edit line starts, while individual carets and
/// single-line selections keep the ordinary insertion/replacement behavior.
pub fn indent_transaction(
    buffer: &Buffer,
    selections: &SelectionSet,
    size: usize,
    insert_spaces: bool,
    outdent: bool,
) -> Result<Transaction, TextError> {
    let unit = if insert_spaces {
        " ".repeat(size)
    } else {
        "\t".into()
    };
    let mut rows = std::collections::BTreeSet::new();
    let mut changes = Vec::new();
    for selection in &selections.selections {
        let range = selection.range();
        buffer.validate_range(&range)?;
        let first = buffer.byte_to_line(range.start);
        let last = buffer.byte_to_line(range.end);
        if outdent || first != last {
            let last = if !range.is_empty() && range.end == buffer.line_to_byte(last) {
                last.saturating_sub(1)
            } else {
                last
            };
            rows.extend(first..=last);
        } else {
            changes.push(Change::new(range, &unit));
        }
    }
    for row in rows {
        let start = buffer.line_to_byte(row);
        let line = buffer.line(row).unwrap().to_string();
        if outdent {
            let count = if line.starts_with('\t') {
                1
            } else {
                line.bytes().take_while(|b| *b == b' ').count().min(size)
            };
            if count > 0 {
                changes.push(Change::new(start..start + count, ""));
            }
        } else if !line.trim().is_empty() {
            changes.push(Change::new(start..start, &unit));
        }
    }
    changes.sort_by_key(|c| (c.range.start, c.range.end));
    let mut after = selections.clone();
    for selection in &mut after.selections {
        selection.anchor = map_point(selection.anchor, &changes);
        selection.head = map_point(selection.head, &changes);
    }
    after.normalize();
    Ok(Transaction::new(changes, selections.clone(), after))
}

fn map_point(point: usize, changes: &[Change]) -> usize {
    let mut delta = 0isize;
    for change in changes {
        if point < change.range.start {
            break;
        }
        if point < change.range.end {
            return (change.range.start as isize + delta) as usize + change.text().len();
        }
        delta += change.text().len() as isize - change.range.len() as isize;
    }
    (point as isize + delta) as usize
}

/// Comment each touched line block at its smallest nonblank indentation.
pub fn toggle_line_comments(
    buffer: &Buffer,
    selections: &SelectionSet,
    token: &str,
    jsx: impl Fn(usize) -> bool,
) -> Result<Transaction, TextError> {
    let mut changes = Vec::new();
    let mut suffixes = std::collections::BTreeSet::new();
    for block in blocks(buffer, selections, false, &single_row)? {
        let lines: Vec<_> = (block.first..=block.last)
            .filter_map(|row| {
                let line = buffer.line(row)?.to_string();
                let line = line.trim_end_matches('\n').to_owned();
                let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
                (!line.trim().is_empty()).then(|| (row, line, indent, jsx(row)))
            })
            .collect();
        let indent = lines
            .iter()
            .map(|(_, _, indent, _)| *indent)
            .min()
            .unwrap_or(0);
        let commented = lines.iter().all(|(_, line, leading, jsx)| {
            let body = &line[*leading..];
            if *jsx {
                body.starts_with("{/*") && body.trim_end().ends_with("*/}")
            } else {
                body.starts_with(token)
            }
        });
        for (row, line, leading, jsx) in lines {
            let start = buffer.line_to_byte(row);
            if commented {
                let prefix = if jsx { "{/*" } else { token };
                let space = usize::from(line[leading + prefix.len()..].starts_with(' '));
                let mut removal = start + leading..start + leading + prefix.len() + space;
                if jsx {
                    let end = start + line.trim_end().len();
                    let space = usize::from(line[..line.trim_end().len() - 3].ends_with(' '));
                    let suffix = end - 3 - space..end;
                    if suffix.start <= removal.end {
                        removal.end = suffix.end;
                    } else {
                        changes.push(Change::new(suffix, ""));
                    }
                }
                changes.push(Change::new(removal, ""));
            } else {
                changes.push(Change::new(
                    start + indent..start + indent,
                    format!("{} ", if jsx { "{/*" } else { token }),
                ));
                if jsx {
                    let end = start + line.len();
                    changes.push(Change::new(end..end, " */}"));
                    suffixes.insert(end);
                }
            }
        }
    }
    changes.sort_by_key(|change| (change.range.start, change.range.end));
    let mut after = selections.clone();
    for selection in &mut after.selections {
        let map = |point| {
            map_point(point, &changes)
                - changes
                    .iter()
                    .filter(|change| {
                        change.range.is_empty()
                            && change.range.start == point
                            && suffixes.contains(&point)
                    })
                    .map(|change| change.text().len())
                    .sum::<usize>()
        };
        selection.anchor = map(selection.anchor);
        selection.head = map(selection.head);
    }
    after.normalize();
    Ok(Transaction::new(changes, selections.clone(), after))
}

/// Wrap each range or remove a wrapper that exactly surrounds it.
pub fn toggle_block_comments(
    buffer: &Buffer,
    selections: &SelectionSet,
    open: &str,
    close: &str,
    jsx: impl Fn(usize) -> bool,
) -> Result<Transaction, TextError> {
    use crate::{Replacement, replace_each};
    let replacements = selections
        .selections
        .iter()
        .map(|selection| {
            let range = selection.range();
            let source = buffer.slice(range.clone())?.to_string();
            let directed = |start, end| {
                if selection.head < selection.anchor {
                    Selection {
                        anchor: end,
                        head: start,
                    }
                } else {
                    Selection {
                        anchor: start,
                        head: end,
                    }
                }
            };
            for (prefix, suffix) in [
                (format!("{{{open}"), format!("{close}}}")),
                (open.to_owned(), close.to_owned()),
            ] {
                if source.len() >= prefix.len() + suffix.len()
                    && source.starts_with(&prefix)
                    && source.ends_with(&suffix)
                {
                    let mut inner = &source[prefix.len()..source.len() - suffix.len()];
                    inner = inner.strip_prefix(' ').unwrap_or(inner);
                    inner = inner.strip_suffix(' ').unwrap_or(inner);
                    return Ok(Replacement {
                        range,
                        text: inner.into(),
                        selection_in_text: directed(0, inner.len()),
                    });
                }
                for before in [format!("{prefix} "), prefix.clone()] {
                    for after in [format!(" {suffix}"), suffix.clone()] {
                        let Some(start) = range.start.checked_sub(before.len()) else {
                            continue;
                        };
                        let end = range.end.saturating_add(after.len());
                        if buffer
                            .slice(start..range.start)
                            .is_ok_and(|s| s.to_string() == before)
                            && buffer
                                .slice(range.end..end)
                                .is_ok_and(|s| s.to_string() == after)
                        {
                            return Ok(Replacement {
                                range: start..end,
                                text: source.clone(),
                                selection_in_text: directed(0, source.len()),
                            });
                        }
                    }
                }
            }
            let (prefix, suffix) = if jsx(range.start) {
                (format!("{{{open} "), format!(" {close}}}"))
            } else {
                (format!("{open} "), format!(" {close}"))
            };
            let selection_in_text = directed(prefix.len(), prefix.len() + source.len());
            Ok(Replacement {
                range,
                text: format!("{prefix}{source}{suffix}"),
                selection_in_text,
            })
        })
        .collect::<Result<Vec<_>, TextError>>()?;
    replace_each(buffer, selections, &replacements)
}

/// Carry bracket depth across nonblank lines for documents without a fresh tree.
pub fn fallback_indent_levels(buffer: &Buffer) -> Vec<usize> {
    let mut depth = 0usize;
    (0..buffer.line_count())
        .map(|row| {
            let line = buffer.line(row).unwrap().to_string();
            let body = line.trim_start_matches([' ', '\t']);
            let closing = body
                .bytes()
                .take_while(|byte| matches!(byte, b')' | b']' | b'}'))
                .count();
            let level = depth.saturating_sub(closing);
            for byte in body.bytes() {
                match byte {
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                    _ => (),
                }
            }
            level
        })
        .collect()
}

pub fn reindent_transaction(
    buffer: &Buffer,
    selections: &SelectionSet,
    size: usize,
    insert_spaces: bool,
    level: impl Fn(usize) -> Option<usize>,
) -> Result<Transaction, TextError> {
    let unit = if insert_spaces {
        " ".repeat(size)
    } else {
        "\t".into()
    };
    let mut changes = Vec::new();
    for block in blocks(buffer, selections, false, &single_row)? {
        for row in block.first..=block.last {
            let line = buffer.line(row).unwrap().to_string();
            if line.trim().is_empty() {
                continue;
            }
            let Some(level) = level(row) else {
                continue;
            };
            let leading = line.len() - line.trim_start_matches([' ', '\t']).len();
            let indent = unit.repeat(level);
            if line[..leading] != indent {
                let start = buffer.line_to_byte(row);
                changes.push(Change::new(start..start + leading, indent));
            }
        }
    }
    let mut after = selections.clone();
    for selection in &mut after.selections {
        selection.anchor = map_point(selection.anchor, &changes);
        selection.head = map_point(selection.head, &changes);
    }
    after.normalize();
    Ok(Transaction::new(changes, selections.clone(), after))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(
        source: &str,
        selections: &[Selection],
        command: LineCommand,
        unit: &dyn Fn(usize) -> RangeInclusive<usize>,
    ) -> (String, Transaction) {
        let mut buffer = Buffer::new(source);
        let mut selections = SelectionSet {
            selections: selections.to_vec(),
        };
        let transaction = line_transaction_with(&buffer, &selections, command, unit).unwrap();
        transaction.apply(&mut buffer, &mut selections).unwrap();
        (buffer.to_string(), transaction)
    }

    #[test]
    fn unit_widens_both_selection_endpoints() {
        let source = "h1\nb1\nmid\nh2\nb2\nlast\n";
        let buffer = Buffer::new(source);
        let reversed = Selection {
            anchor: buffer.line_to_byte(3) + 1,
            head: buffer.line_to_byte(1),
        };
        let unit = |row| match row {
            0..=1 => 0..=1,
            3..=4 => 3..=4,
            _ => row..=row,
        };
        let (text, transaction) = apply(source, &[reversed], LineCommand::Duplicate, &unit);
        assert_eq!(text, "h1\nb1\nmid\nh2\nb2\nh1\nb1\nmid\nh2\nb2\nlast\n");
        let copied = buffer.line_to_byte(5);
        assert_eq!(
            transaction.selections_after.selections,
            [Selection {
                anchor: copied + reversed.anchor,
                head: copied + reversed.head
            }]
        );
    }

    #[test]
    fn widened_blocks_coalesce_before_the_transaction() {
        let unit = |row| match row {
            0..=2 => 0..=2,
            3..=4 => 3..=4,
            _ => row..=row,
        };
        let carets = [
            Selection::caret(0),
            Selection::caret(4),
            Selection::caret(8),
        ];
        let source = "a\nb\nc\nd\ne\nf\ng\n";
        let (text, transaction) = apply(source, &carets, LineCommand::MoveDown, &unit);
        assert_eq!(transaction.changes.len(), 1);
        assert_eq!(text, "f\na\nb\nc\nd\ne\ng\n");
        let (text, transaction) = apply(source, &carets, LineCommand::Duplicate, &unit);
        assert_eq!(transaction.changes.len(), 2);
        assert_eq!(text, "a\nb\nc\na\nb\nc\nd\ne\nd\ne\nf\ng\n");

        let mut buffer = Buffer::new(source);
        let mut selections = SelectionSet {
            selections: vec![Selection::caret(0), Selection::caret(2)],
        };
        let transaction = line_transaction(&buffer, &selections, LineCommand::Duplicate).unwrap();
        assert_eq!(transaction.changes.len(), 2);
        transaction.apply(&mut buffer, &mut selections).unwrap();
        assert_eq!(buffer.to_string(), "a\na\nb\nb\nc\nd\ne\nf\ng\n");
    }

    #[test]
    fn move_swaps_with_a_whole_neighbouring_unit() {
        let unit = |row| {
            if (1..=3).contains(&row) {
                1..=3
            } else {
                row..=row
            }
        };
        let (text, down) = apply(
            "a\nh\nb\nc\nz\n",
            &[Selection::caret(0)],
            LineCommand::MoveDown,
            &unit,
        );
        assert_eq!(text, "h\nb\nc\na\nz\n");
        assert_eq!(down.selections_after, SelectionSet::caret(6));
        let (text, up) = apply(
            "a\nh\nb\nc\nz\n",
            &[Selection::caret(8)],
            LineCommand::MoveUp,
            &unit,
        );
        assert_eq!(text, "a\nz\nh\nb\nc\n");
        assert_eq!(up.selections_after, SelectionSet::caret(2));
    }

    #[test]
    fn adjacent_unit_swaps_in_one_command() {
        let unit = |row| {
            if row < 8 {
                (row & !1)..=(row | 1)
            } else {
                row..=row
            }
        };
        let (text, transaction) = apply(
            "a\nb\nc\nd\ne\nf\ng\nh\ni",
            &[Selection::caret(0), Selection::caret(10)],
            LineCommand::MoveDown,
            &unit,
        );
        assert_eq!(text, "c\nd\na\nb\ng\nh\ne\nf\ni");
        let [left, right] = transaction.changes.as_slice() else {
            panic!("two swaps expected")
        };
        assert_eq!(left.range.end, right.range.start);
        assert_eq!(
            transaction.selections_after.selections,
            [Selection::caret(4), Selection::caret(14)]
        );
    }

    #[test]
    fn a_unit_ending_at_the_last_row_without_a_newline_swaps() {
        let unit = |row| if row == 0 { 0..=0 } else { 1..=2 };
        let (text, transaction) = apply(
            "a\nhead\nbody",
            &[Selection::caret(1)],
            LineCommand::MoveDown,
            &unit,
        );
        assert_eq!(text, "head\nbody\na");
        assert_eq!(
            transaction.selections_after,
            SelectionSet::caret(text.len())
        );
        let (text, transaction) = apply(
            "a\nhead\nbody",
            &[Selection::caret(11)],
            LineCommand::MoveUp,
            &unit,
        );
        assert_eq!(text, "head\nbody\na");
        assert_eq!(transaction.selections_after, SelectionSet::caret(9));
    }
}
