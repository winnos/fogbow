//! Source results stay in their own order. All takes a slice from each source.
use super::{actions::ActionId, popup, symbols};
use std::{path::PathBuf, sync::Arc};
use tempest_project::SearchMatch;

pub const TEXT_MIN_CHARS: usize = 3;
pub const TEXT_TAB_CAP: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    All,
    Classes,
    Files,
    Symbols,
    Actions,
    Text,
}

impl Tab {
    pub const ORDER: [Self; 6] = [
        Self::All,
        Self::Classes,
        Self::Files,
        Self::Symbols,
        Self::Actions,
        Self::Text,
    ];

    pub fn next(self, backward: bool) -> Self {
        let index = Self::ORDER.iter().position(|tab| *tab == self).unwrap();
        let offset = if backward { Self::ORDER.len() - 1 } else { 1 };
        Self::ORDER[(index + offset) % Self::ORDER.len()]
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Classes => "Classes",
            Self::Files => "Files",
            Self::Symbols => "Symbols",
            Self::Actions => "Actions",
            Self::Text => "Text",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Heading(Tab),
    Result { source: Tab, index: usize },
    More(Tab),
    State(Tab, &'static str),
}

#[derive(Default)]
pub enum SourceState<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Unavailable(&'static str),
}

impl<T> SourceState<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(result) => Some(result),
            _ => None,
        }
    }

    fn message(&self) -> Option<&'static str> {
        match self {
            Self::Loading => Some("Searching…"),
            Self::Unavailable(message) => Some(message),
            _ => None,
        }
    }
}

pub struct FileRows {
    pub index: Arc<popup::Files>,
    pub ranked: popup::Popup,
}

pub struct ActionRows {
    pub ids: Vec<ActionId>,
    pub ranked: popup::Popup,
}

pub struct TextRow {
    pub path: Arc<PathBuf>,
    pub matched: SearchMatch,
}

pub struct TextRows {
    pub rows: Vec<TextRow>,
    /// The limit used for this answer. All may need a larger search on Text.
    pub limit: usize,
}

pub enum Answer {
    Files(SourceState<FileRows>),
    Symbols(SourceState<Arc<Vec<symbols::Row>>>),
    Text(SourceState<TextRows>),
}

pub struct Model {
    pub tab: Tab,
    pub generation: u64,
    pub query: String,
    pub recent: FileRows,
    pub files: SourceState<FileRows>,
    pub symbols: SourceState<Arc<Vec<symbols::Row>>>,
    pub actions: ActionRows,
    pub text: SourceState<TextRows>,
    pub rows: Vec<Row>,
    pub selected: Option<usize>,
}

impl Model {
    pub fn new(recent: Arc<popup::Files>, actions: ActionRows) -> Self {
        Self {
            tab: Tab::All,
            generation: 0,
            query: String::new(),
            recent: FileRows {
                ranked: recent.initial.clone(),
                index: recent,
            },
            files: SourceState::Idle,
            symbols: SourceState::Idle,
            actions,
            text: SourceState::Idle,
            rows: Vec::new(),
            selected: None,
        }
    }

    pub fn set_query(&mut self, query: String) -> bool {
        if self.query == query {
            return false;
        }
        self.generation += 1;
        self.query = query;
        self.files = SourceState::Idle;
        self.symbols = SourceState::Idle;
        self.text = SourceState::Idle;
        self.rows.clear();
        self.selected = None;
        true
    }

    pub fn accept(&mut self, generation: u64, answer: Answer) -> bool {
        if generation != self.generation {
            return false;
        }
        match answer {
            Answer::Files(rows) => self.files = rows,
            Answer::Symbols(rows) => self.symbols = rows,
            Answer::Text(rows) => self.text = rows,
        }
        true
    }

    pub fn file_rows(&self) -> Option<&FileRows> {
        if self.tab == Tab::All && self.query.is_empty() {
            Some(&self.recent)
        } else {
            self.files.ready()
        }
    }

    pub fn selected_row(&self) -> Option<Row> {
        self.selected
            .and_then(|index| self.rows.get(index).copied())
    }

    pub fn selectable(&self, row: Row) -> bool {
        match row {
            Row::Result {
                source: Tab::Actions,
                index,
            } => {
                let ranked = &self.actions.ranked;
                ranked.items[ranked.filtered[index].index].enabled
            }
            Row::Result { .. } | Row::More(_) => true,
            Row::Heading(_) | Row::State(_, _) => false,
        }
    }

    pub fn move_selection(&mut self, backward: bool, count: usize) {
        let Some(start) = self.selected else { return };
        let selectable = |&index: &usize| self.selectable(self.rows[index]);
        let next = if backward {
            (0..start).rev().filter(selectable).take(count).last()
        } else {
            (start + 1..self.rows.len())
                .filter(selectable)
                .take(count)
                .last()
        };
        if let Some(next) = next {
            self.selected = Some(next);
        }
    }

    pub fn switch_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.selected = None;
        }
    }

    pub fn layout(&mut self, section_rows: usize) {
        let selected = self.selected_row();
        let mut rows = Vec::new();
        if self.tab == Tab::All {
            if self.query.is_empty() {
                self.append_section(Tab::Files, section_rows, &mut rows);
            } else {
                for &tab in &Tab::ORDER[1..] {
                    if tab != Tab::Text || self.query.chars().count() >= TEXT_MIN_CHARS {
                        self.append_section(tab, section_rows, &mut rows);
                    }
                }
            }
        } else {
            self.append_section(self.tab, usize::MAX, &mut rows);
        }
        self.selected = selected
            .filter(|&row| self.selectable(row))
            .and_then(|row| rows.iter().position(|candidate| *candidate == row))
            .or_else(|| rows.iter().position(|&row| self.selectable(row)));
        self.rows = rows;
    }

    fn append_section(&self, source: Tab, cap: usize, rows: &mut Vec<Row>) {
        let start = rows.len();
        let mut append = |indices: &mut dyn Iterator<Item = usize>| {
            rows.extend(indices.take(cap).map(|index| Row::Result { source, index }));
            if indices.next().is_some() {
                rows.push(Row::More(source));
            }
        };
        let message = match source {
            Tab::Classes | Tab::Symbols => {
                if let Some(symbols) = self.symbols.ready() {
                    append(&mut symbols.iter().enumerate().filter_map(|(index, row)| {
                        (source == Tab::Symbols || row.kind.is_some_and(is_class_kind))
                            .then_some(index)
                    }));
                }
                self.symbols.message()
            }
            Tab::Files => {
                if let Some(files) = self.file_rows() {
                    append(&mut (0..files.ranked.filtered.len()));
                    None
                } else {
                    self.files.message()
                }
            }
            Tab::Actions => {
                append(&mut (0..self.actions.ranked.filtered.len()));
                None
            }
            Tab::Text => {
                if let Some(text) = self.text.ready() {
                    append(&mut (0..text.rows.len()));
                }
                self.text.message()
            }
            Tab::All => None,
        };
        if let Some(message) = message {
            rows.push(Row::State(source, message));
        }
        if self.tab == Tab::All && start < rows.len() {
            rows.insert(start, Row::Heading(source));
        }
    }
}

pub fn is_class_kind(kind: u32) -> bool {
    matches!(kind, 5 | 10 | 11 | 23)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Arc<popup::Files> {
        Arc::new(popup::Files::new(
            PathBuf::new(),
            names.iter().map(PathBuf::from).collect(),
            8,
        ))
    }

    fn model() -> Model {
        Model::new(
            files(&["recent.ts", "older.ts"]),
            ActionRows {
                ids: vec![ActionId::OpenRecent],
                ranked: popup::Popup::new(
                    vec![popup::Item {
                        text: "Recent Files".into(),
                        enabled: true,
                    }],
                    8,
                ),
            },
        )
    }

    #[test]
    fn tab_and_shift_tab_cycle_the_six_tabs_in_order_and_wrap() {
        let order = [
            Tab::All,
            Tab::Classes,
            Tab::Files,
            Tab::Symbols,
            Tab::Actions,
            Tab::Text,
        ];
        let mut current = Tab::All;
        for next in order.into_iter().cycle().skip(1).take(6) {
            assert_eq!(current.next(false), next);
            assert_eq!(next.next(true), current);
            current = next;
        }
    }

    #[test]
    fn all_lists_sections_in_tab_order_capped_with_a_more_row() {
        let mut model = model();
        let index = files(&["file.ts", "file2.ts"]);
        model.set_query("file".into());
        model.accept(
            model.generation,
            Answer::Files(SourceState::Ready(FileRows {
                ranked: index.matching("file"),
                index,
            })),
        );
        model.text = SourceState::Loading;
        model.layout(1);
        assert_eq!(
            model.rows,
            [
                Row::Heading(Tab::Files),
                Row::Result {
                    source: Tab::Files,
                    index: 0
                },
                Row::More(Tab::Files),
                Row::Heading(Tab::Actions),
                Row::Result {
                    source: Tab::Actions,
                    index: 0
                },
                Row::Heading(Tab::Text),
                Row::State(Tab::Text, "Searching…"),
            ]
        );
        assert_eq!(model.selected, Some(1));
        model.move_selection(false, 20);
        assert_eq!(model.selected, Some(4));
        model.symbols = SourceState::Loading;
        model.layout(1);
        assert_eq!(
            model.selected_row(),
            Some(Row::Result {
                source: Tab::Actions,
                index: 0
            })
        );
    }

    #[test]
    fn text_joins_all_only_from_three_characters() {
        let mut model = model();
        for (query, visible) in [("éé", false), ("ééé", true)] {
            model.set_query(query.into());
            model.text = SourceState::Loading;
            model.layout(5);
            assert_eq!(model.rows.contains(&Row::Heading(Tab::Text)), visible);
        }
    }

    #[test]
    fn an_empty_query_shows_recent_files_on_all() {
        let mut model = model();
        model.layout(5);
        assert_eq!(
            model.rows,
            [
                Row::Heading(Tab::Files),
                Row::Result {
                    source: Tab::Files,
                    index: 0
                },
                Row::Result {
                    source: Tab::Files,
                    index: 1
                },
            ]
        );
        assert_eq!(
            model.file_rows().unwrap().index.paths[0],
            PathBuf::from("recent.ts")
        );
    }

    #[test]
    fn classes_are_the_class_interface_enum_and_struct_kinds() {
        assert_eq!(
            (1..=26)
                .filter(|&kind| is_class_kind(kind))
                .collect::<Vec<_>>(),
            [5, 10, 11, 23]
        );
    }

    #[test]
    fn answers_survive_a_tab_switch_but_an_older_generation_is_dropped() {
        let mut model = model();
        model.set_query("one".into());
        let old = model.generation;
        model.set_query("two".into());
        assert!(!model.accept(old, Answer::Symbols(SourceState::Loading)));
        assert!(matches!(model.symbols, SourceState::Idle));
        assert!(model.accept(
            model.generation,
            Answer::Symbols(SourceState::Ready(Arc::default()))
        ));
        model.switch_tab(Tab::Classes);
        assert!(model.symbols.ready().is_some());
    }
}
