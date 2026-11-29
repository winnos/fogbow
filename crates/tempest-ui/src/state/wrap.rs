//! Soft wrap geometry over the fold map, independent of window layout.

use std::ops::Range;

use tempest_text::{AppliedEdit, AppliedTransaction, Buffer};
use unicode_segmentation::UnicodeSegmentation;

use super::folds::DisplayMap;

pub struct Width<'a> {
    pub cell: f32,
    pub tab_width: usize,
    pub glyph: &'a mut dyn FnMut(&str) -> f32,
    /// Additional advance before a line-relative byte. None enables the ASCII fast path.
    pub extra_before: Option<&'a dyn Fn(usize) -> f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Break {
    pub byte: u32,
    /// Tab expansion column, counting Unicode scalars and expanded tab stops.
    pub column: u32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Affinity {
    #[default]
    Downstream,
    Upstream,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowSlice {
    pub display: usize,
    pub line: usize,
    /// Absolute byte range, excluding the line separator.
    pub bytes: Range<usize>,
    pub first: bool,
    pub last: bool,
    pub indent: f32,
    pub column: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WrapKey {
    pub version: u64,
    pub width: f32,
    pub cell: f32,
    pub tab_width: usize,
    /// Changes when shaped advances can change independently of the cell width.
    pub metrics_revision: u64,
}

struct Measured {
    end: Break,
    advance: f64,
    whitespace: usize,
}

#[cfg(test)]
thread_local! {
    static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Breaks and the indent for subsequent rows of one logical line.
pub fn breaks(line: &str, width: f32, w: &mut Width<'_>) -> (Vec<Break>, f32) {
    if w.extra_before.is_none()
        && line.len() as f32 * w.cell <= width
        && line.is_ascii()
        && !line.contains('\t')
    {
        return (Vec::new(), 0.);
    }
    #[cfg(test)]
    SCANNED.set(SCANNED.get() + 1);

    let tab_width = w.tab_width.max(1);
    let leading = line.len() - line.trim_start_matches(char::is_whitespace).len();
    let mut measured = Vec::new();
    let (mut advance, mut indent, mut column, mut whitespace) = (0_f64, 0_f64, 0, 0);
    for (byte, grapheme) in line.grapheme_indices(true) {
        let glyph = if grapheme == "\t" {
            let spaces = tab_width - column % tab_width;
            column += spaces;
            spaces as f32 * w.cell
        } else {
            column += grapheme.chars().count();
            if grapheme.is_ascii() {
                w.cell
            } else {
                (w.glyph)(grapheme)
            }
        };
        let end = byte + grapheme.len();
        if end <= leading {
            indent += f64::from(glyph);
        }
        advance += f64::from(glyph) + f64::from(w.extra_before.map_or(0., |extra| extra(byte)));
        if grapheme.chars().all(char::is_whitespace) {
            whitespace = measured.len() + 1;
        }
        measured.push(Measured {
            end: Break {
                byte: end as u32,
                column: column as u32,
            },
            advance,
            whitespace,
        });
    }

    let width = f64::from(width.max(0.));
    let indent = indent.min(width / 2.) as f32;
    let mut points = Vec::new();
    let (mut start, mut available, mut origin) = (0, width, 0.);
    while start < measured.len() {
        let limit = origin + available;
        let fit = start + measured[start..].partition_point(|g| g.advance <= limit);
        if fit == measured.len() {
            break;
        }
        let end = if fit == start {
            start + 1
        } else {
            let whitespace = measured[fit - 1].whitespace;
            if whitespace > start { whitespace } else { fit }
        };
        if end == measured.len() {
            break;
        }
        points.push(measured[end - 1].end);
        origin = measured[end - 1].advance;
        available = width - f64::from(indent);
        start = end;
    }
    let indent = if points.is_empty() { 0. } else { indent };
    (points, indent)
}

#[derive(Clone, Debug, PartialEq)]
struct LineWrap {
    line: usize,
    breaks: Vec<Break>,
    indent: f32,
}

impl LineWrap {
    fn measure(buffer: &Buffer, line: usize, width: f32, w: &mut Width<'_>) -> Option<Self> {
        let slice = buffer.line(line).expect("wrap line is in the buffer");
        let first = slice.chunks().next().unwrap_or_default();
        let owned;
        let text = if first.len() == slice.len_bytes() {
            first
        } else {
            owned = slice.to_string();
            &owned
        };
        let (breaks, indent) = breaks(text.strip_suffix('\n').unwrap_or(text), width, w);
        (!breaks.is_empty()).then_some(Self {
            line,
            breaks,
            indent,
        })
    }
}

#[derive(Clone, Debug)]
struct Prefix {
    line: usize,
    /// The display row after this line, including its continuations.
    end: usize,
    /// Continuation rows up to and including this line.
    extra: usize,
}

#[derive(Clone, Debug)]
pub struct WrapMap {
    key: WrapKey,
    folds: DisplayMap,
    line_count: usize,
    entries: Vec<LineWrap>,
    prefix: Vec<Prefix>,
    dirty: Vec<Range<usize>>,
    shifted_from: Option<usize>,
    preview: bool,
}

impl WrapMap {
    pub fn build(
        buffer: &Buffer,
        folds: &DisplayMap,
        width: f32,
        w: &mut Width<'_>,
        key: WrapKey,
    ) -> Self {
        debug_assert_eq!(key.width, width);
        let line_count = buffer.line_count();
        let mut map = Self {
            key,
            folds: folds.clone(),
            line_count,
            entries: (0..line_count)
                .filter_map(|line| LineWrap::measure(buffer, line, width, w))
                .collect(),
            prefix: Vec::new(),
            dirty: Vec::new(),
            shifted_from: None,
            preview: false,
        };
        map.reindex(0);
        map
    }

    /// The edit stream advances the expected version. Geometry is usable after refresh.
    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        for record in records.iter().filter(|record| !record.edits.is_empty()) {
            for edit in &record.edits {
                self.edit_lines(edit);
            }
            self.key.version += 1;
        }
    }

    fn edit_lines(&mut self, edit: &AppliedEdit) {
        let start = edit.start_position.row;
        let old_end = edit.old_end_position.row + 1;
        let new_end = edit.new_end_position.row + 1;
        let shift = |line: usize| line - old_end + new_end;

        // Edit points are sequential. Keep the pending ranges in the same
        // coordinates as the next edit, merging ranges that now touch.
        let first = self.dirty.partition_point(|range| range.end < start);
        let after = self.dirty.partition_point(|range| range.start <= old_end);
        let mut range = start..new_end;
        if first < after {
            range.start = start.min(self.dirty[first].start);
            range.end += self.dirty[after - 1].end.saturating_sub(old_end);
        }
        self.dirty.splice(first..after, [range]);

        if new_end != old_end {
            for range in &mut self.dirty[first + 1..] {
                *range = shift(range.start)..shift(range.end);
            }
            let first = self.entries.partition_point(|entry| entry.line < start);
            let after = self.entries.partition_point(|entry| entry.line < old_end);
            self.entries.drain(first..after);
            for entry in &mut self.entries[first..] {
                entry.line = shift(entry.line);
            }
            self.shifted_from = Some(self.shifted_from.map_or(start, |line| line.min(start)));
        }
    }

    /// Measure pending lines for the expected buffer version and project them over its folds.
    pub fn refresh(&mut self, buffer: &Buffer, folds: &DisplayMap, w: &mut Width<'_>) {
        debug_assert_eq!(self.key.cell, w.cell);
        debug_assert_eq!(self.key.tab_width, w.tab_width);

        let mut changed = self.shifted_from.take();
        for range in self.dirty.drain(..) {
            let first = self
                .entries
                .partition_point(|entry| entry.line < range.start);
            let after = self.entries.partition_point(|entry| entry.line < range.end);
            let replacement: Vec<_> = range
                .filter_map(|line| LineWrap::measure(buffer, line, self.key.width, w))
                .collect();
            let previous = &self.entries[first..after];
            let same = previous
                .iter()
                .zip(&replacement)
                .take_while(|(old, new)| old == new)
                .count();
            if let Some(line) = previous
                .get(same)
                .into_iter()
                .chain(replacement.get(same))
                .map(|entry| entry.line)
                .min()
            {
                changed = Some(changed.map_or(line, |before| before.min(line)));
                self.entries.splice(first..after, replacement);
            }
        }

        if self.folds != *folds {
            if let Some(line) =
                first_fold_change(&self.folds, self.line_count, folds, buffer.line_count())
            {
                changed = Some(changed.map_or(line, |before| before.min(line)));
            }
            self.folds = folds.clone();
        }
        self.line_count = buffer.line_count();

        if let Some(line) = changed {
            self.reindex(line);
        }
    }

    /// Reuse the committed breaks with the effective folds of the preview snapshot.
    pub fn previewed(
        &self,
        buffer: &Buffer,
        folds: &DisplayMap,
        record: &AppliedTransaction,
        w: &mut Width<'_>,
    ) -> Self {
        let mut map = self.clone();
        map.preview = true;
        map.edited(std::slice::from_ref(record));
        map.refresh(buffer, folds, w);
        map
    }

    /// The caller can refresh when the layout and the expected buffer version match.
    pub fn can_refresh(&self, key: &WrapKey) -> bool {
        !self.preview && self.key == *key
    }

    /// A committed map is readable only once its pending edits have been measured.
    pub fn matches(&self, key: &WrapKey) -> bool {
        self.can_refresh(key) && self.dirty.is_empty()
    }

    fn reindex(&mut self, from: usize) {
        let keep = self.prefix.partition_point(|entry| entry.line < from);
        self.prefix.truncate(keep);
        let mut extra = self.extra_before(keep);
        let first = self.entries.partition_point(|entry| entry.line < from);
        for entry in &self.entries[first..] {
            if !self.folds.is_hidden(entry.line) {
                extra += entry.breaks.len();
                self.prefix.push(Prefix {
                    line: entry.line,
                    end: self.folds.to_display(entry.line) + extra + 1,
                    extra,
                });
            }
        }
    }

    fn extra_before(&self, index: usize) -> usize {
        index
            .checked_sub(1)
            .map_or(0, |previous| self.prefix[previous].extra)
    }

    pub fn display_rows(&self) -> usize {
        self.folds.display_rows(self.line_count) + self.extra_before(self.prefix.len())
    }

    pub fn first_display(&self, line: usize) -> usize {
        let visible = self.folds.outer_header(line).unwrap_or(line);
        let index = self.prefix.partition_point(|entry| entry.line < visible);
        self.folds.to_display(visible) + self.extra_before(index)
    }

    fn entry(&self, line: usize) -> Option<&LineWrap> {
        let index = self
            .entries
            .binary_search_by_key(&line, |entry| entry.line)
            .ok()?;
        Some(&self.entries[index])
    }

    pub fn locate(&self, buffer: &Buffer, byte: usize, affinity: Affinity) -> RowSlice {
        let line = buffer.byte_to_line(byte);
        let display = self.first_display(line);
        if self.folds.is_hidden(line) {
            return self.row_at(buffer, display);
        }
        let relative = byte.min(buffer.len_bytes()) - buffer.line_to_byte(line);
        let entry = self.entry(line);
        let offset = entry.map_or(0, |entry| {
            entry.breaks.partition_point(|point| {
                let point = point.byte as usize;
                point < relative || (point == relative && affinity == Affinity::Downstream)
            })
        });
        self.slice(buffer, display + offset, line, offset, entry)
    }

    pub fn row_at(&self, buffer: &Buffer, display: usize) -> RowSlice {
        let display = display.min(self.display_rows() - 1);
        let line = self.folds.to_buffer(self.fold_display_y(display));
        let offset = display - self.first_display(line);
        self.slice(buffer, display, line, offset, self.entry(line))
    }

    fn slice(
        &self,
        buffer: &Buffer,
        display: usize,
        line: usize,
        offset: usize,
        entry: Option<&LineWrap>,
    ) -> RowSlice {
        let start = buffer.line_to_byte(line);
        let (points, indent) =
            entry.map_or((&[][..], 0.), |entry| (&entry.breaks[..], entry.indent));
        let previous = offset.checked_sub(1).map(|index| points[index]);
        let next = points.get(offset);
        RowSlice {
            display,
            line,
            bytes: start + previous.map_or(0, |point| point.byte as usize)
                ..next.map_or_else(
                    || line_end(buffer, line),
                    |point| start + point.byte as usize,
                ),
            first: previous.is_none(),
            last: next.is_none(),
            indent: if previous.is_some() { indent } else { 0. },
            column: previous.map_or(0, |point| point.column as usize),
        }
    }

    pub fn rows(&self, buffer: &Buffer, display: Range<usize>) -> Vec<RowSlice> {
        (display.start..display.end.min(self.display_rows()))
            .map(|row| self.row_at(buffer, row))
            .collect()
    }

    pub fn line_runs(&self, display: Range<usize>) -> Vec<Range<usize>> {
        let end = display.end.min(self.display_rows());
        if display.start >= end {
            return Vec::new();
        }
        self.folds
            .runs(self.fold_display_y(display.start)..self.fold_display_y(end - 1) + 1)
            .collect()
    }

    pub fn fold_display_y(&self, display: usize) -> usize {
        let index = self.prefix.partition_point(|entry| entry.end <= display);
        let without_extra = display - self.extra_before(index);
        // A wrapped row before the next cumulative endpoint still belongs to its
        // original fold-only row.
        self.prefix.get(index).map_or(without_extra, |entry| {
            without_extra.min(entry.end - entry.extra - 1)
        })
    }
}

fn line_end(buffer: &Buffer, line: usize) -> usize {
    buffer.line_to_byte(line + 1) - usize::from(line + 1 < buffer.line_count())
}

fn first_fold_change(
    before: &DisplayMap,
    old_count: usize,
    after: &DisplayMap,
    new_count: usize,
) -> Option<usize> {
    let mut before = before.runs(0..before.display_rows(old_count));
    let mut after = after.runs(0..after.display_rows(new_count));
    loop {
        match (before.next(), after.next()) {
            (Some(old), Some(new)) if old == new => {}
            (Some(old), Some(new)) if old.start == new.start => return Some(old.end.min(new.end)),
            (Some(old), Some(new)) => return Some(old.start.min(new.start)),
            (Some(run), None) | (None, Some(run)) => return Some(run.start),
            (None, None) => return None,
        }
    }
}

pub fn top_anchor(map: &WrapMap, buffer: &Buffer, y: f32, line_height: f32) -> (usize, f32) {
    let display = (y / line_height).ceil() as usize;
    let row = map.row_at(buffer, display);
    (row.bytes.start, y - row.display as f32 * line_height)
}

pub fn restore_top(map: &WrapMap, buffer: &Buffer, anchor: (usize, f32), line_height: f32) -> f32 {
    let row = map.locate(buffer, anchor.0, Affinity::Downstream);
    row.display as f32 * line_height + anchor.1
}

pub fn enabled(setting: bool, file_matches: bool, override_on: Option<bool>, large: bool) -> bool {
    !large && override_on.unwrap_or(setting || file_matches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::folds::{Fold, Folds};
    use tempest_text::{Change, SelectionSet, Transaction};

    fn widths(glyph: &mut dyn FnMut(&str) -> f32) -> Width<'_> {
        Width {
            cell: 1.,
            tab_width: 4,
            glyph,
            extra_before: None,
        }
    }

    fn key(version: u64, width: f32) -> WrapKey {
        WrapKey {
            version,
            width,
            cell: 1.,
            tab_width: 4,
            metrics_revision: 0,
        }
    }

    fn map(buffer: &Buffer, folds: &DisplayMap, width: f32) -> WrapMap {
        WrapMap::build(
            buffer,
            folds,
            width,
            &mut widths(&mut |_| 1.),
            key(0, width),
        )
    }

    fn edit(buffer: &mut Buffer, changes: Vec<Change>) -> AppliedTransaction {
        let mut selections = SelectionSet::caret(0);
        Transaction::new(changes, selections.clone(), selections.clone())
            .apply(buffer, &mut selections)
            .unwrap()
    }

    fn replace(buffer: &mut Buffer, range: Range<usize>, text: &str) -> AppliedTransaction {
        edit(buffer, vec![Change::new(range, text)])
    }

    fn fold(buffer: &Buffer, header: usize, last: usize) -> Folds {
        let mut folds = Folds::default();
        assert!(folds.insert(
            buffer,
            Fold {
                start: line_end(buffer, header),
                end: line_end(buffer, last),
                closer: None,
            },
        ));
        folds
    }

    fn break_bytes(line: &str, width: f32) -> Vec<u32> {
        breaks(line, width, &mut widths(&mut |_| 1.))
            .0
            .into_iter()
            .map(|point| point.byte)
            .collect()
    }

    #[test]
    fn a_short_line_is_one_row_without_a_scan() {
        let buffer = Buffer::new("short");
        SCANNED.set(0);
        let map = map(&buffer, &DisplayMap::default(), 5.);
        assert_eq!(map.display_rows(), 1);
        assert_eq!(map.row_at(&buffer, 0).bytes, 0..5);
        assert!(map.entries.is_empty());
        assert_eq!(SCANNED.get(), 0);
    }

    #[test]
    fn breaks_prefer_the_last_whitespace_that_fits() {
        assert_eq!(break_bytes("ab cd efgh", 7.), [6]);
        assert_eq!(break_bytes("abcd ef", 4.), [4]);
    }

    #[test]
    fn a_long_token_is_hard_broken_without_splitting_a_grapheme() {
        let text = "a👩‍💻e\u{301}bc";
        assert_eq!(
            break_bytes(text, 2.),
            ["a👩‍💻".len() as u32, "a👩‍💻e\u{301}b".len() as u32]
        );
        let mut glyph = |_: &str| 4.;
        let (points, _) = breaks(text, 2., &mut widths(&mut glyph));
        assert_eq!(points[0].byte, 1);
        assert_eq!(points[1].byte as usize, "a👩‍💻".len());
        assert_eq!(points[2].byte as usize, "a👩‍💻e\u{301}".len());
    }

    #[test]
    fn tabs_use_their_original_columns_after_a_break() {
        let buffer = Buffer::new("ae\u{301}\tz");
        let map = map(&buffer, &DisplayMap::default(), 2.);
        let row = map.row_at(&buffer, 1);
        assert_eq!(row.bytes.start, "ae\u{301}".len());
        assert_eq!(row.column, 3);
        assert_eq!(
            super::super::editor::expand_tabs_at("\tz", row.column, 4).0,
            " z"
        );
        assert_eq!(map.display_rows(), 2);
    }

    #[test]
    fn continuation_rows_indent_to_the_leading_whitespace_capped_at_half_width() {
        let buffer = Buffer::new("\tabcdefgh\n abcdefgh");
        let map = map(&buffer, &DisplayMap::default(), 6.);
        let first = map.row_at(&buffer, 1);
        assert_eq!(first.indent, 3.);
        assert_eq!(first.bytes, 1..4);
        let second = map.row_at(&buffer, map.first_display(1) + 1);
        assert_eq!(second.indent, 1.);
        assert_eq!(second.bytes.len(), 5);
    }

    #[test]
    fn display_rows_add_wrapped_rows_to_fold_rows() {
        let buffer = Buffer::new(
            &(0..100)
                .map(|line| {
                    if [1, 41, 99].contains(&line) {
                        "abcdef"
                    } else {
                        "x"
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let folds = fold(&buffer, 4, 14);
        let map = map(&buffer, folds.map(), 2.);
        assert_eq!(map.display_rows(), 96);
        assert_eq!(map.first_display(41), 33);
        assert_eq!(map.first_display(99), 93);
        assert_eq!(map.fold_display_y(95), 89);
    }

    #[test]
    fn folded_lines_contribute_no_wrapped_rows() {
        let buffer = Buffer::new("abcd\nabcdef\nx\ny");
        let folds = fold(&buffer, 0, 2);
        let mut wrap = map(&buffer, folds.map(), 2.);
        assert_eq!(wrap.display_rows(), 3);
        assert_eq!(wrap.first_display(1), 0);
        assert_eq!(
            wrap.locate(&buffer, buffer.line_to_byte(2), Affinity::Downstream)
                .line,
            0
        );
        SCANNED.set(0);
        wrap.refresh(&buffer, &DisplayMap::default(), &mut widths(&mut |_| 1.));
        assert_eq!(wrap.display_rows(), 7);
        let inner_fold = fold(&buffer, 1, 2);
        wrap.refresh(&buffer, inner_fold.map(), &mut widths(&mut |_| 1.));
        assert_eq!(wrap.first_display(3), 5);
        assert_eq!(wrap.display_rows(), 6);
        assert_eq!(SCANNED.get(), 0);
    }

    #[test]
    fn locate_and_row_at_round_trip_for_every_row() {
        let buffer = Buffer::new(" abcdef\nlonghidden\n\n👩‍💻 abc\n\nfinal\n");
        let folds = fold(&buffer, 0, 2);
        let map = map(&buffer, folds.map(), 4.);
        let rows = map.rows(&buffer, 0..map.display_rows());
        assert_eq!(rows.len(), map.display_rows());
        for row in rows {
            assert_eq!(
                map.locate(&buffer, row.bytes.start, Affinity::Downstream),
                row
            );
            assert_ne!(
                buffer
                    .slice(row.bytes)
                    .unwrap()
                    .chunks()
                    .last()
                    .and_then(|s| s.chars().last()),
                Some('\n')
            );
        }
    }

    #[test]
    fn a_caret_at_a_break_belongs_to_the_next_row_unless_upstream() {
        let buffer = Buffer::new("x\nabcdef");
        let map = map(&buffer, &DisplayMap::default(), 3.);
        assert_eq!(map.locate(&buffer, 5, Affinity::Downstream).bytes, 5..8);
        assert_eq!(map.locate(&buffer, 5, Affinity::Upstream).bytes, 2..5);
        assert_eq!(map.locate(&buffer, 6, Affinity::Upstream).bytes, 5..8);
    }

    #[test]
    fn an_edit_rescans_only_the_edited_lines() {
        let mut buffer = Buffer::new(&"abcdefgh\n".repeat(100));
        let folds = DisplayMap::default();
        let mut wrap = map(&buffer, &folds, 4.);
        let changes = [10, 30, 90]
            .map(|line| {
                Change::new(
                    buffer.line_to_byte(line)..buffer.line_to_byte(line) + 1,
                    "xyz",
                )
            })
            .into();
        let record = edit(&mut buffer, changes);
        SCANNED.set(0);
        wrap.edited(&[record]);
        wrap.refresh(&buffer, &folds, &mut widths(&mut |_| 1.));
        assert_eq!(SCANNED.get(), 3);
        assert_eq!(wrap.display_rows(), 204);
        assert_eq!(
            wrap.rows(&buffer, 0..204),
            map(&buffer, &folds, 4.).rows(&buffer, 0..204)
        );
    }

    #[test]
    fn an_edit_shifts_later_entries() {
        let mut buffer = Buffer::new("xx\nabcdefgh\ny\nabcdefgh");
        let folds = DisplayMap::default();
        let mut wrap = map(&buffer, &folds, 3.);
        let before = wrap.entries[0].breaks.clone();
        let record = replace(&mut buffer, 1..1, "\n");
        SCANNED.set(0);
        wrap.edited(&[record]);
        wrap.refresh(&buffer, &folds, &mut widths(&mut |_| 1.));
        assert_eq!(SCANNED.get(), 0);
        assert_eq!(wrap.entries[0].line, 2);
        assert_eq!(wrap.entries[0].breaks, before);
        assert_eq!(wrap.entries[1].line, 4);
        assert_eq!(wrap.first_display(4), 6);
    }

    #[test]
    fn a_width_change_rebuilds_every_wrapped_line() {
        let buffer = Buffer::new("abcdefgh\nx\nabcdefgh\nabcdefgh");
        let folds = DisplayMap::default();
        let narrow = map(&buffer, &folds, 2.);
        assert!(!narrow.matches(&key(0, 4.)));
        assert!(!narrow.can_refresh(&key(0, 4.)));
        SCANNED.set(0);
        let wide = map(&buffer, &folds, 4.);
        assert!(wide.matches(&key(0, 4.)));
        assert_eq!(SCANNED.get(), 3);
        assert_eq!(narrow.display_rows(), 13);
        assert_eq!(wide.display_rows(), 7);
    }

    #[test]
    fn the_preview_copy_leaves_the_committed_map_untouched() {
        let buffer = Buffer::new("a\nabcdefgh\nabcdefgh\nabcdef");
        let mut folds = fold(&buffer, 0, 2);
        let committed = map(&buffer, folds.map(), 3.);
        let mut preview = buffer.snapshot();
        let record = replace(&mut preview, 0..2, "xyz\n\n");
        folds.edited(std::slice::from_ref(&record));
        let changed = committed.previewed(&preview, folds.map(), &record, &mut widths(&mut |_| 1.));
        let rebuilt = map(&preview, folds.map(), 3.);
        assert_eq!(
            changed.rows(&preview, 0..usize::MAX),
            rebuilt.rows(&preview, 0..usize::MAX)
        );
        assert_eq!(changed.display_rows(), 10);
        assert!(!changed.matches(&key(1, 3.)));
        assert!(committed.matches(&key(0, 3.)));
        assert_eq!(committed.display_rows(), 3);
        assert_eq!(committed.row_at(&buffer, 2).bytes, 23..26);
    }

    #[test]
    fn the_top_text_stays_put_across_a_width_change() {
        let buffer = Buffer::new("abcdefghijklmnopqrstuvwx\nmore");
        let folds = DisplayMap::default();
        let narrow = map(&buffer, &folds, 4.);
        let wide = map(&buffer, &folds, 8.);
        let anchor = top_anchor(&narrow, &buffer, 33., 10.);
        assert_eq!(anchor, (16, -7.));
        let restored = restore_top(&wide, &buffer, anchor, 10.);
        assert_eq!(restored, 13.);
        assert_eq!(top_anchor(&wide, &buffer, restored, 10.), anchor);
    }

    #[test]
    fn wrap_is_off_for_large_files_and_follows_the_override_then_the_setting_or_file_match() {
        for large in [true, false] {
            for (setting, file_matches, fallback) in [
                (false, false, false),
                (true, false, true),
                (false, true, true),
                (true, true, true),
            ] {
                assert_eq!(
                    enabled(setting, file_matches, None, large),
                    !large && fallback
                );
                assert!(!enabled(setting, file_matches, Some(false), large));
                assert_eq!(enabled(setting, file_matches, Some(true), large), !large);
            }
        }
    }

    #[test]
    fn line_runs_list_each_visible_logical_line_once() {
        let buffer = Buffer::new("abcdef\nx\nabcdef\nx\nabcdef\nx\nx");
        let folds = fold(&buffer, 1, 3);
        let map = map(&buffer, folds.map(), 2.);
        assert_eq!(map.line_runs(1..6), [0..2, 4..5]);
        assert_eq!(map.line_runs(5..7), [4..5]);
        assert!(map.line_runs(100..200).is_empty());
    }

    #[test]
    fn only_the_refreshed_buffer_version_matches() {
        let mut buffer = Buffer::new("abcdefgh");
        let folds = DisplayMap::default();
        let mut wrap = map(&buffer, &folds, 3.);
        let first = replace(&mut buffer, 1..2, "\nx\n");
        let second = replace(&mut buffer, 0..3, "xx");
        wrap.edited(&[first, second]);
        assert!(wrap.can_refresh(&key(2, 3.)));
        assert!(!wrap.matches(&key(2, 3.)));
        assert!(!wrap.matches(&key(0, 3.)));
        assert!(!wrap.can_refresh(&key(3, 3.)));
        wrap.refresh(&buffer, &folds, &mut widths(&mut |_| 1.));
        assert!(wrap.matches(&key(2, 3.)));
        assert!(!wrap.matches(&key(3, 3.)));
        assert_eq!(
            wrap.rows(&buffer, 0..usize::MAX),
            map(&buffer, &folds, 3.).rows(&buffer, 0..usize::MAX)
        );
    }

    #[test]
    fn injected_advance_can_wrap_short_ascii() {
        let mut glyph = |_: &str| 1.;
        let mut w = widths(&mut glyph);
        w.extra_before = Some(&|byte| if byte == 1 { 2. } else { 0. });
        assert_eq!(breaks("abc", 4., &mut w).0, [Break { byte: 2, column: 2 }]);
    }
}
