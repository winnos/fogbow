//! Selection in the clipboard history's filtered, newest-first rows.

use std::{
    collections::HashSet,
    sync::{Arc, OnceLock},
};

use super::{clipboard_history::prefix, fuzzy::fold_text};

pub struct SearchEntry {
    pub id: u64,
    text: Arc<str>,
    // Build the popup's key on the worker and reuse it for later queries.
    folded: OnceLock<String>,
}

impl SearchEntry {
    pub fn new(id: u64, text: Arc<str>) -> Self {
        Self {
            id,
            text,
            folded: OnceLock::new(),
        }
    }

    fn key(&self) -> &str {
        self.folded
            .get_or_init(|| fold_text(prefix(&self.text)).to_lowercase())
    }
}

pub fn matching_cancellable(
    entries: &[Arc<SearchEntry>],
    query: &str,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<u64>> {
    let query = fold_text(query).to_lowercase();
    let mut shown = Vec::new();
    for entry in entries {
        if cancelled() {
            return None;
        }
        if entry.key().contains(&query) {
            shown.push(entry.id);
        }
    }
    Some(shown)
}

pub(crate) fn matching_warm(entries: &[Arc<SearchEntry>], query: &str) -> Option<Vec<u64>> {
    if !entries.iter().all(|entry| entry.folded.get().is_some()) {
        return None;
    }
    let query = fold_text(query).to_lowercase();
    Some(
        entries
            .iter()
            .filter(|entry| entry.folded.get().is_some_and(|key| key.contains(&query)))
            .map(|entry| entry.id)
            .collect(),
    )
}

#[derive(Default)]
pub struct Picks {
    anchor: Option<(usize, u64)>,
    cursor: Option<(usize, u64)>,
    ids: HashSet<u64>,
}

impl Picks {
    pub fn cursor(&self) -> Option<usize> {
        self.cursor.map(|(row, _)| row)
    }

    pub fn contains(&self, id: u64) -> bool {
        self.ids.contains(&id)
    }

    pub(crate) fn cursor_needs_ring(&self, row: usize) -> bool {
        self.cursor.is_some_and(|(cursor, id)| {
            cursor == row && (self.ids.len() > 1 || !self.ids.contains(&id))
        })
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn select(&mut self, row: usize, id: u64) {
        self.anchor = Some((row, id));
        self.cursor = self.anchor;
        self.ids.clear();
        self.ids.insert(id);
    }

    pub fn extend(&mut self, row: usize, shown: &[u64]) {
        let (anchor, _) = *self.anchor.get_or_insert((row, shown[row]));
        self.cursor = Some((row, shown[row]));
        self.ids.clear();
        self.ids
            .extend(shown[anchor.min(row)..=anchor.max(row)].iter().copied());
    }

    pub fn toggle(&mut self, row: usize, id: u64) {
        self.anchor = Some((row, id));
        self.cursor = self.anchor;
        if !self.ids.remove(&id) {
            self.ids.insert(id);
        }
    }

    pub fn picked<'a>(&'a self, shown: &'a [u64]) -> impl Iterator<Item = u64> + 'a {
        shown.iter().copied().filter(|id| self.contains(*id))
    }

    pub fn retain(&mut self, shown: &[u64]) {
        self.ids = self.picked(shown).collect();
        let locate = |(_, id)| {
            shown
                .iter()
                .position(|&shown| shown == id)
                .map(|row| (row, id))
        };
        self.cursor = self.cursor.and_then(locate).or_else(|| {
            shown
                .iter()
                .copied()
                .enumerate()
                .find(|(_, id)| self.contains(*id))
        });
        self.anchor = self.anchor.and_then(locate).or(self.cursor);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::state::clipboard_history::FILTER_PREFIX_BYTES;

    const SHOWN: [u64; 4] = [4, 8, 2, 9];

    #[test]
    fn shift_extends_a_range_from_the_anchor_in_either_direction() {
        let mut picks = Picks::default();
        picks.select(2, SHOWN[2]);
        picks.extend(0, &SHOWN);
        assert!(picks.picked(&SHOWN).eq([4, 8, 2]));
        assert_eq!(picks.cursor(), Some(0));
        picks.extend(3, &SHOWN);
        assert!(picks.picked(&SHOWN).eq([2, 9]));
        assert_eq!(picks.cursor(), Some(3));
    }

    #[test]
    fn command_click_toggles_one_row_and_keeps_the_others() {
        let mut picks = Picks::default();
        picks.select(0, SHOWN[0]);
        picks.toggle(2, SHOWN[2]);
        picks.toggle(3, SHOWN[3]);
        picks.toggle(2, SHOWN[2]);
        assert!(picks.picked(&SHOWN).eq([4, 9]));
    }

    #[test]
    fn a_plain_move_collapses_the_picks_to_one_row() {
        let mut picks = Picks::default();
        picks.extend(0, &SHOWN);
        picks.extend(3, &SHOWN);
        picks.select(1, SHOWN[1]);
        assert!(picks.picked(&SHOWN).eq([8]));
    }

    #[test]
    fn picked_rows_come_back_in_list_order() {
        let mut picks = Picks::default();
        picks.toggle(3, SHOWN[3]);
        picks.toggle(0, SHOWN[0]);
        picks.toggle(2, SHOWN[2]);
        assert!(picks.picked(&SHOWN).eq([4, 2, 9]));
    }

    #[test]
    fn picks_drop_rows_the_filter_hides() {
        let mut picks = Picks::default();
        picks.select(1, SHOWN[1]);
        picks.extend(3, &SHOWN);
        picks.retain(&[4, 9]);
        assert!(picks.picked(&SHOWN).eq([9]));
        assert_eq!(picks.cursor(), Some(1));
        picks.extend(0, &[4, 9]);
        assert!(picks.picked(&SHOWN).eq([4, 9]));
    }

    #[test]
    fn the_search_folds_the_bounded_utf8_prefix_in_list_order() {
        let long = "a".repeat(FILTER_PREFIX_BYTES - 1) + "é outside";
        let entries = [
            Arc::new(SearchEntry::new(8, "Bản ĐỒ".into())),
            Arc::new(SearchEntry::new(2, long.into())),
            Arc::new(SearchEntry::new(4, "ba\u{309}n đo\u{302}\u{300}".into())),
        ];
        assert_eq!(
            matching_cancellable(&entries, "ban do", || false),
            Some(vec![8, 4])
        );
        assert_eq!(
            matching_cancellable(&entries, "outside", || false),
            Some(vec![])
        );
        assert_eq!(matching_cancellable(&entries, "ae", || false), Some(vec![]));
        let scanned = Cell::new(0);
        assert_eq!(
            matching_cancellable(&entries, "ban do", || {
                let row = scanned.get();
                scanned.set(row + 1);
                row == 1
            }),
            None
        );
        assert_eq!(scanned.get(), 2);
    }
}
