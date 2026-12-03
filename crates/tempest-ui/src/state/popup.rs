//! Picker list decisions consume the caller's visible query, including marked text.
use super::fuzzy::{PreparedCandidate, RankedMatch, rank, rank_cancellable};
use std::{ops::Range, path::PathBuf, sync::Arc};

#[derive(Clone, Debug)]
pub struct Item {
    pub text: String,
    pub enabled: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListState {
    Indexing,
    NoResults,
    Results,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Move,
    /// Index in the original items, independent of filtering and ranking.
    Accept(usize),
    Close,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Filter,
    InputOnly,
    ListOnly,
}
#[derive(Clone)]
pub struct Popup {
    pub mode: Mode,
    pub items: Arc<[Item]>,
    pub filtered: Arc<[RankedMatch]>,
    /// Row in the filtered view, never a disabled item.
    pub selected: Option<usize>,
    pub visible: Range<usize>,
    query: String,
    max_visible: usize,
    indexing: bool,
}
impl Popup {
    pub fn new(items: Vec<Item>, max_visible: usize) -> Self {
        let mut popup = Self {
            mode: Mode::Filter,
            items: items.into(),
            filtered: Arc::from([]),
            selected: None,
            visible: 0..0,
            query: String::new(),
            max_visible: max_visible.max(1),
            indexing: false,
        };
        popup.refilter();
        popup
    }
    pub fn input_only() -> Self {
        let mut popup = Self::new(Vec::new(), 1);
        popup.mode = Mode::InputOnly;
        popup
    }
    pub fn list_only(items: Vec<Item>, max_visible: usize) -> Self {
        let mut popup = Self::new(items, max_visible);
        popup.mode = Mode::ListOnly;
        popup
    }
    pub fn indexing(max_visible: usize) -> Self {
        let mut popup = Self::new(Vec::new(), max_visible);
        popup.indexing = true;
        popup
    }
    pub fn query(&self) -> &str {
        &self.query
    }
    pub fn state(&self) -> ListState {
        if self.indexing {
            ListState::Indexing
        } else if self.filtered.is_empty() {
            ListState::NoResults
        } else {
            ListState::Results
        }
    }
    pub fn set_items(&mut self, items: Vec<Item>) {
        self.items = items.into();
        self.indexing = false;
        self.refilter();
    }
    pub fn filter(&mut self, visible_query: &str) {
        if self.query != visible_query {
            self.query = visible_query.to_owned();
            self.refilter();
        }
    }
    pub fn set_ranked(&mut self, query: &str, matched: Vec<RankedMatch>) {
        self.query = query.to_owned();
        self.filtered = matched.into();
        self.selected = (0..self.filtered.len()).find(|row| self.enabled(*row));
        self.visible = 0..self.filtered.len().min(self.max_visible);
        self.reveal_selection();
    }
    fn refilter(&mut self) {
        self.filtered = rank(
            &self.query,
            self.items.iter().map(|item| item.text.as_str()),
        )
        .into();
        self.selected = (0..self.filtered.len()).find(|row| self.enabled(*row));
        self.visible = 0..self.filtered.len().min(self.max_visible);
        self.reveal_selection();
    }
    fn enabled(&self, row: usize) -> bool {
        self.filtered
            .get(row)
            .is_some_and(|m| self.items[m.index].enabled)
    }
    fn reveal_selection(&mut self) {
        if let Some(row) = self.selected {
            let start = if row < self.visible.start {
                row
            } else if row >= self.visible.end {
                row + 1 - self.max_visible
            } else {
                self.visible.start
            };
            self.visible = start..(start + self.max_visible).min(self.filtered.len());
        }
    }
    pub fn select(&mut self, row: usize) -> Effect {
        if !self.enabled(row) || self.selected == Some(row) {
            return Effect::None;
        }
        self.selected = Some(row);
        self.reveal_selection();
        Effect::Move
    }
    fn step(&mut self, forward: bool) -> Effect {
        let count = self.filtered.len();
        for step in 1..=count {
            let row = if forward {
                self.selected.map_or(step - 1, |row| (row + step) % count)
            } else {
                (self.selected.unwrap_or(0) + count - step) % count
            };
            if self.enabled(row) {
                return self.select(row);
            }
        }
        Effect::None
    }
    fn page(&mut self, forward: bool) -> Effect {
        let Some(row) = self.selected else {
            return Effect::None;
        };
        let distance = self.max_visible - 1;
        let target = if forward {
            row.saturating_add(distance).min(self.filtered.len() - 1)
        } else {
            row.saturating_sub(distance)
        };
        let next = if forward {
            (target..self.filtered.len())
                .find(|row| self.enabled(*row))
                .or_else(|| (0..target).rev().find(|row| self.enabled(*row)))
        } else {
            (0..=target)
                .rev()
                .find(|row| self.enabled(*row))
                .or_else(|| (target + 1..self.filtered.len()).find(|row| self.enabled(*row)))
        };
        next.map_or(Effect::None, |row| self.select(row))
    }
    pub fn key(&mut self, key: &str) -> Effect {
        match key {
            "up" => self.step(false),
            "down" => self.step(true),
            "pageup" => self.page(false),
            "pagedown" => self.page(true),
            "enter" => self
                .selected
                .filter(|row| self.enabled(*row))
                .map_or(Effect::None, |row| Effect::Accept(self.filtered[row].index)),
            "escape" => Effect::Close,
            _ => Effect::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(text: &str, enabled: bool) -> Item {
        Item {
            text: text.into(),
            enabled,
        }
    }
    #[test]
    fn arrows_wrap_and_skip_disabled_rows() {
        let mut popup = Popup::new(
            vec![
                item("a", true),
                item("b", false),
                item("c", true),
                item("d", false),
            ],
            3,
        );
        assert_eq!(popup.selected, Some(0));
        for (key, row) in [("up", 2), ("down", 0), ("down", 2), ("down", 0)] {
            assert_eq!(popup.key(key), Effect::Move);
            assert_eq!(popup.selected, Some(row));
        }
        assert_eq!(popup.key("enter"), Effect::Accept(0));
        assert_eq!(popup.key("tab"), Effect::None);
        assert_eq!(popup.key("escape"), Effect::Close);
        popup.set_items(vec![item("disabled", false)]);
        for key in ["up", "down", "pageup", "pagedown", "enter"] {
            assert_eq!(popup.key(key), Effect::None);
            assert_eq!(popup.selected, None);
        }
    }
    #[test]
    fn filter_change_resets_selection_to_best_match() {
        let mut popup = Popup::new(
            vec![
                item("src/user/entry.ts", true),
                item("src/user.ts", true),
                item("other.ts", true),
            ],
            3,
        );
        popup.select(2);
        popup.filter("user");
        assert_eq!(popup.selected, Some(0));
        assert_eq!(popup.key("enter"), Effect::Accept(1));
        let best = &popup.filtered[0];
        assert_eq!(
            best.matched
                .positions
                .iter()
                .map(|r| &popup.items[best.index].text[r.clone()])
                .collect::<String>(),
            "user"
        );
        popup.key("down");
        popup.filter("user");
        assert_eq!(
            popup.selected,
            Some(1),
            "an unchanged visible query keeps selection"
        );
        popup.filter("other");
        assert_eq!(popup.selected, Some(0));
        assert_eq!(popup.key("enter"), Effect::Accept(2));
    }
    #[test]
    fn visible_window_follows_selection() {
        let mut popup = Popup::new(
            ["a", "b", "c", "d", "e", "f", "g"]
                .iter()
                .map(|s| item(s, true))
                .collect(),
            3,
        );
        assert_eq!(popup.visible, 0..3);
        for _ in 0..3 {
            popup.key("down");
        }
        assert_eq!(popup.selected, Some(3));
        assert_eq!(popup.visible, 1..4);
        popup.key("pagedown");
        assert_eq!(popup.selected, Some(5));
        assert_eq!(popup.visible, 3..6);
        popup.key("down");
        assert_eq!(popup.visible, 4..7);
        assert_eq!(popup.key("pagedown"), Effect::None);
        assert_eq!(popup.selected, Some(6), "page navigation clamps");
        popup.key("pageup");
        assert_eq!(popup.selected, Some(4));
        popup.key("pageup");
        assert_eq!(popup.visible, 2..5);
        popup.key("pageup");
        assert_eq!(popup.visible, 0..3);
        assert_eq!(popup.selected, Some(0));
        assert_eq!(popup.key("pageup"), Effect::None);
        popup.key("up");
        assert_eq!(popup.visible, 4..7, "arrow wrap reveals the last row");
        let mut single = Popup::new(vec![item("a", true), item("b", true)], 1);
        assert_eq!(single.key("pagedown"), Effect::None);
        assert_eq!(single.selected, Some(0));
        single.key("down");
        assert_eq!(single.visible, 1..2);
    }
    #[test]
    fn enter_on_empty_result_does_nothing() {
        let mut popup = Popup::new(vec![item("user.ts", true)], 3);
        popup.filter("missing");
        assert_eq!(popup.state(), ListState::NoResults);
        assert_eq!(popup.selected, None);
        assert_eq!(popup.visible, 0..0);
        assert_eq!(popup.key("enter"), Effect::None);
        assert_eq!(Popup::new(Vec::new(), 3).key("enter"), Effect::None);
    }
    #[test]
    fn indexing_state_shows_until_items_arrive() {
        let mut popup = Popup::indexing(3);
        popup.filter("usẻ");
        assert_eq!(popup.state(), ListState::Indexing);
        assert_eq!(popup.key("enter"), Effect::None);
        popup.set_items(vec![item("other.ts", true), item("user.service.ts", true)]);
        assert_eq!(popup.state(), ListState::Results);
        assert_eq!(popup.filtered.len(), 1);
        assert_eq!(popup.key("enter"), Effect::Accept(1));
        popup.set_items(Vec::new());
        assert_eq!(popup.state(), ListState::NoResults);
        assert_eq!(popup.key("enter"), Effect::None);
    }
}

/// Commands use the editor context captured before the query takes focus.
pub fn palette(
    context: &super::actions::ActionContext,
    max_visible: usize,
) -> (Popup, Vec<super::actions::ActionId>) {
    let actions: Vec<_> = super::actions::ACTIONS
        .iter()
        .filter(|spec| spec.is_built() && spec.palette_listable)
        .map(|spec| spec.id)
        .collect();
    let items = actions
        .iter()
        .map(|id| Item {
            text: id.spec().title.into(),
            enabled: id.spec().enabled(context, true),
        })
        .collect();
    (Popup::new(items, max_visible), actions)
}

/// Built off-thread. The empty-query result is retained for immediate reopen.
pub struct Files {
    pub skipped: usize,
    pub root: PathBuf,
    pub paths: Vec<PathBuf>,
    pub initial: Popup,
    candidates: Vec<PreparedCandidate>,
}
impl Files {
    pub fn new(root: PathBuf, paths: Vec<PathBuf>, max_visible: usize) -> Self {
        Self::with_labels(root, paths, max_visible, |path| {
            path.to_string_lossy().into_owned()
        })
    }

    pub(crate) fn with_labels(
        root: PathBuf,
        paths: Vec<PathBuf>,
        max_visible: usize,
        label: impl Fn(&std::path::Path) -> String,
    ) -> Self {
        let items: Vec<_> = paths
            .iter()
            .map(|path| Item {
                text: label(path),
                enabled: true,
            })
            .collect();
        let candidates = items
            .iter()
            .map(|item| PreparedCandidate::new(&item.text))
            .collect();
        Self {
            skipped: 0,
            root,
            paths,
            candidates,
            initial: Popup::new(items, max_visible),
        }
    }
    pub fn matching(&self, visible_query: &str) -> Popup {
        self.matching_cancellable(visible_query, || false)
            .expect("uncancelled file match")
    }
    pub fn matching_cancellable(
        &self,
        visible_query: &str,
        cancelled: impl Fn() -> bool,
    ) -> Option<Popup> {
        if cancelled() {
            return None;
        }
        let mut result = self.initial.clone();
        if !visible_query.is_empty() {
            result.query = visible_query.to_owned();
            result.filtered = rank_cancellable(visible_query, &self.candidates, cancelled)?.into();
            result.selected = (!result.filtered.is_empty()).then_some(0);
            result.visible = 0..result.filtered.len().min(result.max_visible);
        }
        Some(result)
    }
}

/// One-based Unicode scalar coordinates, matching the status bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineColumn {
    pub line: usize,
    pub column: usize,
}
impl LineColumn {
    pub fn parse(query: &str, current_line: usize) -> Option<Self> {
        let number = |text: &str| {
            (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
                .then(|| {
                    text.bytes().fold(0usize, |n, digit| {
                        n.saturating_mul(10).saturating_add((digit - b'0') as usize)
                    })
                })
                .map(|n| n.max(1))
        };
        let (line, column) = match query.trim().split_once(':') {
            Some((line, column)) => (
                if line.is_empty() {
                    current_line
                } else {
                    number(line)?
                },
                number(column)?,
            ),
            None => (number(query.trim())?, 1),
        };
        Some(Self { line, column })
    }
    pub fn byte(self, buffer: &tempest_text::Buffer) -> usize {
        use unicode_segmentation::UnicodeSegmentation;
        let row = self.line.saturating_sub(1).min(buffer.line_count() - 1);
        let text = buffer.line(row).unwrap().to_string();
        let text = text.strip_suffix('\n').unwrap_or(&text);
        let column = text
            .char_indices()
            .nth(self.column.saturating_sub(1))
            .map_or(text.len(), |(byte, _)| byte);
        let snapped = if column == text.len() {
            column
        } else {
            text.grapheme_indices(true)
                .map(|(byte, _)| byte)
                .take_while(|&byte| byte <= column)
                .last()
                .unwrap_or(0)
        };
        buffer.line_to_byte(row) + snapped
    }
}
