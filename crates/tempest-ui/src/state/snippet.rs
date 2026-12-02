//! Bounded, iterative completion-snippet parsing and mirror expansion.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ops::Range,
};
use tempest_text::{AppliedTransaction, Selection, SelectionSet};

pub const INPUT_LIMIT: usize = 65_536;
const WORK_LIMIT: usize = 65_536;
const DEPTH_LIMIT: usize = 16;

#[cfg(test)]
thread_local! {
    static EXPANSION_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static RANGE_MAP_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PAINT_INDEX_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub index: u32,
    pub ranges: Vec<Range<usize>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    pub text: String,
    pub stops: Vec<Stop>,
}

#[derive(Clone, Copy)]
pub(crate) enum EditOrigin<'a> {
    User,
    // The participant's selection index for each edit. Additional edits have none.
    Accept(&'a [Option<usize>]),
}

/// Local placeholder state; the last stop is always the final caret stop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetSession {
    pub stops: Vec<Vec<Range<usize>>>,
    pub current: usize,
    active_order: Vec<usize>,
    paint_index: PaintIndex,
}
impl SnippetSession {
    pub fn start(stops: Vec<Vec<Range<usize>>>, selections: &SelectionSet) -> Option<Self> {
        if stops.len() <= 1 {
            return None;
        }
        Self::from_stops(stops, selections)
    }

    fn from_stops(stops: Vec<Vec<Range<usize>>>, selections: &SelectionSet) -> Option<Self> {
        let mut session = Self {
            stops,
            current: 0,
            active_order: Vec::new(),
            paint_index: PaintIndex::default(),
        };
        session.order_active_ranges();
        if !session.mirror_complete(selections) {
            return None;
        }
        session.paint_index = PaintIndex::new(&session.stops);
        Some(session)
    }

    fn order_active_ranges(&mut self) {
        let ranges = &self.stops[self.current];
        self.active_order = (0..ranges.len()).collect();
        self.active_order
            .sort_by_key(|&index| (ranges[index].start, ranges[index].end));
    }

    pub(crate) fn active_ranges_in_document_order(&self) -> impl Iterator<Item = &Range<usize>> {
        let ranges = &self.stops[self.current];
        self.active_order.iter().map(|&index| &ranges[index])
    }

    pub fn mirror_complete(&self, selections: &SelectionSet) -> bool {
        if self.active_order.len() != selections.selections.len() {
            return false;
        }
        self.active_ranges_in_document_order()
            .zip(selections.in_document_order())
            .all(|(range, (_, selection))| {
                let selected = selection.range();
                range.start <= selected.start && selected.end <= range.end
            })
    }

    pub fn step(&mut self, backwards: bool) -> SelectionSet {
        self.current = if backwards {
            self.current.saturating_sub(1)
        } else {
            (self.current + 1).min(self.stops.len() - 1)
        };
        self.order_active_ranges();
        let mut selections = SelectionSet {
            selections: self.stops[self.current]
                .iter()
                .map(|range| Selection {
                    anchor: range.start,
                    head: range.end,
                })
                .collect(),
        };
        selections.normalize();
        selections
    }

    pub fn finished(&self) -> bool {
        self.current + 1 == self.stops.len()
    }

    fn edit_owner(&self, edit: &Range<usize>, selections: &SelectionSet) -> Option<usize> {
        let active = &self.stops[self.current];
        // Mirrors of one stop are disjoint. Only a shared edge can have two owners.
        let after = self
            .active_order
            .partition_point(|&index| active[index].start <= edit.start);
        let last = *self.active_order.get(after.checked_sub(1)?)?;
        if edit.end > active[last].end {
            return None;
        }
        if edit.is_empty()
            && let Some(previous) = after.checked_sub(2).map(|index| self.active_order[index])
            && active[previous].end == edit.start
        {
            // The caret's document order assigns an insertion at a shared edge.
            let caret = Selection::caret(edit.start);
            let (primary, secondary) = selections.selections.split_first().unwrap();
            let before = secondary.partition_point(|selection| {
                let range = selection.range();
                (range.start, range.end) < (edit.start, edit.end)
            });
            let rank = if *primary == caret {
                Some(before)
            } else if secondary.get(before) == Some(&caret) {
                let range = primary.range();
                Some(before + usize::from((range.start, range.end) < (edit.start, edit.end)))
            } else {
                None
            };
            if let Some(&owner) = rank.and_then(|rank| self.active_order.get(rank))
                && (owner == last || owner == previous)
            {
                return Some(owner);
            }
            return Some(previous.min(last));
        }
        Some(last)
    }

    pub(crate) fn edited(
        &mut self,
        records: &[AppliedTransaction],
        origin: EditOrigin<'_>,
    ) -> bool {
        for record in records.iter().filter(|record| !record.edits.is_empty()) {
            // Applied edits are sequential. Recover shared pre-edit coordinates
            // so each range can be tested and mapped once against the batch.
            let active = &self.stops[self.current];
            let mut sweep = ActiveRangeSweep::new(active, &self.active_order);
            let mut caret_owners = BTreeMap::new();
            let mut selection_owners = Vec::new();
            if matches!(origin, EditOrigin::Accept(_)) {
                selection_owners.resize(active.len(), 0);
            }
            for (&ordinal, (index, selection)) in self
                .active_order
                .iter()
                .zip(record.selections_before.in_document_order())
            {
                match origin {
                    EditOrigin::Accept(_) => selection_owners[index] = ordinal,
                    EditOrigin::User if selection.is_empty() => {
                        caret_owners.insert(selection.head, ordinal);
                    }
                    EditOrigin::User => {}
                }
            }
            let mut delta = 0isize;
            let mut edits = Vec::with_capacity(record.edits.len());
            for (index, edit) in record.edits.iter().enumerate() {
                let old = edit.old_range.start.checked_add_signed(-delta).unwrap()
                    ..edit.old_range.end.checked_add_signed(-delta).unwrap();
                let new = edit.new_range.clone();
                match origin {
                    EditOrigin::Accept(participants) => {
                        let owner =
                            participants[index].map(|selection| selection_owners[selection]);
                        sweep.accept(&old, &new, owner);
                    }
                    EditOrigin::User => {
                        if !sweep.edit(&old, &new, caret_owners.get(&old.start).copied()) {
                            return false;
                        }
                    }
                }
                delta = new.end as isize - old.end as isize;
                edits.push(MappedEdit {
                    old,
                    right_end: new.end,
                    new,
                });
            }
            let buffer_end = record.before.len_bytes();
            sweep.advance(buffer_end, buffer_end.checked_add_signed(delta).unwrap());
            sweep.finish_cursor_ranges();
            let mapped_active = sweep.mapped;

            // A right-affine point captured by an edit lands at the next
            // edit's start when there is no untouched text between them.
            for index in (0..edits.len() - 1).rev() {
                if edits[index].old.end == edits[index + 1].old.start {
                    edits[index].right_end = edits[index + 1].right_end;
                }
            }

            let current = self.current;
            let last = self.stops.len() - 1;
            let mut removed_before = 0;
            let mut stop = 0;
            self.stops.retain_mut(|ranges| {
                let index = stop;
                stop += 1;
                for (ordinal, range) in ranges.iter_mut().enumerate() {
                    #[cfg(test)]
                    RANGE_MAP_VISITS.with(|count| count.set(count.get() + 1));
                    if index == current {
                        *range = mapped_active[ordinal].clone();
                    } else {
                        if index != last && MappedEdit::intersects(&edits, range) {
                            removed_before += usize::from(index < current);
                            return false;
                        }
                        *range = MappedEdit::map_range(&edits, range, None);
                    }
                }
                true
            });
            self.current -= removed_before;
            self.order_active_ranges();
            self.paint_index = PaintIndex::new(&self.stops);
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn paint_ranges(
        &self,
        bytes: Range<usize>,
        preview: Option<&AppliedTransaction>,
    ) -> VisibleSnippet {
        self.paint_ranges_in_runs([bytes], preview).pop().unwrap()
    }

    pub(crate) fn paint_ranges_in_runs(
        &self,
        runs: impl IntoIterator<Item = Range<usize>>,
        preview: Option<&AppliedTransaction>,
    ) -> Vec<VisibleSnippet> {
        // A composition preview has one provisional edit at the primary caret.
        let projection = preview.and_then(|record| {
            let [edit] = record.edits.as_slice() else {
                return None;
            };
            let owner = self.edit_owner(&edit.old_range, &record.selections_before)?;
            Some((
                MappedEdit {
                    old: edit.old_range.clone(),
                    new: edit.new_range.clone(),
                    right_end: edit.new_range.end,
                },
                owner,
            ))
        });
        let mut removed = HashSet::new();
        if let Some((edit, _)) = &projection {
            self.paint_index.visit(&edit.old, |entry| {
                if entry.stop != self.current
                    && MappedEdit::intersects(std::slice::from_ref(edit), &entry.range)
                {
                    removed.insert(entry.stop);
                }
            });
        }

        runs.into_iter()
            .map(|bytes| {
                let source = projection.as_ref().map_or_else(
                    || bytes.clone(),
                    |(edit, _)| edit.inverse(bytes.start, false)..edit.inverse(bytes.end, true),
                );
                let intersects = |range: &Range<usize>| {
                    range.start < bytes.end
                        && (bytes.start < range.end
                            || range.is_empty() && bytes.start == range.start)
                };
                let mut visible = VisibleSnippet::default();
                self.paint_index.visit(&source, |entry| {
                    if removed.contains(&entry.stop)
                        || (projection.is_none() && !intersects(&entry.range))
                    {
                        return;
                    }
                    #[cfg(test)]
                    RANGE_MAP_VISITS.with(|visits| visits.set(visits.get() + 1));
                    let active = entry.stop == self.current;
                    let range = if let Some((edit, owner)) = &projection {
                        let owned = (active && entry.ordinal == *owner).then_some(edit);
                        MappedEdit::map_range(std::slice::from_ref(edit), &entry.range, owned)
                    } else {
                        entry.range.clone()
                    };
                    if intersects(&range) {
                        if active {
                            visible.active.push(range.clone());
                        }
                        visible.fills.push(range);
                    }
                });
                if projection.is_some() {
                    // Opposite affinities can reorder ranges sharing an endpoint.
                    visible.fills.sort_by_key(|range| (range.start, range.end));
                    visible.active.sort_by_key(|range| (range.start, range.end));
                }
                visible
            })
            .collect()
    }
}

// Visit each original endpoint in document order. Open ranges still contain
// untouched bytes ahead of the cursor. Ending and empty ranges can own an
// insertion at the cursor even after their original endpoints were visited.
// Starts at the cursor and empty ranges share its position until a gap
// fixes their position or an owning edit changes their affinity.
struct ActiveRangeSweep<'a> {
    original: &'a [Range<usize>],
    starts: std::slice::Iter<'a, usize>,
    ends: std::vec::IntoIter<usize>,
    mapped: Vec<Range<usize>>,
    cursor: usize,
    open: BTreeSet<usize>,
    starts_at_cursor: BTreeSet<usize>,
    ending: BTreeSet<usize>,
    empty: BTreeSet<usize>,
}

impl<'a> ActiveRangeSweep<'a> {
    fn new(original: &'a [Range<usize>], order: &'a [usize]) -> Self {
        let mut ends: Vec<_> = order
            .iter()
            .copied()
            .filter(|&ordinal| !original[ordinal].is_empty())
            .collect();
        ends.sort_unstable_by_key(|&ordinal| original[ordinal].end);
        Self {
            original,
            starts: order.iter(),
            ends: ends.into_iter(),
            mapped: vec![0..0; original.len()],
            cursor: 0,
            open: BTreeSet::new(),
            starts_at_cursor: BTreeSet::new(),
            ending: BTreeSet::new(),
            empty: BTreeSet::new(),
        }
    }

    fn finish_cursor_ranges(&mut self) {
        self.finish_starts();
        for ordinal in std::mem::take(&mut self.empty) {
            self.mapped[ordinal] = self.cursor..self.cursor;
        }
    }

    fn finish_starts(&mut self) {
        for ordinal in std::mem::take(&mut self.starts_at_cursor) {
            self.mapped[ordinal].start = self.cursor;
        }
    }

    fn advance(&mut self, old: usize, new: usize) {
        if new > self.cursor {
            self.finish_cursor_ranges();
            self.ending.clear();
            self.cursor = new;
        }
        // The gap before this edit contains only untouched bytes.
        let map = |byte| new - (old - byte);
        self.open_through(old, |_, range| map(range.start));
        self.close_through(old, |_, byte| map(byte));
    }

    fn open_through(&mut self, through: usize, map: impl Fn(usize, &Range<usize>) -> usize) {
        while let Some(&ordinal) = self.starts.as_slice().first() {
            let range = &self.original[ordinal];
            if range.start > through {
                break;
            }
            self.starts.next();
            let start = map(ordinal, range);
            if range.is_empty() {
                self.mapped[ordinal] = start..start;
                if start == self.cursor {
                    self.empty.insert(ordinal);
                }
            } else {
                self.open.insert(ordinal);
                if start == self.cursor {
                    self.starts_at_cursor.insert(ordinal);
                } else {
                    self.mapped[ordinal].start = start;
                }
            }
        }
    }

    fn close_through(&mut self, through: usize, map: impl Fn(usize, usize) -> usize) {
        while let Some(&ordinal) = self.ends.as_slice().first() {
            let old_end = self.original[ordinal].end;
            if old_end > through {
                break;
            }
            self.ends.next();
            self.open.remove(&ordinal);
            let end = map(ordinal, old_end);
            self.mapped[ordinal].end = end;
            if end == self.cursor {
                if self.starts_at_cursor.remove(&ordinal) {
                    self.empty.insert(ordinal);
                } else {
                    self.ending.insert(ordinal);
                }
            }
        }
    }

    fn edit(&mut self, old: &Range<usize>, new: &Range<usize>, caret_owner: Option<usize>) -> bool {
        self.advance(old.start, new.start);
        let owner = if old.is_empty() {
            caret_owner
                .filter(|&i| {
                    self.open.contains(&i) || self.ending.contains(&i) || self.empty.contains(&i)
                })
                .or_else(|| {
                    // Without a paired caret, the first containing range in
                    // snippet order owns the insertion.
                    [self.open.first(), self.ending.first(), self.empty.first()]
                        .into_iter()
                        .flatten()
                        .copied()
                        .min()
                })
        } else {
            // These endpoints are consumed by this edit. A range ending
            // inside the edit cannot own it, even when it was open at the start.
            for &ordinal in self
                .ends
                .as_slice()
                .iter()
                .take_while(|&&i| self.original[i].end < old.end)
            {
                self.open.remove(&ordinal);
            }
            self.open.first().copied()
        };
        let Some(owner) = owner else {
            return false;
        };

        if new.end > new.start {
            if self.starts_at_cursor.remove(&owner) {
                self.mapped[owner].start = new.start;
            }
            let owns_ending = self.ending.contains(&owner);
            self.ending.clear();
            if self.empty.remove(&owner) {
                self.mapped[owner] = new.clone();
                self.ending.insert(owner);
            } else if owns_ending {
                self.mapped[owner].end = new.end;
                self.ending.insert(owner);
            }
        }
        self.cursor = new.end;
        if !old.is_empty() {
            self.open_through(old.end, |_, _| new.end);
            self.close_through(
                old.end,
                |ordinal, _| {
                    if ordinal == owner { new.end } else { new.start }
                },
            );
        }
        true
    }

    fn accept(&mut self, old: &Range<usize>, new: &Range<usize>, owner: Option<usize>) {
        self.advance(old.start, new.start);
        let inserts_text = new.start < new.end;
        if inserts_text {
            if !old.is_empty() {
                // Every nonempty range starting here overlaps the replacement.
                self.finish_starts();
            } else if let Some(owner) = owner
                && self.starts_at_cursor.remove(&owner)
            {
                self.mapped[owner].start = new.start;
            }
            let owns_ending = owner.filter(|ordinal| self.ending.contains(ordinal));
            self.ending.clear();
            if let Some(owner) = owns_ending {
                self.mapped[owner].end = new.end;
                self.ending.insert(owner);
            }
        }
        self.cursor = new.end;
        if !old.is_empty() {
            self.open_through(old.end, |ordinal, range| {
                if !range.is_empty() && (range.start < old.end || owner == Some(ordinal)) {
                    new.start
                } else {
                    new.end
                }
            });
            self.close_through(old.end, |_, _| new.end);
        }
        if inserts_text
            && let Some(owner) = owner
            && self.empty.remove(&owner)
        {
            self.mapped[owner] = new.clone();
            self.ending.insert(owner);
        }
    }
}

struct MappedEdit {
    // The spans use stable coordinates before and after the batch.
    old: Range<usize>,
    new: Range<usize>,
    right_end: usize,
}
impl MappedEdit {
    fn intersects(edits: &[Self], range: &Range<usize>) -> bool {
        let first = edits.partition_point(|edit| edit.old.end <= range.start);
        edits.get(first).is_some_and(|edit| {
            edit.old.start < range.end || (range.is_empty() && edit.old.start == range.start)
        })
    }

    fn map_point(edits: &[Self], byte: usize, right: bool) -> usize {
        let before = edits
            .partition_point(|edit| edit.old.start < byte || (right && edit.old.start == byte));
        before.checked_sub(1).map_or(byte, |index| {
            let edit = &edits[index];
            if byte > edit.old.end {
                edit.new.end + (byte - edit.old.end)
            } else if right {
                edit.right_end
            } else {
                edit.new.start
            }
        })
    }

    fn map_range(edits: &[Self], range: &Range<usize>, owned: Option<&Self>) -> Range<usize> {
        let start = owned
            .filter(|edit| edit.old.start == range.start)
            .map_or_else(
                || Self::map_point(edits, range.start, true),
                |edit| edit.new.start,
            );
        let end = owned.filter(|edit| edit.old.end == range.end).map_or_else(
            || Self::map_point(edits, range.end, range.is_empty()),
            |edit| edit.new.end,
        );
        start..end
    }

    fn inverse(&self, byte: usize, right: bool) -> usize {
        if byte < self.new.start {
            byte
        } else if byte <= self.new.end {
            if right { self.old.end } else { self.old.start }
        } else {
            self.old.end + (byte - self.new.end)
        }
    }
}

#[derive(Default)]
pub(crate) struct VisibleSnippet {
    pub(crate) fills: Vec<Range<usize>>,
    pub(crate) active: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PaintEntry {
    range: Range<usize>,
    stop: usize,
    ordinal: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct PaintIndex {
    entries: Vec<PaintEntry>,
    max_end: Vec<usize>,
}
impl PaintIndex {
    fn new(stops: &[Vec<Range<usize>>]) -> Self {
        let mut entries: Vec<_> = stops[..stops.len() - 1]
            .iter()
            .enumerate()
            .flat_map(|(stop, ranges)| {
                ranges
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(move |(ordinal, range)| PaintEntry {
                        range,
                        stop,
                        ordinal,
                    })
            })
            .collect();
        entries.sort_by_key(|entry| (entry.range.start, entry.range.end));
        let size = entries.len().next_power_of_two();
        let mut max_end = vec![0; size * 2];
        for (offset, entry) in entries.iter().enumerate() {
            max_end[size + offset] = entry.range.end;
        }
        // A stop can span nested stops and many rows. Index the maximum end
        // of each subtree so a long range does not hide the offscreen cutoff.
        for node in (1..size).rev() {
            max_end[node] = max_end[node * 2].max(max_end[node * 2 + 1]);
        }
        Self { entries, max_end }
    }

    fn visit(&self, bytes: &Range<usize>, mut visit: impl FnMut(&PaintEntry)) {
        let last = self
            .entries
            .partition_point(|entry| entry.range.start <= bytes.end);
        if last == 0 {
            return;
        }
        let mut pending = vec![(1, 0, self.max_end.len() / 2)];
        while let Some((node, first, end)) = pending.pop() {
            #[cfg(test)]
            PAINT_INDEX_VISITS.with(|count| count.set(count.get() + 1));
            if first >= last || self.max_end[node] < bytes.start {
                continue;
            }
            if end - first == 1 {
                visit(&self.entries[first]);
            } else {
                let middle = (first + end) / 2;
                pending.push((node * 2 + 1, middle, end));
                pending.push((node * 2, first, middle));
            }
        }
    }
}
enum Node {
    Text(String),
    Stop(u32, Option<Vec<usize>>),
    Variable(Vec<usize>),
}
struct Frame {
    index: Option<u32>,
    children: Vec<usize>,
}
fn add(nodes: &mut Vec<Node>, frames: &mut [Frame], node: Node) {
    let id = nodes.len();
    nodes.push(node);
    frames.last_mut().unwrap().children.push(id);
}
fn choice(input: &str, at: &mut usize) -> Option<String> {
    let mut first = String::new();
    let mut keeping = true;
    while *at < input.len() {
        let ch = input[*at..].chars().next()?;
        *at += ch.len_utf8();
        match ch {
            '\\' => {
                let escaped = input[*at..].chars().next()?;
                if matches!(escaped, ',' | '|' | '\\' | '$' | '}') {
                    *at += escaped.len_utf8();
                    if keeping {
                        first.push(escaped);
                    }
                } else if keeping {
                    first.push('\\');
                }
            }
            ',' => keeping = false,
            '|' if input[*at..].starts_with('}') => {
                *at += 1;
                return Some(first);
            }
            '|' => return None,
            _ if keeping => first.push(ch),
            _ => (),
        }
    }
    None
}
fn syntax(input: &str) -> Option<(Vec<Node>, Vec<usize>)> {
    let mut nodes = Vec::new();
    let mut frames = vec![Frame {
        index: None,
        children: Vec::new(),
    }];
    let mut at = 0;
    while at < input.len() {
        let ch = input[at..].chars().next()?;
        at += ch.len_utf8();
        match ch {
            '\\' => {
                let escaped = input[at..].chars().next();
                if escaped.is_some_and(|ch| matches!(ch, '$' | '}' | '\\')) {
                    let escaped = escaped.unwrap();
                    at += escaped.len_utf8();
                    add(&mut nodes, &mut frames, Node::Text(escaped.to_string()));
                } else {
                    add(&mut nodes, &mut frames, Node::Text("\\".into()));
                }
            }
            '}' if frames.len() > 1 => {
                let frame = frames.pop()?;
                let node = match frame.index {
                    Some(index) => Node::Stop(index, Some(frame.children)),
                    None => Node::Variable(frame.children),
                };
                add(&mut nodes, &mut frames, node);
            }
            '$' => {
                let braced = input[at..].starts_with('{');
                if braced {
                    at += 1;
                }
                let start = at;
                let numeric = input[at..].starts_with(|ch: char| ch.is_ascii_digit());
                if numeric {
                    while at < input.len() && input.as_bytes()[at].is_ascii_digit() {
                        at += 1;
                    }
                } else if input[at..].starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_')
                {
                    while at < input.len()
                        && (input.as_bytes()[at].is_ascii_alphanumeric()
                            || input.as_bytes()[at] == b'_')
                    {
                        at += 1;
                    }
                } else if braced {
                    return None;
                } else {
                    add(&mut nodes, &mut frames, Node::Text("$".into()));
                    continue;
                }
                let index = if numeric {
                    Some(input[start..at].parse::<u32>().ok()?)
                } else {
                    None
                };
                if !braced {
                    let node = index.map_or_else(
                        || Node::Variable(Vec::new()),
                        |index| Node::Stop(index, None),
                    );
                    add(&mut nodes, &mut frames, node);
                    continue;
                }
                match input.as_bytes().get(at).copied()? {
                    b'}' => {
                        at += 1;
                        let node = index.map_or_else(
                            || Node::Variable(Vec::new()),
                            |index| Node::Stop(index, None),
                        );
                        add(&mut nodes, &mut frames, node);
                    }
                    b':' => {
                        at += 1;
                        if frames.len() > DEPTH_LIMIT {
                            return None;
                        }
                        frames.push(Frame {
                            index,
                            children: Vec::new(),
                        });
                    }
                    b'|' if index.is_some() => {
                        at += 1;
                        let text = choice(input, &mut at)?;
                        let child = nodes.len();
                        nodes.push(Node::Text(text));
                        add(
                            &mut nodes,
                            &mut frames,
                            Node::Stop(index.unwrap(), Some(vec![child])),
                        );
                    }
                    _ => return None,
                }
            }
            _ => {
                let start = at - ch.len_utf8();
                while at < input.len() && !matches!(input.as_bytes()[at], b'$' | b'\\' | b'}') {
                    at += input[at..].chars().next()?.len_utf8();
                }
                add(&mut nodes, &mut frames, Node::Text(input[start..at].into()));
            }
        }
    }
    (frames.len() == 1).then(|| (nodes, frames.pop().unwrap().children))
}
enum Task {
    Visit(usize, bool),
    Finish(u32, usize, bool),
}
fn expand(nodes: &[Node], roots: &[usize]) -> Option<Snippet> {
    let mut defaults = HashMap::new();
    let mut pending: Vec<_> = roots.iter().rev().copied().collect();
    while let Some(id) = pending.pop() {
        match &nodes[id] {
            Node::Stop(index, Some(children)) if !defaults.contains_key(index) => {
                defaults.insert(*index, id);
                pending.extend(children.iter().rev().copied());
            }
            Node::Variable(children) => pending.extend(children.iter().rev().copied()),
            _ => (),
        }
    }
    let mut text = String::new();
    let mut stops: BTreeMap<u32, Vec<Range<usize>>> = BTreeMap::new();
    let mut active = HashSet::new();
    let mut pending: Vec<_> = roots
        .iter()
        .rev()
        .map(|id| Task::Visit(*id, true))
        .collect();
    let mut steps = 0;
    while let Some(task) = pending.pop() {
        steps += 1;
        #[cfg(test)]
        EXPANSION_STEPS.with(|count| count.set(count.get() + 1));
        if steps > WORK_LIMIT {
            return None;
        }
        match task {
            Task::Visit(id, record) => match &nodes[id] {
                Node::Text(value) => {
                    if value.len() > INPUT_LIMIT - text.len() {
                        return None;
                    }
                    text.push_str(value);
                }
                Node::Variable(children) => {
                    pending.extend(children.iter().rev().map(|id| Task::Visit(*id, record)))
                }
                Node::Stop(index, _) => {
                    if !active.insert(*index) {
                        return None;
                    }
                    pending.push(Task::Finish(*index, text.len(), record));
                    if let Some(&default) = defaults.get(index)
                        && let Node::Stop(_, Some(children)) = &nodes[default]
                    {
                        let nested = record && default == id;
                        pending.extend(children.iter().rev().map(|id| Task::Visit(*id, nested)));
                    }
                }
            },
            Task::Finish(index, start, record) => {
                active.remove(&index);
                if record {
                    let start = if index == 0 { text.len() } else { start };
                    stops.entry(index).or_default().push(start..text.len());
                }
            }
        }
    }
    let final_stop = stops
        .remove(&0)
        .unwrap_or_else(|| vec![text.len()..text.len()]);
    let mut stops: Vec<_> = stops
        .into_iter()
        .map(|(index, ranges)| Stop { index, ranges })
        .collect();
    stops.push(Stop {
        index: 0,
        ranges: final_stop,
    });
    Some(Snippet { text, stops })
}
pub fn parse(input: &str) -> Snippet {
    if input.len() <= INPUT_LIMIT
        && let Some((nodes, roots)) = syntax(input)
        && let Some(snippet) = expand(&nodes, &roots)
    {
        return snippet;
    }
    Snippet {
        text: input.into(),
        stops: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_text::{Buffer, Change, Transaction};

    // Reference mapper from before batching. Keep the sequential coordinates
    // and affinity decisions independent of the production sweep.
    fn map_per_edit(
        session: &mut SnippetSession,
        record: &AppliedTransaction,
        origin: EditOrigin<'_>,
    ) -> bool {
        let mut active_order: Vec<_> = session.stops[session.current].iter().enumerate().collect();
        active_order.sort_by_key(|(_, range)| (range.start, range.end));
        let mut selection_owners = vec![0; active_order.len()];
        // A caret at a shared edge belongs to the mirror paired with it in
        // document order. Subsequent edits still refer back to that caret.
        let caret_owners: Vec<_> = active_order
            .into_iter()
            .zip(record.selections_before.in_document_order())
            .filter_map(|((ordinal, _), (index, selection))| {
                selection_owners[index] = ordinal;
                selection.is_empty().then_some((selection.head, ordinal))
            })
            .collect();
        let mut shift = 0isize;
        for (edit_index, edit) in record.edits.iter().enumerate() {
            let old = &edit.old_range;
            let contains = |range: &Range<usize>| range.start <= old.start && old.end <= range.end;
            let active = &session.stops[session.current];
            let caret_owner = old
                .is_empty()
                .then(|| {
                    let byte = old.start.checked_add_signed(-shift).unwrap();
                    caret_owners
                        .binary_search_by_key(&byte, |&(caret, _)| caret)
                        .ok()
                        .map(|index| caret_owners[index].1)
                })
                .flatten()
                .filter(|&index| contains(&active[index]));
            let owner = match origin {
                EditOrigin::Accept(participants) => {
                    participants[edit_index].map(|index| selection_owners[index])
                }
                EditOrigin::User => {
                    let owner = caret_owner.or_else(|| active.iter().position(contains));
                    if owner.is_none() {
                        return false;
                    }
                    owner
                }
            };
            let delta = edit.new_range.len() as isize - old.len() as isize;
            shift += delta;
            let current = session.current;
            let last = session.stops.len() - 1;
            let mut removed_before = 0;
            let mut index = 0;
            session.stops.retain_mut(|ranges| {
                let active = index == current;
                let final_stop = index == last;
                index += 1;
                let intersects = |range: &Range<usize>| {
                    if old.is_empty() {
                        range.start < old.start && old.start < range.end
                    } else {
                        old.start < range.end && range.start < old.end
                            || (range.is_empty()
                                && old.start <= range.start
                                && range.start < old.end)
                    }
                };
                if !active && !final_stop && ranges.iter().any(intersects) {
                    removed_before += usize::from(index - 1 < current);
                    return false;
                }
                let map = |byte: usize, right: bool| {
                    if byte < old.start || (byte == old.start && !right) {
                        byte
                    } else if byte > old.end || (byte == old.end && right) {
                        byte.checked_add_signed(delta).unwrap()
                    } else {
                        edit.new_range.start + if right { edit.new_range.len() } else { 0 }
                    }
                };
                for (range_index, range) in ranges.iter_mut().enumerate() {
                    let owns_edit = active && owner == Some(range_index);
                    let empty = Range::is_empty(range);
                    if active && matches!(origin, EditOrigin::Accept(_)) && owns_edit {
                        range.start = map(range.start, true).min(edit.new_range.start);
                        range.end = map(range.end, false).max(edit.new_range.end);
                    } else {
                        let widens = owns_edit
                            || active
                                && matches!(origin, EditOrigin::Accept(_))
                                && !empty
                                && intersects(range);
                        range.start = map(range.start, !widens);
                        range.end = map(range.end, widens || empty);
                    }
                }
                true
            });
            session.current -= removed_before;
        }
        true
    }

    fn seeded_choice(seed: &mut u64, max: usize) -> usize {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((*seed >> 32) as usize) % max
    }

    fn seeded_dense_edits(seed: &mut u64, range: &Range<usize>) -> Vec<Change> {
        let mut edits = Vec::new();
        let mut start = range.start;
        while start < range.end {
            if seeded_choice(seed, 2) == 0 {
                edits.push(Change::new(start..start, "z"));
            }
            let end = start + 1 + seeded_choice(seed, range.end - start);
            match seeded_choice(seed, 4) {
                0 => {}
                1 => edits.push(Change::new(start..end, "")),
                length => edits.push(Change::new(start..end, &"xxx"[..length])),
            }
            start = end;
        }
        for _ in 0..seeded_choice(seed, 3) {
            edits.push(Change::new(start..start, "y"));
        }
        edits
    }

    fn seeded_accept_edits(
        seed: &mut u64,
        end: usize,
        selections: &SelectionSet,
    ) -> (Vec<Change>, Vec<Option<usize>>) {
        use crate::state::lsp::edits_conflict;

        let mut changes: Vec<Change> = Vec::new();
        let mut participants = Vec::new();
        let mut used = vec![false; selections.selections.len()];
        for edit in seeded_dense_edits(seed, &(0..end)) {
            if changes
                .last()
                .is_some_and(|previous| edits_conflict(&previous.range, &edit.range))
            {
                continue;
            }
            let participant = selections
                .selections
                .iter()
                .enumerate()
                .find_map(|(index, s)| {
                    (!used[index]
                        && edit.range.start <= s.head
                        && s.head <= edit.range.end
                        && seeded_choice(seed, 2) == 0)
                        .then_some(index)
                });
            if let Some(index) = participant {
                used[index] = true;
            }
            changes.push(edit);
            participants.push(participant);
        }
        (changes, participants)
    }

    #[test]
    fn batched_snippet_mapping_matches_the_sequential_mapper() {
        let mut seed = 0x6137_AA12_E29B_075C;
        let mut mismatches = 0;
        let mut status_mismatches = 0;
        let mut first = None;
        let mut first_validity = None;
        for case in 0..200_000 {
            let accept = case >= 100_000;
            // Preserve the original seeded corpus before adding denser edits.
            let dense = case >= 25_000;
            let mut s = 0;
            let active: Vec<_> = (0..1 + seeded_choice(&mut seed, 6))
                .map(|_| {
                    s += seeded_choice(&mut seed, 3);
                    let start = s;
                    s += 1 + seeded_choice(&mut seed, 5);
                    start..s
                })
                .collect();
            let mut selected = SelectionSet {
                selections: active
                    .iter()
                    .map(|r| match (dense, case % 3) {
                        (true, 1) => Selection::caret(r.start),
                        (true, 2) => Selection::caret(r.end),
                        _ => Selection {
                            anchor: r.start,
                            head: r.end,
                        },
                    })
                    .collect(),
            };
            let primary = seeded_choice(&mut seed, active.len());
            let selection = selected.selections.remove(primary);
            selected.selections.insert(0, selection);
            let other = (0..3)
                .map(|_| {
                    let start = seeded_choice(&mut seed, s + 1);
                    let end = start + seeded_choice(&mut seed, s - start + 1);
                    vec![start..end]
                })
                .collect::<Vec<_>>();
            let final_byte = seeded_choice(&mut seed, s + 1);
            let mut stored = active.clone();
            if case >= 90_000 {
                // A previous transaction can leave overlapping active ranges
                // that still have one selection per range.
                for range in &mut stored {
                    range.end += seeded_choice(&mut seed, (s - range.end).min(3) + 1);
                }
            }
            if accept && case % 3 != 0 {
                for (range, (_, selection)) in stored.iter_mut().zip(selected.in_document_order()) {
                    if seeded_choice(&mut seed, 4) == 0 {
                        *range = selection.range();
                    }
                }
            }
            if dense {
                let primary = stored.remove(primary);
                stored.insert(0, primary);
            }
            let mut stops = vec![stored];
            stops.extend(other);
            stops.push(vec![final_byte..final_byte]);
            let original = SnippetSession::start(stops, &selected).unwrap();
            let (changes, participants) = if accept {
                seeded_accept_edits(&mut seed, s, &selected)
            } else {
                let changes = active
                    .iter()
                    .flat_map(|r| {
                        if dense {
                            return seeded_dense_edits(&mut seed, r);
                        }
                        let start = r.start + seeded_choice(&mut seed, r.len() + 1);
                        let end = start + seeded_choice(&mut seed, r.end - start + 1);
                        let n = seeded_choice(&mut seed, 4);
                        let mut edits = vec![Change::new(start..end, "xxx"[..n].to_string())];
                        if seeded_choice(&mut seed, 5) == 0 {
                            let point = end + seeded_choice(&mut seed, r.end - end + 1);
                            edits.push(Change::new(point..point, "z"));
                        }
                        edits
                    })
                    .collect();
                (changes, Vec::new())
            };
            let mut buffer = Buffer::new(&"a".repeat(s));
            let record =
                Transaction::new(changes.clone(), selected.clone(), SelectionSet::caret(0))
                    .apply(&mut buffer, &mut selected)
                    .unwrap();
            let mut old = original.clone();
            let mut new = original.clone();
            let origin = if accept {
                EditOrigin::Accept(&participants)
            } else {
                EditOrigin::User
            };
            let a = map_per_edit(&mut old, &record, origin);
            let b = new.edited(&[record], origin);
            if a != b {
                status_mismatches += 1;
                first_validity.get_or_insert_with(|| {
                    format!(
                        "case={case} initial={:?} changes={changes:?} participants={participants:?} old={a}/{:?} new={b}/{:?}",
                        original.stops, old.stops, new.stops
                    )
                });
            }
            if a && b && (old.current != new.current || old.stops != new.stops) {
                mismatches += 1;
                first.get_or_insert_with(|| {
                    format!(
                        "case={case} initial={:?} changes={changes:?} participants={participants:?} old={:?} new={:?}",
                        original.stops, old.stops, new.stops
                    )
                });
            }
        }
        eprintln!(
            "100,000 user and 100,000 accept batches: {mismatches} range differences, {status_mismatches} success/refusal differences"
        );
        eprintln!("first range difference: {first:?}");
        eprintln!("first validity difference: {first_validity:?}");
        assert_eq!((mismatches, status_mismatches), (0, 0));
    }

    #[test]
    fn overlapping_mapped_edges_keep_the_first_owner() {
        let mut buffer = Buffer::new("abc");
        let mut selections = SelectionSet {
            selections: vec![
                Selection { anchor: 0, head: 1 },
                Selection { anchor: 1, head: 3 },
            ],
        };
        let mut session =
            SnippetSession::start(vec![vec![0..1, 1..3], vec![3..3]], &selections).unwrap();
        let record = Transaction::new(
            vec![
                Change::new(0..1, ""),
                Change::new(1..2, "x"),
                Change::new(2..2, "y"),
                Change::new(2..3, ""),
                Change::new(3..3, "z"),
            ],
            selections.clone(),
            SelectionSet {
                selections: vec![Selection::caret(3), Selection::caret(0)],
            },
        )
        .apply(&mut buffer, &mut selections)
        .unwrap();
        assert!(session.edited(&[record], EditOrigin::User));
        assert_eq!(session.stops, [vec![1..3, 0..2], vec![3..3]]);
        assert!(session.mirror_complete(&selections));

        let record = Transaction::new(
            vec![Change::new(1..2, "ww")],
            selections.clone(),
            SelectionSet::caret(0),
        )
        .apply(&mut buffer, &mut selections)
        .unwrap();
        assert!(session.edited(&[record], EditOrigin::User));
        assert_eq!(session.stops, [vec![1..4, 0..1], vec![4..4]]);
    }

    fn many_caret_session(participants: usize) -> (Buffer, SelectionSet, SnippetSession) {
        let text = Buffer::new(&"x y\n".repeat(participants));
        let ranges = |start, end| {
            (0..participants)
                .map(|i| i * 4 + start..i * 4 + end)
                .collect::<Vec<_>>()
        };
        let stops = vec![ranges(0, 1), ranges(2, 3), ranges(3, 3)];
        let selections = SelectionSet {
            selections: stops[0]
                .iter()
                .map(|range| Selection {
                    anchor: range.start,
                    head: range.end,
                })
                .collect(),
        };
        let session = SnippetSession::start(stops, &selections).unwrap();
        (text, selections, session)
    }

    #[test]
    fn editing_many_carets_maps_each_placeholder_range_once() {
        for participants in [1000, 100, 10, 1] {
            let (mut buffer, mut selections, mut session) = many_caret_session(participants);
            let changes = selections
                .selections
                .iter()
                .map(|selection| Change::new(selection.range(), "yy"))
                .collect();
            let after = SelectionSet {
                selections: (0..participants)
                    .map(|i| Selection::caret(i * 5 + 2))
                    .collect(),
            };
            let record = Transaction::new(changes, selections.clone(), after)
                .apply(&mut buffer, &mut selections)
                .unwrap();
            RANGE_MAP_VISITS.with(|count| count.set(0));
            assert!(session.edited(&[record], EditOrigin::User));
            let visits = RANGE_MAP_VISITS.with(|count| count.get());
            eprintln!("carets={participants}, range visits={visits}");
            assert_eq!(visits, 3 * participants);
            assert!(session.mirror_complete(&selections));
            assert_eq!(
                session.stops[1][participants - 1],
                (participants - 1) * 5 + 3..(participants - 1) * 5 + 4
            );
        }
    }

    #[test]
    fn snippet_paint_skips_offscreen_ranges_and_maps_the_visible_preview() {
        let (mut buffer, mut selections, session) = many_caret_session(1000);
        let preview = Transaction::new(
            vec![Change::new(0..1, "abc")],
            selections.clone(),
            SelectionSet::caret(3),
        )
        .apply(&mut buffer, &mut selections)
        .unwrap();
        PAINT_INDEX_VISITS.with(|count| count.set(0));
        let visible = session.paint_ranges(2502..2506, Some(&preview));
        assert_eq!(visible.fills, vec![2502..2503, 2504..2505]);
        assert_eq!(visible.active, vec![2502..2503]);
        let visits = PAINT_INDEX_VISITS.with(|count| count.get());
        eprintln!("{visits} index nodes visited for two visible ranges");
        assert!(visits < 100, "visited {visits} index nodes");
    }

    #[test]
    fn snippet_paint_includes_placeholders_that_start_above_the_viewport() {
        let stops = vec![
            vec![2..20],
            vec![5..12],
            vec![13..14],
            vec![14..18],
            vec![21..22],
            vec![15..15],
        ];
        let session = SnippetSession::start(stops, &SelectionSet::caret(3)).unwrap();

        let visible = session.paint_ranges(10..16, None);

        assert_eq!(visible.fills, [2..20, 5..12, 13..14, 14..18]);
        assert_eq!(visible.active, [2..20]);
    }

    #[test]
    fn large_mirrors_stop_before_expanding_past_the_output_limit() {
        let input = format!("${{1:{}}}$1$1", "x".repeat(30_000));
        EXPANSION_STEPS.with(|count| count.set(0));
        let result = parse(&input);
        let steps = EXPANSION_STEPS.with(|count| count.get());
        eprintln!(
            "expansion steps={steps}, output bytes={}",
            result.text.len()
        );
        assert_eq!(
            steps, 8,
            "expansion must stop before finishing the third mirror"
        );
        assert_eq!(result.text, input, "the whole input stays literal");
        assert!(result.stops.is_empty());
    }
    #[test]
    fn empty_defaults_stop_at_the_expansion_work_limit() {
        for (end, expected_steps) in [(8, 1_004), (12, 16_356), (16, WORK_LIMIT + 1)] {
            let input = (1..end)
                .map(|i| format!("${{{i}:${}${}}}", i + 1, i + 1))
                .collect::<String>()
                + &format!("${{{end}:}}");
            EXPANSION_STEPS.with(|count| count.set(0));
            let result = parse(&input);
            let steps = EXPANSION_STEPS.with(|count| count.get());
            eprintln!("last default={end}, expansion steps={steps}");
            assert_eq!(
                steps, expected_steps,
                "expansion must stop at the work limit"
            );
            if end == 16 {
                assert_eq!(
                    result,
                    Snippet {
                        text: input,
                        stops: vec![]
                    }
                );
            } else {
                assert_eq!(result.text, "");
                assert!(!result.stops.is_empty());
            }
        }
    }
    #[test]
    fn amplified_defaults_over_the_output_limit_are_literal_text() {
        let input = (1..20)
            .map(|i| format!("${{{i}:${}${}}}", i + 1, i + 1))
            .collect::<String>()
            + "${20:x}";
        let result = parse(&input);
        assert_eq!(
            result.text.len(),
            input.len(),
            "the whole input stays literal"
        );
        assert_eq!(
            result,
            Snippet {
                text: input,
                stops: vec![]
            }
        );
        let input = format!("${{1:{}}}$1", "ế".repeat(INPUT_LIMIT / 6));
        assert_eq!(parse(&input).text.len(), INPUT_LIMIT - INPUT_LIMIT % 6);
    }
    #[test]
    fn tab_stops_and_placeholders_are_parsed() {
        let result = parse("f(${2:arg}, $1, ${3})$0");
        assert_eq!(result.text, "f(arg, , )");
        assert_eq!(
            result.stops,
            vec![
                Stop {
                    index: 1,
                    ranges: vec![7..7]
                },
                Stop {
                    index: 2,
                    ranges: vec![2..5]
                },
                Stop {
                    index: 3,
                    ranges: vec![9..9]
                },
                Stop {
                    index: 0,
                    ranges: vec![10..10]
                }
            ]
        );
    }
    #[test]
    fn zero_is_last_and_added_when_absent() {
        for input in ["$0${1:a}", "${1:a}"] {
            let result = parse(input);
            assert_eq!(
                result.stops.iter().map(|s| s.index).collect::<Vec<_>>(),
                [1, 0]
            );
            assert!(result.stops[1].ranges.iter().all(Range::is_empty));
        }
        assert_eq!(parse("abc").stops[0].ranges, vec![3..3]);
    }
    #[test]
    fn a_choice_becomes_its_first_option() {
        let result = parse(r"${1|a\,b\|c,d|}");
        assert_eq!(result.text, "a,b|c");
        assert_eq!(result.stops[0].ranges, vec![0..5]);
    }
    #[test]
    fn variables_become_their_default_or_nothing() {
        let result = parse("$NAME:${NAME}:${NAME:default}");
        assert_eq!(result.text, "::default");
        assert_eq!(result.stops.len(), 1);
    }
    #[test]
    fn a_variable_default_may_hold_a_stop() {
        let result = parse("${NAME:${1:value}}");
        assert_eq!(result.text, "value");
        assert_eq!(result.stops[0].ranges, vec![0..5]);
    }
    #[test]
    fn escapes_are_literal() {
        assert_eq!(parse(r"\$1 \} \\").text, "$1 } \\");
    }
    #[test]
    fn a_transformation_makes_the_input_literal() {
        let input = "${1/a/b/}";
        assert_eq!(
            parse(input),
            Snippet {
                text: input.into(),
                stops: vec![]
            }
        );
    }
    #[test]
    fn a_repeated_index_expands_every_mirror_to_its_default() {
        let result = parse("${1:name} = $1");
        assert_eq!(result.text, "name = name");
        assert_eq!(result.stops[0].ranges, vec![0..4, 7..11]);
    }
    #[test]
    fn a_forward_reference_takes_the_later_default() {
        let result = parse("$1 = ${1:name}");
        assert_eq!(result.text, "name = name");
        assert_eq!(result.stops[0].ranges, vec![0..4, 7..11]);
    }
    #[test]
    fn a_conflicting_later_default_is_ignored_with_its_nested_stops() {
        let result = parse("${1:a${2:b}} $1 ${1:wrong${3:dropped}}");
        assert_eq!(result.text, "ab ab ab");
        assert_eq!(
            result.stops.iter().map(|s| s.index).collect::<Vec<_>>(),
            [1, 2, 0]
        );
        assert_eq!(result.stops[1].ranges, vec![1..2]);
        assert_eq!(result.stops[0].ranges, vec![0..2, 3..5, 6..8]);
    }
    #[test]
    fn nested_placeholders_give_an_inner_range_inside_the_outer() {
        let result = parse("${1:outer ${2:inner}}");
        assert_eq!(result.text, "outer inner");
        assert_eq!(result.stops[0].ranges, vec![0..11]);
        assert_eq!(result.stops[1].ranges, vec![6..11]);
    }
    #[test]
    fn an_unclosed_placeholder_is_literal_text() {
        let result = parse("${1:unfinished");
        assert_eq!(result.text, "${1:unfinished");
        assert!(result.stops.is_empty());
    }
    #[test]
    fn seventeen_levels_of_nesting_are_literal_text() {
        // Distinct indices avoid cyclic mirror defaults while testing the grammar limit.
        let allowed =
            (1..=16).map(|i| format!("${{{i}:")).collect::<String>() + "x" + &"}".repeat(16);
        assert_eq!(parse(&allowed).text, "x");
        let input =
            (1..=17).map(|i| format!("${{{i}:")).collect::<String>() + "x" + &"}".repeat(17);
        assert_eq!(
            parse(&input),
            Snippet {
                text: input,
                stops: vec![]
            }
        );
    }
    #[test]
    fn ten_thousand_nested_placeholders_parse_without_overflow() {
        let input = "${1:".repeat(10_000) + &"}".repeat(10_000);
        assert_eq!(
            parse(&input),
            Snippet {
                text: input,
                stops: vec![]
            }
        );
    }
    #[test]
    fn input_over_the_limit_is_literal_text() {
        let input = "a".repeat(INPUT_LIMIT + 1);
        assert_eq!(
            parse(&input),
            Snippet {
                text: input,
                stops: vec![]
            }
        );
        assert_eq!(parse(&"a".repeat(INPUT_LIMIT)).stops.len(), 1);
    }
    #[test]
    fn ranges_land_on_character_boundaries() {
        let result = parse("${1:tiếng} $1");
        assert_eq!(result.text, "tiếng tiếng");
        for range in result.stops.iter().flat_map(|s| &s.ranges) {
            assert!(result.text.is_char_boundary(range.start));
            assert!(result.text.is_char_boundary(range.end));
        }
    }
}

impl SnippetSession {
    pub(crate) fn linked(ranges: Vec<Range<usize>>, selections: &SelectionSet) -> Option<Self> {
        Self::from_stops(vec![ranges], selections)
    }

    // A local linked edit can keep its mirror caret private to the transaction.
    pub(crate) fn mirror_primary_change(
        &self,
        buffer: &tempest_text::Buffer,
        tx: &tempest_text::Transaction,
    ) -> Option<tempest_text::Transaction> {
        use tempest_text::{Replacement, replace_each};

        let [source, mirror] = self.stops[self.current].as_slice() else {
            return None;
        };
        let [change] = tx.changes.as_slice() else {
            return None;
        };
        let [before] = tx.selections_before.selections.as_slice() else {
            return None;
        };
        let [after] = tx.selections_after.selections.as_slice() else {
            return None;
        };
        let offset = change.range.start.checked_sub(source.start)?;
        if change.range.end > source.end || offset + change.range.len() > mirror.len() {
            return None;
        }
        let target = mirror.start + offset..mirror.start + offset + change.range.len();
        let selections = SelectionSet {
            selections: vec![*before, Selection::caret(target.start)],
        };
        let text = change.text().to_owned();
        let mut tx = replace_each(
            buffer,
            &selections,
            &[
                Replacement {
                    range: change.range.clone(),
                    text: text.clone(),
                    selection_in_text: Selection {
                        anchor: after.anchor.checked_sub(change.range.start)?,
                        head: after.head.checked_sub(change.range.start)?,
                    },
                },
                Replacement {
                    range: target,
                    selection_in_text: Selection::caret(text.len()),
                    text,
                },
            ],
        )
        .ok()?;
        tx.selections_before.selections.truncate(1);
        tx.selections_after.selections.truncate(1);
        Some(tx)
    }
}
