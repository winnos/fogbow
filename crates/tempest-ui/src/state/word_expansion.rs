//! In-place word expansion over snapshots, independent of language and UI.
use super::{
    completion::{identifier_grapheme, word_start},
    documents::DocumentId,
};
use std::{cell::RefCell, collections::HashSet, ops::Range, rc::Rc};
use tempest_text::{Buffer, Change, Selection, SelectionSet, Transaction};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

pub const SCAN_BUDGET_BYTES: usize = 16 * 1024 * 1024;
pub const CANDIDATE_CAP: usize = 1_000;

#[derive(Clone, Copy)]
pub struct Limits {
    pub bytes: usize,
    pub candidates: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: SCAN_BUDGET_BYTES,
            candidates: CANDIDATE_CAP,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Stamp {
    pub document: DocumentId,
    pub version: u64,
    pub history: u64,
    pub history_break: u64,
    pub selections: SelectionSet,
}

pub struct Position(Vec<usize>);

pub struct Session {
    stamp: Option<Stamp>,
    active: Buffer,
    others: Vec<Buffer>,
    members: Vec<Option<usize>>,
    rings: Vec<Ring>,
    scans: RefCell<Vec<Scan>>,
    candidate_cap: usize,
}

struct Ring {
    prefix: String,
    anchor: usize,
    index: usize,
    carets: Vec<usize>,
}

struct Scan {
    // Active backward, active forward, then each of the other documents.
    source: usize,
    offset: usize,
    bytes_left: [usize; 3],
    words: Vec<Rc<str>>,
    seen: HashSet<Rc<str>>,
}

impl Session {
    /// `others` are snapshots in descending order of last activation.
    pub fn start(
        buffer: &Buffer,
        selections: &SelectionSet,
        others: Vec<Buffer>,
        limits: Limits,
    ) -> Option<Self> {
        let mut rings: Vec<Ring> = Vec::new();
        let mut groups = Vec::new();
        let mut members = Vec::new();
        for &selection in &selections.selections {
            let group = (|| {
                let caret = selection.head;
                if !selection.is_empty() {
                    return None;
                }
                let start = word_start(buffer, caret)?;
                if start == caret {
                    return None;
                }
                let prefix = buffer.slice(start..caret).ok()?.to_string();
                let index = if let Some(index) = rings.iter().position(|ring| ring.prefix == prefix)
                {
                    index
                } else {
                    let index = rings.len();
                    rings.push(Ring {
                        prefix,
                        anchor: caret,
                        index: 0,
                        carets: Vec::new(),
                    });
                    groups.push(Scan {
                        source: 0,
                        offset: start,
                        bytes_left: [0; 3],
                        words: Vec::new(),
                        seen: HashSet::new(),
                    });
                    index
                };
                rings[index].carets.push(caret);
                Some(index)
            })();
            members.push(group);
        }
        for ring in &mut rings {
            ring.carets.sort_unstable();
        }
        let phases = groups.len() * 3;
        // At the normal limit, even the maximum caret count gets over one
        // scan page per group and phase. Divide the remainder without exceeding the cap.
        for (phase, bytes) in groups
            .iter_mut()
            .flat_map(|scan| &mut scan.bytes_left)
            .enumerate()
        {
            *bytes = limits.bytes / phases + usize::from(phase < limits.bytes % phases);
        }
        (!rings.is_empty()).then(|| Self {
            stamp: None,
            active: buffer.snapshot(),
            others,
            members,
            rings,
            scans: RefCell::new(groups),
            candidate_cap: limits.candidates,
        })
    }

    pub fn continues(&self, stamp: &Stamp) -> bool {
        self.stamp.as_ref() == Some(stamp)
    }

    pub fn commit(&mut self, stamp: Stamp) {
        self.stamp = Some(stamp);
    }

    pub fn advance(&mut self, position: Position) {
        for (ring, index) in self.rings.iter_mut().zip(position.0) {
            ring.index = index;
        }
    }

    /// Candidate discovery can be cached even if the proposed edit is refused.
    pub fn next(
        &self,
        selections: &SelectionSet,
        direction: Direction,
    ) -> Option<(Transaction, Position)> {
        let groups = &mut *self.scans.borrow_mut();
        let indices: Vec<_> = self
            .rings
            .iter()
            .zip(groups.iter_mut())
            .map(|(ring, scan)| match direction {
                Direction::Forward => {
                    scan.fill(self, ring, ring.index + 1);
                    if ring.index < scan.words.len() {
                        ring.index + 1
                    } else {
                        0
                    }
                }
                Direction::Backward if ring.index > 0 => ring.index - 1,
                Direction::Backward => {
                    scan.fill(self, ring, self.candidate_cap);
                    scan.words.len()
                }
            })
            .collect();
        let mut after = selections.clone();
        let mut changes = Vec::new();
        let (mut old_cursor, mut new_cursor) = (0, 0);
        for (index, selection) in selections.in_document_order() {
            let shift = |byte| new_cursor + (byte - old_cursor);
            if let Some(group) = self.members[index]
                && indices[group] != self.rings[group].index
            {
                let ring = &self.rings[group];
                let scan = &groups[group];
                let old = scan.suffix(ring, ring.index);
                let new = scan.suffix(ring, indices[group]);
                // The prefix is common to every candidate. Editing only its
                // suffix lets two carets in the same word advance independently.
                let start = selection.head - old.len();
                let next = shift(start) + new.len();
                changes.push(Change::new(start..selection.head, new));
                old_cursor = selection.head;
                new_cursor = next;
                after.selections[index] = Selection::caret(next);
            } else {
                after.selections[index] = Selection {
                    anchor: shift(selection.anchor),
                    head: shift(selection.head),
                };
            }
        }
        (!changes.is_empty()).then(|| {
            (
                Transaction::new(changes, selections.clone(), after),
                Position(indices),
            )
        })
    }
}

impl Scan {
    fn suffix<'a>(&'a self, ring: &Ring, index: usize) -> &'a str {
        match index {
            0 => "",
            _ => &self.words[index - 1][ring.prefix.len()..],
        }
    }

    fn fill(&mut self, session: &Session, ring: &Ring, count: usize) {
        let count = count.min(session.candidate_cap);
        while self.words.len() < count {
            let (buffer, direction) = match self.source {
                0 => (&session.active, Direction::Backward),
                1 => (&session.active, Direction::Forward),
                _ if self.bytes_left[2] == 0 => return,
                source => match session.others.get(source - 2) {
                    Some(buffer) => (buffer, Direction::Forward),
                    None => return,
                },
            };
            let bytes_left = &mut self.bytes_left[self.source.min(2)];
            let mut text = ScanText::new(buffer, direction);
            while self.words.len() < count
                && let Some(range) = text.word(&mut self.offset, bytes_left)
            {
                if range.len() <= ring.prefix.len()
                    || (self.source < 2
                        && ring.carets[ring.carets.partition_point(|&at| at < range.start)..]
                            .first()
                            .is_some_and(|&at| at <= range.end))
                {
                    continue;
                }
                let prefix_end = range.start + ring.prefix.len();
                if !buffer
                    .chunks(range.start..prefix_end)
                    .is_ok_and(|chunks| chunks.flat_map(str::bytes).eq(ring.prefix.bytes()))
                {
                    continue;
                }
                let word = buffer.slice(range).unwrap().to_string();
                if !self.seen.contains(word.as_str()) {
                    let word: Rc<str> = word.into();
                    self.seen.insert(word.clone());
                    self.words.push(word);
                }
            }
            if self.words.len() < count {
                self.source += 1;
                self.offset = if self.source == 1 { ring.anchor } else { 0 };
            }
        }
    }
}

const PAGE_BYTES: usize = 4096;

struct ScanText<'a> {
    buffer: &'a Buffer,
    direction: Direction,
    page: String,
    start: usize,
    cursor: GraphemeCursor,
}

impl<'a> ScanText<'a> {
    fn new(buffer: &'a Buffer, direction: Direction) -> Self {
        Self {
            buffer,
            direction,
            page: String::new(),
            start: 0,
            cursor: GraphemeCursor::new(0, buffer.len_bytes(), true),
        }
    }

    fn load(&mut self, at: usize) {
        if (self.start..self.start + self.page.len()).contains(&at) {
            return;
        }
        let boundary = |mut at| {
            while !self.buffer.is_char_boundary(at) {
                at += 1;
            }
            at
        };
        let mut start = at / PAGE_BYTES * PAGE_BYTES;
        if at < boundary(start) {
            start -= PAGE_BYTES;
        }
        let end = (start + PAGE_BYTES).min(self.buffer.len_bytes());
        self.start = boundary(start);
        self.page.clear();
        for chunk in self.buffer.chunks(self.start..boundary(end)).unwrap() {
            self.page.push_str(chunk);
        }
    }

    fn word(&mut self, offset: &mut usize, bytes_left: &mut usize) -> Option<Range<usize>> {
        let end = match self.direction {
            Direction::Forward => self.buffer.len_bytes(),
            Direction::Backward => 0,
        };
        let mut start = None;
        while *offset != end {
            let from = *offset;
            let (to, identifier) = self.grapheme(from, bytes_left)?;
            *offset = to;
            if identifier {
                start.get_or_insert(from);
            } else if let Some(start) = start {
                return Some(start.min(from)..start.max(from));
            }
        }
        start.map(|start| start.min(end)..start.max(end))
    }

    fn grapheme(&mut self, at: usize, bytes_left: &mut usize) -> Option<(usize, bool)> {
        if *bytes_left == 0 {
            return None;
        }
        let forward = self.direction == Direction::Forward;
        let byte = if forward { at } else { at - 1 };
        self.load(byte);
        let local = byte - self.start;
        let ascii = self.page.as_bytes()[local];
        let adjacent = if forward {
            self.page.as_bytes().get(local + 1)
        } else {
            local
                .checked_sub(1)
                .and_then(|i| self.page.as_bytes().get(i))
        };
        if ascii.is_ascii()
            && adjacent.is_some_and(|&other| {
                other.is_ascii()
                    && if forward {
                        (ascii, other) != (b'\r', b'\n')
                    } else {
                        (other, ascii) != (b'\r', b'\n')
                    }
            })
        {
            *bytes_left -= 1;
            return Some((
                if forward { at + 1 } else { at - 1 },
                ascii.is_ascii_alphanumeric() || matches!(ascii, b'_' | b'$'),
            ));
        }

        if self.cursor.cur_cursor() != at {
            self.cursor.set_cursor(at);
        }
        let mut page_byte = byte;
        let to = loop {
            self.load(page_byte);
            let boundary = if forward {
                self.cursor.next_boundary(&self.page, self.start)
            } else {
                self.cursor.prev_boundary(&self.page, self.start)
            };
            if self.cursor.cur_cursor().abs_diff(at) > *bytes_left {
                *bytes_left = 0;
                return None;
            }
            match boundary {
                Ok(to) => break to?,
                Err(GraphemeIncomplete::NextChunk) => page_byte = self.start + self.page.len(),
                Err(GraphemeIncomplete::PrevChunk) => page_byte = self.start - 1,
                Err(GraphemeIncomplete::PreContext(end)) => {
                    self.load(end - 1);
                    let context_len = end - self.start;
                    if context_len > *bytes_left {
                        *bytes_left = 0;
                        return None;
                    }
                    *bytes_left -= context_len;
                    self.cursor
                        .provide_context(&self.page[..context_len], self.start);
                }
                Err(GraphemeIncomplete::InvalidOffset) => unreachable!("cursor follows the text"),
            }
        };
        *bytes_left -= at.abs_diff(to);
        let start = at.min(to);
        self.load(start);
        Some((to, identifier_grapheme(&self.page[start - self.start..])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_segmentation::UnicodeSegmentation;

    fn start(marked: &str, others: &[&str], limits: Limits) -> (Buffer, SelectionSet, Session) {
        let mut segments = marked.split('|');
        let mut text = segments.next().unwrap().to_owned();
        let mut carets = Vec::new();
        for segment in segments {
            carets.push(Selection::caret(text.len()));
            text.push_str(segment);
        }
        let buffer = Buffer::new(&text);
        let selections = SelectionSet { selections: carets };
        let session = Session::start(
            &buffer,
            &selections,
            others.iter().map(|text| Buffer::new(text)).collect(),
            limits,
        )
        .unwrap();
        (buffer, selections, session)
    }

    fn press(
        (buffer, selections, session): &mut (Buffer, SelectionSet, Session),
        direction: Direction,
    ) -> bool {
        let Some((tx, position)) = session.next(selections, direction) else {
            return false;
        };
        tx.apply(buffer, selections).unwrap();
        session.advance(position);
        true
    }

    fn cycle(marked: &str, others: &[&str], limits: Limits) -> Vec<String> {
        let mut run = start(marked, others, limits);
        let original = run.0.to_string();
        let mut results = Vec::new();
        for _ in 0..=limits.candidates {
            if !press(&mut run, Direction::Forward) || run.0.to_string() == original {
                break;
            }
            results.push(run.0.to_string());
        }
        results
    }

    #[test]
    fn the_prefix_is_the_identifier_run_before_the_caret_with_dollar_underscore_and_vietnamese() {
        let mut run = start("$tiếng_Việt $tiếng_Vi|", &[], Limits::default());
        assert!(press(&mut run, Direction::Forward));
        assert_eq!(run.0.to_string(), "$tiếng_Việt $tiếng_Việt");
    }

    #[test]
    fn candidates_come_backward_nearest_first_then_forward_then_other_documents() {
        assert_eq!(
            cycle(
                "fable fact fa| fan far",
                &["fast fate", "fat"],
                Limits::default()
            ),
            [
                "fable fact fact fan far",
                "fable fact fable fan far",
                "fable fact fan fan far",
                "fable fact far fan far",
                "fable fact fast fan far",
                "fable fact fate fan far",
                "fable fact fat fan far",
            ]
        );
    }

    #[test]
    fn candidates_are_distinct_longer_than_the_prefix_and_case_sensitive() {
        assert_eq!(
            cycle(
                "FRog frog from frog fr| fr",
                &["frog fry"],
                Limits::default()
            ),
            [
                "FRog frog from frog frog fr",
                "FRog frog from frog from fr",
                "FRog frog from frog fry fr"
            ]
        );
    }

    #[test]
    fn the_word_under_a_caret_in_the_same_prefix_group_is_not_offered() {
        let mut run = start("food fo|ol fo|am", &[], Limits::default());
        assert!(press(&mut run, Direction::Forward));
        assert_eq!(run.0.to_string(), "food foodol foodam");
        assert!(press(&mut run, Direction::Forward));
        assert_eq!(run.0.to_string(), "food fool foam");
    }

    #[test]
    fn a_word_at_a_caret_in_another_prefix_group_can_be_offered() {
        let mut run = start("bark|\nba|", &[], Limits::default());
        assert!(press(&mut run, Direction::Forward));
        assert_eq!(run.0.to_string(), "bark\nbark");
    }

    #[test]
    fn text_after_the_caret_is_left_in_place() {
        let mut run = start("food fo|rest", &[], Limits::default());
        assert!(press(&mut run, Direction::Forward));
        assert_eq!(run.0.to_string(), "food foodrest");
        assert_eq!(run.1.selections, [Selection::caret("food food".len())]);
    }

    #[test]
    fn the_ring_wraps_through_the_original_prefix_in_both_directions() {
        let mut run = start("file final fi|", &[], Limits::default());
        for (direction, word) in [
            (Direction::Forward, "final"),
            (Direction::Forward, "file"),
            (Direction::Forward, "fi"),
            (Direction::Backward, "file"),
            (Direction::Backward, "final"),
            (Direction::Backward, "fi"),
            (Direction::Forward, "final"),
        ] {
            assert!(press(&mut run, direction));
            assert_eq!(run.0.to_string(), format!("file final {word}"));
        }
    }

    #[test]
    fn a_backward_first_press_selects_the_last_candidate() {
        let mut run = start("file fi| final", &["first fixed"], Limits::default());
        assert!(press(&mut run, Direction::Backward));
        assert_eq!(run.0.to_string(), "file fixed final");
    }

    #[test]
    fn carets_sharing_a_prefix_get_one_word_and_other_prefixes_cycle_on_their_own() {
        let (buffer, mut selections, _) =
            start("file fi| final fi| berry be|!", &[], Limits::default());
        selections.selections.swap(0, 1);
        let session = Session::start(&buffer, &selections, vec![], Limits::default()).unwrap();
        let mut run = (buffer, selections, session);
        assert!(press(&mut run, Direction::Forward));
        assert_eq!(run.0.to_string(), "file final final final berry berry!");
        assert!(press(&mut run, Direction::Forward));
        assert_eq!(run.0.to_string(), "file file final file berry be!");
    }

    #[test]
    fn carets_with_a_selection_or_no_prefix_are_left_alone() {
        let (buffer, mut selections, _) = start("food fo| !| word", &[], Limits::default());
        let end = buffer.len_bytes();
        selections.selections.push(Selection {
            anchor: end,
            head: end - 4,
        });
        let session = Session::start(&buffer, &selections, vec![], Limits::default()).unwrap();
        let mut run = (buffer, selections, session);
        assert!(press(&mut run, Direction::Forward));
        assert_eq!(run.0.to_string(), "food food ! word");
        assert_eq!(
            run.1.selections,
            [
                Selection::caret(9),
                Selection::caret(11),
                Selection {
                    anchor: 16,
                    head: 12
                }
            ]
        );
        assert!(
            Session::start(&run.0, &SelectionSet::caret(11), vec![], Limits::default()).is_none()
        );
    }

    #[test]
    fn word_expansion_shares_the_scan_cap_across_many_prefixes() {
        let limits = Limits {
            bytes: 24 * 1024,
            candidates: 10,
        };
        let padding = " ".repeat(limits.bytes);
        let prefixes = (0..24).map(|i| format!("p{i:02}|\n")).collect::<String>();
        let (buffer, selections, _) = start(&format!("{padding}{prefixes}"), &[], limits);
        let session = Session::start(&buffer, &selections, vec![], limits).unwrap();
        let remaining = || {
            session
                .scans
                .borrow()
                .iter()
                .flat_map(|scan| scan.bytes_left)
                .sum::<usize>()
        };
        let before = remaining();
        assert!(session.next(&selections, Direction::Forward).is_none());
        let scanned = before - remaining();
        assert!(
            (1..=limits.bytes).contains(&scanned),
            "scanned {scanned} bytes with a {}-byte cap",
            limits.bytes
        );
    }

    #[test]
    fn an_exhausted_prefix_cannot_starve_a_second_caret() {
        let padding = " ".repeat(SCAN_BUDGET_BYTES + 1);
        let (buffer, mut selections, _) =
            start(&format!("{padding}bark\nba|\nzz|"), &[], Limits::default());
        selections.selections.swap(0, 1);
        let session = Session::start(&buffer, &selections, vec![], Limits::default()).unwrap();
        let mut run = (buffer, selections, session);
        assert!(press(&mut run, Direction::Forward));
        assert!(run.0.to_string().ends_with("bark\nbark\nzz"));
    }

    #[test]
    fn exhausted_backward_and_forward_searches_leave_a_budget_for_later_sources() {
        let limits = Limits {
            bytes: 48,
            candidates: 10,
        };
        let padding = " ".repeat(limits.bytes + 1);
        assert_eq!(
            cycle(
                &format!("{padding}ba| bark{padding} bangle"),
                &["batch"],
                limits
            ),
            [
                format!("{padding}bark bark{padding} bangle"),
                format!("{padding}batch bark{padding} bangle"),
            ]
        );
    }

    #[test]
    fn the_scan_stops_at_the_byte_budget_and_at_the_candidate_cap() {
        let limits = Limits {
            bytes: 18,
            candidates: 10,
        };
        assert_eq!(
            cycle("forest\nfoxy fo|", &["foxtrot"], limits),
            ["forest\nfoxy foxy"]
        );
        assert!(cycle("forest fo|", &[], limits).is_empty());
        assert_eq!(
            cycle(
                "forest foxy fo|",
                &["fossil"],
                Limits {
                    bytes: 100,
                    candidates: 1
                }
            ),
            ["forest foxy foxy"]
        );
        assert_eq!(cycle("fo|", &["", "foxy ", "foe"], limits), ["foxy"]);
        let mut run = start("fable fact fa|", &[], Limits::default());
        assert!(press(&mut run, Direction::Forward));
        let scanned = &run.2.scans.borrow()[0];
        assert_eq!(scanned.words.len(), 1);
        assert_eq!(scanned.offset, "fable".len());
    }

    #[test]
    fn the_ascii_fast_path_agrees_with_grapheme_scanning_on_mixed_text() {
        let text = format!(
            "{}a\u{301}\u{300} bão a$ _k \u{600}p 👩‍💻 1a\u{301} 🇻🇳\r!",
            " ".repeat(PAGE_BYTES - 2)
        );
        let buffer = Buffer::new(&text);
        let mut expected: Vec<Range<usize>> = Vec::new();
        for (start, cluster) in text.grapheme_indices(true) {
            if identifier_grapheme(cluster) {
                if let Some(last) = expected.last_mut()
                    && last.end == start
                {
                    last.end += cluster.len();
                } else {
                    expected.push(start..start + cluster.len());
                }
            }
        }
        for (direction, mut offset) in [
            (Direction::Forward, 0),
            (Direction::Backward, buffer.len_bytes()),
        ] {
            let mut scan = ScanText::new(&buffer, direction);
            let mut remaining = PAGE_BYTES * 3;
            let mut actual: Vec<_> =
                std::iter::from_fn(|| scan.word(&mut offset, &mut remaining)).collect();
            if direction == Direction::Backward {
                actual.reverse();
            }
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn a_word_split_across_rope_chunks_is_found_whole() {
        let word = format!("prefix{}", "x".repeat(PAGE_BYTES * 2));
        let mut run = start(&format!("{word} pre|"), &[], Limits::default());
        assert!(run.0.chunks(0..word.len()).unwrap().count() > 1);
        assert!(press(&mut run, Direction::Forward));
        assert_eq!(run.0.to_string(), format!("{word} {word}"));
    }

    #[test]
    fn overlapping_prefixes_change_only_their_own_suffixes() {
        let mut run = start("fable about foo foody f|o|rest", &[], Limits::default());
        assert!(press(&mut run, Direction::Forward));
        assert_eq!(run.0.to_string(), "fable about foo foody foodyoodyrest");
        assert!(press(&mut run, Direction::Forward));
        assert_eq!(run.0.to_string(), "fable about foo foody foooorest");
        assert!(press(&mut run, Direction::Backward));
        assert_eq!(run.0.to_string(), "fable about foo foody foodyoodyrest");
    }
}
