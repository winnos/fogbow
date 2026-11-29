//! Symbol metadata stays beside the shared picker items, addressed by original index.
use super::{documents::Documents, lsp::DefinitionTarget, navigation::Request};
use super::{
    fuzzy::{PreparedCandidate, rank_cancellable},
    popup::{Item, Popup},
};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolList {
    Structure,
    Workspace,
    Targets,
    Siblings,
}
#[derive(Clone)]
pub struct Row {
    pub name: String,
    pub secondary: String,
    pub kind: Option<u32>,
    pub depth: u16,
    pub target: DefinitionTarget,
    pub byte: Option<usize>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Loading,
    Ready,
    Empty,
    Unavailable,
    Hint,
    Searching,
    Waiting,
}
pub struct SymbolSession {
    pub kind: SymbolList,
    pub rows: Arc<Vec<Row>>,
    pub origin: Request,
    pub slot: super::requests::Slot,
    pub ticket: Option<super::requests::Ticket>,
    pub status: Status,
    /// The status whose row stays on screen while a newer query waits for its answer.
    pub waiting_from: Status,
    pub data: Option<Arc<Structure>>,
    pub request_running: bool,
    pub request_cancel: Option<tokio::sync::oneshot::Sender<()>>,
    pub filter_running: bool,
    pub filter_query: Option<String>,
    pub filter_cancelled: Arc<AtomicBool>,
    pub filter_request: u64,
}
/// Targets that land on the same position are one target, whatever their range ends.
pub fn distinct_targets(targets: Vec<DefinitionTarget>) -> Vec<DefinitionTarget> {
    let mut distinct: Vec<DefinitionTarget> = Vec::new();
    for target in targets {
        if !distinct.iter().any(|seen| {
            seen.key == target.key
                && seen.position == target.position
                && seen.encoding == target.encoding
        }) {
            distinct.push(target);
        }
    }
    distinct
}
pub fn relative_line(target: &DefinitionTarget, root: &Path) -> String {
    format!(
        "{}:{}",
        target
            .key
            .path()
            .strip_prefix(root)
            .unwrap_or(target.key.path())
            .display(),
        target.position.line as usize + 1
    )
}
pub fn workspace_rows(rows: Vec<super::lsp::SymbolTarget>, root: &Path) -> Arc<Vec<Row>> {
    Arc::new(
        rows.into_iter()
            .map(|row| {
                let path = relative_line(&row.target, root);
                Row {
                    name: row.name,
                    secondary: row
                        .container
                        .filter(|name| !name.is_empty())
                        .map_or(path.clone(), |container| format!("{container} · {path}")),
                    kind: Some(row.kind),
                    depth: 0,
                    target: row.target,
                    byte: None,
                }
            })
            .collect(),
    )
}
impl SymbolSession {
    pub fn new(kind: SymbolList, origin: Request) -> Self {
        Self {
            kind,
            origin,
            rows: Arc::new(Vec::new()),
            slot: Default::default(),
            ticket: None,
            status: Status::Loading,
            waiting_from: Status::Hint,
            data: None,
            request_running: false,
            request_cancel: None,
            filter_running: false,
            filter_query: None,
            filter_cancelled: Arc::new(AtomicBool::new(false)),
            filter_request: 0,
        }
    }
    pub fn targets(
        targets: Vec<DefinitionTarget>,
        origin: Request,
        docs: &Documents,
        root: &Path,
    ) -> Self {
        let mut rows: Vec<Row> = Vec::new();
        for target in distinct_targets(targets) {
            let secondary = docs
                .tabs
                .iter()
                .find(|doc| doc.key() == Some(&target.key))
                .and_then(|doc| doc.buffer.as_ref())
                .and_then(|buffer| buffer.line(target.position.line as usize))
                .map_or_else(String::new, |line| line.to_string().trim().to_owned());
            rows.push(Row {
                name: relative_line(&target, root),
                secondary,
                kind: None,
                depth: 0,
                target,
                byte: None,
            });
        }
        let mut session = Self::new(SymbolList::Targets, origin);
        session.rows = Arc::new(rows);
        session.status = Status::Ready;
        session
    }
}
impl SymbolSession {
    /// The text of the state row that replaces an empty or loading list.
    pub fn state_row(&self) -> &'static str {
        let status = match (self.status, self.waiting_from) {
            (Status::Waiting, Status::Hint) => Status::Searching,
            (Status::Waiting, from) => from,
            (status, _) => status,
        };
        match status {
            Status::Loading | Status::Searching | Status::Waiting => {
                if self.kind == SymbolList::Workspace {
                    "Searching…"
                } else {
                    "Loading symbols…"
                }
            }
            Status::Unavailable => "Symbols unavailable",
            Status::Hint => "Type to search symbols",
            Status::Empty if self.kind == SymbolList::Structure => "No symbols in this file",
            Status::Empty | Status::Ready => "No matching symbols",
        }
    }
}
impl Drop for SymbolSession {
    fn drop(&mut self) {
        self.filter_cancelled.store(true, Ordering::Relaxed);
    }
}
pub struct Structure {
    pub rows: Arc<Vec<Row>>,
    pub initial: Popup,
    candidates: Vec<PreparedCandidate>,
    humps: Vec<PreparedCandidate>,
}
impl Structure {
    pub fn new(
        nodes: Vec<super::lsp::SymbolNode>,
        key: tempest_project::DocumentKey,
        max: usize,
        caret: usize,
        truncated: bool,
    ) -> Self {
        let selected = nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.range.start <= caret && caret <= node.range.end)
            .max_by_key(|(_, node)| node.depth)
            .map(|(i, _)| i);
        let mut ancestors: Vec<String> = Vec::new();
        let rows: Vec<Row> = nodes
            .into_iter()
            .map(|node| {
                ancestors.truncate(node.depth as usize);
                let secondary = ancestors.join(" › ");
                ancestors.push(node.name.clone());
                Row {
                    name: node.name,
                    secondary,
                    depth: node.depth,
                    kind: Some(node.kind),
                    byte: Some(node.selection.start),
                    target: DefinitionTarget {
                        key: key.clone(),
                        position: tempest_lsp::sync::Position {
                            line: 0,
                            character: 0,
                        },
                        encoding: tempest_lsp::lifecycle::Encoding::Utf8,
                    },
                }
            })
            .collect();
        let mut items: Vec<Item> = rows
            .iter()
            .map(|row| Item {
                text: row.name.clone(),
                enabled: true,
            })
            .collect();
        if truncated {
            items.push(Item {
                text: "First 50000 symbols".into(),
                enabled: false,
            });
        }
        let candidates = rows
            .iter()
            .map(|row| PreparedCandidate::new(&row.name))
            .collect();
        let humps = rows
            .iter()
            .map(|row| {
                let mut previous = None;
                let letters: String = row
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
        let mut initial = Popup::new(items, max);
        if let Some(index) = selected {
            initial.select(index);
        }
        Self {
            rows: Arc::new(rows),
            initial,
            candidates,
            humps,
        }
    }
    pub fn matching(&self, query: &str, cancelled: impl Fn() -> bool) -> Option<Popup> {
        if cancelled() {
            return None;
        }
        if query.is_empty() {
            return Some(self.initial.clone());
        }
        let mut matched = rank_cancellable(query, &self.candidates, &cancelled)?;
        let hump_matches: std::collections::HashSet<_> =
            rank_cancellable(query, &self.humps, &cancelled)?
                .into_iter()
                .map(|m| m.index)
                .collect();
        matched
            .sort_by_key(|m| std::cmp::Reverse((hump_matches.contains(&m.index), m.matched.score)));
        if self.initial.items.last().is_some_and(|item| !item.enabled) {
            matched.push(super::fuzzy::RankedMatch {
                index: self.rows.len(),
                matched: super::fuzzy::Match {
                    score: 0,
                    positions: Vec::new(),
                },
            });
        }
        let mut result = self.initial.clone();
        result.set_ranked(query, matched);
        Some(result)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Type,
    Keyword,
    Function,
    Property,
    Constant,
    Variable,
}
pub fn glyph(kind: u32) -> (&'static str, Ink) {
    match kind {
        1..=4 => ("icons/symbol-module.svg", Ink::Keyword),
        5 => ("icons/symbol-class.svg", Ink::Type),
        6 | 9 => ("icons/symbol-method.svg", Ink::Function),
        7 | 8 => ("icons/symbol-property.svg", Ink::Property),
        10 => ("icons/symbol-enum.svg", Ink::Type),
        11 => ("icons/symbol-interface.svg", Ink::Type),
        12 => ("icons/symbol-function.svg", Ink::Function),
        14 | 22 => ("icons/symbol-constant.svg", Ink::Constant),
        23 | 26 => ("icons/symbol-type.svg", Ink::Type),
        _ => ("icons/symbol-variable.svg", Ink::Variable),
    }
}
