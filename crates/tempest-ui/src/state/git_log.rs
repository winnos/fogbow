//! Commit paging, selection and row geometry for the Git Log.

use std::path::PathBuf;

use tempest_git::{
    CommitDetails, Edge, EdgeKind, GraphRow, LogCursor, LogFilter, LogPage, LogQuery, LogRefs,
};

pub const PAGE: usize = 2_000;
pub const PREFETCH: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Branch,
    Author,
    Path,
    Text,
}

impl Field {
    pub(crate) const ALL: [Self; 4] = [Self::Branch, Self::Author, Self::Path, Self::Text];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Branch => "Branch",
            Self::Author => "Author",
            Self::Path => "Path",
            Self::Text => "Text",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filters {
    pub branch: Option<String>,
    pub author: Option<String>,
    pub path: Option<PathBuf>,
    pub text: Option<String>,
}

impl Filters {
    pub fn query(&self, limit: usize) -> (LogQuery, LogFilter) {
        let refs = self
            .branch
            .as_ref()
            .map_or(LogRefs::All, |name| LogRefs::Refs(vec![name.clone()]));
        (
            LogQuery { refs, limit },
            LogFilter {
                author: self.author.clone(),
                paths: self.path.iter().cloned().collect(),
                text: self.text.clone(),
            },
        )
    }

    pub fn shows_graph(&self) -> bool {
        self.author.is_none() && self.text.is_none()
    }

    pub(crate) fn value(&self, field: Field) -> Option<&str> {
        match field {
            Field::Branch => self.branch.as_deref(),
            Field::Author => self.author.as_deref(),
            Field::Path => self.path.as_deref().and_then(std::path::Path::to_str),
            Field::Text => self.text.as_deref(),
        }
    }

    pub fn chips(&self) -> Vec<(Field, String)> {
        Field::ALL
            .into_iter()
            .filter_map(|field| {
                let value = self.value(field)?;
                let label = if field == Field::Branch {
                    branch_label(value).unwrap_or(value)
                } else {
                    value
                };
                Some((field, label.to_owned()))
            })
            .collect()
    }

    pub fn clear(&mut self, field: Field) {
        match field {
            Field::Branch => self.branch = None,
            Field::Author => self.author = None,
            Field::Path => self.path = None,
            Field::Text => self.text = None,
        }
    }
}

pub(crate) fn branch_label(reference: &str) -> Option<&str> {
    reference
        .strip_prefix("refs/heads/")
        .or_else(|| reference.strip_prefix("refs/remotes/"))
}

#[derive(Default)]
pub struct LogModel {
    pub rows: Vec<GraphRow>,
    pub cursor: Option<LogCursor>,
    pub graph: bool,
    pub selected: Option<usize>,
    pub pending: Option<String>,
    pub loading: bool,
    pub stale: bool,
    pub generation: u64,
    pub error: Option<String>,
}

impl LogModel {
    pub fn begin(&mut self) -> u64 {
        self.loading = true;
        self.generation += 1;
        self.generation
    }

    pub fn adopt(&mut self, generation: u64, page: LogPage, replace: bool) -> bool {
        if generation != self.generation {
            return false;
        }
        self.loading = false;
        self.error = None;
        self.graph = page.graph;
        self.cursor = page.cursor;
        if replace {
            let selected = self.selected_oid();
            self.selected = selected.and_then(|oid| index_of(&page.rows, oid));
            self.rows = page.rows;
        } else {
            self.rows.extend(page.rows);
        }
        self.resolve_pending();
        true
    }

    pub fn selected_oid(&self) -> Option<&str> {
        let row = self.rows.get(self.selected?)?;
        Some(&row.commit.oid)
    }

    pub fn select_when_loaded(&mut self, oid: String) {
        self.pending = Some(oid);
        // Before the first page there is no cursor to exhaust.
        if !self.rows.is_empty() {
            self.resolve_pending();
        }
    }

    fn resolve_pending(&mut self) {
        if let Some(oid) = self.pending.as_deref() {
            if let Some(index) = index_of(&self.rows, oid) {
                self.selected = Some(index);
                self.pending = None;
            } else if self.cursor.is_none() {
                self.pending = None;
            }
        }
    }

    pub fn needs_more(&self, visible_end: usize) -> bool {
        self.needs_more_with_prefetch(visible_end, PREFETCH)
    }

    pub(crate) fn needs_more_with_prefetch(&self, visible_end: usize, prefetch: usize) -> bool {
        !self.loading
            && self.error.is_none()
            && self.cursor.is_some()
            && (self.pending.is_some()
                || (visible_end > 0 && visible_end.saturating_add(prefetch) >= self.rows.len()))
    }

    pub fn key(&self, key: &str, page_rows: usize) -> Option<usize> {
        let last = self.rows.len().checked_sub(1)?;
        let current = self.selected.unwrap_or(0);
        Some(match key {
            "up" => current.saturating_sub(1),
            "down" => self.selected.map_or(0, |index| index + 1).min(last),
            "pageup" => current.saturating_sub(page_rows),
            "pagedown" => current.saturating_add(page_rows).min(last),
            "home" => 0,
            "end" => last,
            _ => return None,
        })
    }
}

pub(crate) fn index_of(rows: &[GraphRow], oid: &str) -> Option<usize> {
    rows.iter().position(|row| row.commit.oid == oid)
}

pub fn date_label(seconds: i64) -> String {
    let Ok(seconds) = libc::time_t::try_from(i128::from(seconds)) else {
        return "Unknown date".into();
    };
    let mut at = std::mem::MaybeUninit::uninit();
    // SAFETY: localtime_r initializes the output on success.
    let at = unsafe {
        if libc::localtime_r(&seconds, at.as_mut_ptr()).is_null() {
            return "Unknown date".into();
        }
        at.assume_init()
    };
    format!(
        "{:04}-{:02}-{:02}",
        i64::from(at.tm_year) + 1900,
        at.tm_mon + 1,
        at.tm_mday
    )
}

#[derive(Default)]
pub struct DetailsModel {
    pub oid: Option<String>,
    pub content: Option<Result<CommitDetails, String>>,
    pub selected_file: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    Head,
    Branch,
    Remote,
    Tag,
}

pub struct RefChip<'a> {
    pub kind: RefKind,
    pub label: &'a str,
}

pub fn ref_chips(refs: &[String]) -> impl Iterator<Item = RefChip<'_>> {
    refs.iter().filter_map(|reference| {
        let (kind, label) = if reference == "HEAD" {
            (RefKind::Head, reference.as_str())
        } else if let Some(name) = reference.strip_prefix("refs/heads/") {
            (RefKind::Branch, name)
        } else if let Some(name) = reference.strip_prefix("refs/remotes/") {
            (RefKind::Remote, name)
        } else if let Some(name) = reference.strip_prefix("refs/tags/") {
            (RefKind::Tag, name)
        } else {
            return None;
        };
        Some(RefChip { kind, label })
    })
}

pub struct GraphCell {
    pub incoming: Vec<HalfEdge>,
    pub outgoing: Vec<HalfEdge>,
    pub dot: Option<u16>,
    pub overflow: bool,
    pub width: u16,
}

#[derive(Debug, PartialEq)]
pub struct HalfEdge {
    pub boundary: f32,
    pub centre: u16,
    pub color_lane: u16,
}

pub fn graph_cell(previous: Option<&GraphRow>, row: &GraphRow, cap: u16) -> GraphCell {
    let half = |edge: &Edge, centre| HalfEdge {
        boundary: (f32::from(edge.from) + f32::from(edge.to)) / 2.,
        centre,
        color_lane: match edge.kind {
            EdgeKind::MergeParent => edge.to,
            _ => edge.from,
        },
    };
    let visible = |edge: &&Edge| edge.from.min(edge.to) < cap;
    GraphCell {
        incoming: previous
            .into_iter()
            .flat_map(|row| &row.edges)
            .filter(visible)
            .map(|edge| half(edge, edge.to))
            .collect(),
        outgoing: row
            .edges
            .iter()
            .filter(visible)
            .map(|edge| half(edge, edge.from))
            .collect(),
        dot: (cap > 0 && row.width > 0).then(|| row.lane.min(cap - 1)),
        overflow: row.lane >= cap,
        width: row.width.max(previous.map_or(0, |row| row.width)).min(cap),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::git_test_support::Fixture;
    use tempest_git::CommitSummary;

    pub(crate) fn row(oid: &str) -> GraphRow {
        GraphRow {
            commit: CommitSummary {
                oid: oid.into(),
                parents: Vec::new(),
                author_name: "Fixture Author".into(),
                author_email: "fixture@example.invalid".into(),
                author_time: 1_700_000_000,
                subject: format!("Commit {oid}"),
                refs: Vec::new(),
            },
            lane: 0,
            edges: Vec::new(),
            width: 1,
        }
    }

    fn page(oids: &[&str]) -> LogPage {
        LogPage {
            rows: oids.iter().map(|oid| row(oid)).collect(),
            cursor: None,
            graph: true,
        }
    }

    fn cursor() -> LogCursor {
        let fixture = Fixture::new();
        fixture.git(&["commit", "--allow-empty", "-m", "First"]);
        fixture.git(&["commit", "--allow-empty", "-m", "Second"]);
        let repo = fixture.open();
        repo.log(&LogQuery {
            refs: LogRefs::All,
            limit: 1,
        })
        .unwrap()
        .cursor
        .unwrap()
    }

    #[test]
    fn a_page_is_requested_within_500_rows_of_the_loaded_end() {
        let model = LogModel {
            rows: (0..PAGE).map(|_| row("old")).collect(),
            cursor: Some(cursor()),
            ..Default::default()
        };
        assert!(!model.needs_more(PAGE - 501));
        assert!(model.needs_more(PAGE - 500));
    }

    #[test]
    fn no_second_fetch_starts_while_one_is_in_flight() {
        let mut model = LogModel {
            cursor: Some(cursor()),
            ..Default::default()
        };
        assert!(model.needs_more(1));
        model.begin();
        assert!(!model.needs_more(1));
    }

    #[test]
    fn a_page_from_a_superseded_generation_is_dropped() {
        let mut model = LogModel::default();
        let old = model.begin();
        let current = model.begin();
        assert!(!model.adopt(old, page(&["old"]), false));
        assert!(model.loading);
        assert!(model.adopt(current, page(&["new"]), true));
        assert_eq!(model.rows[0].commit.oid, "new");
    }

    #[test]
    fn reload_keeps_the_selected_commit_when_it_is_still_present() {
        let mut model = LogModel {
            rows: vec![row("old")],
            selected: Some(0),
            ..Default::default()
        };
        let generation = model.begin();
        assert!(model.adopt(generation, page(&["new", "old"]), true));
        assert_eq!(model.selected, Some(1));
    }

    #[test]
    fn a_pending_commit_is_selected_once_its_page_arrives() {
        let mut model = LogModel {
            rows: vec![row("new")],
            cursor: Some(cursor()),
            ..Default::default()
        };
        model.select_when_loaded("old".into());
        assert_eq!(model.pending.as_deref(), Some("old"));
        let generation = model.begin();
        assert!(model.adopt(generation, page(&["old"]), false));
        assert_eq!(model.selected, Some(1));
        assert!(model.pending.is_none());
    }

    #[test]
    fn ref_chips_classify_head_branch_remote_and_tag() {
        let refs = [
            "HEAD",
            "refs/heads/main",
            "refs/remotes/origin/main",
            "refs/tags/v1",
            "refs/stash",
        ]
        .map(str::to_owned);
        let chips = ref_chips(&refs)
            .map(|chip| (chip.kind, chip.label))
            .collect::<Vec<_>>();
        assert_eq!(
            chips,
            [
                (RefKind::Head, "HEAD"),
                (RefKind::Branch, "main"),
                (RefKind::Remote, "origin/main"),
                (RefKind::Tag, "v1")
            ]
        );
    }

    #[test]
    fn graph_cell_joins_the_previous_rows_edges_to_this_rows_dot() {
        let mut merge = row("merge");
        merge.width = 2;
        merge.edges.push(Edge {
            from: 0,
            to: 1,
            kind: EdgeKind::MergeParent,
        });
        let mut parent = row("parent");
        parent.lane = 1;
        parent.width = 2;
        let above = graph_cell(None, &merge, 8);
        let below = graph_cell(Some(&merge), &parent, 8);
        assert_eq!(
            above.outgoing[0],
            HalfEdge {
                boundary: 0.5,
                centre: 0,
                color_lane: 1
            }
        );
        assert_eq!(
            below.incoming[0],
            HalfEdge {
                boundary: 0.5,
                centre: 1,
                color_lane: 1
            }
        );
        assert_eq!(below.dot, Some(1));
    }

    #[test]
    fn lanes_beyond_the_cap_are_clipped() {
        let mut row = row("wide");
        row.width = 21;
        row.lane = 20;
        row.edges.push(Edge {
            from: 20,
            to: 20,
            kind: EdgeKind::Through,
        });
        row.edges.push(Edge {
            from: 20,
            to: 1,
            kind: EdgeKind::Through,
        });
        let cell = graph_cell(None, &row, 8);
        assert_eq!(cell.width, 8);
        assert_eq!(cell.dot, Some(7));
        assert!(cell.overflow);
        assert_eq!(cell.outgoing.len(), 1);
    }

    #[test]
    fn author_or_text_filters_hide_the_graph() {
        for filters in [
            Filters {
                author: Some("An Nguyen".into()),
                ..Filters::default()
            },
            Filters {
                text: Some("cache".into()),
                ..Filters::default()
            },
        ] {
            assert!(!filters.shows_graph());
            let (_, query) = filters.query(PAGE);
            assert_eq!(query.author, filters.author);
            assert_eq!(query.text, filters.text);
        }
    }

    #[test]
    fn a_path_filter_keeps_the_graph() {
        let filters = Filters {
            path: Some("src/cache.ts".into()),
            ..Filters::default()
        };
        assert!(filters.shows_graph());
        assert_eq!(filters.query(PAGE).1.paths, [PathBuf::from("src/cache.ts")]);
    }

    #[test]
    fn a_branch_filter_maps_to_named_refs() {
        let filters = Filters {
            branch: Some("refs/remotes/origin/main".into()),
            ..Filters::default()
        };
        assert_eq!(
            filters.query(PAGE).0.refs,
            LogRefs::Refs(vec!["refs/remotes/origin/main".into()])
        );
        assert_eq!(
            filters.chips(),
            [(Field::Branch, String::from("origin/main"))]
        );
    }

    #[test]
    fn clearing_the_last_chip_restores_the_unfiltered_query() {
        let mut filters = Filters {
            branch: Some("refs/heads/main".into()),
            author: Some("An Nguyen".into()),
            path: Some("src/cache.ts".into()),
            text: Some("cache".into()),
        };
        for (field, _) in filters.chips() {
            filters.clear(field);
        }
        assert!(filters.chips().is_empty());
        assert!(filters.shows_graph());
        assert_eq!(
            filters.query(PAGE),
            (
                LogQuery {
                    refs: LogRefs::All,
                    limit: PAGE
                },
                LogFilter::default()
            )
        );
    }
}
