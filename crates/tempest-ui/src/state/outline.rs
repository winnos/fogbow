use super::{
    documents::DocumentId,
    fuzzy::{PreparedCandidate, rank_cancellable},
    lsp::SymbolNode,
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

pub(super) const SYMBOL_LIMIT: usize = 50_000;

pub struct OutlineData {
    pub nodes: Vec<SymbolNode>,
    pub parent: Vec<Option<u32>>,
    pub truncated: bool,
    roots: Vec<u32>,
    children: Vec<Vec<u32>>,
    spans: Vec<CaretSpan>,
    candidates: Vec<PreparedCandidate>,
    humps: Vec<PreparedCandidate>,
}

impl OutlineData {
    /// Nodes arrive in preorder, with siblings in source order.
    pub fn new(mut nodes: Vec<SymbolNode>, truncated: bool) -> Self {
        let truncated = truncated || nodes.len() > SYMBOL_LIMIT;
        nodes.truncate(SYMBOL_LIMIT);
        let mut ancestors = Vec::new();
        let mut parent = Vec::with_capacity(nodes.len());
        let mut roots = Vec::new();
        let mut children = vec![Vec::new(); nodes.len()];
        for (index, node) in nodes.iter().enumerate() {
            ancestors.truncate(node.depth as usize);
            let enclosing: Option<u32> = ancestors.last().copied();
            parent.push(enclosing);
            match enclosing {
                Some(enclosing) => children[enclosing as usize].push(index as u32),
                None => roots.push(index as u32),
            }
            ancestors.push(index as u32);
        }
        let spans = caret_spans(&nodes);
        let candidates = nodes
            .iter()
            .map(|node| PreparedCandidate::new(&node.name))
            .collect();
        let humps = nodes
            .iter()
            .map(|node| {
                let mut previous = None;
                let letters: String = node
                    .name
                    .chars()
                    .filter(|ch| {
                        let head = previous.is_none_or(|p: char| {
                            !p.is_alphanumeric() || (p.is_lowercase() && ch.is_uppercase())
                        });
                        previous = Some(*ch);
                        head && ch.is_alphanumeric()
                    })
                    .collect();
                PreparedCandidate::new(&letters)
            })
            .collect();
        Self {
            nodes,
            parent,
            truncated,
            roots,
            children,
            spans,
            candidates,
            humps,
        }
    }

    pub fn path_at(&self, byte: usize) -> Vec<u32> {
        let mut path = Vec::new();
        let mut current = self.innermost_at(byte);
        while let Some(index) = current {
            let range = &self.nodes[index as usize].range;
            if range.start <= byte && byte <= range.end {
                path.push(index);
            }
            current = self.parent[index as usize];
        }
        path.reverse();
        path
    }

    pub fn innermost_at(&self, byte: usize) -> Option<u32> {
        self.lookup(byte, || {})
    }

    fn lookup(&self, byte: usize, mut visit: impl FnMut()) -> Option<u32> {
        let mut spans = self.spans.as_slice();
        while !spans.is_empty() {
            let mid = spans.len() / 2;
            let span = &spans[mid];
            visit();
            if byte < span.start {
                spans = &spans[..mid];
            } else if byte > span.end {
                spans = &spans[mid + 1..];
            } else {
                return Some(span.node);
            }
        }
        None
    }

    pub fn children(&self, parent: Option<u32>) -> Vec<u32> {
        self.child_indices(parent).to_vec()
    }

    pub(super) fn child_indices(&self, parent: Option<u32>) -> &[u32] {
        match parent {
            Some(parent) => self
                .children
                .get(parent as usize)
                .map_or(&[], Vec::as_slice),
            None => &self.roots,
        }
    }

    pub fn siblings(&self, node: u32) -> Vec<u32> {
        self.parent
            .get(node as usize)
            .map_or_else(Vec::new, |parent| self.children(*parent))
    }

    pub fn crumb_text(&self, byte: usize) -> String {
        self.path_at(byte)
            .iter()
            .map(|&node| self.nodes[node as usize].name.as_str())
            .collect::<Vec<_>>()
            .join(" › ")
    }

    /// Positions are UTF-8 offsets at the start of matched graphemes in the symbol name.
    pub fn matching(
        &self,
        query: &str,
        cancelled: impl Fn() -> bool,
    ) -> Option<Vec<(u32, Vec<usize>)>> {
        if cancelled() {
            return None;
        }
        if query.is_empty() {
            return Some(
                (0..self.nodes.len() as u32)
                    .map(|index| (index, Vec::new()))
                    .collect(),
            );
        }
        let mut matches = rank_cancellable(query, &self.candidates, &cancelled)?;
        let mut hump_match = vec![false; self.nodes.len()];
        for matched in rank_cancellable(query, &self.humps, &cancelled)? {
            hump_match[matched.index] = true;
        }
        matches.sort_by_key(|matched| Reverse((hump_match[matched.index], matched.matched.score)));
        (!cancelled()).then(|| {
            matches
                .into_iter()
                .map(|matched| {
                    (
                        matched.index as u32,
                        matched
                            .matched
                            .positions
                            .into_iter()
                            .map(|range| range.start)
                            .collect(),
                    )
                })
                .collect()
        })
    }
}

struct CaretSpan {
    start: usize,
    end: usize,
    node: u32,
}

// Resolve overlapping ranges once so a caret lookup only searches disjoint spans.
// At the same depth the later symbol wins, including at a shared endpoint.
fn caret_spans(nodes: &[SymbolNode]) -> Vec<CaretSpan> {
    let mut events = Vec::with_capacity(nodes.len() * 2);
    for (index, node) in nodes.iter().enumerate() {
        if node.range.start > node.range.end {
            continue;
        }
        let priority = (node.depth, node.range.start, index as u32);
        events.push((node.range.start, true, priority));
        if let Some(after_end) = node.range.end.checked_add(1) {
            events.push((after_end, false, priority));
        }
    }
    events.sort_unstable_by_key(|event| event.0);
    let mut active = BTreeSet::new();
    let mut spans = Vec::new();
    let mut winner = None;
    let mut start = 0;
    for events in events.chunk_by(|a, b| a.0 == b.0) {
        let byte = events[0].0;
        for &(_, entering, priority) in events {
            if entering {
                active.insert(priority);
            } else {
                active.remove(&priority);
            }
        }
        let next = active.last().map(|&(_, _, node)| node);
        if next != winner {
            if let Some(node) = winner {
                spans.push(CaretSpan {
                    start,
                    end: byte - 1,
                    node,
                });
            }
            start = byte;
            winner = next;
        }
    }
    if let Some(node) = winner {
        spans.push(CaretSpan {
            start,
            end: usize::MAX,
            node,
        });
    }
    spans
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NoLanguage,
    Waiting,
    NotRunning,
    Unavailable,
    Ready,
    Building,
}

impl Status {
    pub fn message(self) -> Option<&'static str> {
        match self {
            Self::NoLanguage => Some("No structure for this file"),
            Self::Waiting => Some("Waiting for language server…"),
            Self::NotRunning => Some("Language server is not running"),
            Self::Unavailable => Some("Structure unavailable"),
            Self::Ready => None,
            Self::Building => Some("Building outline…"),
        }
    }
}

pub struct Outline {
    pub version: u64,
    pub generation: u64,
    pub data: Arc<OutlineData>,
    pub shifts: Vec<(Range<usize>, Range<usize>)>,
}

impl Outline {
    pub fn live_byte(&self, byte: usize) -> usize {
        self.shifts.iter().fold(byte, |byte, (old, new)| {
            if byte < old.start {
                byte
            } else if byte >= old.end {
                new.end + (byte - old.end)
            } else {
                new.start
            }
        })
    }

    pub fn snapshot_byte(&self, byte: usize) -> usize {
        self.shifts.iter().rev().fold(byte, |byte, (old, new)| {
            if byte < new.start {
                byte
            } else if byte >= new.end {
                old.end + (byte - new.end)
            } else {
                old.start
            }
        })
    }
}

#[derive(Default)]
pub struct Outlines {
    entries: BTreeMap<DocumentId, Outline>,
}

impl Outlines {
    pub fn get(&self, id: DocumentId) -> Option<&Outline> {
        self.entries.get(&id)
    }

    pub fn get_mut(&mut self, id: DocumentId) -> Option<&mut Outline> {
        self.entries.get_mut(&id)
    }

    pub fn insert(&mut self, id: DocumentId, outline: Outline) {
        self.entries.insert(id, outline);
    }

    pub fn remove(&mut self, id: DocumentId) -> Option<Outline> {
        self.entries.remove(&id)
    }

    pub fn retain(&mut self, mut keep: impl FnMut(DocumentId, &mut Outline) -> bool) {
        self.entries.retain(|&id, outline| keep(id, outline));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::lsp::SymbolNode;

    fn symbol(name: &str, depth: u16, range: std::ops::Range<usize>) -> SymbolNode {
        SymbolNode {
            name: name.into(),
            detail: None,
            kind: 12,
            deprecated: false,
            selection: range.start..range.start,
            range,
            depth,
        }
    }

    fn outline() -> OutlineData {
        OutlineData::new(
            vec![
                symbol("Class", 0, 0..70),
                symbol("fooBar", 1, 10..29),
                symbol("local", 2, 15..20),
                symbol("farBelow", 1, 40..60),
                symbol("other", 0, 80..100),
            ],
            false,
        )
    }

    #[test]
    fn parent_index_follows_depth() {
        assert_eq!(outline().parent, [None, Some(0), Some(1), Some(0), None]);
    }

    #[test]
    fn path_runs_from_the_outermost_to_the_innermost_symbol() {
        let data = outline();
        assert_eq!(data.path_at(17), [0, 1, 2]);
        assert_eq!(data.crumb_text(17), "Class › fooBar › local");
    }

    #[test]
    fn caret_between_siblings_selects_their_parent() {
        let data = outline();
        assert_eq!(data.innermost_at(35), Some(0));
        assert_eq!(data.path_at(35), [0]);
    }

    #[test]
    fn caret_outside_the_outline_has_no_path() {
        let data = outline();
        assert!(data.path_at(75).is_empty());
        assert_eq!(data.innermost_at(101), None);
    }

    #[test]
    fn children_follow_position_order() {
        let data = outline();
        assert_eq!(data.children(None), [0, 4]);
        assert_eq!(data.children(Some(0)), [1, 3]);
        assert!(data.children(Some(2)).is_empty());
    }

    #[test]
    fn siblings_of_a_root_are_the_roots() {
        let data = outline();
        assert_eq!(data.siblings(4), [0, 4]);
        assert_eq!(data.siblings(3), [1, 3]);
    }

    #[test]
    fn camel_humps_match_with_original_name_positions() {
        let data = OutlineData::new(
            vec![symbol("fuzzyblob", 0, 0..1), symbol("fooBar", 0, 2..3)],
            false,
        );
        let matches = data.matching("fB", || false).unwrap();
        assert_eq!(matches[0], (1, vec![0, 3]));
        assert_eq!(matches[1].0, 0);
    }

    #[test]
    fn matching_stops_when_cancelled() {
        let checks = std::cell::Cell::new(0);
        let result = outline().matching("f", || {
            checks.set(checks.get() + 1);
            checks.get() >= 3
        });
        assert_eq!(result, None);
        assert_eq!(checks.get(), 3);
    }

    #[test]
    fn path_lookup_visits_logarithmically_many_ranges() {
        let count = 50_000usize;
        let data = OutlineData::new(
            (0..count)
                .map(|index| symbol("symbol", 0, index * 8..index * 8 + 2))
                .collect(),
            false,
        );

        let mut visits = 0;
        let index = data.lookup(31_337 * 8 + 1, || visits += 1).unwrap();
        assert_eq!(index, 31_337);
        let path = data.path_at(31_337 * 8 + 1);
        assert_eq!(path, [31_337]);
        assert!(
            visits <= count.ilog2() as usize + path.len(),
            "{visits} range visits"
        );
    }

    #[test]
    fn an_earlier_overlapping_symbol_remains_active_after_the_later_one_ends() {
        let data = OutlineData::new(
            vec![symbol("first", 0, 0..20), symbol("second", 0, 5..10)],
            false,
        );
        assert_eq!(data.path_at(10), [1]);
        assert_eq!(data.path_at(11), [0]);
    }

    #[test]
    fn edits_map_current_caret_positions_back_to_the_outline_snapshot() {
        let entry = Outline {
            version: 1,
            generation: 0,
            data: std::sync::Arc::new(outline()),
            shifts: vec![(28..28, 28..31), (2..4, 2..2)],
        };
        assert_eq!(entry.snapshot_byte(1), 1);
        assert_eq!(entry.snapshot_byte(2), 4);
        assert_eq!(entry.snapshot_byte(28), 28);
        assert_eq!(entry.data.innermost_at(entry.snapshot_byte(30)), Some(1));
    }

    #[test]
    fn live_and_snapshot_bytes_round_trip_outside_edited_spans() {
        let entry = Outline {
            version: 1,
            generation: 0,
            data: std::sync::Arc::new(outline()),
            shifts: vec![(28..28, 28..31), (2..4, 2..2)],
        };
        for (snapshot, live) in [(1, 1), (4, 2), (27, 25), (28, 29), (30, 31)] {
            assert_eq!(entry.live_byte(snapshot), live);
            assert_eq!(entry.snapshot_byte(live), snapshot);
        }
    }
}
