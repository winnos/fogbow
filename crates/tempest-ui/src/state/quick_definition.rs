use super::{
    editor::LONG_LINE_BYTES,
    file_policy::FILE_THRESHOLDS,
    lsp::{Definition, DefinitionTarget},
    navigation::Request,
    symbols::distinct_targets,
};
use std::{collections::VecDeque, ops::Range};
use tempest_syntax::{
    LanguageConfig, SyntaxState, TreeSnapshot,
    declaration::{MAX_ROWS, Peek, peek},
};
use tempest_text::Buffer;

const CONTEXT_ROWS: usize = 8;
const CACHE_SIZE: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Loading,
    Ready,
    Empty,
    Unreadable,
}

pub enum Scroll {
    Rows(isize),
    Pages(isize),
    Home,
    End,
}

pub struct Loaded {
    pub buffer: Buffer,
    pub peek: Peek,
    pub label: String,
    pub target_row: usize,
}

impl Loaded {
    /// Build on a background executor when a fresh parse is needed. A non-empty
    /// target range is highlighted as answered; an empty one marks the identifier.
    pub fn new(
        buffer: Buffer,
        tree: Option<&TreeSnapshot>,
        language: Option<&LanguageConfig>,
        target: Range<usize>,
        label: String,
    ) -> Self {
        let byte = target.start;
        let language = language.filter(|_| {
            FILE_THRESHOLDS
                .mode(buffer.len_bytes() as u64)
                .language_features_enabled()
        });
        let fresh = if tree.is_none() {
            language
                .and_then(|language| SyntaxState::new(language, &buffer).ok())
                .map(|syntax| syntax.snapshot())
        } else {
            None
        };
        let tree = language.and(tree.or(fresh.as_ref()));
        let mut peek = peek(tree, language, &buffer, byte, MAX_ROWS, CONTEXT_ROWS);
        if !target.is_empty() {
            peek.name = Some(target);
        }
        let target_row = buffer.byte_to_line(byte);
        Self {
            buffer,
            peek,
            label,
            target_row,
        }
    }

    /// Source bytes for the preview painter, clipped before tab expansion and shaping.
    pub fn line_range(&self, row: usize) -> Range<usize> {
        let line_start = self.buffer.line_to_byte(row);
        let line_end = self.buffer.line_to_byte(row.saturating_add(1));
        let mut start = line_start;
        if row == self.target_row
            && let Some(name) = &self.peek.name
            && name.end > line_start.saturating_add(LONG_LINE_BYTES)
        {
            start = name
                .start
                .saturating_sub(LONG_LINE_BYTES / 2)
                .max(line_start);
            while !self.buffer.is_char_boundary(start) {
                start += 1;
            }
        }
        let mut end = start.saturating_add(LONG_LINE_BYTES).min(line_end);
        while !self.buffer.is_char_boundary(end) {
            end -= 1;
        }
        start..end
    }
}

pub struct Session {
    pub origin: Request,
    pub status: Status,
    targets: Vec<DefinitionTarget>,
    ends: Vec<Option<tempest_lsp::sync::Position>>,
    index: usize,
    loaded: VecDeque<(usize, Loaded)>,
    top_row: Option<usize>,
}

impl Session {
    pub fn new(origin: Request) -> Self {
        Self {
            origin,
            status: Status::Loading,
            targets: Vec::new(),
            ends: Vec::new(),
            index: 0,
            loaded: VecDeque::new(),
            top_row: None,
        }
    }

    pub fn set_targets(&mut self, targets: Vec<DefinitionTarget>) {
        self.set_ranged_targets(targets.into_iter().map(|target| (target, None)).collect());
    }

    pub fn set_definitions(&mut self, definitions: Vec<Definition>) {
        self.set_ranged_targets(
            definitions
                .into_iter()
                .map(|definition| (definition.target, Some(definition.end)))
                .collect(),
        );
    }

    /// Keep each distinct target with the range end of its first answer.
    fn set_ranged_targets(
        &mut self,
        targets: Vec<(DefinitionTarget, Option<tempest_lsp::sync::Position>)>,
    ) {
        self.targets = distinct_targets(targets.iter().map(|(target, _)| target.clone()).collect());
        self.ends = self
            .targets
            .iter()
            .map(|target| {
                targets.iter().find_map(|(seen, end)| {
                    (seen.key == target.key
                        && seen.position == target.position
                        && seen.encoding == target.encoding)
                        .then_some(*end)
                        .flatten()
                })
            })
            .collect();
        self.index = 0;
        self.loaded.clear();
        self.top_row = None;
        self.status = if self.targets.is_empty() {
            Status::Empty
        } else {
            Status::Loading
        };
    }

    pub fn complete_target(&mut self, index: usize, loaded: Option<Loaded>) {
        if self.status != Status::Loading || self.index() != Some(index) {
            return;
        }
        if let Some(loaded) = loaded {
            if self.loaded.len() == CACHE_SIZE {
                self.loaded.pop_front();
            }
            self.loaded.push_back((index, loaded));
            self.status = Status::Ready;
        } else {
            self.status = Status::Unreadable;
        }
    }

    pub fn counter(&self) -> Option<String> {
        let count = self.targets.len();
        (count > 1).then(|| format!("{} of {count}", self.index + 1))
    }

    pub fn step(&mut self, forward: bool) -> bool {
        let count = self.targets.len();
        if count < 2 {
            return false;
        }
        self.index = if forward {
            (self.index + 1) % count
        } else {
            self.index.checked_sub(1).unwrap_or(count - 1)
        };
        self.top_row = None;
        self.status = if let Some(cached) = self
            .loaded
            .iter()
            .position(|(index, _)| *index == self.index)
        {
            let entry = self.loaded.remove(cached).unwrap();
            self.loaded.push_back(entry);
            Status::Ready
        } else {
            Status::Loading
        };
        true
    }

    pub fn index(&self) -> Option<usize> {
        self.target().map(|_| self.index)
    }

    pub fn target(&self) -> Option<&DefinitionTarget> {
        self.targets.get(self.index)
    }

    /// End of the shown target's answered range, when the server sent one.
    pub fn target_end(&self) -> Option<tempest_lsp::sync::Position> {
        self.ends.get(self.index).copied().flatten()
    }

    pub fn shown(&self) -> Option<&Loaded> {
        let (index, loaded) = self.loaded.back()?;
        (*index == self.index).then_some(loaded)
    }

    /// First visible row, relative to the start of the excerpt.
    pub fn top_row(&self, visible: usize) -> usize {
        let Some(loaded) = self.shown() else {
            return 0;
        };
        let visible = visible.max(1);
        let initial = loaded
            .target_row
            .saturating_sub(loaded.peek.rows.start)
            .saturating_sub(visible - 1);
        self.top_row
            .unwrap_or(initial)
            .min(loaded.peek.rows.len().saturating_sub(visible))
    }

    pub fn scroll(&mut self, by: Scroll, visible: usize) {
        let Some(loaded) = self.shown() else {
            return;
        };
        let visible = visible.max(1);
        let end = loaded.peek.rows.len().saturating_sub(visible);
        let current = self.top_row(visible);
        let next = match by {
            Scroll::Rows(rows) => current.saturating_add_signed(rows),
            Scroll::Pages(pages) => {
                let visible = isize::try_from(visible).unwrap_or(isize::MAX);
                current.saturating_add_signed(pages.saturating_mul(visible))
            }
            Scroll::Home => 0,
            Scroll::End => end,
        };
        self.top_row = Some(next.min(end));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{documents::Documents, navigation::Navigation};
    use tempest_lsp::{lifecycle::Encoding, sync::Position};
    use tempest_project::DocumentKey;
    use tempest_syntax::language_for_path;

    fn target(line: usize) -> DefinitionTarget {
        DefinitionTarget {
            key: DocumentKey::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/ts-sample/src/insight/peek.ts"
            ))
            .unwrap(),
            position: Position { line, character: 0 },
            encoding: Encoding::Utf16,
        }
    }

    fn session(count: usize) -> Session {
        let origin = Navigation::default().checkpoint(&Documents::default(), 0);
        let mut session = Session::new(origin);
        session.set_targets((0..count).map(target).collect());
        session
    }

    fn loaded(target_row: usize) -> Loaded {
        Loaded {
            buffer: Buffer::new(&"source\n".repeat(30)),
            peek: Peek {
                rows: 3..23,
                name: None,
                spans: Vec::new(),
            },
            label: format!("definition.ts:{}", target_row + 1),
            target_row,
        }
    }

    #[test]
    fn counter_appears_only_for_multiple_targets() {
        assert_eq!(session(0).counter(), None);
        assert_eq!(session(1).counter(), None);
        assert_eq!(session(2).counter().as_deref(), Some("1 of 2"));
    }

    #[test]
    fn step_wraps_in_both_directions() {
        let mut session = session(3);
        assert!(session.step(false));
        assert_eq!(session.counter().as_deref(), Some("3 of 3"));
        assert_eq!(session.target().unwrap().position.line, 2);
        assert!(session.step(true));
        assert_eq!(session.counter().as_deref(), Some("1 of 3"));
        assert_eq!(session.target().unwrap().position.line, 0);
        assert!(!self::session(0).step(true));
        assert!(!self::session(1).step(false));
    }

    #[test]
    fn cache_keeps_the_four_most_recently_shown_targets() {
        let mut session = session(5);
        for index in 0..4 {
            session.complete_target(index, Some(loaded(6 + index)));
            if index < 3 {
                assert!(session.step(true));
            }
        }
        // Revisiting an already loaded target makes its excerpt recent again.
        for _ in 0..3 {
            assert!(session.step(false));
        }
        assert_eq!(session.shown().unwrap().target_row, 6);
        assert!(session.step(false));
        assert!(session.shown().is_none());
        session.complete_target(4, Some(loaded(10)));
        assert!(session.step(true));
        assert_eq!(session.status, Status::Ready);
        assert_eq!(session.shown().unwrap().target_row, 6);
        assert!(session.step(false));
        assert_eq!(session.status, Status::Ready);
        assert!(session.step(false));
        assert_eq!(session.target().unwrap().position.line, 3);
        assert_eq!(session.status, Status::Loading);
        assert!(session.shown().is_none());
    }

    #[test]
    fn scrolling_clamps_at_both_ends() {
        let mut session = session(1);
        session.complete_target(0, Some(loaded(6)));
        session.scroll(Scroll::Rows(isize::MAX), 5);
        assert_eq!(session.top_row(5), 15);
        session.scroll(Scroll::Rows(isize::MIN), 5);
        assert_eq!(session.top_row(5), 0);
        session.scroll(Scroll::Rows(1), 50);
        assert_eq!(session.top_row(50), 0);
    }

    #[test]
    fn home_and_end_scroll_to_the_first_and_last_pages() {
        let mut session = session(1);
        session.complete_target(0, Some(loaded(6)));
        session.scroll(Scroll::End, 5);
        assert_eq!(session.top_row(5), 15);
        session.scroll(Scroll::Home, 5);
        assert_eq!(session.top_row(5), 0);
    }

    #[test]
    fn page_scroll_moves_by_the_visible_row_count() {
        let mut session = session(1);
        session.complete_target(0, Some(loaded(6)));
        session.scroll(Scroll::Pages(1), 5);
        assert_eq!(session.top_row(5), 5);
        session.scroll(Scroll::Pages(-1), 5);
        assert_eq!(session.top_row(5), 0);
    }

    #[test]
    fn initial_scroll_position_reveals_the_target_row() {
        let mut session = session(2);
        session.complete_target(0, Some(loaded(20)));
        let top = session.top_row(5);
        assert!((top..top + 5).contains(&(20 - 3)));
        session.scroll(Scroll::Home, 5);
        assert_eq!(session.top_row(5), 0);
        assert!(session.step(true));
        session.complete_target(1, Some(loaded(9)));
        let top = session.top_row(5);
        assert!((top..top + 5).contains(&(9 - 3)));
    }

    #[test]
    fn loading_resolves_to_ready_empty_or_unreadable() {
        let mut session = Session::new(Navigation::default().checkpoint(&Documents::default(), 0));
        assert_eq!(session.status, Status::Loading);
        session.set_targets(Vec::new());
        assert_eq!(session.status, Status::Empty);
        assert!(session.target().is_none());
        session.set_targets(vec![target(0), target(1)]);
        assert_eq!(session.status, Status::Loading);
        session.complete_target(0, None);
        assert_eq!(session.status, Status::Unreadable);
        assert!(session.shown().is_none());
        assert!(session.step(true));
        session.complete_target(0, Some(loaded(6)));
        assert_eq!(session.status, Status::Loading);
        assert!(session.shown().is_none());
        session.complete_target(1, Some(loaded(7)));
        assert_eq!(session.status, Status::Ready);
        assert_eq!(session.shown().unwrap().target_row, 7);
    }

    #[test]
    fn duplicate_targets_collapse_in_server_order() {
        let mut session = session(0);
        session.set_targets(vec![target(7), target(7), target(5)]);
        assert_eq!(session.counter().as_deref(), Some("1 of 2"));
        assert_eq!(session.target().unwrap().position.line, 7);
        assert!(session.step(true));
        assert_eq!(session.target().unwrap().position.line, 5);
    }

    #[test]
    fn minified_target_builds_one_clipped_utf8_row_containing_the_name() {
        let source = format!(
            "const prefix = '{}';const target = 1;{}",
            "ế".repeat(65_000),
            " ".repeat(5_000)
        );
        assert!(source.len() >= 200_000);
        let start = source.find("target").unwrap();
        let excerpt = Loaded::new(
            Buffer::new(&source),
            None,
            language_for_path("definition.ts"),
            start..start,
            "definition.ts:1".to_owned(),
        );
        assert_eq!(excerpt.peek.rows, 0..1);
        let range = excerpt.line_range(0);
        assert!(range.len() <= LONG_LINE_BYTES);
        assert!(range.start <= start && range.end >= start + "target".len());
        assert!(
            excerpt
                .buffer
                .slice(range)
                .unwrap()
                .to_string()
                .contains("target")
        );
    }

    #[test]
    fn file_above_the_large_file_threshold_uses_uncoloured_context() {
        let padding = " ".repeat(FILE_THRESHOLDS.large_file_bytes as usize);
        let source = format!("\nfunction target() {{\n  return 1;\n}}\n\n{padding}");
        let excerpt = Loaded::new(
            Buffer::new(&source),
            None,
            language_for_path("definition.ts"),
            source.find("target").unwrap()..source.find("target").unwrap(),
            "definition.ts:2".to_owned(),
        );
        assert_eq!(excerpt.peek.rows, 0..6);
        assert_eq!(excerpt.peek.name, None);
        assert!(excerpt.peek.spans.is_empty());
    }
}
