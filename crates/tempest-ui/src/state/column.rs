//! Rectangular selections and virtual space, independent of the window toolkit.

use std::ops::Range;
use tempest_text::{
    Buffer, Change, EditCommand, Movement, Selection, SelectionSet, Transaction, UndoGroupToken,
    edit_transaction,
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug)]
struct Boundary {
    byte: usize,
    x: f32,
    after_tab: bool,
}

/// Byte and x coordinates at the grapheme boundaries of one line, excluding its LF.
#[derive(Clone, Debug)]
pub struct LineCells {
    boundaries: Vec<Boundary>,
    cell: f32,
}

pub fn measure(
    line: &str,
    cell: f32,
    tab_width: usize,
    mut glyph_width: impl FnMut(&str) -> f32,
) -> LineCells {
    let tab_width = tab_width.max(1);
    let mut boundaries = vec![Boundary {
        byte: 0,
        x: 0.,
        after_tab: false,
    }];
    let (mut x, mut column) = (0., 0);
    for (byte, grapheme) in line.grapheme_indices(true) {
        let after_tab = grapheme == "\t";
        if after_tab {
            // Tab stops count scalars, as in the renderer's tab expansion.
            let spaces = tab_width - column % tab_width;
            for _ in 0..spaces {
                x += cell;
            }
            column += spaces;
        } else {
            x += if grapheme.is_ascii() {
                cell
            } else {
                glyph_width(grapheme)
            };
            column += grapheme.chars().count();
        }
        boundaries.push(Boundary {
            byte: byte + grapheme.len(),
            x,
            after_tab,
        });
    }
    LineCells { boundaries, cell }
}

impl LineCells {
    pub fn width(&self) -> f32 {
        self.boundaries.last().unwrap().x
    }

    /// An offset inside a grapheme uses the grapheme's leading edge.
    pub fn x_of(&self, byte: usize) -> f32 {
        let right = self.boundaries.partition_point(|point| point.byte <= byte);
        self.boundaries[right - 1].x
    }

    pub fn caret(&self, x: f32) -> (usize, u32) {
        let last = self.boundaries.last().unwrap();
        if x >= last.x {
            return (last.byte, ((x - last.x) / self.cell).round() as u32);
        }
        let right = self.boundaries.partition_point(|point| point.x < x);
        if right == 0 {
            return (0, 0);
        }
        let left = self.boundaries[right - 1];
        let right = self.boundaries[right];
        let half = if right.after_tab {
            self.cell / 2.
        } else {
            (right.x - left.x) / 2.
        };
        (
            if right.x - x < half {
                right.byte
            } else {
                left.byte
            },
            0,
        )
    }

    pub fn span(&self, left: f32, right: f32) -> Range<usize> {
        let start = self.boundaries.partition_point(|point| point.x <= left);
        let end = self.boundaries.partition_point(|point| point.x < right);
        let first = self.boundaries[start.saturating_sub(1)].byte;
        let last = self.boundaries[end.min(self.boundaries.len() - 1)].byte;
        first..last.max(first)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColumnBlock {
    pub anchor: (usize, u32),
    pub head: (usize, u32),
    pub set: SelectionSet,
    /// Missing cells at line ends, in the same order as the selections.
    pub virtual_cells: Vec<u32>,
    /// Edits update the selections before a window can measure their new corners.
    pub(crate) remeasure_corners: bool,
}

impl ColumnBlock {
    pub fn has_virtual_carets(&self) -> bool {
        self.virtual_cells.iter().any(|&cells| cells != 0)
    }

    pub(crate) fn corners(
        &self,
        buffer: &Buffer,
        cells: &mut dyn FnMut(usize) -> LineCells,
        cell: f32,
    ) -> ((usize, u32), (usize, u32)) {
        if !self.remeasure_corners {
            return (self.anchor, self.head);
        }
        let primary = self.set.selections[0];
        let (index, selection) = match self.anchor.0.cmp(&self.head.0) {
            std::cmp::Ordering::Less => self.set.in_document_order().next().unwrap(),
            std::cmp::Ordering::Greater => self.set.in_document_order().last().unwrap(),
            std::cmp::Ordering::Equal => (0, primary),
        };
        let mut anchor = corner(buffer, selection.anchor, cells, cell);
        let mut head = corner(buffer, primary.head, cells, cell);
        anchor.1 = anchor.1.saturating_add(self.virtual_cells[index]);
        head.1 = head.1.saturating_add(self.virtual_cells[0]);
        (anchor, head)
    }
}

pub(crate) fn corner(
    buffer: &Buffer,
    byte: usize,
    cells: &mut dyn FnMut(usize) -> LineCells,
    cell: f32,
) -> (usize, u32) {
    let row = buffer.byte_to_line(byte);
    let offset = byte - buffer.line_to_byte(row);
    (row, (cells(row).x_of(offset) / cell).round() as u32)
}

#[derive(Clone, Default)]
pub struct ColumnState {
    pub mode: bool,
    pub block: Option<ColumnBlock>,
    pub composition_group: Option<UndoGroupToken>,
    /// Document version after padding and the block to restore on cancellation.
    pub composition_before_padding: Option<(u64, ColumnBlock)>,
}

impl ColumnState {
    pub fn block_for(&self, selections: &SelectionSet) -> Option<&ColumnBlock> {
        self.block.as_ref().filter(|block| block.set == *selections)
    }
}

pub fn build(
    buffer: &Buffer,
    anchor: (usize, u32),
    head: (usize, u32),
    visible: &dyn Fn(usize) -> bool,
    cells: &mut dyn FnMut(usize) -> LineCells,
    cell: f32,
) -> (ColumnBlock, bool) {
    let last = buffer.line_count() - 1;
    let anchor = (anchor.0.min(last), anchor.1);
    let head = (head.0.min(last), head.1);
    let rows = head.0.min(anchor.0)..=head.0.max(anchor.0);
    let mut rows: Vec<_> = if head.0 < anchor.0 {
        rows.filter(|&row| visible(row))
            .take(SelectionSet::MAX + 1)
            .collect()
    } else {
        rows.rev()
            .filter(|&row| visible(row))
            .take(SelectionSet::MAX + 1)
            .collect()
    };
    if rows.is_empty() {
        // Both corners can have become hidden since the last layout.
        let row = (0..head.0)
            .rev()
            .chain(head.0 + 1..=last)
            .find(|&row| visible(row))
            .unwrap_or(0);
        rows.push(row);
    }
    let capped = rows.len() > SelectionSet::MAX;
    rows.truncate(SelectionSet::MAX);
    if head.0 >= anchor.0 {
        rows[1..].reverse();
    }
    (
        block_on_rows(buffer, anchor, head, rows, cells, cell),
        capped,
    )
}

fn block_on_rows(
    buffer: &Buffer,
    anchor: (usize, u32),
    head: (usize, u32),
    rows: impl IntoIterator<Item = usize>,
    cells: &mut dyn FnMut(usize) -> LineCells,
    cell: f32,
) -> ColumnBlock {
    let left = anchor.1.min(head.1) as f32 * cell;
    let right = anchor.1.max(head.1) as f32 * cell;
    let (selections, virtual_cells) = rows
        .into_iter()
        .map(|row| {
            let line = cells(row);
            let start = buffer.line_to_byte(row);
            if anchor.1 == head.1 || left >= line.width() {
                let (byte, missing) = line.caret(left);
                return (Selection::caret(start + byte), missing);
            }
            let span = line.span(left, right);
            let a = start + span.start;
            let b = start + span.end;
            let selection = if anchor.1 < head.1 {
                Selection { anchor: a, head: b }
            } else {
                Selection { anchor: b, head: a }
            };
            (selection, 0)
        })
        .unzip();
    ColumnBlock {
        anchor,
        head,
        set: SelectionSet { selections },
        virtual_cells,
        remeasure_corners: false,
    }
}

pub fn add(base: &SelectionSet, block: ColumnBlock) -> (SelectionSet, bool) {
    let mut set = block.set;
    set.selections.extend_from_slice(&base.selections);
    let before = (set.selections.len() > SelectionSet::MAX).then(|| set.clone());
    set.normalize();
    let capped = before.is_some_and(|before| {
        let mut kept = set.in_document_order().map(|(_, s)| s.range()).peekable();
        before.in_document_order().any(|(_, selection)| {
            let range = selection.range();
            while kept
                .peek()
                .is_some_and(|k| k.end < range.start || (k.end == range.start && !range.is_empty()))
            {
                kept.next();
            }
            kept.peek()
                .is_none_or(|k| k.start > range.start || k.end < range.end)
        })
    });
    (set, capped)
}

/// Apply index-aligned edits on distinct lines, preserving the primary and sidecar order.
/// The operation returns post-edit offsets before applying earlier lines' shifts.
fn edit_block(
    block: &ColumnBlock,
    mut edit: impl FnMut(Selection, &mut u32) -> (Selection, Option<Change>),
) -> (Transaction, ColumnBlock) {
    let mut after = block.clone();
    let mut changes = Vec::new();
    let mut delta = 0;
    for (index, selection) in block.set.in_document_order() {
        let (next, change) = edit(selection, &mut after.virtual_cells[index]);
        after.set.selections[index] = Selection {
            anchor: next.anchor.checked_add_signed(delta).unwrap(),
            head: next.head.checked_add_signed(delta).unwrap(),
        };
        if let Some(change) = change {
            delta += change.text().len() as isize - change.range.len() as isize;
            changes.push(change);
        }
    }
    (
        Transaction::new(changes, block.set.clone(), after.set.clone()),
        after,
    )
}

/// The column typing path is for blocks with virtual space. Callers route other
/// blocks through the ordinary typing path so pairing and indentation still run.
pub fn insert(_buffer: &Buffer, block: &ColumnBlock, text: &str) -> (Transaction, ColumnBlock) {
    edit_block(block, |selection, missing| {
        let range = selection.range();
        let mut replacement = " ".repeat(std::mem::take(missing) as usize);
        replacement.push_str(text);
        let change = Change::new(range, replacement);
        let after = Selection::caret(change.range.start + change.text().len());
        let changed = !change.range.is_empty() || !change.text().is_empty();
        (after, changed.then_some(change))
    })
}

#[derive(Debug)]
pub enum Erase {
    Edit(Transaction, ColumnBlock),
    Moved(ColumnBlock),
    Nothing,
}

pub fn backspace(buffer: &Buffer, block: &ColumnBlock) -> Erase {
    erase(buffer, block, EditCommand::Backspace)
}

pub fn delete(buffer: &Buffer, block: &ColumnBlock) -> Erase {
    erase(buffer, block, EditCommand::Delete)
}

fn erase(buffer: &Buffer, block: &ColumnBlock, command: EditCommand<'_>) -> Erase {
    let back = command == EditCommand::Backspace;
    let (tx, mut after) = edit_block(block, |selection, missing| {
        if *missing != 0 {
            *missing -= u32::from(back);
            return (selection, None);
        }
        let row = buffer.byte_to_line(selection.head);
        let start = buffer.line_to_byte(row);
        let end = buffer.line_to_byte(row + 1) - usize::from(row + 1 < buffer.line_count());
        // Rectangle erasure stays on the selected lines, including at a folded header.
        if selection.is_empty() && selection.head == if back { start } else { end } {
            return (selection, None);
        }
        let mut tx = edit_transaction(buffer, selection, command).expect("valid block selection");
        let change = tx.changes.pop().map(|mut change| {
            // A literal CR inserted before the LF can share its grapheme.
            change.range.end = change.range.end.min(end);
            change
        });
        (tx.selections_after.selections[0], change)
    });
    if !tx.changes.is_empty() {
        Erase::Edit(tx, after)
    } else if after.virtual_cells != block.virtual_cells {
        after.anchor.1 = after.anchor.1.saturating_sub(1);
        after.head.1 = after.head.1.saturating_sub(1);
        Erase::Moved(after)
    } else {
        Erase::Nothing
    }
}

pub fn pad(_buffer: &Buffer, block: &ColumnBlock) -> Option<(Transaction, ColumnBlock)> {
    block.has_virtual_carets().then(|| {
        edit_block(block, |selection, missing| {
            let count = std::mem::take(missing) as usize;
            let change = (count != 0)
                .then(|| Change::new(selection.head..selection.head, " ".repeat(count)));
            (
                Selection {
                    anchor: selection.anchor + count,
                    head: selection.head + count,
                },
                change,
            )
        })
    })
}

pub fn paste(
    buffer: &Buffer,
    block: &ColumnBlock,
    text: &str,
    metadata: Option<&str>,
) -> (Transaction, ColumnBlock) {
    let Some((padding, mut after)) = pad(buffer, block) else {
        let tx = super::clipboard::paste(buffer, &block.set, text, metadata)
            .expect("valid block selection");
        let mut after = block.clone();
        after.set = tx.selections_after.clone();
        after.virtual_cells.resize(after.set.selections.len(), 0);
        return (tx, after);
    };
    let mut padded = buffer.snapshot();
    padding
        .apply(&mut padded, &mut block.set.clone())
        .expect("valid column padding");
    let paste = super::clipboard::paste(&padded, &after.set, text, metadata)
        .expect("valid padded block selection");
    let mut changes = Vec::with_capacity(padding.changes.len() + paste.changes.len());
    let mut pads = padding.changes.into_iter().peekable();
    let mut shift = 0;
    for mut change in paste.changes {
        // Clipboard replacements start at the padded caret. A linewise paste can
        // instead start before padding, even at the same byte on an empty line.
        while pads
            .peek()
            .is_some_and(|pad| pad.range.start + shift + pad.text().len() <= change.range.start)
        {
            let pad = pads.next().unwrap();
            shift += pad.text().len();
            changes.push(pad);
        }
        change.range = change.range.start - shift..change.range.end - shift;
        changes.push(change);
    }
    changes.extend(pads);
    after.set = paste.selections_after;
    after.virtual_cells.resize(after.set.selections.len(), 0);
    (
        Transaction::new(changes, block.set.clone(), after.set.clone()),
        after,
    )
}

pub fn step(
    buffer: &Buffer,
    block: &ColumnBlock,
    movement: Movement,
    extend: bool,
    visible: &dyn Fn(usize) -> bool,
    cells: &mut dyn FnMut(usize) -> LineCells,
    cell: f32,
) -> (ColumnBlock, bool) {
    let (mut anchor, mut head) = block.corners(buffer, cells, cell);
    let horizontal = matches!(movement, Movement::Left | Movement::Right);
    let vertical = matches!(movement, Movement::Up | Movement::Down);
    if extend {
        if horizontal {
            head.1 = step_cell(head.1, movement);
        } else if vertical {
            head.0 = step_row(head.0, buffer.line_count(), movement, visible);
        } else {
            return (block.clone(), false);
        }
        let (mut block, capped) = build(buffer, anchor, head, visible, cells, cell);
        let primary = block.set.selections[0];
        // On the head row a keyboard extension can move the active caret into
        // virtual space even when the whole interval is beyond the line end.
        if head.1 > anchor.1 && primary.is_empty() && buffer.byte_to_line(primary.head) == head.0 {
            let (_, missing) = cells(head.0).caret(head.1 as f32 * cell);
            block.virtual_cells[0] = missing;
        }
        return (block, capped);
    }
    if !(horizontal || vertical) {
        return (block.clone(), false);
    }

    let mut moved = block.clone();
    for (index, &selection) in block.set.selections.iter().enumerate() {
        let row = buffer.byte_to_line(selection.head);
        let start = buffer.line_to_byte(row);
        let line = cells(row);
        let missing = block.virtual_cells[index];
        let (byte, missing) = if vertical {
            let target = step_row(row, buffer.line_count(), movement, visible);
            if target == row {
                (selection.head, missing)
            } else {
                let x = line.x_of(selection.head - start) + missing as f32 * cell;
                let (byte, missing) = cells(target).caret(x);
                (buffer.line_to_byte(target) + byte, missing)
            }
        } else if !selection.is_empty() {
            let range = selection.range();
            (
                if movement == Movement::Left {
                    range.start
                } else {
                    range.end
                },
                0,
            )
        } else if missing != 0
            || (movement == Movement::Right
                && selection.head - start == line.boundaries.last().unwrap().byte)
        {
            (selection.head, step_cell(missing, movement))
        } else {
            let offset = selection.head - start;
            let right = line.boundaries.partition_point(|point| point.byte < offset);
            let target = if movement == Movement::Left {
                right.saturating_sub(1)
            } else {
                right + usize::from(line.boundaries[right].byte == offset)
            };
            (start + line.boundaries[target].byte, 0)
        };
        moved.set.selections[index] = Selection::caret(byte);
        moved.virtual_cells[index] = missing;
    }
    // Vertical movement can converge on a visible line at the document edge.
    // Keep the primary first and the virtual state of the surviving caret.
    let mut order: Vec<_> = moved.set.in_document_order().collect();
    order.dedup_by_key(|(_, selection)| selection.head);
    let primary = order.iter().position(|(index, _)| *index == 0).unwrap();
    let primary = order.remove(primary);
    order.insert(0, primary);
    let (selections, virtual_cells) = order
        .into_iter()
        .map(|(index, selection)| (selection, moved.virtual_cells[index]))
        .unzip();
    moved.set.selections = selections;
    moved.virtual_cells = virtual_cells;
    if vertical {
        anchor.0 = step_row(anchor.0, buffer.line_count(), movement, visible);
        head.0 = step_row(head.0, buffer.line_count(), movement, visible);
    } else {
        let byte = moved.set.selections[0].head;
        let row = buffer.byte_to_line(byte);
        let x = cells(row).x_of(byte - buffer.line_to_byte(row));
        let column = ((x / cell).round() as u32).saturating_add(moved.virtual_cells[0]);
        anchor.1 = column;
        head.1 = column;
    }
    moved.anchor = anchor;
    moved.head = head;
    moved.remeasure_corners = false;
    (moved, false)
}

fn step_cell(column: u32, movement: Movement) -> u32 {
    if movement == Movement::Left {
        column.saturating_sub(1)
    } else {
        column.saturating_add(1)
    }
}

fn step_row(
    row: usize,
    lines: usize,
    movement: Movement,
    visible: &dyn Fn(usize) -> bool,
) -> usize {
    if movement == Movement::Up {
        (0..row).rev().find(|&row| visible(row)).unwrap_or(row)
    } else {
        (row + 1..lines).find(|&row| visible(row)).unwrap_or(row)
    }
}

/// Map offsets using sorted secondary edits expressed as (OS end, byte delta).
/// Bytes in the removed tail map to the end of its painted replacement.
pub fn os_to_paint(byte: usize, secondary: &[(usize, isize)]) -> usize {
    let mut shift = 0;
    for &(end, delta) in secondary {
        if byte < end {
            return byte
                .min(end.saturating_add_signed(delta.min(0)))
                .saturating_add_signed(shift);
        }
        shift += delta;
    }
    byte.saturating_add_signed(shift)
}

/// Positions inside added text map to the corresponding OS edit boundary.
pub fn paint_to_os(byte: usize, secondary: &[(usize, isize)]) -> usize {
    let mut shift = 0;
    for &(end, delta) in secondary {
        if byte < end.saturating_add_signed(shift + delta) {
            return byte.saturating_add_signed(-shift).min(end);
        }
        shift += delta;
    }
    byte.saturating_add_signed(-shift)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{
        documents::{DocumentEdit, Documents},
        editor::LineSegments,
        folds::{Fold, FoldCache, Folds},
    };
    use std::time::Duration;
    use tempest_text::{EditKind, UndoHistory};

    const CELL: f32 = 8.;

    fn widths(grapheme: &str) -> f32 {
        if grapheme == "世" { 13. } else { CELL }
    }

    fn line(buffer: &Buffer, row: usize) -> LineCells {
        let text = buffer.line(row).unwrap().to_string();
        measure(text.strip_suffix('\n').unwrap_or(&text), CELL, 4, widths)
    }

    fn rectangle(buffer: &Buffer, anchor: (usize, u32), head: (usize, u32)) -> ColumnBlock {
        build(
            buffer,
            anchor,
            head,
            &|_| true,
            &mut |row| line(buffer, row),
            CELL,
        )
        .0
    }

    fn apply(buffer: &mut Buffer, block: &ColumnBlock, transaction: &Transaction) -> SelectionSet {
        let mut set = block.set.clone();
        transaction.apply(buffer, &mut set).unwrap();
        set
    }

    fn heads_by_row(buffer: &Buffer, block: &ColumnBlock) -> Vec<(usize, usize, u32)> {
        block
            .set
            .in_document_order()
            .map(|(index, selection)| {
                let row = buffer.byte_to_line(selection.head);
                (
                    row,
                    selection.head - buffer.line_to_byte(row),
                    block.virtual_cells[index],
                )
            })
            .collect()
    }

    #[test]
    fn a_block_over_five_lines_has_five_carets_in_one_column() {
        let buffer = Buffer::new("abc\ndef\nghi\njkl\nmno");
        for (anchor, head) in [(0, 4), (4, 0)] {
            let block = rectangle(&buffer, (anchor, 2), (head, 2));
            assert_eq!(
                heads_by_row(&buffer, &block),
                [(0, 2, 0), (1, 2, 0), (2, 2, 0), (3, 2, 0), (4, 2, 0)]
            );
            assert_eq!(
                block.set.selections[0],
                Selection::caret(buffer.line_to_byte(head) + 2)
            );
        }
    }

    #[test]
    fn short_lines_get_virtual_carets() {
        let buffer = Buffer::new("abcdefghijk\nabc\n");
        let block = rectangle(&buffer, (0, 10), (2, 10));
        assert_eq!(
            heads_by_row(&buffer, &block),
            [(0, 10, 0), (1, 3, 7), (2, 0, 10)]
        );
        assert_eq!(block.virtual_cells, [10, 0, 7]);
    }

    #[test]
    fn tabs_align_by_the_renderers_stops() {
        let buffer = Buffer::new("\tx\n    x");
        let block = rectangle(&buffer, (0, 4), (1, 4));
        assert_eq!(heads_by_row(&buffer, &block), [(0, 1, 0), (1, 4, 0)]);
        assert_eq!(line(&buffer, 0).x_of(1), line(&buffer, 1).x_of(4));
    }

    #[test]
    fn a_caret_inside_a_tab_follows_the_click_rule() {
        let line = measure("\tx", CELL, 4, widths);
        assert_eq!(line.caret(24.), (0, 0));
        assert_eq!(line.caret(27.), (0, 0));
        assert_eq!(line.caret(28.), (0, 0));
        assert_eq!(line.caret(29.), (1, 0));
        assert_eq!(line.span(8., 16.), 0..1);
    }

    #[test]
    fn a_block_edge_inside_a_wide_glyph_selects_it_whole() {
        let line = measure("a世b", CELL, 4, widths);
        assert_eq!(line.span(0., 16.), 0..4);
        assert_eq!(line.span(16., 24.), 1..5);
        let buffer = Buffer::new("a世b");
        let block = rectangle(&buffer, (0, 3), (0, 2));
        assert_eq!(block.set.selections[0], Selection { anchor: 5, head: 1 });
    }

    #[test]
    fn composed_and_decomposed_vietnamese_never_split_a_grapheme() {
        for grapheme in ["ế", "e\u{302}\u{301}"] {
            let text = format!("a{grapheme}z");
            let line = measure(&text, CELL, 4, widths);
            assert_eq!(line.caret(11.), (1, 0));
            assert_eq!(line.caret(13.), (1 + grapheme.len(), 0));
            assert_eq!(line.span(10., 14.), 1..1 + grapheme.len());
            assert_eq!(line.x_of(2), CELL);
        }
    }

    #[test]
    fn the_nfd_tab_stop_matches_the_renderer() {
        let text = "e\u{302}\u{301}\t";
        let line = measure(text, CELL, 4, widths);
        assert_eq!(
            line.x_of(text.len()),
            LineSegments::new(text, CELL, 4, widths).width
        );
        assert_eq!(line.width(), CELL * 2.);
    }

    #[test]
    fn folded_lines_are_skipped() {
        let buffer = Buffer::new("abc\ndef\nghi\njkl");
        let mut folds = Folds::default();
        assert!(folds.insert(
            &buffer,
            Fold {
                start: 3,
                end: 11,
                closer: None
            }
        ));
        let (block, capped) = build(
            &buffer,
            (0, 1),
            (3, 1),
            &|row| !folds.map().is_hidden(row),
            &mut |row| line(&buffer, row),
            CELL,
        );
        assert!(!capped);
        assert_eq!(heads_by_row(&buffer, &block), [(0, 1, 0), (3, 1, 0)]);
    }

    #[test]
    fn a_block_is_capped_at_the_selection_limit() {
        let buffer = Buffer::new(&"a\n".repeat(1199));
        let mut measured = 0;
        let (block, capped) = build(
            &buffer,
            (0, 0),
            (1199, 0),
            &|_| true,
            &mut |row| {
                measured += 1;
                line(&buffer, row)
            },
            CELL,
        );
        assert!(capped);
        assert_eq!(measured, SelectionSet::MAX);
        assert_eq!(block.set.selections.len(), SelectionSet::MAX);
        assert_eq!(block.set.selections[0].head, buffer.line_to_byte(1199));
        assert_eq!(block.set.selections[1].head, buffer.line_to_byte(200));
    }

    #[test]
    fn a_block_over_a_folded_region_header_pads_the_header_without_unfolding() {
        let mut documents = Documents::default();
        let id = documents
            .request_open("regions.ts".into(), None)
            .unwrap()
            .id;
        let doc = documents.get_mut(id).unwrap();
        let buffer =
            Buffer::new("//#region small\n  const hidden = 1;\n//#endregion\nconst visible = 2;");
        let language = tempest_syntax::language_for_path(&doc.path).unwrap();
        let syntax = tempest_syntax::SyntaxState::new(language, &buffer).unwrap();
        let candidate =
            tempest_syntax::structure::fold_at(&syntax.snapshot(), &buffer, language.id, 0)
                .unwrap();
        let fold = Fold::from_candidate(&buffer, &candidate).unwrap();
        let header_end = fold.start;
        assert!(doc.folds.insert(&buffer, fold));
        let (block, _) = build(
            &buffer,
            (0, 18),
            (3, 18),
            &|row| !doc.folds.map().is_hidden(row),
            &mut |row| line(&buffer, row),
            CELL,
        );
        assert_eq!(block.virtual_cells, [0, 3]);
        let (tx, after) = insert(&buffer, &block, "x");
        doc.buffer = Some(buffer);
        doc.selections = block.set;
        doc.apply(DocumentEdit::Column(&tx), EditKind::Typing, Duration::ZERO)
            .unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        assert_eq!(
            buffer.to_string(),
            "//#region small   x\n  const hidden = 1;\n//#endregion\nconst visible = 2;x"
        );
        assert_eq!(doc.selections, after.set);
        assert_eq!(doc.folds.header(0).unwrap().start, header_end + 4);
        assert!(!doc.folds.suspect_windows(buffer).is_empty());
        let syntax = tempest_syntax::SyntaxState::new(language, buffer).unwrap();
        let candidate =
            tempest_syntax::structure::fold_at(&syntax.snapshot(), buffer, language.id, 0).unwrap();
        doc.folds
            .validate(&[Fold::from_candidate(buffer, &candidate).unwrap()]);
        assert_eq!(doc.folds.header(0).unwrap().start, header_end + 4);
        assert!(doc.folds.map().is_hidden(1));
        assert!(doc.folds.map().is_hidden(2));
        assert!(
            FoldCache::default()
                .effective(&doc.folds, doc.version, 0, buffer, &doc.selections, None,)
                .is_none()
        );
    }

    #[test]
    fn typing_pads_short_lines_in_one_transaction() {
        let original = "abcdef\na\nabc";
        let mut buffer = Buffer::new(original);
        let block = rectangle(&buffer, (0, 4), (2, 4));
        let (tx, after) = insert(&buffer, &block, "世");
        assert_eq!(tx.changes.len(), 3);
        let mut history = UndoHistory::new(Duration::from_millis(500));
        let mut set = block.set.clone();
        history
            .apply(&tx, &mut buffer, &mut set, EditKind::Typing, Duration::ZERO)
            .unwrap();
        assert_eq!(buffer.to_string(), "abcd世ef\na   世\nabc 世");
        assert_eq!(set, after.set);
        assert!(!after.has_virtual_carets());
        assert_eq!(
            heads_by_row(&buffer, &after),
            [(0, 7, 0), (1, 7, 0), (2, 7, 0)]
        );
        assert_eq!(history.undo(&mut buffer, &mut set).unwrap().len(), 1);
        assert_eq!(buffer.to_string(), original);
        assert_eq!(set, block.set);
        assert!(!history.can_undo());
    }

    #[test]
    fn padding_is_spaces_even_with_tabs_configured() {
        let mut buffer = Buffer::new("\t\na");
        let block = rectangle(&buffer, (0, 6), (1, 6));
        let (tx, after) = pad(&buffer, &block).unwrap();
        assert_eq!(
            tx.changes.iter().map(Change::text).collect::<Vec<_>>(),
            ["  ", "     "]
        );
        apply(&mut buffer, &block, &tx);
        assert_eq!(buffer.to_string(), "\t  \na     ");
        assert!(!after.has_virtual_carets());
        assert!(pad(&buffer, &after).is_none());
    }

    #[test]
    fn backspace_in_virtual_space_moves_left_without_editing() {
        let buffer = Buffer::new("ab\nabc");
        let block = rectangle(&buffer, (0, 4), (1, 4));
        let Erase::Moved(after) = backspace(&buffer, &block) else {
            panic!("expected a move")
        };
        assert_eq!(after.set, block.set);
        assert_eq!(after.virtual_cells, [0, 1]);
        assert_eq!(after.anchor, (0, 3));
        assert_eq!(after.head, (1, 3));
        assert!(matches!(delete(&buffer, &block), Erase::Nothing));
    }

    #[test]
    fn backspace_on_real_carets_deletes_one_grapheme_per_line() {
        let mut buffer = Buffer::new("aế\nae\u{302}\u{301}\nab");
        let block = rectangle(&buffer, (0, 2), (2, 2));
        let Erase::Edit(tx, after) = backspace(&buffer, &block) else {
            panic!("expected an edit")
        };
        assert_eq!(apply(&mut buffer, &block, &tx), after.set);
        assert_eq!(buffer.to_string(), "a\na\na");
        assert_eq!(after.virtual_cells, [0; 3]);
    }

    #[test]
    fn delete_on_a_virtual_caret_does_nothing_for_that_line() {
        let mut buffer = Buffer::new("abc\na\nxyz");
        let block = rectangle(&buffer, (0, 2), (2, 2));
        let Erase::Edit(tx, after) = delete(&buffer, &block) else {
            panic!("expected an edit")
        };
        assert_eq!(apply(&mut buffer, &block, &tx), after.set);
        assert_eq!(buffer.to_string(), "ab\na\nxy");
        assert_eq!(after.virtual_cells, [0, 0, 1]);
    }

    #[test]
    fn deleting_an_inserted_carriage_return_keeps_the_line_separator() {
        let mut buffer = Buffer::new("a\nb");
        buffer.insert(1, "\r").unwrap();
        let block = rectangle(&buffer, (0, 1), (1, 1));
        let Erase::Edit(tx, after) = delete(&buffer, &block) else {
            panic!("expected an edit");
        };
        assert_eq!(apply(&mut buffer, &block, &tx), after.set);
        assert_eq!(buffer.to_string(), "a\nb");
    }

    #[test]
    fn a_non_empty_block_on_a_short_line_replaces_only_the_real_part() {
        let mut buffer = Buffer::new("abcde\nabc\na\n");
        let block = rectangle(&buffer, (0, 2), (3, 4));
        assert_eq!(block.set.selections[2].range(), 8..9);
        assert_eq!(block.virtual_cells, [2, 0, 0, 1]);
        let (tx, _) = insert(&buffer, &block, "!");
        apply(&mut buffer, &block, &tx);
        assert_eq!(buffer.to_string(), "ab!e\nab!\na !\n  !");
    }

    #[test]
    fn paste_distributes_one_line_per_caret_when_counts_match() {
        let mut buffer = Buffer::new("abc\na\n");
        let block = rectangle(&buffer, (2, 2), (0, 3));
        let (tx, after) = paste(&buffer, &block, "one\r\ntwo\r\n世", None);
        assert_eq!(apply(&mut buffer, &block, &tx), after.set);
        assert_eq!(buffer.to_string(), "abone\na two\n  世");
        assert!(!after.has_virtual_carets());
        let undo = tx
            .apply(&mut Buffer::new("abc\na\n"), &mut block.set.clone())
            .unwrap()
            .invert();
        undo.apply(&mut buffer, &mut after.set.clone()).unwrap();
        assert_eq!(buffer.to_string(), "abc\na\n");
    }

    #[test]
    fn linewise_paste_on_an_empty_line_inserts_before_padding() {
        let source = Buffer::new("copy\n");
        let (_, metadata, _) =
            super::super::clipboard::copy(&source, &SelectionSet::caret(0)).unwrap();
        let mut buffer = Buffer::new("a\n");
        let block = rectangle(&buffer, (1, 2), (1, 2));
        let (tx, after) = paste(&buffer, &block, "copy\n", metadata.as_deref());
        assert_eq!(apply(&mut buffer, &block, &tx), after.set);
        assert_eq!(buffer.to_string(), "a\ncopy\n  ");
        assert_eq!(after.set.selections[0].head, buffer.len_bytes());
    }

    #[test]
    fn the_sidecar_is_valid_only_for_its_own_selection_set() {
        let buffer = Buffer::new("abc\na");
        let block = rectangle(&buffer, (0, 2), (1, 2));
        let state = ColumnState {
            block: Some(block.clone()),
            ..Default::default()
        };
        assert_eq!(state.block_for(&block.set), Some(&block));
        assert!(state.block_for(&SelectionSet::caret(0)).is_none());
    }

    #[test]
    fn only_blocks_with_virtual_carets_need_the_padding_typing_path() {
        let buffer = Buffer::new("abc\na");
        assert!(!rectangle(&buffer, (0, 1), (1, 1)).has_virtual_carets());
        assert!(rectangle(&buffer, (0, 2), (1, 2)).has_virtual_carets());
    }

    #[test]
    fn typing_a_paren_on_a_padded_block_inserts_it_once_per_line() {
        let mut buffer = Buffer::new("ab\n");
        let block = rectangle(&buffer, (0, 2), (1, 2));
        let (tx, _) = insert(&buffer, &block, "(");
        apply(&mut buffer, &block, &tx);
        assert_eq!(buffer.to_string(), "ab(\n  (");
    }

    #[test]
    fn extending_a_block_skips_hidden_rows_and_plain_arrows_move_each_caret() {
        let buffer = Buffer::new("abc\nfolded\na\n\tx");
        let visible = |row| row != 1;
        let mut cells = |row| line(&buffer, row);
        let initial = rectangle(&buffer, (0, 2), (0, 2));
        let (block, _) = step(
            &buffer,
            &initial,
            Movement::Down,
            true,
            &visible,
            &mut cells,
            CELL,
        );
        assert_eq!(heads_by_row(&buffer, &block), [(0, 2, 0), (2, 1, 1)]);
        let (moved, _) = step(
            &buffer,
            &block,
            Movement::Right,
            false,
            &visible,
            &mut cells,
            CELL,
        );
        assert_eq!(heads_by_row(&buffer, &moved), [(0, 3, 0), (2, 1, 2)]);
        let tab = rectangle(&buffer, (3, 0), (3, 0));
        let (across, _) = step(
            &buffer,
            &tab,
            Movement::Right,
            false,
            &visible,
            &mut cells,
            CELL,
        );
        assert_eq!(heads_by_row(&buffer, &across), [(3, 1, 0)]);
    }

    #[test]
    fn adding_a_block_preserves_the_new_primary_and_only_reports_actual_truncation() {
        let buffer = Buffer::new(&"a\n".repeat(1001));
        let base = rectangle(&buffer, (0, 0), (998, 0)).set;
        let overlap = rectangle(&buffer, (997, 0), (999, 0));
        let (set, capped) = add(&base, overlap);
        assert!(!capped);
        assert_eq!(set.selections.len(), SelectionSet::MAX);
        assert_eq!(set.selections[0].head, buffer.line_to_byte(999));
        let (set, capped) = add(&set, rectangle(&buffer, (1000, 0), (1000, 0)));
        assert!(capped);
        assert_eq!(set.selections[0].head, buffer.line_to_byte(1000));
    }

    #[test]
    fn os_and_paint_offsets_round_trip() {
        let secondary = [(3, 2), (11, -2), (15, 4)];
        for byte in (0..20).filter(|byte| !(9..11).contains(byte)) {
            assert_eq!(paint_to_os(os_to_paint(byte, &secondary), &secondary), byte);
        }
        assert_eq!(os_to_paint(3, &secondary), 5);
        assert_eq!(paint_to_os(4, &secondary), 3);
        assert_eq!(os_to_paint(10, &secondary), 11);
        assert_eq!(paint_to_os(11, &secondary), 11);
    }
}
