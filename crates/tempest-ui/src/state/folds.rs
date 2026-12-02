//! Per-document fold anchors and the row geometry derived from them.
use std::{
    cell::RefCell,
    cmp::Reverse,
    collections::BTreeSet,
    ops::{Range, RangeInclusive},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use tempest_syntax::FoldCandidate;
use tempest_text::{AppliedEdit, AppliedTransaction, Buffer, Change, Selection, SelectionSet};

#[cfg(test)]
thread_local! {
    pub(crate) static DISPLAY_MAP_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static DISPLAY_MAP_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FOLD_EDIT_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static FOLD_ADOPT_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static FOLD_REVEAL_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static FOLD_REVEAL_WORK: std::cell::Cell<FoldRevealWork> = Default::default();
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FoldRevealWork {
    pub(crate) cloned: usize,
    pub(crate) reindexed: usize,
    pub(crate) rebuilt: usize,
    pub(crate) updated: usize,
}

#[cfg(test)]
fn count_fold_work(update: impl FnOnce(&mut FoldRevealWork)) {
    FOLD_REVEAL_WORK.with(|counter| {
        let mut work = counter.get();
        update(&mut work);
        counter.set(work);
    });
}

fn probe() {
    #[cfg(test)]
    DISPLAY_MAP_PROBES.with(|count| count.set(count.get() + 1));
}

fn next_fold_generation() -> u64 {
    // Each effective map has its own revision, even when projections share a base.
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Fold {
    pub start: usize,
    pub end: usize,
    pub closer: Option<Range<usize>>,
}

impl Fold {
    pub fn from_candidate(buffer: &Buffer, candidate: &FoldCandidate) -> Option<Self> {
        let (header, last) = candidate.hidden_rows(buffer)?;
        Some(Self {
            start: line_end(buffer, header),
            end: line_end(buffer, last),
            closer: (last == buffer.byte_to_line(candidate.end - 1))
                .then(|| candidate.closer.clone())
                .flatten(),
        })
    }
}

fn line_end(buffer: &Buffer, row: usize) -> usize {
    buffer.line_to_byte(row + 1) - usize::from(row + 1 < buffer.line_count())
}

#[derive(Clone, Debug, Default)]
pub struct DisplayMap {
    hidden: Vec<RangeInclusive<usize>>,
    before: Vec<usize>,
    ranked: HiddenTree,
    lenses: Vec<(usize, usize)>,
}

impl PartialEq for DisplayMap {
    fn eq(&self, other: &Self) -> bool {
        if self.lenses != other.lenses {
            return false;
        }
        if self.ranked_view().is_none() && other.ranked_view().is_none() {
            return self.hidden == other.hidden;
        }
        let end = [self, other]
            .into_iter()
            .filter_map(|map| map.ranked.as_ref().map(|root| root.span.end))
            .max()
            .unwrap_or(0);
        let rows = self.display_rows(end);
        rows == other.display_rows(end) && self.runs(0..rows).eq(other.runs(0..rows))
    }
}

impl Eq for DisplayMap {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisplayRowKind {
    Text(usize),
    Lens(usize),
}

impl DisplayMap {
    fn build(folds: &[IndexedFold]) -> Self {
        #[cfg(test)]
        DISPLAY_MAP_BUILDS.with(|count| count.set(count.get() + 1));
        super::measurement::count_fold_work(|work| work.map_builds += 1);
        #[cfg(test)]
        count_fold_work(|work| work.rebuilt += folds.len());
        let mut map = Self::default();
        let mut hidden_rows = 0;
        for fold in folds {
            let start = fold.header + 1;
            if let Some(previous) = map.hidden.last_mut()
                && start <= previous.end() + 1
            {
                if fold.last > *previous.end() {
                    hidden_rows += fold.last - *previous.end();
                    *previous = *previous.start()..=fold.last;
                }
                continue;
            }
            map.hidden.push(start..=fold.last);
            map.before.push(hidden_rows);
            hidden_rows += fold.last - fold.header;
        }
        map.ranked = HiddenNode::from_ranges(&map.hidden);
        map
    }

    // A bulk map uses flat prefixes. A reveal edits only the affected rank-tree
    // paths and shares the rest instead of copying and rewriting those prefixes.
    fn ranked_view(&self) -> Option<&HiddenNode> {
        self.hidden
            .is_empty()
            .then_some(self.ranked.as_deref())
            .flatten()
    }

    fn hidden_through(&self, index: usize) -> usize {
        let range = &self.hidden[index];
        self.before[index] + range.end() - range.start() + 1
    }

    pub fn display_rows(&self, line_count: usize) -> usize {
        line_count - self.hidden_rows() + self.lenses.len()
    }

    fn hidden_rows(&self) -> usize {
        if let Some(root) = self.ranked_view() {
            return root.hidden;
        }
        self.hidden
            .len()
            .checked_sub(1)
            .map_or(0, |index| self.hidden_through(index))
    }

    fn at_or_before(&self, row: usize) -> Option<usize> {
        self.hidden
            .partition_point(|range| {
                probe();
                *range.start() <= row
            })
            .checked_sub(1)
    }

    pub fn to_display(&self, row: usize) -> usize {
        let (visible, display) = self.folded_display(row);
        if self.lenses.is_empty() {
            return display;
        }
        display + self.lenses.partition_point(|&(line, _)| line <= visible)
    }

    // The visible buffer line and its display row before inserting lenses.
    fn folded_display(&self, row: usize) -> (usize, usize) {
        if let Some(root) = self.ranked_view() {
            let (before, header) = root.find_row(row);
            let visible = header.unwrap_or(row);
            return (visible, visible - before);
        }
        let Some(index) = self.at_or_before(row) else {
            return (row, row);
        };
        let range = &self.hidden[index];
        if row <= *range.end() {
            let header = range.start() - 1;
            (header, header - self.before[index])
        } else {
            (row, row - self.hidden_through(index))
        }
    }

    fn project_lenses(&mut self, lines: &[usize]) {
        self.lenses.clear();
        for &line in lines {
            let (visible, display) = self.folded_display(line);
            if visible == line {
                self.lenses.push((line, display + self.lenses.len()));
            }
        }
    }

    pub fn has_lenses(&self) -> bool {
        !self.lenses.is_empty()
    }

    pub(crate) fn lens_lines(&self) -> impl Iterator<Item = usize> + '_ {
        self.lenses.iter().map(|&(line, _)| line)
    }

    pub fn lens_at(&self, display: usize) -> Option<usize> {
        let index = self
            .lenses
            .binary_search_by_key(&display, |&(_, row)| row)
            .ok()?;
        Some(self.lenses[index].0)
    }

    fn before_display(&self, display: usize) -> usize {
        let mut start = 0;
        let mut end = self.hidden.len();
        while start < end {
            probe();
            let mid = start + (end - start) / 2;
            if self.hidden[mid].start() - self.before[mid] <= display {
                start = mid + 1;
            } else {
                end = mid;
            }
        }
        start
    }

    /// A lens row resolves to its declaration for scroll anchors and bounds.
    pub fn to_buffer(&self, display: usize) -> usize {
        match self.row_kind(display) {
            DisplayRowKind::Text(line) | DisplayRowKind::Lens(line) => line,
        }
    }

    /// Resolve a text row, leaving lens rows unavailable to text hit tests.
    pub fn text_line(&self, display: usize) -> Option<usize> {
        match self.row_kind(display) {
            DisplayRowKind::Text(line) => Some(line),
            DisplayRowKind::Lens(_) => None,
        }
    }

    pub(crate) fn row_kind(&self, display: usize) -> DisplayRowKind {
        if self.lenses.is_empty() {
            return DisplayRowKind::Text(self.folded_buffer(display));
        }
        let before = self.lenses.partition_point(|&(_, row)| row < display);
        match self.lenses.get(before) {
            Some(&(line, row)) if row == display => DisplayRowKind::Lens(line),
            _ => DisplayRowKind::Text(self.folded_buffer(display - before)),
        }
    }

    fn folded_buffer(&self, display: usize) -> usize {
        if let Some(root) = self.ranked_view() {
            return display + root.before_display(display, |_| {});
        }
        let index = self.before_display(display);
        display
            + index
                .checked_sub(1)
                .map_or(0, |index| self.hidden_through(index))
    }

    pub fn is_hidden(&self, row: usize) -> bool {
        self.outer_header(row).is_some()
    }

    pub fn outer_header(&self, row: usize) -> Option<usize> {
        if let Some(root) = self.ranked_view() {
            return root.find_row(row).1;
        }
        let range = &self.hidden[self.at_or_before(row)?];
        (row <= *range.end()).then(|| range.start() - 1)
    }

    /// Step among visible text rows. The caller bounds downward steps by the buffer's
    /// line count, which can change without changing fold geometry.
    pub fn step(&self, row: usize, down: bool) -> Option<usize> {
        let display = self.to_display(row);
        if down {
            Some(self.to_buffer(display.checked_add(1)?))
        } else if let Some(header) = self.outer_header(row) {
            Some(header)
        } else {
            let previous = display.checked_sub(1)?;
            let text = previous.checked_sub(usize::from(self.lens_at(previous).is_some()))?;
            Some(self.to_buffer(text))
        }
    }

    pub fn rows(
        &self,
        display: Range<usize>,
    ) -> impl Iterator<Item = (usize, DisplayRowKind)> + '_ {
        display.map(|row| (row, self.row_kind(row)))
    }

    /// Contiguous buffer runs represented by the text rows in this display range.
    pub fn runs(&self, mut display: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
        if self.has_lenses() {
            let without_lenses = |row| row - self.lenses.partition_point(|&(_, lens)| lens < row);
            display = without_lenses(display.start)..without_lenses(display.end);
        }
        let mut remaining = display.end.saturating_sub(display.start);
        let (mut row, mut ranges) = if let Some(root) = self.ranked_view().filter(|_| remaining > 0)
        {
            let mut later = Vec::new();
            let before = root.before_display(display.start, |node| later.push(node));
            (display.start + before, HiddenRanges::Ranked(later))
        } else {
            let index = if remaining == 0 {
                0
            } else {
                self.before_display(display.start)
            };
            let before = index
                .checked_sub(1)
                .map_or(0, |index| self.hidden_through(index));
            (
                display.start + before,
                HiddenRanges::Bulk(self.hidden[index..].iter()),
            )
        };
        std::iter::from_fn(move || {
            if remaining == 0 {
                return None;
            }
            let next = ranges.next();
            let len = next
                .as_ref()
                .map_or(remaining, |range| (range.start - row).min(remaining));
            let run = row..row + len;
            remaining -= len;
            if let Some(next) = next {
                row = next.end;
            }
            Some(run)
        })
    }
}

type HiddenTree = Option<Rc<HiddenNode>>;

/// An immutable AVL tree of disjoint hidden runs. Subtree counts give the
/// buffer/display rank in one descent. A reveal only replaces the paths whose
/// coverage changes, so the committed and preview maps can share the others.
#[derive(Debug)]
struct HiddenNode {
    span: Range<usize>,
    hidden: usize,
    height: usize,
    children: Option<(Rc<Self>, Rc<Self>)>,
}

impl HiddenNode {
    fn from_ranges(ranges: &[RangeInclusive<usize>]) -> HiddenTree {
        match ranges {
            [] => None,
            [range] => {
                visit_reveal_update();
                let span = *range.start()..range.end() + 1;
                Some(Rc::new(Self {
                    hidden: span.len(),
                    span,
                    height: 1,
                    children: None,
                }))
            }
            _ => {
                let (left, right) = ranges.split_at(ranges.len() / 2);
                Some(Self::branch(
                    Self::from_ranges(left).unwrap(),
                    Self::from_ranges(right).unwrap(),
                ))
            }
        }
    }

    fn branch(left: Rc<Self>, right: Rc<Self>) -> Rc<Self> {
        visit_reveal_update();
        Rc::new(Self {
            span: left.span.start..right.span.end,
            hidden: left.hidden + right.hidden,
            height: 1 + left.height.max(right.height),
            children: Some((left, right)),
        })
    }

    fn join(left: HiddenTree, right: HiddenTree) -> HiddenTree {
        match (left, right) {
            (Some(left), Some(right)) => Some(Self::join_nonempty(left, right)),
            (left, right) => left.or(right),
        }
    }

    fn join_nonempty(left: Rc<Self>, right: Rc<Self>) -> Rc<Self> {
        visit_reveal_update();
        if left.height > right.height + 1 {
            let (outer, inner) = left.children.as_ref().unwrap();
            let middle = Self::join_nonempty(inner.clone(), right);
            Self::balance(outer.clone(), middle)
        } else if right.height > left.height + 1 {
            let (inner, outer) = right.children.as_ref().unwrap();
            let middle = Self::join_nonempty(left, inner.clone());
            Self::balance(middle, outer.clone())
        } else {
            Self::branch(left, right)
        }
    }

    fn balance(left: Rc<Self>, right: Rc<Self>) -> Rc<Self> {
        if left.height > right.height + 1 {
            let (outer, inner) = left.children.as_ref().unwrap();
            if outer.height >= inner.height {
                Self::branch(outer.clone(), Self::branch(inner.clone(), right))
            } else {
                let (middle_left, middle_right) = inner.children.as_ref().unwrap();
                Self::branch(
                    Self::branch(outer.clone(), middle_left.clone()),
                    Self::branch(middle_right.clone(), right),
                )
            }
        } else if right.height > left.height + 1 {
            let (inner, outer) = right.children.as_ref().unwrap();
            if outer.height >= inner.height {
                Self::branch(Self::branch(left, inner.clone()), outer.clone())
            } else {
                let (middle_left, middle_right) = inner.children.as_ref().unwrap();
                Self::branch(
                    Self::branch(left, middle_left.clone()),
                    Self::branch(middle_right.clone(), outer.clone()),
                )
            }
        } else {
            Self::branch(left, right)
        }
    }

    fn replacing(&self, covered: Range<usize>, kept: Vec<RangeInclusive<usize>>) -> HiddenTree {
        visit_reveal_update();
        debug_assert!(self.span.start <= covered.start && covered.end <= self.span.end);
        if let Some((left, right)) = &self.children {
            if covered.end <= left.span.end {
                return Self::join(left.replacing(covered, kept), Some(right.clone()));
            }
            return Self::join(Some(left.clone()), right.replacing(covered, kept));
        }
        let mut runs: Vec<RangeInclusive<usize>> = Vec::with_capacity(kept.len() + 2);
        let mut append = |range: RangeInclusive<usize>| {
            visit_reveal_update();
            if let Some(previous) = runs.last_mut()
                && *range.start() == previous.end() + 1
            {
                *previous = *previous.start()..=*range.end();
            } else {
                runs.push(range);
            }
        };
        if self.span.start < covered.start {
            append(self.span.start..=covered.start - 1);
        }
        for range in kept {
            append(range);
        }
        if covered.end < self.span.end {
            append(covered.end..=self.span.end - 1);
        }
        Self::from_ranges(&runs)
    }

    fn find_row(&self, row: usize) -> (usize, Option<usize>) {
        probe();
        if row < self.span.start {
            (0, None)
        } else if row >= self.span.end {
            (self.hidden, None)
        } else if let Some((left, right)) = &self.children {
            if row < right.span.start {
                left.find_row(row)
            } else {
                let (before, header) = right.find_row(row);
                (left.hidden + before, header)
            }
        } else {
            (0, Some(self.span.start - 1))
        }
    }

    fn before_display<'a>(&'a self, display: usize, mut later: impl FnMut(&'a Self)) -> usize {
        let mut node = self;
        let mut hidden = 0;
        loop {
            probe();
            if display >= node.span.end - node.hidden - hidden {
                return hidden + node.hidden;
            }
            if display < node.span.start - hidden {
                later(node);
                return hidden;
            }
            let (left, right) = node.children.as_ref().expect("a leaf has no visible rows");
            if display >= left.span.end - left.hidden - hidden {
                hidden += left.hidden;
                node = right;
            } else {
                later(right);
                node = left;
            }
        }
    }
}

enum HiddenRanges<'a> {
    Bulk(std::slice::Iter<'a, RangeInclusive<usize>>),
    Ranked(Vec<&'a HiddenNode>),
}

impl Iterator for HiddenRanges<'_> {
    type Item = Range<usize>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Bulk(ranges) => ranges.next().map(|range| *range.start()..range.end() + 1),
            Self::Ranked(later) => {
                let mut node = later.pop()?;
                while let Some((left, right)) = &node.children {
                    later.push(right);
                    node = left;
                }
                Some(node.span.clone())
            }
        }
    }
}

#[derive(Clone, Debug)]
struct IndexedFold {
    fold: Fold,
    header: usize,
    last: usize,
    parent: Option<usize>,
    suspect: bool,
}

pub(crate) struct MovedFold {
    header: usize,
    last: usize,
    closer: Option<(usize, Range<usize>)>,
    suspect: bool,
}

pub(crate) struct EofDuplicate {
    appended_bytes: usize,
    suspect_offsets: BTreeSet<usize>,
}

/// The end index also orders the real tokens associated with those ends.
/// A whitespace edit between a token and its anchor can move just the anchor.
#[derive(Clone, Copy, Debug)]
enum EndAnchor {
    End(usize),
    Closer(usize),
}

impl EndAnchor {
    fn index(self) -> usize {
        match self {
            Self::End(index) | Self::Closer(index) => index,
        }
    }

    fn point(self, folds: &[IndexedFold]) -> usize {
        let fold = &folds[self.index()].fold;
        match self {
            Self::End(_) => fold.end,
            Self::Closer(_) => fold.closer.as_ref().unwrap().start,
        }
    }

    fn remap(&mut self, indices: &[Option<usize>]) -> bool {
        let Some(index) = indices[self.index()] else {
            return false;
        };
        *self = match self {
            Self::End(_) => Self::End(index),
            Self::Closer(_) => Self::Closer(index),
        };
        true
    }
}

#[derive(Debug, Default)]
pub struct Folds {
    entries: Vec<IndexedFold>,
    active: BTreeSet<usize>,
    by_end: Vec<EndAnchor>,
    map: DisplayMap,
    lens_lines: Vec<usize>,
    needs_validation: bool,
    language: Option<&'static str>,
    pub generation: u64,
    pub intent: u64,
}

impl Clone for Folds {
    fn clone(&self) -> Self {
        #[cfg(test)]
        count_fold_work(|work| work.cloned += self.entries.len());
        Self {
            entries: self.entries.clone(),
            active: self.active.clone(),
            by_end: self.by_end.clone(),
            map: self.map.clone(),
            lens_lines: self.lens_lines.clone(),
            needs_validation: self.needs_validation,
            language: self.language,
            generation: self.generation,
            intent: self.intent,
        }
    }
}

impl Folds {
    pub fn map(&self) -> &DisplayMap {
        &self.map
    }

    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }

    pub fn is_identity(&self) -> bool {
        self.is_empty() && !self.map.has_lenses()
    }

    /// Set declaration lines in the current buffer's coordinates.
    pub fn set_lens_lines(&mut self, mut lines: Vec<usize>) -> bool {
        lines.sort_unstable();
        lines.dedup();
        if self.lens_lines == lines {
            return false;
        }
        self.lens_lines = lines;
        self.map.project_lenses(&self.lens_lines);
        self.generation = next_fold_generation();
        true
    }

    pub fn len(&self) -> usize {
        self.active.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Fold> {
        self.active.iter().map(|&index| &self.entries[index].fold)
    }

    fn first_header_at_or_after(&self, row: usize, visit: fn()) -> usize {
        self.entries.partition_point(|entry| {
            visit();
            entry.header < row
        })
    }

    fn header_index(&self, row: usize) -> Option<usize> {
        let mut index = self.first_header_at_or_after(row, probe);
        if self.active.len() != self.entries.len() {
            index = *self.active.range(index..).next()?;
        }
        (self.entries.get(index)?.header == row).then_some(index)
    }

    pub fn header(&self, row: usize) -> Option<&Fold> {
        Some(&self.entries[self.header_index(row)?].fold)
    }

    pub fn outer_header(&self, row: usize) -> Option<usize> {
        self.map.outer_header(row)
    }

    pub(crate) fn unit(&self, row: usize) -> RangeInclusive<usize> {
        // One displayed row can own the hidden rows of several connected folds.
        let display = self.map.to_display(row);
        self.map.to_buffer(display)..=self.map.to_buffer(display + 1) - 1
    }

    pub(crate) fn duplicate_at_eof(&self, eof: usize, append: &Change) -> Option<EofDuplicate> {
        if append.range != (eof..eof) || !append.text().starts_with('\n') {
            return None;
        }
        let first = self
            .by_end
            .partition_point(|end| end.point(&self.entries) < eof);
        let mut folds = self.by_end[first..]
            .iter()
            .filter(|end| self.active.contains(&end.index()))
            .map(|end| &self.entries[end.index()])
            .peekable();
        folds.peek()?;
        Some(EofDuplicate {
            appended_bytes: append.text().len(),
            suspect_offsets: folds
                .filter(|entry| entry.suspect)
                .map(|entry| eof - entry.fold.start)
                .collect(),
        })
    }

    pub(crate) fn finish_eof_duplicate(&mut self, buffer: &Buffer, duplicate: EofDuplicate) {
        let eof = buffer.len_bytes();
        let end = eof - duplicate.appended_bytes;
        let last = buffer.byte_to_line(end);
        let first = self
            .by_end
            .partition_point(|end| end.point(&self.entries) < eof);
        // The separator is now the last LF of the original. Earlier copies
        // shift the original header and separator by the same amount.
        for anchor in &self.by_end[first..] {
            let entry = &mut self.entries[anchor.index()];
            entry.fold.end = end;
            entry.last = last;
            entry.suspect = duplicate
                .suspect_offsets
                .contains(&(end - entry.fold.start));
        }
        self.needs_validation = self.entries.iter().any(|entry| entry.suspect);
        // All other end and closer anchors already precede the separator.
        self.rebuild();
    }

    pub(crate) fn moved_folds(
        &self,
        buffer: &Buffer,
        changes: &[Change],
        down: bool,
    ) -> Vec<MovedFold> {
        let mut moved = Vec::new();
        for change in changes {
            let first = buffer.byte_to_line(change.range.start);
            let last = buffer.byte_to_line(change.range.end - 1);
            let split = if down {
                *self.unit(last).start()
            } else {
                self.unit(first).end() + 1
            };
            let index = self.first_header_at_or_after(first, probe);
            for fold in self
                .active
                .range(index..)
                .map(|&index| &self.entries[index])
                .take_while(|fold| fold.header <= last)
            {
                let destination = |row| {
                    if fold.header < split {
                        row + (last + 1 - split)
                    } else {
                        row - (split - first)
                    }
                };
                let closer = fold.fold.closer.as_ref().map(|closer| {
                    let row = buffer.byte_to_line(closer.start);
                    let start = buffer.line_to_byte(row);
                    (destination(row), closer.start - start..closer.end - start)
                });
                moved.push(MovedFold {
                    header: destination(fold.header),
                    last: destination(fold.last),
                    closer,
                    suspect: fold.suspect,
                });
            }
        }
        moved
    }

    pub(crate) fn restore_moved(&mut self, buffer: &Buffer, moved: Vec<MovedFold>) {
        self.compact();
        self.entries.extend(moved.into_iter().map(|entry| {
            self.needs_validation |= entry.suspect;
            let closer = entry.closer.map(|(row, token)| {
                let start = buffer.line_to_byte(row);
                start + token.start..start + token.end
            });
            IndexedFold {
                fold: Fold {
                    start: line_end(buffer, entry.header),
                    end: line_end(buffer, entry.last),
                    closer,
                },
                header: entry.header,
                last: entry.last,
                parent: None,
                suspect: entry.suspect,
            }
        }));
        self.entries
            .sort_by_key(|entry| (entry.fold.start, Reverse(entry.fold.end)));
        self.reindex();
        self.rebuild();
    }

    pub fn relocate_heads(&self, buffer: &Buffer, selections: &mut SelectionSet) -> bool {
        let header_end = |byte| {
            self.outer_header(buffer.byte_to_line(byte))
                .map(|row| line_end(buffer, row))
        };
        if !selections
            .selections
            .iter()
            .any(|s| header_end(s.head).is_some())
        {
            return false;
        }
        for selection in &mut selections.selections {
            if let Some(end) = header_end(selection.head) {
                *selection = Selection::caret(end);
            }
        }
        selections.normalize();
        for selection in &mut selections.selections {
            if let Some(end) = header_end(selection.head) {
                if header_end(selection.anchor).is_none() {
                    std::mem::swap(&mut selection.anchor, &mut selection.head);
                } else {
                    *selection = Selection::caret(end);
                }
            }
        }
        selections.normalize();
        debug_assert!(
            selections
                .selections
                .iter()
                .all(|s| header_end(s.head).is_none())
        );
        true
    }

    fn reveal_from(&self, row: usize, removed: &mut Vec<usize>) -> usize {
        let after = self.first_header_at_or_after(row, visit_reveal);
        let compact = self.active.len() == self.entries.len();
        let mut index = if compact {
            after.checked_sub(1)
        } else {
            self.active.range(..after).next_back().copied()
        };
        while let Some(i) = index {
            visit_reveal();
            let entry = &self.entries[i];
            if row <= entry.last && (compact || self.active.contains(&i)) {
                removed.push(i);
            }
            index = entry.parent;
        }
        after
    }

    fn effective(
        &self,
        buffer: &Buffer,
        heads: impl Iterator<Item = usize>,
        current: Option<&Range<usize>>,
    ) -> Option<FoldReveal> {
        let mut removed = Vec::new();
        for head in heads {
            self.reveal_from(buffer.byte_to_line(head), &mut removed);
        }
        if let Some(range) = current {
            let first = buffer.byte_to_line(range.start);
            let last = buffer.byte_to_line(range.end.saturating_sub(1).max(range.start));
            let after = self.reveal_from(first, &mut removed);
            removed.extend(self.active.range(after..).copied().take_while(|&index| {
                visit_reveal();
                self.entries[index].header < last
            }));
        }
        if removed.is_empty() {
            return None;
        }
        removed.sort_unstable();
        removed.dedup();
        let mut ranked = self.map.ranked.clone();
        let mut after_root = 0;
        for &index in &removed {
            visit_reveal_update();
            if index < after_root {
                continue;
            }
            let root = &self.entries[index];
            after_root = self.after_descendants(root);
            // All enclosing folds that hide a revealed row are removed. For
            // each such root, only its surviving outer child ranges stay hidden.
            let mut kept = Vec::new();
            let mut child_start = index + 1;
            while let Some(&child) = self.active.range(child_start..after_root).next() {
                visit_reveal_update();
                let entry = &self.entries[child];
                if removed.binary_search(&child).is_ok() {
                    child_start = child + 1;
                } else {
                    kept.push(entry.header + 1..=entry.last);
                    child_start = self.after_descendants(entry);
                }
                if child_start >= after_root {
                    break;
                }
            }
            ranked = ranked
                .expect("active fold has a hidden run")
                .replacing(root.header + 1..root.last + 1, kept);
        }
        let mut map = DisplayMap {
            ranked,
            ..DisplayMap::default()
        };
        map.project_lenses(&self.lens_lines);
        Some(FoldReveal {
            source: self.generation,
            generation: next_fold_generation(),
            removed,
            map,
        })
    }

    fn after_descendants(&self, entry: &IndexedFold) -> usize {
        self.entries.partition_point(|possible| {
            visit_reveal_update();
            possible.fold.start < entry.fold.end
        })
    }

    pub(crate) fn apply_reveal(&mut self, reveal: &FoldReveal) {
        if self.generation != reveal.source {
            return;
        }
        for index in &reveal.removed {
            visit_reveal_update();
            self.active.remove(index);
        }
        if self.active.is_empty() {
            self.entries.clear();
            self.by_end.clear();
        }
        self.map = reveal.map.clone();
        self.generation = reveal.generation;
    }

    pub fn insert(&mut self, buffer: &Buffer, fold: Fold) -> bool {
        let header = buffer.byte_to_line(fold.start);
        let last = buffer.byte_to_line(fold.end);
        if header >= last
            || fold.start != line_end(buffer, header)
            || fold.end != line_end(buffer, last)
            || fold.closer.as_ref().is_some_and(|token| {
                token.start <= fold.start || token.is_empty() || token.end > fold.end
            })
        {
            return false;
        }
        self.compact();
        if self.entries.iter().any(|entry| {
            let other = &entry.fold;
            (other.start < fold.start && fold.start < other.end && other.end < fold.end)
                || (fold.start < other.start && other.start < fold.end && fold.end < other.end)
        }) {
            return false;
        }
        let entry = IndexedFold {
            fold,
            header,
            last,
            parent: None,
            suspect: false,
        };
        // Shared headers have the same start anchor. Keep the outer fold first
        // so header lookup and the parent stack both see it before its children.
        let key = |entry: &IndexedFold| (entry.fold.start, Reverse(entry.fold.end));
        match self.entries.binary_search_by_key(&key(&entry), key) {
            Ok(index) if self.entries[index].fold == entry.fold => return false,
            Ok(index) => self.entries[index] = entry,
            Err(index) => self.entries.insert(index, entry),
        }
        self.reindex();
        self.rebuild();
        true
    }

    pub(crate) fn replace_candidates(&mut self, buffer: &Buffer, candidates: Vec<FoldCandidate>) {
        let mut entries: Vec<IndexedFold> = Vec::new();
        let mut parent: Option<usize> = None;
        for candidate in candidates {
            #[cfg(test)]
            FOLD_ADOPT_VISITS.with(|count| count.set(count.get() + 1));
            let Some(fold) = Fold::from_candidate(buffer, &candidate) else {
                continue;
            };
            while let Some(above) = parent {
                if entries[above].fold.end > fold.start {
                    break;
                }
                parent = entries[above].parent;
            }
            if parent.is_some_and(|index| fold.end > entries[index].fold.end) {
                continue;
            }
            let header = buffer.byte_to_line(fold.start);
            let last = buffer.byte_to_line(fold.end);
            entries.push(IndexedFold {
                fold,
                header,
                last,
                parent,
                suspect: false,
            });
            parent = Some(entries.len() - 1);
        }
        if self.len() == entries.len()
            && self.iter().zip(&entries).all(|(old, new)| {
                #[cfg(test)]
                FOLD_ADOPT_VISITS.with(|count| count.set(count.get() + 1));
                *old == new.fold
            })
        {
            return;
        }
        self.entries = entries;
        self.needs_validation = false;
        self.reindex();
        self.rebuild();
    }

    pub(crate) fn clear(&mut self) {
        if !self.is_empty() {
            self.entries.clear();
            self.active.clear();
            self.by_end.clear();
            self.needs_validation = false;
            self.rebuild();
        }
    }

    pub fn remove(&mut self, header: usize) -> bool {
        self.compact();
        let Some(index) = self.header_index(header) else {
            return false;
        };
        self.entries.remove(index);
        self.reindex();
        self.rebuild();
        true
    }

    fn reindex(&mut self) {
        #[cfg(test)]
        count_fold_work(|work| work.reindexed += self.entries.len());
        self.by_end.clear();
        for (index, entry) in self.entries.iter().enumerate() {
            self.by_end.push(EndAnchor::End(index));
            if entry.fold.closer.is_some() {
                self.by_end.push(EndAnchor::Closer(index));
            }
        }
        self.by_end
            .sort_unstable_by_key(|anchor| anchor.point(&self.entries));
        self.reparent();
    }

    // Bulk anchor edits still use the two dense, ordered anchor indexes.
    // Reveals leave slot numbers stable and only these operations compact them.
    fn compact(&mut self) {
        if self.active.len() != self.entries.len() {
            #[cfg(test)]
            count_fold_work(|work| work.cloned += self.active.len());
            self.entries = self
                .active
                .iter()
                .map(|&index| self.entries[index].clone())
                .collect();
            self.reindex();
            // A cached reveal still refers to the old slots.
            self.generation = next_fold_generation();
        }
    }

    fn reparent(&mut self) {
        self.active = (0..self.entries.len()).collect();
        let mut parent: Option<usize> = None;
        for index in 0..self.entries.len() {
            while let Some(above) = parent {
                if self.entries[above].fold.end > self.entries[index].fold.start {
                    break;
                }
                parent = self.entries[above].parent;
            }
            self.entries[index].parent = parent;
            parent = Some(index);
        }
    }

    fn rebuild(&mut self) {
        self.map = DisplayMap::build(&self.entries);
        self.map.project_lenses(&self.lens_lines);
        self.generation = next_fold_generation();
    }

    /// Fold anchors outlive the parser, including when a rename resets it.
    pub(crate) fn set_language(&mut self, language: Option<&'static str>) -> bool {
        if self.language == language {
            return false;
        }
        self.language = language;
        if self.is_empty() {
            return false;
        }
        if language.is_some() {
            self.mark_suspect();
        } else {
            self.clear();
        }
        true
    }

    fn mark_suspect(&mut self) {
        self.compact();
        for entry in &mut self.entries {
            entry.suspect = true;
        }
        self.needs_validation = !self.entries.is_empty();
    }

    pub(crate) fn suspect_windows(&self, buffer: &Buffer) -> Vec<Range<usize>> {
        if !self.needs_validation {
            return Vec::new();
        }
        self.active
            .iter()
            .map(|&index| &self.entries[index])
            .filter(|entry| entry.suspect)
            .map(|entry| entry.header)
            .fold(Vec::<Range<usize>>::new(), |mut windows, row| {
                let window = buffer.line_to_byte(row)..buffer.line_to_byte(row + 1);
                if let Some(previous) = windows.last_mut()
                    && previous.end >= window.start
                {
                    previous.end = previous.end.max(window.end);
                } else {
                    windows.push(window);
                }
                windows
            })
    }

    pub(crate) fn validate(&mut self, candidates: &[Fold]) {
        if !self.needs_validation {
            return;
        }
        self.compact();
        self.needs_validation = false;
        let mut closer_changed = false;
        let len = self.entries.len();
        self.entries.retain_mut(|entry| {
            if !std::mem::take(&mut entry.suspect) {
                return true;
            }
            let Ok(index) = candidates
                .binary_search_by_key(&(entry.fold.start, entry.fold.end), |fold| {
                    (fold.start, fold.end)
                })
            else {
                return false;
            };
            let fresh = &candidates[index];
            if entry.fold.closer != fresh.closer {
                entry.fold.closer = fresh.closer.clone();
                closer_changed = true;
            }
            true
        });
        if self.entries.len() != len {
            self.reindex();
            self.rebuild();
        } else if closer_changed {
            self.reindex();
            self.generation = next_fold_generation();
        }
    }

    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        self.edited_with_header_policy(records, false);
    }

    pub(crate) fn edited_with_header_policy(
        &mut self,
        records: &[AppliedTransaction],
        preserve_headers: bool,
    ) {
        for record in records {
            self.edit(record, preserve_headers);
        }
    }

    pub fn previewed(&self, record: &AppliedTransaction) -> Self {
        let mut preview = self.clone();
        preview.edit(record, true);
        preview
    }

    fn edit(&mut self, record: &AppliedTransaction, preserve_headers: bool) {
        self.edit_folds(record, preserve_headers);
        if self.edit_lenses(record) {
            self.map.project_lenses(&self.lens_lines);
            self.generation = next_fold_generation();
        }
    }

    fn edit_lenses(&mut self, record: &AppliedTransaction) -> bool {
        if self.lens_lines.is_empty() {
            return false;
        }
        let mut changed = false;
        let mut bytes = record.before.len_bytes();
        for edit in &record.edits {
            let start = edit.start_position;
            let end = edit.old_end_position;
            let new_end = edit.new_end_position.row;
            let removes_eof = start.row < end.row && end.column > 0 && edit.old_range.end == bytes;
            bytes = bytes - edit.old_range.len() + edit.new_range.len();
            self.lens_lines.retain_mut(|line| {
                let old = *line;
                if old < start.row || (old == start.row && start.column > 0) {
                    return true;
                }
                // The first row's start is inside the deletion only at column zero.
                // The ending row survives through its suffix unless the edit reaches EOF.
                if old < end.row || (old == end.row && removes_eof) {
                    changed = true;
                    return false;
                }
                *line = old - end.row + new_end;
                changed |= *line != old;
                true
            });
            self.lens_lines.dedup();
        }
        changed
    }

    fn edit_folds(&mut self, record: &AppliedTransaction, preserve_headers: bool) {
        self.compact();
        let Some(last) = self.by_end.last() else {
            return;
        };
        let largest_end = last.point(&self.entries);
        if record
            .edits
            .first()
            .is_none_or(|edit| edit.old_range.start > largest_end)
        {
            return;
        }

        // Merge the start and end indexes with the edits in original byte order.
        // Removing the prior delta from each sequential edit recovers that order.
        let mut starts = 0;
        let mut ends = 0;
        let mut byte_delta = 0;
        let mut row_delta = 0;
        let mut kept = vec![Some(0); self.entries.len()];
        let mut changed = false;
        let mut rebuild = false;
        let mut previous_edit: Option<&AppliedEdit> = None;
        for (count, edit) in record
            .edits
            .iter()
            .map(Some)
            .chain(std::iter::once(None))
            .enumerate()
        {
            let range = edit.map(|edit| {
                edit.old_range
                    .start
                    .checked_add_signed(-byte_delta)
                    .unwrap()
                    ..edit.old_range.end.checked_add_signed(-byte_delta).unwrap()
            });
            let newline_neutral = edit.is_some_and(|edit| {
                edit.old_end_position.row == edit.start_position.row
                    && edit.new_end_position.row == edit.start_position.row
            });
            while let Some((point, event)) = self.next_anchor(starts, ends) {
                let start = event.is_none();
                if let Some(range) = &range
                    && (point > range.end
                        || (point == range.end
                            && (!start || (preserve_headers && newline_neutral))))
                {
                    break;
                }
                match event {
                    None => {
                        visit_edit();
                        let index = starts;
                        starts += 1;
                        if range.as_ref().is_some_and(|range| range.start <= point) {
                            kept[index] = None;
                        } else {
                            let entry = &mut self.entries[index];
                            entry.fold.start = point.checked_add_signed(byte_delta).unwrap();
                            entry.header = entry.header.checked_add_signed(row_delta).unwrap();
                            // The opener lives in the visible header, before its LF anchor.
                            if previous_edit.is_some_and(|edit| {
                                edit.new_end_position.row == entry.header
                                    && (edit.start_position.row == entry.header
                                        || edit.new_end_position.column != 0)
                            }) {
                                entry.suspect = true;
                                self.needs_validation = true;
                            }
                            kept[index] = Some(count);
                            changed |= byte_delta != 0 || row_delta != 0;
                        }
                    }
                    Some(anchor) => {
                        visit_edit();
                        ends += 1;
                        let index = anchor.index();
                        let entry = &mut self.entries[index];
                        match anchor {
                            EndAnchor::End(_) => {
                                if let Some(before) = kept[index] {
                                    if range.as_ref().is_some_and(|range| range.start <= point) {
                                        kept[index] = None;
                                        continue;
                                    }
                                    entry.fold.end = point.checked_add_signed(byte_delta).unwrap();
                                    entry.last = entry.last.checked_add_signed(row_delta).unwrap();
                                    if entry.fold.start >= entry.fold.end {
                                        kept[index] = None;
                                    }
                                    changed |= byte_delta != 0
                                        || row_delta != 0
                                        || (before != count && !entry.suspect);
                                    entry.suspect |= before != count;
                                    self.needs_validation |= entry.suspect;
                                }
                            }
                            EndAnchor::Closer(_) => {
                                let token = entry.fold.closer.as_mut().unwrap();
                                if range.as_ref().is_some_and(|range| range.start < token.end) {
                                    kept[index] = None;
                                } else {
                                    token.start = point.checked_add_signed(byte_delta).unwrap();
                                    token.end = token.end.checked_add_signed(byte_delta).unwrap();
                                    changed |= byte_delta != 0;
                                }
                            }
                        }
                    }
                }
            }

            if let Some(edit) = edit {
                visit_edit();
                let lines = edit.new_end_position.row as isize - edit.old_end_position.row as isize;
                rebuild |= lines != 0 && range.unwrap().start <= largest_end;
                byte_delta += edit.new_range.len() as isize - edit.old_range.len() as isize;
                row_delta += lines;
                previous_edit = Some(edit);
            }
        }

        // The two cursors count the same anchor visits as the test probe.
        super::measurement::count_fold_work(|work| {
            work.edit_visits += starts + ends + record.edits.len();
        });

        if kept.contains(&None) {
            let mut old_index = 0;
            let mut new_index = 0;
            self.entries.retain(|_| {
                let mapped = &mut kept[old_index];
                old_index += 1;
                if mapped.is_none() {
                    return false;
                }
                *mapped = Some(new_index);
                new_index += 1;
                true
            });
            self.by_end.retain_mut(|anchor| anchor.remap(&kept));
            self.reparent();
            rebuild = true;
        }

        if rebuild {
            self.rebuild();
        } else if changed {
            self.generation = next_fold_generation();
        }
    }

    fn next_anchor(&self, start: usize, end: usize) -> Option<(usize, Option<EndAnchor>)> {
        let start = self.entries.get(start).map(|entry| entry.fold.start);
        let end = self
            .by_end
            .get(end)
            .map(|anchor| (anchor.point(&self.entries), Some(*anchor)));
        match (start, end) {
            (Some(start), end) if end.is_none_or(|(end, _)| start <= end) => Some((start, None)),
            (_, end) => end,
        }
    }
}

impl super::documents::Document {
    pub(crate) fn fold_at_carets(&mut self) {
        if !self.mode.language_features_enabled() {
            return;
        }
        let Some((buffer, tree, language)) = self.buffer.as_ref().and_then(|buffer| {
            Some((
                buffer,
                self.syntax.tree(self.version)?,
                tempest_syntax::language_for_path(&self.path)?,
            ))
        }) else {
            return;
        };
        for selection in &self.selections.selections {
            let candidate =
                tempest_syntax::structure::fold_at(tree, buffer, language.id, selection.head);
            if let Some(fold) =
                candidate.and_then(|candidate| Fold::from_candidate(buffer, &candidate))
            {
                self.folds.insert(buffer, fold);
            }
        }
        if self.folds.relocate_heads(buffer, &mut self.selections) {
            self.history.break_group();
            self.viewport.borrow_mut().reveal_caret = true;
            self.sync_fold_snippet();
        }
    }

    pub(crate) fn sync_fold_snippet(&mut self) {
        if self
            .snippet
            .as_ref()
            .is_some_and(|session| !session.mirror_complete(&self.selections))
        {
            self.snippet = None;
        }
    }
}

fn visit_edit() {
    #[cfg(test)]
    FOLD_EDIT_VISITS.with(|count| count.set(count.get() + 1));
}

fn visit_reveal() {
    #[cfg(test)]
    FOLD_REVEAL_VISITS.with(|count| count.set(count.get() + 1));
}

fn visit_reveal_update() {
    #[cfg(test)]
    count_fold_work(|work| work.updated += 1);
}

pub(crate) struct FoldReveal {
    source: u64,
    pub(crate) generation: u64,
    removed: Vec<usize>,
    pub(crate) map: DisplayMap,
}

impl FoldReveal {
    pub(crate) fn header<'a>(&self, folds: &'a Folds, row: usize) -> Option<&'a Fold> {
        let first = folds.first_header_at_or_after(row, probe);
        folds
            .active
            .range(first..)
            .take_while(|&&index| folds.entries[index].header == row)
            .find(|&index| self.removed.binary_search(index).is_err())
            .map(|&index| &folds.entries[index].fold)
    }

    pub(crate) fn is_empty(&self, folds: &Folds) -> bool {
        folds.len() == self.removed.len()
    }
}

type PreviewKey = (u64, u64, u64);

struct EffectiveCache {
    key: PreviewKey,
    heads: Vec<usize>,
    current: Option<Range<usize>>,
    revealed: Option<Rc<FoldReveal>>,
}

#[derive(Default)]
pub struct FoldCache {
    preview: Rc<RefCell<Option<(PreviewKey, Rc<Folds>)>>>,
    effective: Rc<RefCell<Option<EffectiveCache>>>,
}

impl FoldCache {
    pub(crate) fn effective(
        &self,
        folds: &Folds,
        version: u64,
        composition_generation: u64,
        buffer: &Buffer,
        selections: &SelectionSet,
        current: Option<Range<usize>>,
    ) -> Option<Rc<FoldReveal>> {
        if folds.is_identity() {
            return None;
        }
        let key = (version, composition_generation, folds.generation);
        let heads = selections.selections.iter().map(|selection| selection.head);
        let mut cache = self.effective.borrow_mut();
        if let Some(cached) = cache.as_ref()
            && cached.key == key
            && cached.current == current
            && heads.clone().eq(cached.heads.iter().copied())
        {
            return cached.revealed.clone();
        }
        let effective = folds
            .effective(buffer, heads.clone(), current.as_ref())
            .map(Rc::new);
        *cache = Some(EffectiveCache {
            key,
            heads: heads.collect(),
            current,
            revealed: effective.clone(),
        });
        effective
    }

    pub fn previewed(
        &self,
        folds: &Folds,
        version: u64,
        composition_generation: u64,
        record: &AppliedTransaction,
    ) -> Rc<Folds> {
        let key = (version, composition_generation, folds.generation);
        let mut cache = self.preview.borrow_mut();
        if let Some((cached, preview)) = cache.as_ref()
            && *cached == key
        {
            return preview.clone();
        }
        let preview = Rc::new(folds.previewed(record));
        *cache = Some((key, preview.clone()));
        preview
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::documents::{Document, DocumentEdit, Documents};
    use std::time::Duration;
    use tempest_text::{
        Change, EditCommand, EditKind, Selection, SelectionSet, Transaction, edit_selections,
    };

    const SOURCE: &str = "pre\nhead\nbody\n}   \npost\n";

    fn add_rows(folds: &mut Folds, buffer: &Buffer, header: usize, last: usize) {
        assert!(folds.insert(
            buffer,
            Fold {
                start: line_end(buffer, header),
                end: line_end(buffer, last),
                closer: None,
            }
        ));
    }

    fn fixture() -> (Buffer, Folds, Fold) {
        let buffer = Buffer::new(SOURCE);
        let start = line_end(&buffer, 1);
        let end = line_end(&buffer, 3);
        let closer = buffer.line_to_byte(3);
        let fold = Fold {
            start,
            end,
            closer: Some(closer..closer + 1),
        };
        let mut folds = Folds::default();
        assert!(folds.insert(&buffer, fold.clone()));
        (buffer, folds, fold)
    }

    #[test]
    fn lens_rows_round_trip_with_and_without_a_fold() {
        use DisplayRowKind::{Lens, Text};

        let (buffer, mut folds, _) = fixture();
        let folded = folds.map().clone();
        assert!(folds.set_lens_lines(vec![4, 2, 1, 1]));
        let generation = folds.generation;
        assert!(!folds.set_lens_lines(vec![1, 2, 4]));
        assert_eq!(folds.generation, generation);

        let map = folds.map();
        assert_ne!(map, &folded);
        assert_eq!(map, &map.clone());
        assert_eq!(map.display_rows(buffer.line_count()), 6);
        assert_eq!(
            map.rows(0..6).collect::<Vec<_>>(),
            [
                (0, Text(0)),
                (1, Lens(1)),
                (2, Text(1)),
                (3, Lens(4)),
                (4, Text(4)),
                (5, Text(5))
            ]
        );
        assert_eq!(map.to_display(2), 2);
        assert_eq!(map.to_display(3), 2);
        assert_eq!(map.runs(1..5).collect::<Vec<_>>(), [1..2, 4..5]);
        assert_eq!(map.runs(1..2).next(), None);
        assert_eq!(map.step(1, false), Some(0));
        assert_eq!(map.step(1, true), Some(4));
        assert_eq!(map.step(4, false), Some(1));
        assert_eq!(folds.unit(2), 1..=3);

        folds.clear();
        assert!(folds.is_empty());
        assert!(!folds.is_identity());
        let map = folds.map();
        let rows = map.display_rows(buffer.line_count());
        assert_eq!(rows, 9);
        assert_eq!(map.lens_at(map.to_display(2) - 1), Some(2));
        for (display, kind) in map.rows(0..rows) {
            match kind {
                Text(line) => {
                    assert_eq!(map.text_line(display), Some(line));
                    assert_eq!(map.to_display(line), display);
                }
                Lens(line) => {
                    assert_eq!(map.text_line(display), None);
                    assert_eq!(map.to_display(line), display + 1);
                }
            }
            assert_eq!(
                map.to_buffer(display),
                match kind {
                    Text(line) | Lens(line) => line,
                }
            );
        }

        folds.set_lens_lines(vec![0, 1]);
        assert_eq!(folds.map().step(0, false), None);
        assert_eq!(folds.map().step(0, true), Some(1));

        let edit = record(&buffer, vec![Change::new(0..0, "\n")]);
        let preview = folds.previewed(&edit);
        assert!(preview.is_empty());
        assert_eq!(preview.map().lens_lines().collect::<Vec<_>>(), [1, 2]);
        assert_eq!(folds.map().lens_lines().collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn lens_edits_track_surviving_lines_in_sequential_coordinates() {
        let mut buffer = Buffer::new("pre\nlens\nplain\nother");
        let mut folds = Folds::default();
        folds.set_lens_lines(vec![1, 3]);
        let mut selections = SelectionSet::caret(0);
        let changes = [
            vec![Change::new(0..0, "\n"), Change::new(5..6, "E")],
            vec![Change::new(5..5, "\n")],
            vec![Change::new(5..11, "")],
            vec![Change::new(5..buffer.len_bytes() - 4, "")],
        ];
        for (changes, expected) in changes.into_iter().zip([&[2, 4][..], &[3, 5], &[3], &[]]) {
            let tx = Transaction::new(changes, selections.clone(), selections.clone());
            let applied = tx.apply(&mut buffer, &mut selections).unwrap();
            folds.edited(&[applied]);
            assert_eq!(folds.map().lens_lines().collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn lens_lines_invalidate_both_fold_caches() {
        let (buffer, mut folds, _) = fixture();
        let cache = FoldCache::default();
        let selections = SelectionSet::caret(buffer.line_to_byte(2));
        let preview_edit = record(&buffer, vec![Change::new(0..0, "\n")]);
        let before = cache.previewed(&folds, 0, 1, &preview_edit);
        let reveal = cache
            .effective(&folds, 0, 0, &buffer, &selections, None)
            .unwrap();
        assert!(!reveal.map.has_lenses());
        assert!(folds.set_lens_lines(vec![1, 2]));
        let preview = cache.previewed(&folds, 0, 1, &preview_edit);
        assert!(!before.map().has_lenses());
        assert_eq!(preview.map().lens_at(2), Some(2));
        let reveal = cache
            .effective(&folds, 0, 0, &buffer, &selections, None)
            .unwrap();
        assert_eq!(reveal.map.lens_at(3), Some(2));
        folds.apply_reveal(&reveal);
        assert_eq!(folds.map(), &reveal.map);
        assert!(folds.set_lens_lines(Vec::new()));
        let cleared = cache.previewed(&folds, 0, 1, &preview_edit);
        assert!(!cleared.map().has_lenses());
        assert!(
            cache
                .effective(&folds, 0, 0, &buffer, &selections, None)
                .is_none()
        );

        let (_, mut folded, _) = fixture();
        folded.set_lens_lines(vec![2]);
        let reveal = cache
            .effective(&folded, 0, 0, &buffer, &selections, None)
            .unwrap();
        assert!(reveal.map.has_lenses());
        folded.set_lens_lines(Vec::new());
        let cleared = cache
            .effective(&folded, 0, 0, &buffer, &selections, None)
            .unwrap();
        assert!(!cleared.map.has_lenses());
    }

    #[test]
    fn an_empty_lens_list_keeps_fold_work_unchanged() {
        use crate::state::measurement::{clear_fold_work, enable_fold_work, fold_work};

        let (buffer, folds, _) = fixture();
        let sample = |mut folds: Folds| {
            DISPLAY_MAP_BUILDS.set(0);
            DISPLAY_MAP_PROBES.set(0);
            FOLD_EDIT_VISITS.set(0);
            enable_fold_work();
            let rows = folds.map().display_rows(buffer.line_count());
            assert_eq!(folds.map().runs(0..rows).collect::<Vec<_>>(), [0..2, 4..6]);
            assert_eq!(folds.map().step(4, false), Some(1));
            edit_one(&mut folds, &buffer, 0..0, "\n");
            let measured = fold_work().unwrap();
            clear_fold_work();
            (
                measured,
                DISPLAY_MAP_BUILDS.get(),
                DISPLAY_MAP_PROBES.get(),
                FOLD_EDIT_VISITS.get(),
            )
        };
        let expected = sample(folds.clone());
        let mut cleared = folds;
        cleared.set_lens_lines(vec![1, 4]);
        cleared.set_lens_lines(Vec::new());
        assert_eq!(sample(cleared), expected);
    }

    fn record(buffer: &Buffer, changes: Vec<Change>) -> AppliedTransaction {
        let mut selections = SelectionSet::caret(0);
        Transaction::new(changes, selections.clone(), selections.clone())
            .apply(&mut buffer.snapshot(), &mut selections)
            .unwrap()
    }

    fn edit_one(folds: &mut Folds, buffer: &Buffer, range: Range<usize>, text: &str) {
        folds.edited(&[record(buffer, vec![Change::new(range, text)])]);
    }

    #[test]
    fn fold_edit_table_before_start_shifts_both() {
        let (buffer, mut folds, original) = fixture();
        edit_one(&mut folds, &buffer, 0..0, "abc");
        let closer = original.closer.unwrap();
        assert_eq!(
            folds.header(1),
            Some(&Fold {
                start: original.start + 3,
                end: original.end + 3,
                closer: Some(closer.start + 3..closer.end + 3),
            })
        );
        assert!(!folds.entries[0].suspect);
    }

    #[test]
    fn fold_edit_table_touching_start_removes() {
        let (buffer, mut folds, fold) = fixture();
        edit_one(&mut folds, &buffer, fold.start..fold.start, "x");
        assert!(folds.is_empty());
    }

    #[test]
    fn fold_edit_table_deleting_the_header_newline_removes() {
        let (buffer, mut folds, fold) = fixture();
        edit_one(&mut folds, &buffer, fold.start..fold.start + 1, "");
        assert!(folds.is_empty());
    }

    #[test]
    fn fold_edit_table_editing_the_closer_removes() {
        let (buffer, mut folds, fold) = fixture();
        edit_one(&mut folds, &buffer, fold.closer.unwrap(), "]");
        assert!(folds.is_empty());
    }

    #[test]
    fn fold_edit_table_inside_moves_the_end() {
        let (buffer, mut folds, original) = fixture();
        let at = buffer.line_to_byte(2) + 1;
        edit_one(&mut folds, &buffer, at..at, "aa");
        let closer = original.closer.unwrap();
        assert_eq!(
            folds.header(1),
            Some(&Fold {
                start: original.start,
                end: original.end + 2,
                closer: Some(closer.start + 2..closer.end + 2),
            })
        );
        assert!(folds.entries[0].suspect);
    }

    #[test]
    fn fold_edit_table_deleting_the_end_newline_removes() {
        let (buffer, mut folds, fold) = fixture();
        edit_one(&mut folds, &buffer, fold.end..fold.end + 1, "");
        assert!(folds.is_empty());
    }

    #[test]
    fn fold_edit_table_insertion_at_end_is_inside() {
        let (buffer, mut folds, fold) = fixture();
        edit_one(&mut folds, &buffer, fold.end..fold.end, " ");
        let mapped = folds.header(1).unwrap();
        assert_eq!(mapped.start, fold.start);
        assert_eq!(mapped.end, fold.end + 1);
        assert_eq!(mapped.closer, fold.closer);
        assert!(folds.entries[0].suspect);
    }

    #[test]
    fn fold_edit_table_after_end_is_unchanged() {
        let (buffer, mut folds, fold) = fixture();
        let generation = folds.generation;
        edit_one(&mut folds, &buffer, fold.end + 1..fold.end + 1, "x");
        assert_eq!(folds.header(1), Some(&fold));
        assert_eq!(folds.generation, generation);
    }

    #[test]
    fn fold_edit_table_collapsed_fold_is_removed() {
        let (buffer, mut folds, fold) = fixture();
        // Stage a collapsed anchor pair to exercise the merge's invariant guard.
        folds.entries[0].fold.end = fold.start;
        folds.entries[0].fold.closer = None;
        folds.reindex();
        edit_one(&mut folds, &buffer, 0..0, "x");
        assert!(folds.is_empty());
        assert_eq!(folds.map(), &DisplayMap::default());
    }

    #[test]
    fn fold_at_buffer_end_without_newline() {
        let source = "{\n  a\n}";
        let buffer = Buffer::new(source);
        let fold = Fold::from_candidate(
            &buffer,
            &FoldCandidate {
                start: 0,
                end: source.len(),
                closer: Some(source.len() - 1..source.len()),
                group: false,
            },
        )
        .unwrap();
        assert_eq!(fold.end, source.len());
        let mut folds = Folds::default();
        assert!(folds.insert(&buffer, fold));
        assert_eq!(folds.map().display_rows(buffer.line_count()), 1);
        assert_eq!(folds.outer_header(2), Some(0));
    }

    #[test]
    fn candidate_hides_the_end_row_only_when_the_closer_ends_it() {
        for (text, closer, group, last) in [
            ("{\n  a\n}  \n", true, false, 2),
            ("{\n  a\n};\n", true, false, 1),
            ("{\n  a\n}  \n", false, false, 1),
            ("import a\nimport b\n", false, true, 1),
        ] {
            let buffer = Buffer::new(text);
            let token = closer.then(|| {
                let at = text.find('}').unwrap();
                at..at + 1
            });
            let end = text.trim_end().len();
            let fold = Fold::from_candidate(
                &buffer,
                &FoldCandidate {
                    start: 0,
                    end,
                    closer: token.clone(),
                    group,
                },
            )
            .unwrap();
            assert_eq!(buffer.byte_to_line(fold.end), last, "{text:?}");
            assert_eq!(fold.closer, token.filter(|_| last == 2));
        }
    }

    #[test]
    fn a_closer_on_a_body_row_hides_that_row() {
        let text = "{\n   work(); }  ";
        let buffer = Buffer::new(text);
        let close = text.find('}').unwrap();
        let fold = Fold::from_candidate(
            &buffer,
            &FoldCandidate {
                start: 0,
                end: close + 1,
                closer: Some(close..close + 1),
                group: false,
            },
        )
        .unwrap();
        assert_eq!(fold.end, text.len());
        assert_eq!(fold.closer, Some(close..close + 1));
    }

    #[test]
    fn nested_folds_merge_into_one_hidden_range() {
        let buffer = Buffer::new("0\n1\n2\n3\n4\n5\n6");
        let mut folds = Folds::default();
        add_rows(&mut folds, &buffer, 0, 5);
        add_rows(&mut folds, &buffer, 1, 4);
        add_rows(&mut folds, &buffer, 2, 3);
        assert_eq!(folds.map().hidden, [1..=5]);
        assert_eq!(
            folds
                .entries
                .iter()
                .map(|entry| entry.parent)
                .collect::<Vec<_>>(),
            [None, Some(0), Some(1)]
        );
        assert!(folds.remove(0));
        assert_eq!(folds.map().hidden, [2..=4]);
        assert_eq!(folds.entries[1].parent, Some(0));
    }

    #[test]
    fn incremental_reveals_keep_nested_children_and_split_touching_ranges() {
        let buffer = Buffer::new(&"row\n".repeat(24));
        let mut folds = Folds::default();
        for (header, last) in [(0, 10), (0, 6), (2, 4), (6, 8), (12, 14), (14, 16)] {
            add_rows(&mut folds, &buffer, header, last);
        }
        let mut rebuilt = folds.clone();
        let count = buffer.line_count();
        for (row, header) in [(9, 0), (2, 0), (13, 12), (16, 14)] {
            let reveal = folds
                .effective(&buffer, std::iter::once(buffer.line_to_byte(row)), None)
                .expect("the head is inside a fold");
            assert!(rebuilt.remove(header));
            let reference = rebuilt.map();
            let projected = &reveal.map;
            assert_eq!(
                projected, reference,
                "changed merged hidden runs after revealing row {row}"
            );
            for physical in 0..count {
                assert_eq!(
                    projected.to_display(physical),
                    reference.to_display(physical)
                );
                assert_eq!(
                    projected.outer_header(physical),
                    reference.outer_header(physical)
                );
                assert_eq!(reveal.header(&folds, physical), rebuilt.header(physical));
            }
            for display in 0..reference.display_rows(count) {
                assert_eq!(projected.to_buffer(display), reference.to_buffer(display));
            }
            folds.apply_reveal(&reveal);
            assert_eq!(
                folds.iter().collect::<Vec<_>>(),
                rebuilt.iter().collect::<Vec<_>>()
            );
            assert_eq!(folds.map(), rebuilt.map());
        }
    }

    fn disjoint() -> Folds {
        let buffer = Buffer::new("\n".repeat(9).as_str());
        let mut folds = Folds::default();
        add_rows(&mut folds, &buffer, 0, 2);
        add_rows(&mut folds, &buffer, 3, 6);
        folds
    }

    #[test]
    fn display_and_buffer_rows_round_trip() {
        let folds = disjoint();
        let map = folds.map();
        assert_eq!(map.display_rows(10), 5);
        for (display, row) in [0, 3, 7, 8, 9].into_iter().enumerate() {
            assert_eq!(map.to_buffer(display), row);
            assert_eq!(map.to_display(row), display);
        }
    }

    #[test]
    fn hidden_rows_map_to_their_outer_header() {
        let folds = disjoint();
        assert_eq!(folds.outer_header(0), None);
        assert_eq!(folds.outer_header(2), Some(0));
        assert_eq!(folds.outer_header(4), Some(3));
        assert!(folds.map().is_hidden(6));
        assert_eq!(folds.map().to_display(2), 0);
        assert_eq!(folds.map().to_display(6), 1);
    }

    #[test]
    fn step_skips_hidden_rows_both_ways() {
        let folds = disjoint();
        let map = folds.map();
        assert_eq!(map.step(0, false), None);
        assert_eq!(map.step(0, true), Some(3));
        assert_eq!(map.step(3, true), Some(7));
        assert_eq!(map.step(7, false), Some(3));
        assert_eq!(map.step(3, false), Some(0));
    }

    #[test]
    fn runs_cover_exactly_the_visible_rows() {
        let folds = disjoint();
        assert_eq!(
            folds.map().runs(0..5).collect::<Vec<_>>(),
            [0..1, 3..4, 7..10]
        );
        assert_eq!(folds.map().runs(1..4).collect::<Vec<_>>(), [3..4, 7..9]);
        assert_eq!(folds.map().runs(2..3).collect::<Vec<_>>(), [7..8]);
        assert_eq!(folds.map().runs(3..3).count(), 0);
    }

    #[test]
    fn no_folds_is_the_identity_without_a_build() {
        DISPLAY_MAP_BUILDS.set(0);
        DISPLAY_MAP_PROBES.set(0);
        FOLD_EDIT_VISITS.set(0);
        let mut folds = Folds::default();
        let buffer = Buffer::new("abc\ndef");
        edit_one(&mut folds, &buffer, 1..1, "\n");
        let map = folds.map();
        assert_eq!(map.display_rows(3), 3);
        assert_eq!(map.to_display(2), 2);
        assert_eq!(map.to_buffer(2), 2);
        assert_eq!(map.step(1, false), Some(0));
        assert_eq!(map.runs(0..3).next(), Some(0..3));
        assert_eq!(folds.header(1), None);
        assert_eq!(folds.outer_header(1), None);
        assert!(map.hidden.capacity() == 0 && map.before.capacity() == 0);
        assert_eq!(
            (
                DISPLAY_MAP_BUILDS.get(),
                DISPLAY_MAP_PROBES.get(),
                FOLD_EDIT_VISITS.get()
            ),
            (0, 0, 0)
        );
    }

    fn many_folds(count: usize) -> (Buffer, Folds) {
        let buffer = Buffer::new(&"head\n0123456789\nlast\n".repeat(count));
        let mut folds = Folds::default();
        for index in 0..count {
            let header = index * 3;
            let last = header + 2;
            folds.entries.push(IndexedFold {
                fold: Fold {
                    start: line_end(&buffer, header),
                    end: line_end(&buffer, last),
                    closer: None,
                },
                header,
                last,
                parent: None,
                suspect: false,
            });
        }
        folds.reindex();
        folds.rebuild();
        (buffer, folds)
    }

    #[test]
    fn newline_neutral_record_does_not_rebuild() {
        let (buffer, mut folds) = many_folds(10_000);
        let old = folds.map().clone();
        DISPLAY_MAP_BUILDS.set(0);
        edit_one(&mut folds, &buffer, 0..0, "x");
        assert_eq!(DISPLAY_MAP_BUILDS.get(), 0);
        assert_eq!(folds.map(), &old);
        for _ in 0..100 {
            assert_eq!(folds.map().runs(0..25).count(), 25);
        }
        assert_eq!(DISPLAY_MAP_BUILDS.get(), 0);
    }

    fn equal_newline_record(buffer: &Buffer, row: usize) -> AppliedTransaction {
        record(
            buffer,
            vec![
                Change::new(0..0, "\n"),
                Change::new(line_end(buffer, row)..buffer.line_to_byte(row + 1), " "),
            ],
        )
    }

    #[test]
    fn one_record_adding_and_removing_a_newline_rebuilds_once() {
        let (buffer, mut folds) = many_folds(10_000);
        DISPLAY_MAP_BUILDS.set(0);
        folds.edited(&[equal_newline_record(&buffer, 1)]);
        assert_eq!(DISPLAY_MAP_BUILDS.get(), 1);
        assert_eq!(folds.map().hidden[0], 2..=2);
        assert_eq!(folds.map().hidden[1], 4..=5);
    }

    #[test]
    fn newline_after_every_fold_does_not_rebuild() {
        let (buffer, mut folds) = many_folds(10_000);
        let end = buffer.len_bytes();
        DISPLAY_MAP_BUILDS.set(0);
        edit_one(&mut folds, &buffer, end..end, "\n");
        assert_eq!(DISPLAY_MAP_BUILDS.get(), 0);
    }

    #[test]
    fn newline_before_a_fold_rebuilds_once() {
        let (buffer, mut folds) = many_folds(10_000);
        DISPLAY_MAP_BUILDS.set(0);
        edit_one(&mut folds, &buffer, 0..0, "\n");
        assert_eq!(DISPLAY_MAP_BUILDS.get(), 1);
        assert_eq!(folds.map().hidden[0], 2..=3);
        let at = buffer.line_to_byte(1);
        let (_, mut folds) = many_folds(10_000);
        DISPLAY_MAP_BUILDS.set(0);
        edit_one(&mut folds, &buffer, at..at, "\n");
        assert_eq!(DISPLAY_MAP_BUILDS.get(), 1);
        assert_eq!(folds.map().hidden[0], 1..=3);
    }

    #[test]
    fn equal_net_newline_replace_all_moves_the_hidden_rows() {
        let (buffer, mut folds, _) = fixture();
        let before = folds.map().display_rows(buffer.line_count());
        let applied = equal_newline_record(&buffer, 2);
        let mut after = buffer.snapshot();
        for edit in &applied.edits {
            edit.apply_to(&mut after).unwrap();
        }
        folds.edited(&[applied]);
        assert_eq!(after.line_count(), buffer.line_count());
        assert_eq!(folds.map().display_rows(after.line_count()), before + 1);
        let fold = folds.header(2).unwrap();
        assert_eq!(fold.start, line_end(&after, 2));
        assert_eq!(fold.end, line_end(&after, 3));
        assert_eq!(folds.map().hidden, [3..=3]);
    }

    #[test]
    fn sequential_multi_caret_edits_map_through_running_offsets() {
        let (buffer, mut folds, fold) = fixture();
        let start = buffer.line_to_byte(2);
        let applied = record(
            &buffer,
            vec![
                Change::new(0..0, "long"),
                Change::new(start..start + 1, ""),
                Change::new(fold.end + 1..fold.end + 1, "\n"),
            ],
        );
        assert_eq!(applied.edits[1].old_range.start, start + 4);
        assert_eq!(applied.edits[2].old_range.start, fold.end + 4);
        folds.edited(&[applied]);
        let mapped = folds.header(1).unwrap();
        assert_eq!((mapped.start, mapped.end), (fold.start + 4, fold.end + 3));
        assert_eq!(folds.map().hidden, [2..=3]);
    }

    #[test]
    fn fold_edit_visits_are_linear_in_folds_plus_edits() {
        for count in [100, 10_000] {
            let (buffer, mut folds) = many_folds(count);
            let changes = (0..count)
                .flat_map(|index| {
                    let from = buffer.line_to_byte(3 * index + 1);
                    (from..from + 10).map(|at| Change::new(at..at + 1, "z"))
                })
                .collect();
            let applied = record(&buffer, changes);
            FOLD_EDIT_VISITS.set(0);
            let preview = folds.previewed(&applied);
            let limit = 2 * count + applied.edits.len();
            assert!(
                FOLD_EDIT_VISITS.get() <= limit,
                "preview {} > {limit}",
                FOLD_EDIT_VISITS.get()
            );
            assert_eq!(preview.len(), count);
            FOLD_EDIT_VISITS.set(0);
            folds.edited(&[applied]);
            println!(
                "edit merge: {} visits (bound {limit})",
                FOLD_EDIT_VISITS.get()
            );
            assert!(FOLD_EDIT_VISITS.get() <= limit);
            assert_eq!(folds.len(), count);
            assert!(folds.entries.iter().all(|entry| entry.suspect));
        }
    }

    #[test]
    fn fold_edit_visits_count_closers_in_large_replace_all_records() {
        let count = 10_000;
        let buffer = Buffer::new(&"head {\n0123456789\n}\n".repeat(count));
        let mut folds = Folds::default();
        let candidates = (0..count)
            .map(|index| {
                let closer = buffer.line_to_byte(3 * index + 2);
                FoldCandidate {
                    start: buffer.line_to_byte(3 * index),
                    end: closer + 1,
                    closer: Some(closer..closer + 1),
                    group: false,
                }
            })
            .collect();
        folds.replace_candidates(&buffer, candidates);
        assert_eq!(folds.len(), count);
        assert!(folds.iter().all(|fold| fold.closer.is_some()));

        let changes = (0..count)
            .flat_map(|index| {
                let body = buffer.line_to_byte(3 * index + 1);
                (body..body + 10).map(|at| Change::new(at..at + 1, "z"))
            })
            .collect();
        let applied = record(&buffer, changes);
        assert_eq!(applied.edits.len(), 100_000);
        let expected = 3 * count + applied.edits.len();

        FOLD_EDIT_VISITS.set(0);
        let preview = folds.previewed(&applied);
        println!(
            "preview visited {} anchor and edit events",
            FOLD_EDIT_VISITS.get()
        );
        assert_eq!(
            FOLD_EDIT_VISITS.get(),
            expected,
            "preview must count each closer"
        );
        assert_eq!(preview.len(), count);

        FOLD_EDIT_VISITS.set(0);
        folds.edited(&[applied]);
        println!(
            "commit visited {} anchor and edit events",
            FOLD_EDIT_VISITS.get()
        );
        assert_eq!(
            FOLD_EDIT_VISITS.get(),
            expected,
            "commit must count each closer"
        );
        assert_eq!(folds.len(), count);
    }

    #[test]
    fn lookups_stay_logarithmic() {
        let (buffer, mut folds) = many_folds(10_000);
        for nested in [false, true] {
            if nested {
                for (index, entry) in folds.entries.iter_mut().enumerate() {
                    entry.header = index;
                    entry.last = 20_000 - index;
                    entry.fold.start = line_end(&buffer, entry.header);
                    entry.fold.end = line_end(&buffer, entry.last);
                }
                folds.reindex();
                folds.rebuild();
            }
            let hidden = folds.map().hidden.len();
            assert_eq!(hidden, if nested { 1 } else { 10_000 });
            let row_limit = hidden.next_power_of_two().trailing_zeros() as usize + 2;
            let fold_limit = folds.len().next_power_of_two().trailing_zeros() as usize + 2;
            for display in [0, 100, 9_999] {
                DISPLAY_MAP_PROBES.set(0);
                let row = folds.map().to_buffer(display);
                assert!(DISPLAY_MAP_PROBES.get() <= row_limit);
                DISPLAY_MAP_PROBES.set(0);
                assert_eq!(folds.map().to_display(row), display);
                assert!(DISPLAY_MAP_PROBES.get() <= row_limit);
            }
            let header = if nested { 9_999 } else { 29_997 };
            DISPLAY_MAP_PROBES.set(0);
            assert!(folds.header(header).is_some());
            assert!(DISPLAY_MAP_PROBES.get() <= fold_limit);
            DISPLAY_MAP_PROBES.set(0);
            assert_eq!(
                folds.outer_header(header + 1),
                Some(if nested { 0 } else { header })
            );
            assert!(DISPLAY_MAP_PROBES.get() <= row_limit);
        }
    }

    #[test]
    fn preview_keeps_a_fold_for_a_header_end_insertion() {
        let (buffer, mut folds, fold) = fixture();
        let applied = record(&buffer, vec![Change::new(fold.start..fold.start, "vi")]);
        let preview = folds.previewed(&applied);
        assert_eq!(preview.header(1).unwrap().start, fold.start + 2);
        assert_eq!(preview.header(1).unwrap().end, fold.end + 2);
        assert_eq!(preview.map(), folds.map());
        folds.edited(&[applied]);
        assert!(folds.is_empty());
    }

    #[test]
    fn preview_keeps_a_fold_through_a_telex_rewrite_at_the_header_end() {
        let (buffer, folds, fold) = fixture();
        let applied = record(&buffer, vec![Change::new(fold.start - 1..fold.start, "á")]);
        let preview = folds.previewed(&applied);
        assert_eq!(preview.header(1).unwrap().start, fold.start + 1);
        assert_eq!(preview.map(), folds.map());
    }

    #[test]
    fn preview_spanning_a_boundary_unfolds_only_the_preview() {
        let (buffer, folds, fold) = fixture();
        let applied = record(
            &buffer,
            vec![Change::new(fold.start - 1..fold.start + 2, "a")],
        );
        assert!(folds.previewed(&applied).is_empty());
        assert_eq!(folds.header(1), Some(&fold));
    }

    fn documents(source: &str, read_only: Option<String>) -> (Documents, u64) {
        let mut documents = Documents::default();
        let id = documents
            .request_open("a.txt".into(), read_only)
            .unwrap()
            .id;
        documents.get_mut(id).unwrap().buffer = Some(Buffer::new(source));
        (documents, id)
    }

    fn fold_doc(doc: &mut Document, header: usize, last: usize) {
        add_rows(&mut doc.folds, doc.buffer.as_ref().unwrap(), header, last);
    }

    #[test]
    fn preview_mapping_never_mutates_the_document_folds() {
        let (mut documents, id) = documents(SOURCE, None);
        let doc = documents.get_mut(id).unwrap();
        fold_doc(doc, 1, 3);
        let fold = doc.folds.header(1).unwrap().clone();
        let generation = doc.folds.generation;
        let applied = record(
            doc.buffer.as_ref().unwrap(),
            vec![Change::new(fold.start..fold.start, "á")],
        );
        let preview = doc
            .fold_cache
            .previewed(&doc.folds, doc.version, 1, &applied);
        assert_ne!(preview.header(1), Some(&fold));
        assert_eq!(doc.folds.header(1), Some(&fold));
        assert_eq!(doc.folds.generation, generation);
        assert!(!doc.dirty);
    }

    #[test]
    fn preview_mapping_is_cached_per_composition_generation() {
        let (mut documents, id) = documents(SOURCE, None);
        let doc = documents.get_mut(id).unwrap();
        fold_doc(doc, 1, 3);
        let buffer = doc.buffer.as_ref().unwrap();
        let applied = record(buffer, vec![Change::new(0..0, "\n")]);
        DISPLAY_MAP_BUILDS.set(0);
        let one = doc
            .fold_cache
            .previewed(&doc.folds, doc.version, 1, &applied);
        let same = doc
            .fold_cache
            .previewed(&doc.folds, doc.version, 1, &applied);
        assert!(Rc::ptr_eq(&one, &same));
        assert_eq!(DISPLAY_MAP_BUILDS.get(), 1);
        let two = doc
            .fold_cache
            .previewed(&doc.folds, doc.version, 2, &applied);
        assert!(!Rc::ptr_eq(&one, &two));
        let versioned = doc
            .fold_cache
            .previewed(&doc.folds, doc.version + 1, 2, &applied);
        assert!(!Rc::ptr_eq(&two, &versioned));
        doc.folds.remove(1);
        let changed = doc
            .fold_cache
            .previewed(&doc.folds, doc.version + 1, 2, &applied);
        assert!(!Rc::ptr_eq(&versioned, &changed));
        assert!(changed.is_empty());
    }

    fn apply(doc: &mut Document, changes: Vec<Change>) {
        let tx = Transaction::new(changes, doc.selections.clone(), doc.selections.clone());
        doc.apply(&tx, EditKind::Isolated, Duration::ZERO).unwrap();
    }

    #[test]
    fn apply_maps_folds_through_undo_and_redo() {
        let (mut documents, id) = documents(SOURCE, None);
        let doc = documents.get_mut(id).unwrap();
        fold_doc(doc, 1, 3);
        let original = doc.folds.header(1).unwrap().clone();
        apply(doc, vec![Change::new(0..0, "\n")]);
        assert_eq!(doc.folds.map().hidden, [3..=4]);
        for (action, header) in [(DocumentEdit::Undo, 1), (DocumentEdit::Redo, 2)] {
            FOLD_EDIT_VISITS.set(0);
            DISPLAY_MAP_BUILDS.set(0);
            let records = doc
                .apply(action, EditKind::Isolated, Duration::ZERO)
                .unwrap();
            assert_eq!(records.len(), 1);
            assert_eq!(DISPLAY_MAP_BUILDS.get(), 1);
            assert!(FOLD_EDIT_VISITS.get() <= 2 + records[0].edits.len());
            assert_eq!(
                doc.folds.header(header).unwrap().start,
                original.start + header - 1
            );
        }
    }

    #[test]
    fn grouped_undo_that_rebuilds_then_restores_a_head_inside_another_fold() {
        let source = "a\nx\nhead\nbody\n}\nsecond\ninside\n}\n";
        let (mut documents, id) = documents(source, None);
        let doc = documents.get_mut(id).unwrap();
        fold_doc(doc, 2, 4);
        fold_doc(doc, 5, 7);
        let inside = source.find("inside").unwrap() + "inside".len();
        doc.selections = SelectionSet {
            selections: vec![Selection::caret(inside), Selection::caret(3)],
        };
        let initial = doc.selections.clone();
        for time in [0, 10] {
            let tx = edit_selections(
                doc.buffer.as_ref().unwrap(),
                &doc.selections,
                EditCommand::Backspace,
            )
            .unwrap();
            doc.apply(&tx, EditKind::Typing, Duration::from_millis(time))
                .unwrap();
        }
        assert_eq!(doc.folds.map().hidden, [2..=3, 5..=6]);
        DISPLAY_MAP_BUILDS.set(0);
        let records = doc
            .apply(
                DocumentEdit::Undo,
                EditKind::Isolated,
                Duration::from_millis(20),
            )
            .unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(DISPLAY_MAP_BUILDS.get(), 1);
        assert_eq!(doc.selections, initial);
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), source);
        assert_eq!(doc.folds.map().hidden, [3..=4, 6..=7]);
        assert_eq!(
            doc.folds
                .outer_header(doc.buffer.as_ref().unwrap().byte_to_line(inside)),
            Some(5)
        );
    }

    #[test]
    fn redo_never_resurrects_a_removed_fold() {
        let (mut documents, id) = documents(SOURCE, None);
        let doc = documents.get_mut(id).unwrap();
        fold_doc(doc, 1, 3);
        let start = doc.folds.header(1).unwrap().start;
        apply(doc, vec![Change::new(start..start, "x")]);
        assert!(doc.folds.is_empty());
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert!(doc.folds.is_empty());
        doc.apply(DocumentEdit::Redo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert!(doc.folds.is_empty());
    }

    #[test]
    fn reload_removes_every_fold() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("a.txt");
        std::fs::write(&path, SOURCE).unwrap();
        let mut documents = Documents::default();
        let id = documents.request_open(path.clone(), None).unwrap().id;
        documents.complete_open(id, Ok(tempest_project::open_file(&path).unwrap()));
        fold_doc(documents.get_mut(id).unwrap(), 1, 3);
        fold_doc(documents.get_mut(id).unwrap(), 2, 3);
        std::fs::write(&path, "reloaded\n").unwrap();
        documents
            .complete_reload(id, 0, tempest_project::open_file(&path).unwrap())
            .unwrap();
        let doc = documents.get(id).unwrap();
        assert!(doc.folds.is_empty());
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "reloaded\n");
    }

    #[test]
    fn folding_a_read_only_document_changes_no_text_version_or_history() {
        let (mut documents, id) = documents(SOURCE, Some("read-only".into()));
        let doc = documents.get_mut(id).unwrap();
        let before = (
            doc.version,
            doc.history.version(),
            doc.history.can_undo(),
            doc.history.can_redo(),
            doc.dirty,
        );
        fold_doc(doc, 1, 3);
        assert!(doc.folds.map().is_hidden(2));
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), SOURCE);
        assert_eq!(
            (
                doc.version,
                doc.history.version(),
                doc.history.can_undo(),
                doc.history.can_redo(),
                doc.dirty
            ),
            before
        );
    }
}
