//! Merge content and undo state share the editor's normalized byte coordinates.
use std::{collections::BTreeMap, ops::Range};

use tempest_git::{Entry, Region};
use tempest_text::{AppliedTransaction, Buffer, Change, SelectionSet, Transaction};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Side {
    #[default]
    Pending,
    Applied,
    Ignored,
}

#[derive(Clone, Copy)]
pub(crate) enum PaneSide {
    Left,
    Right,
}

#[derive(Clone, Copy)]
pub(crate) enum Choice {
    Accept(PaneSide),
    Both,
    Ignore(PaneSide),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ChunkState {
    range: Range<usize>,
    left: Side,
    right: Side,
}

pub(crate) struct Chunk {
    pub(crate) ours: String,
    pub(crate) base: Option<String>,
    pub(crate) theirs: String,
    left_rows: Range<usize>,
    right_rows: Range<usize>,
    state: ChunkState,
}

impl Chunk {
    pub(crate) fn range(&self) -> &Range<usize> {
        &self.state.range
    }

    pub(crate) fn side(&self, side: PaneSide) -> Side {
        match side {
            PaneSide::Left => self.state.left,
            PaneSide::Right => self.state.right,
        }
    }

    pub(crate) fn unresolved(&self) -> bool {
        matches!(
            (self.state.left, self.state.right),
            (Side::Pending, Side::Pending)
                | (Side::Ignored, Side::Pending)
                | (Side::Pending, Side::Ignored)
        )
    }
}

pub struct ChunkEdit {
    pub(crate) transaction: Transaction,
    index: usize,
    state: ChunkState,
}

struct Snapshot {
    chunks: Vec<ChunkState>,
    typed: bool,
}

pub struct MergeTab {
    pub(crate) entry: Entry,
    pub(crate) ours: Buffer,
    pub(crate) theirs: Buffer,
    pub(crate) chunks: Vec<Chunk>,
    undo: BTreeMap<u64, Snapshot>,
    pub(crate) typed: bool,
    pub(crate) original: Vec<u8>,
    pub(crate) whole_file: Option<[Vec<u8>; 2]>,
    pub(crate) exiting: bool,
    pub(crate) perf: bool,
}

impl MergeTab {
    pub(crate) fn new(
        entry: Entry,
        regions: &[Region],
    ) -> Result<(Buffer, Self), std::str::Utf8Error> {
        let (middle, chunks, ours, theirs) = assemble(regions)?;
        let mut tab = Self {
            entry,
            ours: Buffer::new(&ours),
            theirs: Buffer::new(&theirs),
            chunks,
            undo: BTreeMap::new(),
            typed: false,
            original: Vec::new(),
            whole_file: None,
            exiting: false,
            perf: false,
        };
        tab.remember(0);
        Ok((Buffer::new(&middle), tab))
    }

    pub(crate) fn from_sides(entry: Entry, ours: Vec<u8>, theirs: Vec<u8>) -> (Buffer, Self) {
        let region = Region::Conflict {
            ours: String::from_utf8_lossy(&ours)
                .replace('\0', "�")
                .into_bytes(),
            base: None,
            theirs: String::from_utf8_lossy(&theirs)
                .replace('\0', "�")
                .into_bytes(),
        };
        let (buffer, mut tab) = Self::new(entry, &[region]).expect("display sides are valid UTF-8");
        tab.whole_file = Some([ours, theirs]);
        (buffer, tab)
    }

    pub(crate) fn from_perf_source(path: std::path::PathBuf, source: &Buffer) -> (Buffer, Self) {
        use tempest_git::ConflictKind;
        let entry = Entry::Conflicted {
            path,
            kind: ConflictKind::BothModified,
            stages: Default::default(),
        };
        let mut regions = Vec::new();
        let mut common = Vec::new();
        for (row, line) in source.to_string().split_inclusive('\n').enumerate() {
            if row % 200 == 100 {
                regions.push(Region::Common(std::mem::take(&mut common)));
                regions.push(Region::Conflict {
                    base: Some(line.as_bytes().to_vec()),
                    ours: format!("// Local change at line {}\n", row + 1).into_bytes(),
                    theirs: format!("// Incoming change at line {}\n", row + 1).into_bytes(),
                });
            } else {
                common.extend(line.as_bytes());
            }
        }
        regions.push(Region::Common(common));
        let (buffer, mut tab) = Self::new(entry, &regions).expect("the pinned file is UTF-8");
        tab.perf = true;
        (buffer, tab)
    }

    pub(crate) fn result(&self, middle: &Buffer) -> Option<Vec<u8>> {
        if let Some([ours, theirs]) = &self.whole_file {
            let chunk = &self.chunks[0];
            return match (chunk.state.left, chunk.state.right) {
                (Side::Applied, _) => Some(ours.clone()),
                (_, Side::Applied) => Some(theirs.clone()),
                _ => None,
            };
        }
        Some(middle.serialize().into_bytes())
    }

    pub(crate) fn side_chunk_at(&self, row: usize, side: PaneSide) -> Option<&Chunk> {
        let rows = |chunk: &Chunk| match side {
            PaneSide::Left => chunk.left_rows.clone(),
            PaneSide::Right => chunk.right_rows.clone(),
        };
        self.chunks
            .get(self.chunks.partition_point(|chunk| rows(chunk).end <= row))
            .filter(|chunk| rows(chunk).contains(&row))
    }

    pub(crate) fn side_available(&self, index: usize, side: PaneSide) -> bool {
        self.chunks.get(index).is_some_and(|chunk| {
            chunk.side(side) == Side::Pending && (self.whole_file.is_none() || chunk.unresolved())
        }) && !self.exiting
    }

    pub(crate) fn unresolved(&self) -> usize {
        self.chunks
            .iter()
            .filter(|chunk| chunk.unresolved())
            .count()
    }

    pub(crate) fn chunk_at(&self, byte: usize) -> Option<usize> {
        self.chunks.iter().position(|chunk| {
            chunk.range().contains(&byte)
                || (chunk.range().is_empty() && chunk.range().start == byte)
        })
    }

    pub(crate) fn choose(
        &self,
        index: usize,
        choice: Choice,
        selections: &SelectionSet,
    ) -> Option<ChunkEdit> {
        if self.exiting
            || (self.whole_file.is_some()
                && (!matches!(choice, Choice::Accept(_)) || !self.chunks.first()?.unresolved()))
        {
            return None;
        }
        let chunk = self.chunks.get(index)?;
        let mut state = chunk.state.clone();
        let mut range = state.range.end..state.range.end;
        let mut text = String::new();
        if let Choice::Ignore(side) = choice {
            let disposition = match side {
                PaneSide::Left => &mut state.left,
                PaneSide::Right => &mut state.right,
            };
            if *disposition != Side::Pending {
                return None;
            }
            *disposition = Side::Ignored;
        } else {
            if state.left != Side::Applied && state.right != Side::Applied {
                range = state.range.clone();
            }
            for (side, source, disposition) in [
                (PaneSide::Left, &chunk.ours, &mut state.left),
                (PaneSide::Right, &chunk.theirs, &mut state.right),
            ] {
                let take = match (choice, side) {
                    (Choice::Both, _) => true,
                    (Choice::Accept(PaneSide::Left), PaneSide::Left) => true,
                    (Choice::Accept(PaneSide::Right), PaneSide::Right) => true,
                    _ => false,
                };
                if take && *disposition == Side::Pending {
                    text.push_str(source);
                    *disposition = Side::Applied;
                }
            }
            if state == chunk.state {
                return None;
            }
        }
        // Even an ignore has a transaction so Undo and Redo restore side state.
        let change = Change::new(range.clone(), text);
        state.range.end = range.start + change.text().len();
        let after = SelectionSet::caret(state.range.start);
        Some(ChunkEdit {
            transaction: Transaction::new(vec![change], selections.clone(), after),
            index,
            state,
        })
    }

    pub(crate) fn edited(
        &mut self,
        records: &[AppliedTransaction],
        version: u64,
        replay: bool,
        choice: Option<&ChunkEdit>,
    ) {
        if replay {
            if let Some(snapshot) = self.undo.get(&version) {
                for (chunk, state) in self.chunks.iter_mut().zip(&snapshot.chunks) {
                    chunk.state = state.clone();
                }
                self.typed = snapshot.typed;
            }
            return;
        }
        for edit in records.iter().flat_map(|record| &record.edits) {
            if edit.deleted_text == edit.inserted_text {
                continue;
            }
            self.typed |= choice.is_none();
            for (index, chunk) in self.chunks.iter_mut().enumerate() {
                if let Some(choice) = choice
                    && choice.index == index
                {
                    continue;
                }
                let range = &mut chunk.state.range;
                let old = &edit.old_range;
                let new = &edit.new_range;
                let before = old.end <= range.start
                    && (!old.is_empty()
                        || old.end < range.start
                        || choice.is_some_and(|choice| choice.index < index));
                if before {
                    range.start = new.end + (range.start - old.end);
                    range.end = new.end + (range.end - old.end);
                } else if old.start < range.end || (old.is_empty() && old.start == range.start) {
                    let fully_replaced =
                        range.start < range.end && old.start <= range.start && old.end >= range.end;
                    if old.start < range.start {
                        range.start = new.end;
                    }
                    range.end = new.end + range.end.saturating_sub(old.end);
                    if fully_replaced {
                        chunk.state.left = Side::Ignored;
                        chunk.state.right = Side::Ignored;
                    }
                }
            }
        }
        if let Some(choice) = choice {
            self.chunks[choice.index].state = choice.state.clone();
        }
        self.remember(version);
    }

    fn remember(&mut self, version: u64) {
        self.undo.insert(
            version,
            Snapshot {
                chunks: self
                    .chunks
                    .iter()
                    .map(|chunk| chunk.state.clone())
                    .collect(),
                typed: self.typed,
            },
        );
    }

    pub(crate) fn map_row(&self, middle: &Buffer, row: usize, side: PaneSide) -> usize {
        let next = self
            .chunks
            .partition_point(|chunk| middle.byte_to_line(chunk.range().start) <= row);
        let Some(chunk) = next.checked_sub(1).map(|index| &self.chunks[index]) else {
            return row;
        };
        let start = middle.byte_to_line(chunk.range().start);
        let end_byte = chunk.range().end;
        let mut end = middle.byte_to_line(end_byte);
        if end_byte != middle.line_to_byte(end) {
            end += 1;
        }
        let side_rows = chunk.side_rows(side);
        if row <= start || row < end {
            side_rows.start + (row - start).min(side_rows.len().saturating_sub(1))
        } else {
            side_rows.end + row - end
        }
    }
}

impl Chunk {
    pub(crate) fn side_rows(&self, side: PaneSide) -> &Range<usize> {
        match side {
            PaneSide::Left => &self.left_rows,
            PaneSide::Right => &self.right_rows,
        }
    }
}

type Assembly = (String, Vec<Chunk>, String, String);

fn assemble(regions: &[Region]) -> Result<Assembly, std::str::Utf8Error> {
    let mut middle = String::new();
    let mut ours_text = String::new();
    let mut theirs_text = String::new();
    let mut chunks = Vec::new();
    let (mut byte, mut left, mut right) = (0, 0, 0);
    let lf_count = |text: &str| text.bytes().filter(|&byte| byte == b'\n').count();
    let normalized_len = |text: &str| super::git_markers::normalize_crlf(text.as_bytes()).len();
    let rows = |text: &str| lf_count(text) + usize::from(!text.is_empty() && !text.ends_with('\n'));
    for region in regions {
        match region {
            Region::Common(bytes) => {
                let text = std::str::from_utf8(bytes)?;
                middle.push_str(text);
                ours_text.push_str(text);
                theirs_text.push_str(text);
                byte += normalized_len(text);
                left += lf_count(text);
                right += lf_count(text);
            }
            Region::Conflict { ours, base, theirs } => {
                let ours = std::str::from_utf8(ours)?;
                let base = base
                    .as_deref()
                    .map(std::str::from_utf8)
                    .transpose()?
                    .map(str::to_owned);
                let theirs = std::str::from_utf8(theirs)?;
                let start = byte;
                let mut chunk = Chunk {
                    ours: ours.to_owned(),
                    base,
                    theirs: theirs.to_owned(),
                    left_rows: left..left + rows(ours),
                    right_rows: right..right + rows(theirs),
                    state: ChunkState {
                        range: start..start,
                        ..Default::default()
                    },
                };
                if let Some(base) = &chunk.base {
                    middle.push_str(base);
                    byte += normalized_len(base);
                }
                chunk.state.range.end = byte;
                ours_text.push_str(ours);
                theirs_text.push_str(theirs);
                chunks.push(chunk);
                left += lf_count(ours);
                right += lf_count(theirs);
            }
        }
    }
    Ok((middle, chunks, ours_text, theirs_text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tempest_git::ConflictKind;
    use tempest_text::{EditKind, UndoHistory};

    fn sample(base: Option<&str>, ours: &str, theirs: &str) -> Region {
        Region::Conflict {
            base: base.map(|base| base.as_bytes().to_vec()),
            ours: ours.as_bytes().to_vec(),
            theirs: theirs.as_bytes().to_vec(),
        }
    }

    struct Harness {
        tab: MergeTab,
        buffer: Buffer,
        selections: SelectionSet,
        history: UndoHistory,
    }

    impl Harness {
        fn new(regions: &[Region]) -> Self {
            let entry = Entry::Conflicted {
                path: "fixture".into(),
                kind: ConflictKind::BothModified,
                stages: Default::default(),
            };
            let (buffer, tab) = MergeTab::new(entry, regions).unwrap();
            Self {
                tab,
                buffer,
                selections: SelectionSet::caret(0),
                history: UndoHistory::new(Duration::ZERO),
            }
        }

        fn edit(&mut self, transaction: &Transaction) -> AppliedTransaction {
            self.history
                .apply(
                    transaction,
                    &mut self.buffer,
                    &mut self.selections,
                    EditKind::Isolated,
                    Duration::ZERO,
                )
                .unwrap()
        }

        fn choose(&mut self, index: usize, choice: Choice) {
            let edit = self.tab.choose(index, choice, &self.selections).unwrap();
            let record = self.edit(&edit.transaction);
            self.tab
                .edited(&[record], self.history.version(), false, Some(&edit));
        }

        fn type_text(&mut self, range: Range<usize>, text: &str) {
            let record = self.edit(&Transaction::new(
                vec![Change::new(range, text)],
                self.selections.clone(),
                SelectionSet::caret(0),
            ));
            self.tab
                .edited(&[record], self.history.version(), false, None);
        }

        fn replay(&mut self, undo: bool) {
            let records = if undo {
                self.history.undo(&mut self.buffer, &mut self.selections)
            } else {
                self.history.redo(&mut self.buffer, &mut self.selections)
            }
            .unwrap();
            self.tab
                .edited(&records, self.history.version(), true, None);
        }
    }

    fn single() -> Harness {
        Harness::new(&[
            Region::Common(b"top\n".to_vec()),
            sample(Some("base\n"), "ours\n", "theirs\n"),
        ])
    }

    #[test]
    fn the_result_starts_from_base() {
        let h = single();
        assert_eq!(h.buffer.to_string(), "top\nbase\n");
        assert_eq!(h.tab.ours.to_string(), "top\nours\n");
        assert_eq!(h.tab.theirs.to_string(), "top\ntheirs\n");
        assert_eq!(h.tab.chunks[0].base.as_deref(), Some("base\n"));
        assert_eq!(h.tab.chunks[0].range(), &(4..9));
    }

    #[test]
    fn a_conflict_without_a_base_starts_empty() {
        let h = Harness::new(&[sample(None, "ours\n", "theirs\n")]);
        assert!(h.buffer.is_empty());
        assert_eq!(h.tab.chunk_at(0), Some(0));
        assert_eq!(h.tab.unresolved(), 1);
    }

    #[test]
    fn accept_left_replaces_the_base_text() {
        let mut h = single();
        h.choose(0, Choice::Accept(PaneSide::Left));
        assert_eq!(h.buffer.to_string(), "top\nours\n");
        assert_eq!(h.tab.chunks[0].side(PaneSide::Left), Side::Applied);
        assert_eq!(h.tab.unresolved(), 0);
        assert!(!h.tab.typed);
    }

    #[test]
    fn accept_right_after_left_keeps_both() {
        let mut h = single();
        h.choose(0, Choice::Accept(PaneSide::Left));
        h.choose(0, Choice::Accept(PaneSide::Right));
        assert_eq!(h.buffer.to_string(), "top\nours\ntheirs\n");
        assert_eq!(h.tab.chunks[0].range(), &(4..16));
    }

    #[test]
    fn ignore_marks_the_side_without_editing() {
        let mut h = single();
        h.choose(0, Choice::Ignore(PaneSide::Left));
        assert_eq!(h.buffer.to_string(), "top\nbase\n");
        assert_eq!(h.tab.chunks[0].side(PaneSide::Left), Side::Ignored);
        assert_eq!(h.tab.unresolved(), 1);
        h.replay(true);
        assert_eq!(h.tab.chunks[0].side(PaneSide::Left), Side::Pending);
        h.replay(false);
        assert_eq!(h.tab.chunks[0].side(PaneSide::Left), Side::Ignored);
    }

    #[test]
    fn undo_returns_the_chunk_to_pending_and_redo_reapplies() {
        let mut h = single();
        h.choose(0, Choice::Both);
        assert_eq!(h.buffer.to_string(), "top\nours\ntheirs\n");
        h.replay(true);
        assert_eq!(h.buffer.to_string(), "top\nbase\n");
        assert_eq!(h.tab.unresolved(), 1);
        h.replay(false);
        assert_eq!(h.buffer.to_string(), "top\nours\ntheirs\n");
        assert_eq!(h.tab.unresolved(), 0);
    }

    #[test]
    fn typing_inside_a_chunk_keeps_its_range() {
        let mut h = single();
        h.type_text(5..5, "ñ");
        assert_eq!(h.tab.chunks[0].range(), &(4..11));
        assert_eq!(h.tab.chunk_at(6), Some(0));
        assert!(h.tab.typed);
    }

    #[test]
    fn an_edit_above_shifts_every_later_chunk() {
        let mut h = Harness::new(&[
            Region::Common(b"top\n".to_vec()),
            sample(Some("base\n"), "ours\n", "theirs\n"),
            Region::Common(b"gap\n".to_vec()),
            sample(Some("base\n"), "ours\n", "theirs\n"),
        ]);
        h.type_text(0..0, "before\n");
        assert_eq!(h.tab.chunks[0].range(), &(11..16));
        assert_eq!(h.tab.chunks[1].range(), &(20..25));
    }

    #[test]
    fn deleting_a_whole_chunk_counts_it_resolved() {
        let mut h = single();
        h.type_text(4..9, "");
        assert_eq!(h.tab.chunks[0].range(), &(4..4));
        assert_eq!(h.tab.unresolved(), 0);
        h.replay(true);
        assert_eq!(h.tab.unresolved(), 1);
    }

    #[test]
    fn the_row_mapping_is_monotonic_and_aligned() {
        let h = Harness::new(&[
            Region::Common(b"top\n".to_vec()),
            sample(Some("one\ntwo\n"), "ours\n", "a\nb\nc\n"),
            Region::Common(b"gap\n".to_vec()),
            sample(Some("base\n"), "ours\n", "theirs\n"),
            Region::Common(b"end\n".to_vec()),
        ]);
        let rows = |side| {
            (0..6)
                .map(|row| h.tab.map_row(&h.buffer, row, side))
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(PaneSide::Left), [0, 1, 1, 2, 3, 4]);
        assert_eq!(rows(PaneSide::Right), [0, 1, 2, 4, 5, 6]);
    }

    #[test]
    fn crlf_sides_keep_their_line_endings() {
        let mut h = Harness::new(&[
            Region::Common(b"top\r\n".to_vec()),
            sample(Some("base\r\n"), "ours\r\n", "theirs\r\n"),
        ]);
        h.choose(0, Choice::Both);
        assert_eq!(h.buffer.serialize(), "top\r\nours\r\ntheirs\r\n");
        assert_eq!(h.tab.ours.serialize(), "top\r\nours\r\n");
        assert_eq!(h.tab.theirs.serialize(), "top\r\ntheirs\r\n");
    }
}
