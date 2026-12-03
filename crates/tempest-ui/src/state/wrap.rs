//! Soft wrap geometry over the fold map, independent of window layout.

use std::{collections::HashMap, ops::Range};

use tempest_text::{AppliedEdit, AppliedTransaction, Buffer, Selection, SelectionSet};
use unicode_segmentation::UnicodeSegmentation;

use super::folds::{DisplayMap, DisplayRowKind};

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
    pub lens: bool,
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

/// Lines that ran the full grapheme scan on this thread since the last call.
#[cfg(test)]
pub(crate) fn take_scanned() -> usize {
    SCANNED.replace(0)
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
    /// Lines not measured at this width yet, each counted as one row.
    unmeasured: Vec<Range<usize>>,
    shifted_from: Option<usize>,
    preview: bool,
}

/// Bytes measured per frame while a map completes after a width change.
pub const COMPLETION_BYTES: usize = 128 * 1024;

impl WrapMap {
    #[cfg(test)]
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
            unmeasured: Vec::new(),
            shifted_from: None,
            preview: false,
        };
        map.reindex(0);
        map
    }

    /// A map whose lines are all pending. Callers measure what they read
    /// through `cover` and `measure_near`, and the rest through `complete`.
    pub fn deferred(buffer: &Buffer, folds: &DisplayMap, key: WrapKey) -> Self {
        let line_count = buffer.line_count();
        Self {
            key,
            folds: folds.clone(),
            line_count,
            entries: Vec::new(),
            prefix: Vec::new(),
            dirty: Vec::new(),
            unmeasured: (line_count > 0)
                .then_some(0..line_count)
                .into_iter()
                .collect(),
            shifted_from: None,
            preview: false,
        }
    }

    pub fn is_complete(&self) -> bool {
        self.unmeasured.is_empty()
    }

    fn is_unmeasured(&self, line: usize) -> bool {
        let index = self.unmeasured.partition_point(|range| range.end <= line);
        self.unmeasured
            .get(index)
            .is_some_and(|range| range.start <= line)
    }

    /// Rows of one visible line, measuring it into `fresh` when it is pending.
    /// Each line is passed once per pass.
    fn rows_of(
        &self,
        buffer: &Buffer,
        line: usize,
        w: &mut Width<'_>,
        fresh: &mut Vec<(usize, Option<LineWrap>)>,
    ) -> usize {
        if self.is_unmeasured(line) {
            let entry = LineWrap::measure(buffer, line, self.key.width, w);
            let rows = 1 + entry.as_ref().map_or(0, |entry| entry.breaks.len());
            fresh.push((line, entry));
            rows
        } else {
            1 + self.entry(line).map_or(0, |entry| entry.breaks.len())
        }
    }

    /// Measure the visible lines around the row holding `byte`: at least
    /// `before` rows above that row and `after` rows from it down, so a row
    /// deep inside a long line still reaches the lines below it.
    /// Returns whether any line was measured.
    pub fn cover(
        &mut self,
        buffer: &Buffer,
        byte: usize,
        before: usize,
        after: usize,
        w: &mut Width<'_>,
    ) -> bool {
        if self.unmeasured.is_empty() || self.line_count == 0 {
            return false;
        }
        let byte = byte.min(buffer.len_bytes());
        let line = buffer.byte_to_line(byte).min(self.line_count - 1);
        let start = self.folds.to_display(line);
        let rows = self.folds.display_rows(self.line_count);
        let mut fresh = Vec::new();
        let shown = self.folds.to_buffer(start);
        let measured = fresh.len();
        let first = self.rows_of(buffer, shown, w, &mut fresh);
        // A hidden line shows as its header's first row.
        let offset = if shown == line {
            let relative = byte - buffer.line_to_byte(line);
            let entry = if fresh.len() > measured {
                fresh.last().and_then(|(_, entry)| entry.as_ref())
            } else {
                self.entry(line)
            };
            entry.map_or(0, |entry| {
                entry
                    .breaks
                    .partition_point(|point| point.byte as usize <= relative)
            })
        } else {
            0
        };
        let (mut covered, mut display) = (first - offset, start + 1);
        while covered < after && display < rows {
            covered += self
                .folds
                .text_line(display)
                .map_or(1, |line| self.rows_of(buffer, line, w, &mut fresh));
            display += 1;
        }
        let (mut covered, mut display) = (offset, start);
        while covered < before && display > 0 {
            display -= 1;
            covered += self
                .folds
                .text_line(display)
                .map_or(1, |line| self.rows_of(buffer, line, w, &mut fresh));
        }
        self.adopt(fresh)
    }

    /// Measure each visible line with its visible neighbours, for row-relative moves.
    pub fn measure_near(
        &mut self,
        buffer: &Buffer,
        lines: impl IntoIterator<Item = usize>,
        w: &mut Width<'_>,
    ) -> bool {
        if self.unmeasured.is_empty() || self.line_count == 0 {
            return false;
        }
        let rows = self.folds.display_rows(self.line_count);
        let mut near = Vec::new();
        for line in lines {
            let display = self.folds.to_display(line.min(self.line_count - 1));
            let start = display.saturating_sub(1);
            let end = (display + 2).min(rows);
            // If the adjacent row is a lens, include the text row beyond it.
            near.extend(
                start.saturating_sub(usize::from(self.folds.lens_at(start).is_some()))
                    ..end + usize::from(end < rows && self.folds.lens_at(end - 1).is_some()),
            );
        }
        near.sort_unstable();
        near.dedup();
        let mut fresh = Vec::new();
        for line in near
            .into_iter()
            .filter_map(|display| self.folds.text_line(display))
        {
            self.rows_of(buffer, line, w, &mut fresh);
        }
        self.adopt(fresh)
    }

    /// Measure pending lines in order until `budget` bytes have been read,
    /// always at least one line. Returns whether any line was measured.
    pub fn complete(&mut self, buffer: &Buffer, budget: usize, w: &mut Width<'_>) -> bool {
        let mut fresh = Vec::new();
        let mut spent = 0;
        'ranges: for range in &self.unmeasured {
            for line in range.clone() {
                if !fresh.is_empty() && spent >= budget {
                    break 'ranges;
                }
                spent += buffer.line_to_byte(line + 1) - buffer.line_to_byte(line);
                fresh.push((line, LineWrap::measure(buffer, line, self.key.width, w)));
            }
        }
        self.adopt(fresh)
    }

    fn adopt(&mut self, mut fresh: Vec<(usize, Option<LineWrap>)>) -> bool {
        if fresh.is_empty() {
            return false;
        }
        fresh.sort_unstable_by_key(|(line, _)| *line);
        let from = fresh[0].0;
        let mut run: Option<Range<usize>> = None;
        for &(line, _) in &fresh {
            match &mut run {
                Some(lines) if lines.end == line => lines.end += 1,
                _ => {
                    if let Some(lines) = run.replace(line..line + 1) {
                        self.mark_measured(lines);
                    }
                }
            }
        }
        if let Some(lines) = run {
            self.mark_measured(lines);
        }
        // Both runs are sorted, so the stable sort merges them in linear time.
        self.entries
            .extend(fresh.into_iter().filter_map(|(_, entry)| entry));
        self.entries.sort_by_key(|entry| entry.line);
        self.reindex(from);
        true
    }

    /// Remove consecutive measured lines, which always lie in one pending range.
    fn mark_measured(&mut self, lines: Range<usize>) {
        let index = self
            .unmeasured
            .partition_point(|range| range.end <= lines.start);
        let range = self.unmeasured[index].clone();
        debug_assert!(range.start <= lines.start && lines.end <= range.end);
        let parts = [range.start..lines.start, lines.end..range.end];
        self.unmeasured.splice(
            index..=index,
            parts.into_iter().filter(|part| !part.is_empty()),
        );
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

        // Edited lines are measured through the pending ranges above; the
        // lines after them keep their pending state at their new position.
        if !self.unmeasured.is_empty() {
            let mut unmeasured = Vec::with_capacity(self.unmeasured.len() + 1);
            for range in self.unmeasured.drain(..) {
                if range.start < start {
                    unmeasured.push(range.start..range.end.min(start));
                }
                if range.end > old_end {
                    unmeasured.push(shift(range.start.max(old_end))..shift(range.end));
                }
            }
            self.unmeasured = unmeasured;
        }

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

    pub(crate) fn key(&self) -> WrapKey {
        self.key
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

    /// The first row of a visible line. A pending line is measured for this
    /// call only, so its display row still counts it as one row.
    pub fn first_row(&self, buffer: &Buffer, line: usize, w: &mut Width<'_>) -> RowSlice {
        let display = self.first_display(line);
        if !self.is_unmeasured(line) {
            return self.row_at(buffer, display);
        }
        let entry = LineWrap::measure(buffer, line, self.key.width, w);
        self.slice(buffer, display, line, 0, entry.as_ref())
    }

    pub fn row_at(&self, buffer: &Buffer, display: usize) -> RowSlice {
        let display = display.min(self.display_rows() - 1);
        let line = match self.folds.row_kind(self.fold_display_y(display)) {
            DisplayRowKind::Text(line) => line,
            DisplayRowKind::Lens(line) => {
                let start = buffer.line_to_byte(line);
                return RowSlice {
                    display,
                    line,
                    lens: true,
                    bytes: start..start,
                    first: false,
                    last: false,
                    indent: 0.,
                    column: 0,
                };
            }
        };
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
            lens: false,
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
    let mut old_lenses = before.lens_lines();
    let mut new_lenses = after.lens_lines();
    let first_lens_change = loop {
        match (old_lenses.next(), new_lenses.next()) {
            (Some(old), Some(new)) if old == new => {}
            (old, new) => break old.into_iter().chain(new).min(),
        }
    };
    let mut before = before.runs(0..before.display_rows(old_count));
    let mut after = after.runs(0..after.display_rows(new_count));
    let first_text_change = loop {
        match (before.next(), after.next()) {
            (Some(old), Some(new)) if old == new => {}
            (Some(old), Some(new)) if old.start == new.start => break Some(old.end.min(new.end)),
            (Some(old), Some(new)) => break Some(old.start.min(new.start)),
            (Some(run), None) | (None, Some(run)) => break Some(run.start),
            (None, None) => break None,
        }
    };
    first_text_change.into_iter().chain(first_lens_change).min()
}

pub fn top_anchor(map: &WrapMap, buffer: &Buffer, y: f32, line_height: f32) -> (usize, f32) {
    let display = (y / line_height).ceil() as usize;
    let row = map.row_at(buffer, display);
    // A lens slice starts at the declaration byte, which restores to its text row.
    (row.bytes.start, y - row.display as f32 * line_height)
}

pub fn restore_top(map: &WrapMap, buffer: &Buffer, anchor: (usize, f32), line_height: f32) -> f32 {
    let row = map.locate(buffer, anchor.0, Affinity::Downstream);
    row.display as f32 * line_height + anchor.1
}

pub fn enabled(setting: bool, file_matches: bool, override_on: Option<bool>, large: bool) -> bool {
    !large && override_on.unwrap_or(setting || file_matches)
}

pub fn file_matches(patterns: &str, file_name: &str) -> bool {
    use globset::{Glob, GlobSet};
    use std::cell::RefCell;

    // Prepaint asks for the active preference in each pane. Compile the
    // current settings value once and replace it when the patterns change.
    thread_local! {
        static MATCHER: RefCell<Option<(String, Option<GlobSet>)>> = const { RefCell::new(None) };
    }
    if patterns.is_empty() {
        return false;
    }
    MATCHER.with_borrow_mut(|cached| {
        if cached.as_ref().is_none_or(|(source, _)| source != patterns) {
            let mut builder = GlobSet::builder();
            for glob in patterns
                .split(';')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .filter_map(|part| Glob::new(part).ok())
            {
                builder.add(glob);
            }
            *cached = Some((patterns.to_owned(), builder.build().ok()));
        }
        cached
            .as_ref()
            .and_then(|(_, matcher)| matcher.as_ref())
            .is_some_and(|matcher| matcher.is_match(file_name))
    })
}

#[derive(Clone, Copy, Debug, Default)]
struct CaretPosition {
    goal: Option<f32>,
    affinity: Affinity,
}

/// Pixel goals and break affinities keyed to the selections they describe.
#[derive(Clone, Debug)]
pub struct Navigation {
    selections: SelectionSet,
    positions: Vec<CaretPosition>,
}

impl Navigation {
    pub fn new(selections: SelectionSet) -> Self {
        let positions = vec![CaretPosition::default(); selections.selections.len()];
        Self {
            selections,
            positions,
        }
    }

    pub(crate) fn after_upstream_hit(selections: SelectionSet) -> Self {
        let mut navigation = Self::new(selections);
        navigation.positions[0].affinity = Affinity::Upstream;
        navigation
    }

    pub fn for_selections(&self, selections: &SelectionSet) -> Option<&Self> {
        (self.selections() == selections).then_some(self)
    }

    pub fn selections(&self) -> &SelectionSet {
        &self.selections
    }

    pub fn affinity(&self, index: usize) -> Affinity {
        self.positions
            .get(index)
            .map_or(Affinity::Downstream, |position| position.affinity)
    }

    fn move_heads(
        &self,
        extend: bool,
        mut target: impl FnMut(usize, CaretPosition) -> (usize, CaretPosition),
    ) -> Self {
        let mut moved = self.selections.clone();
        let positions: Vec<_> = moved
            .selections
            .iter_mut()
            .zip(&self.positions)
            .map(|(selection, &position)| {
                let (head, position) = target(selection.head, position);
                *selection = Selection {
                    anchor: if extend { selection.anchor } else { head },
                    head,
                };
                position
            })
            .collect();
        let mut selections = moved.clone();
        selections.normalize();
        let positions = if selections == moved {
            positions
        } else {
            // A normalized head keeps the geometry computed for that byte.
            // On a shared head, prefer the primary, then the last supplied caret.
            let mut by_head: HashMap<_, _> = moved
                .selections
                .iter()
                .zip(&positions)
                .map(|(selection, position)| (selection.head, *position))
                .collect();
            if let Some(primary) = moved.selections.first() {
                by_head.insert(primary.head, positions[0]);
            }
            selections
                .selections
                .iter()
                .map(|selection| by_head.get(&selection.head).copied().unwrap_or_default())
                .collect()
        };
        Self {
            selections,
            positions,
        }
    }
}

fn row_affinity(row: &RowSlice, byte: usize) -> Affinity {
    if !row.last && byte == row.bytes.end {
        Affinity::Upstream
    } else {
        Affinity::Downstream
    }
}

/// Both geometry callbacks use x from the start of the display row, including
/// continuation indent. The hit test returns a valid caret byte in that row.
pub fn move_vertical(
    map: &WrapMap,
    buffer: &Buffer,
    current: &Navigation,
    down: bool,
    extend: bool,
    x_of: &mut dyn FnMut(&RowSlice, usize) -> f32,
    byte_at: &mut dyn FnMut(&RowSlice, f32) -> usize,
) -> Navigation {
    let rows = map.display_rows();
    current.move_heads(extend, |head, position| {
        let row = map.locate(buffer, head, position.affinity);
        let x = position
            .goal
            .unwrap_or_else(|| x_of(&row, head.clamp(row.bytes.start, row.bytes.end)));
        let step = |display: usize| {
            if down {
                (display + 1 < rows).then_some(display + 1)
            } else {
                display.checked_sub(1)
            }
        };
        let target = step(row.display)
            .map(|display| map.row_at(buffer, display))
            .and_then(|row| {
                if row.lens {
                    step(row.display).map(|display| map.row_at(buffer, display))
                } else {
                    Some(row)
                }
            });
        let (byte, affinity) = if let Some(row) = target {
            let byte = byte_at(&row, x);
            (byte, row_affinity(&row, byte))
        } else {
            (
                if down { buffer.len_bytes() } else { 0 },
                Affinity::Downstream,
            )
        };
        (
            byte,
            CaretPosition {
                goal: Some(x),
                affinity,
            },
        )
    })
}

pub fn move_row_edge(
    map: &WrapMap,
    buffer: &Buffer,
    current: &Navigation,
    end: bool,
    extend: bool,
) -> Navigation {
    current.move_heads(extend, |head, position| {
        let row = map.locate(buffer, head, position.affinity);
        let byte = if end { row.bytes.end } else { row.bytes.start };
        let affinity = row_affinity(&row, byte);
        (
            byte,
            CaretPosition {
                goal: None,
                affinity,
            },
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::folds::{Fold, Folds};
    use tempest_text::{Change, Transaction};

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

    #[test]
    fn lens_rows_round_trip_through_wrap_and_folds() {
        let buffer = Buffer::new("abcdef\nhidden\nuvwxyz\nend");
        for folded in [false, true] {
            let mut folds = if folded {
                fold(&buffer, 0, 1)
            } else {
                Folds::default()
            };
            let plain = map(&buffer, folds.map(), 3.);
            folds.set_lens_lines(vec![0, 1, 2]);
            let wrapped = map(&buffer, folds.map(), 3.);
            assert_eq!(
                wrapped.display_rows(),
                plain.display_rows() + if folded { 2 } else { 3 }
            );
            let rows = wrapped.rows(&buffer, 0..wrapped.display_rows());
            assert_eq!(
                rows.iter()
                    .filter(|row| row.lens)
                    .map(|row| row.line)
                    .collect::<Vec<_>>(),
                if folded { vec![0, 2] } else { vec![0, 1, 2] }
            );
            for row in rows {
                let text = wrapped.locate(&buffer, row.bytes.start, Affinity::Downstream);
                if row.lens {
                    assert_eq!(text.line, row.line);
                    assert_eq!(text.display, row.display + 1);
                    assert!(row.bytes.is_empty());
                    assert!(wrapped.line_runs(row.display..row.display + 1).is_empty());
                    let anchor = top_anchor(&wrapped, &buffer, row.display as f32 * 10., 10.);
                    assert_eq!(
                        restore_top(&wrapped, &buffer, anchor, 10.),
                        text.display as f32 * 10.
                    );
                    assert_eq!(
                        restore_top(&plain, &buffer, anchor, 10.),
                        plain.first_display(row.line) as f32 * 10.
                    );
                } else {
                    assert_eq!(text, row);
                }
            }
        }
    }

    #[test]
    fn lens_only_changes_reindex_wrapped_endpoints() {
        let buffer = Buffer::new("abcdef\nxyz\nuvwxyz");
        let mut folds = Folds::default();
        let mut wrapped = map(&buffer, folds.map(), 3.);
        let old = folds.map().clone();
        folds.set_lens_lines(vec![1]);
        assert_eq!(
            first_fold_change(&old, buffer.line_count(), folds.map(), buffer.line_count()),
            Some(1)
        );
        wrapped.refresh(&buffer, folds.map(), &mut widths(&mut |_| 1.));
        assert_eq!(wrapped.first_display(1), 3);
        assert_eq!(wrapped.row_at(&buffer, 2).line, 1);
        assert!(wrapped.row_at(&buffer, 2).lens);
        assert_eq!(wrapped.row_at(&buffer, 5).bytes, 14..17);

        folds.set_lens_lines(vec![]);
        wrapped.refresh(&buffer, folds.map(), &mut widths(&mut |_| 1.));
        assert_eq!(wrapped.row_at(&buffer, 4).bytes, 14..17);
        assert!(!wrapped.row_at(&buffer, 2).lens);
    }

    #[test]
    fn lens_rows_do_not_measure_their_text_twice_or_hide_the_next_caret_row() {
        let buffer = Buffer::new("abcdef\nghijkl\nmnopqr");
        let mut folds = Folds::default();
        folds.set_lens_lines(vec![0, 1, 2]);
        let mut glyph = |_: &str| 1.;
        let mut w = widths(&mut glyph);

        let mut cover = WrapMap::deferred(&buffer, folds.map(), key(0, 3.));
        assert!(cover.cover(&buffer, 8, 4, 5, &mut w));
        assert!(cover.is_complete());
        assert_eq!(cover.entries.len(), 3);

        let mut near = WrapMap::deferred(&buffer, folds.map(), key(0, 3.));
        assert!(near.measure_near(&buffer, [1], &mut w));
        assert!(near.is_complete());
        assert_eq!(near.entries.len(), 3);

        let start = Navigation::new(SelectionSet::caret(4));
        let lower = vertical(&near, &buffer, &start, true, false);
        assert_eq!(lower.selections, SelectionSet::caret(8));
        assert_eq!(
            vertical(&near, &buffer, &lower, false, false).selections,
            start.selections
        );
        let edge = move_row_edge(&near, &buffer, &lower, false, false);
        assert_eq!(edge.selections, SelectionSet::caret(7));
        let edge = move_row_edge(&near, &buffer, &lower, true, false);
        assert_eq!(edge.selections, SelectionSet::caret(10));
        let top = Navigation::new(SelectionSet::caret(1));
        assert_eq!(
            vertical(&near, &buffer, &top, false, false).selections,
            SelectionSet::caret(0)
        );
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

    fn vertical(
        map: &WrapMap,
        buffer: &Buffer,
        current: &Navigation,
        down: bool,
        extend: bool,
    ) -> Navigation {
        move_vertical(
            map,
            buffer,
            current,
            down,
            extend,
            &mut |row, byte| row.indent + (byte - row.bytes.start) as f32,
            &mut |row, x| {
                row.bytes.start + ((x - row.indent).round() as usize).min(row.bytes.len())
            },
        )
    }

    #[test]
    fn down_moves_within_a_wrapped_line_before_leaving_it() {
        let buffer = Buffer::new("abcdef\nxyz");
        let map = map(&buffer, &DisplayMap::default(), 3.);
        let start = Navigation::new(SelectionSet::caret(1));
        let inside = vertical(&map, &buffer, &start, true, false);
        assert_eq!(inside.selections, SelectionSet::caret(4));
        let next = vertical(&map, &buffer, &inside, true, false);
        assert_eq!(next.selections, SelectionSet::caret(8));
    }

    #[test]
    fn up_and_down_keep_the_x_goal_across_a_short_row() {
        let buffer = Buffer::new("abc\nx\n  abcd");
        let map = map(&buffer, &DisplayMap::default(), 4.);
        let start = Navigation::new(SelectionSet::caret(3));
        let short = vertical(&map, &buffer, &start, true, false);
        assert_eq!(short.selections, SelectionSet::caret(5));
        let indent = vertical(&map, &buffer, &short, true, false);
        assert_eq!(indent.selections, SelectionSet::caret(8));
        let continuation = vertical(&map, &buffer, &indent, true, false);
        assert_eq!(continuation.selections, SelectionSet::caret(9));
        let indent = vertical(&map, &buffer, &continuation, false, false);
        assert_eq!(indent.selections, SelectionSet::caret(8));
        let short = vertical(&map, &buffer, &indent, false, false);
        assert_eq!(short.selections, SelectionSet::caret(5));
        let first = vertical(&map, &buffer, &short, false, false);
        assert_eq!(first.selections, start.selections);
    }

    #[test]
    fn down_from_the_last_row_of_a_line_enters_the_next_visible_line() {
        let buffer = Buffer::new("abcdef\nhidden\nhidden\nxyz");
        let folds = fold(&buffer, 0, 2);
        let map = map(&buffer, folds.map(), 3.);
        let start = Navigation::new(SelectionSet::caret(5));
        let next = vertical(&map, &buffer, &start, true, false);
        assert_eq!(
            next.selections,
            SelectionSet::caret(buffer.line_to_byte(3) + 2)
        );
    }

    #[test]
    fn row_end_on_a_wrapped_row_lands_on_the_break_upstream() {
        let buffer = Buffer::new("abcdefghi");
        let map = map(&buffer, &DisplayMap::default(), 3.);
        let start = Navigation::new(SelectionSet::caret(1));
        let edge = move_row_edge(&map, &buffer, &start, true, false);
        assert_eq!(edge.selections, SelectionSet::caret(3));
        assert_eq!(edge.affinity(0), Affinity::Upstream);
        assert_eq!(map.locate(&buffer, 3, edge.affinity(0)).display, 0);
        let same = move_row_edge(&map, &buffer, &edge, true, false);
        assert_eq!(same.selections, edge.selections);
        let next = vertical(&map, &buffer, &edge, true, false);
        assert_eq!(next.selections, SelectionSet::caret(6));
        assert_eq!(next.affinity(0), Affinity::Upstream);
        let last = move_row_edge(&map, &buffer, &next, true, false);
        assert_eq!(last.selections, next.selections);
        let last = vertical(&map, &buffer, &last, true, false);
        assert_eq!(last.selections, SelectionSet::caret(9));
        assert_eq!(last.affinity(0), Affinity::Downstream);
    }

    #[test]
    fn row_start_goes_to_the_continuation_rows_first_byte() {
        let buffer = Buffer::new("abcdef");
        let map = map(&buffer, &DisplayMap::default(), 3.);
        let start = Navigation::new(SelectionSet::caret(5));
        let edge = move_row_edge(&map, &buffer, &start, false, false);
        assert_eq!(edge.selections, SelectionSet::caret(3));
        assert_eq!(edge.affinity(0), Affinity::Downstream);
        assert_eq!(map.locate(&buffer, 3, edge.affinity(0)).display, 1);
    }

    #[test]
    fn extend_keeps_the_anchor() {
        let buffer = Buffer::new("abcdefghi");
        let map = map(&buffer, &DisplayMap::default(), 3.);
        let start = Navigation::new(SelectionSet::caret(4));
        let up = vertical(&map, &buffer, &start, false, true);
        assert_eq!(up.selections.selections, [Selection { anchor: 4, head: 1 }]);
        let edge = move_row_edge(&map, &buffer, &up, false, true);
        assert_eq!(
            edge.selections.selections,
            [Selection { anchor: 4, head: 0 }]
        );
    }

    #[test]
    fn every_caret_moves_independently() {
        let buffer = Buffer::new("abcdef\nabcdef");
        let map = map(&buffer, &DisplayMap::default(), 3.);
        let start = Navigation::new(SelectionSet {
            selections: vec![Selection::caret(9), Selection::caret(1)],
        });
        let down = vertical(&map, &buffer, &start, true, false);
        assert_eq!(
            down.selections.selections,
            [Selection::caret(12), Selection::caret(4)]
        );
        let up = vertical(&map, &buffer, &down, false, false);
        assert_eq!(up.selections, start.selections);
    }

    #[test]
    fn movement_at_the_document_edges_matches_logical_movement() {
        use tempest_text::{Movement, move_selection};

        let buffer = Buffer::new("abcdef");
        let map = map(&buffer, &DisplayMap::default(), 3.);
        for (byte, down, movement) in [
            (1, false, Movement::DocumentStart),
            (4, true, Movement::DocumentEnd),
        ] {
            let start = Navigation::new(SelectionSet::caret(byte));
            let edge = vertical(&map, &buffer, &start, down, true);
            let expected = move_selection(&buffer, Selection::caret(byte), movement, true, None)
                .unwrap()
                .selection;
            assert_eq!(edge.selections.selections, [expected]);
        }
    }

    #[test]
    fn merged_carets_keep_the_primary_goal() {
        let buffer = Buffer::new("abcd\nz");
        let map = map(&buffer, &DisplayMap::default(), 4.);
        let start = Navigation::new(SelectionSet {
            selections: vec![Selection::caret(3), Selection::caret(2)],
        });
        let down = vertical(&map, &buffer, &start, true, false);
        assert_eq!(down.selections, SelectionSet::caret(6));
        let up = vertical(&map, &buffer, &down, false, false);
        assert_eq!(up.selections, SelectionSet::caret(3));
    }

    #[test]
    fn navigation_state_requires_the_same_selection_set() {
        let buffer = Buffer::new("abcdefghi");
        let map = map(&buffer, &DisplayMap::default(), 3.);
        let start = Navigation::new(SelectionSet::caret(1));
        let edge = move_row_edge(&map, &buffer, &start, true, true);
        let matching = edge.selections.clone();
        let changed = SelectionSet::caret(3);
        assert!(edge.for_selections(&matching).is_some());
        assert!(edge.for_selections(&changed).is_none());
    }

    #[test]
    fn patterns_match_file_names_and_skip_invalid_ones() {
        let patterns = &crate::state::settings::Settings::default().soft_wrap_files;
        for name in ["notes.md", "README.markdown", "a.txt", "x.rst"] {
            assert!(file_matches(patterns, name), "{name}");
        }
        assert!(!file_matches(patterns, "wrap.ts"));
        assert!(file_matches("[; *.md", "notes.md"));
        assert!(!file_matches(" ", "notes.md"));
        assert!(file_matches(patterns, "x.rst"));
    }

    fn mixed(lines: usize) -> Buffer {
        Buffer::new(
            &(0..lines)
                .map(|i| {
                    if i % 3 == 0 {
                        format!("\t{}\n", "ab cd ".repeat(4))
                    } else {
                        format!("x{i}\n")
                    }
                })
                .collect::<String>(),
        )
    }

    #[test]
    fn a_deferred_map_completes_to_the_full_build() {
        let buffer = mixed(300);
        let folds = fold(&buffer, 160, 170);
        let folds = folds.map();
        let mut glyph = |_: &str| 1.;
        let mut wrap = WrapMap::deferred(&buffer, folds, key(0, 8.));
        assert_eq!(wrap.display_rows(), folds.display_rows(buffer.line_count()));
        SCANNED.set(0);
        assert!(wrap.cover(
            &buffer,
            buffer.line_to_byte(150),
            5,
            30,
            &mut widths(&mut glyph)
        ));
        assert!(SCANNED.get() <= 35);
        let full = map(&buffer, folds, 8.);
        let top = wrap.first_display(150);
        let offset = full.first_display(150) - top;
        for row in wrap.rows(&buffer, top - 5..top + 30) {
            let expected = full.row_at(&buffer, row.display + offset);
            assert_eq!(
                (row.line, row.bytes, row.indent, row.column),
                (
                    expected.line,
                    expected.bytes,
                    expected.indent,
                    expected.column
                )
            );
        }
        let mut chunks = 0;
        while !wrap.is_complete() {
            assert!(wrap.complete(&buffer, 64, &mut widths(&mut glyph)));
            chunks += 1;
        }
        assert!(chunks > 1);
        assert!(!wrap.complete(&buffer, 64, &mut widths(&mut glyph)));
        assert_eq!(wrap.display_rows(), full.display_rows());
        assert_eq!(
            wrap.rows(&buffer, 0..usize::MAX),
            full.rows(&buffer, 0..usize::MAX)
        );
    }

    #[test]
    fn edits_while_completing_match_the_full_build_of_the_edited_text() {
        let mut buffer = mixed(300);
        let folds = DisplayMap::default();
        let mut glyph = |_: &str| 1.;
        let mut wrap = WrapMap::deferred(&buffer, &folds, key(0, 8.));
        wrap.cover(
            &buffer,
            buffer.line_to_byte(150),
            5,
            10,
            &mut widths(&mut glyph),
        );
        wrap.complete(&buffer, 64, &mut widths(&mut glyph));
        assert!(!wrap.is_complete());
        let mut records = Vec::new();
        let pending = buffer.line_to_byte(250);
        records.push(replace(
            &mut buffer,
            pending..pending + 1,
            "\tlong ab cd ab cd ab cd\nnew\n",
        ));
        let covered = buffer.line_to_byte(150);
        records.push(replace(
            &mut buffer,
            covered + 1..covered + 3,
            "zz zz zz zz zz zz",
        ));
        let across = buffer.line_to_byte(140)..buffer.line_to_byte(152) + 2;
        records.push(replace(&mut buffer, across, "joined ab cd ab cd ab cd"));
        let first = buffer.line_to_byte(1);
        records.push(replace(&mut buffer, first..first, "\n\n"));
        wrap.edited(&records);
        wrap.refresh(&buffer, &folds, &mut widths(&mut glyph));
        assert!(wrap.matches(&key(4, 8.)));
        assert!(!wrap.is_complete());
        while wrap.complete(&buffer, 64, &mut widths(&mut glyph)) {}
        assert!(wrap.is_complete());
        let full = map(&buffer, &folds, 8.);
        assert_eq!(wrap.display_rows(), full.display_rows());
        assert_eq!(
            wrap.rows(&buffer, 0..usize::MAX),
            full.rows(&buffer, 0..usize::MAX)
        );
    }

    #[test]
    fn the_first_row_of_a_pending_line_matches_the_full_build() {
        let buffer = mixed(30);
        let folds = DisplayMap::default();
        let wrap = WrapMap::deferred(&buffer, &folds, key(0, 8.));
        let full = map(&buffer, &folds, 8.);
        let row = wrap.first_row(&buffer, 3, &mut widths(&mut |_| 1.));
        let expected = full.row_at(&buffer, full.first_display(3));
        assert!(row.first && !row.last);
        assert_eq!(row.bytes, expected.bytes);
        assert_eq!(row.display, 3);
        assert_eq!(wrap.display_rows(), buffer.line_count());
    }
}
