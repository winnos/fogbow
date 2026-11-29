use super::{
    lsp::{Call, CallItem},
    virtual_tree::{Key, Node, VirtualTree},
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use tempest_lsp::{
    lifecycle::Encoding,
    sync::{Position, Range},
};
use tempest_project::DocumentKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Callers,
    Callees,
}

pub struct Row {
    /// The truncation notice has no item to expand or navigate to.
    pub item: Option<CallItem>,
    pub from_ranges: Vec<Range>,
    pub recursive: bool,
    source_version: u64,
}

pub struct Preview {
    pub key: DocumentKey,
    pub ranges: Vec<Range>,
}

pub type Versions = HashMap<DocumentKey, u64>;

pub enum Message {
    NoSymbol,
    Unavailable,
    NotRunning,
    Waiting,
    Failed(String),
}

impl Message {
    pub fn text(&self) -> String {
        match self {
            Self::NoSymbol => "No symbol at the caret".into(),
            Self::Unavailable => "Call hierarchy is not available for this file".into(),
            Self::NotRunning => "Language server is not running".into(),
            Self::Waiting => "Waiting for language server…".into(),
            Self::Failed(error) => format!("Call hierarchy failed: {error}"),
        }
    }
}

pub struct Session {
    pub mode: Mode,
    pub encoding: Encoding,
    pub generation: u64,
    pub root_versions: Versions,
    callers: ModeTree,
    callees: ModeTree,
}

struct ModeTree {
    tree: VirtualTree<Row>,
    viewed: bool,
    error: Option<String>,
}

impl ModeTree {
    fn new(items: Vec<CallItem>) -> Self {
        let mut tree = VirtualTree::default();
        tree.set_roots(
            items
                .into_iter()
                .enumerate()
                .map(|(index, item)| call_node(index, item, Vec::new(), false, 0))
                .collect(),
        );
        Self {
            tree,
            viewed: false,
            error: None,
        }
    }
}

impl Session {
    pub fn new(items: Vec<CallItem>, encoding: Encoding, generation: u64) -> Self {
        Self {
            mode: Mode::Callers,
            encoding,
            generation,
            root_versions: Versions::new(),
            callers: ModeTree::new(items.clone()),
            callees: ModeTree::new(items),
        }
    }

    pub fn tree(&self) -> &VirtualTree<Row> {
        &self.current_mode().tree
    }

    fn current_mode(&self) -> &ModeTree {
        match self.mode {
            Mode::Callers => &self.callers,
            Mode::Callees => &self.callees,
        }
    }

    pub fn tree_mut(&mut self) -> &mut VirtualTree<Row> {
        &mut self.mode_mut(self.mode).tree
    }

    pub fn set_mode(&mut self, mode: Mode) -> Vec<(Key, Arc<Value>)> {
        self.mode = mode;
        let state = self.mode_mut(mode);
        if state.viewed {
            return Vec::new();
        }
        state.viewed = true;
        let first = state
            .tree
            .rows()
            .first()
            .filter(|row| !row.expanded)
            .map(|row| row.key.clone());
        first
            .and_then(|key| self.toggle(&key))
            .into_iter()
            .collect()
    }

    pub fn toggle(&mut self, key: &Key) -> Option<(Key, Arc<Value>)> {
        let tree = self.tree_mut();
        let key = tree.toggle(key)?;
        let raw = Arc::clone(&tree.get(&key)?.item.as_ref()?.raw);
        Some((key, raw))
    }

    pub fn loaded(&mut self, mode: Mode, key: &Key, calls: Vec<Call>, truncated: bool) {
        self.loaded_with_versions(mode, key, calls, truncated, &Versions::new());
    }

    pub fn loaded_with_versions(
        &mut self,
        mode: Mode,
        key: &Key,
        calls: Vec<Call>,
        truncated: bool,
        versions: &Versions,
    ) {
        let tree = &mut self.mode_mut(mode).tree;
        let parent = tree.get(key).and_then(|row| row.item.as_ref());
        let mut ancestors = HashSet::new();
        let mut path = key.clone();
        while let Some(item) = tree.get(&path).and_then(|row| row.item.as_ref()) {
            ancestors.insert(identity(item));
            path.pop();
        }

        let mut children = Vec::with_capacity(calls.len() + usize::from(truncated));
        children.extend(calls.into_iter().enumerate().map(|(index, call)| {
            let recursive = ancestors.contains(&identity(&call.item));
            let source = match mode {
                Mode::Callers => Some(&call.item),
                Mode::Callees => parent,
            };
            let version = source
                .and_then(|item| versions.get(&item.key).copied())
                .unwrap_or_default();
            call_node(index, call.item, call.from_ranges, recursive, version)
        }));
        if truncated {
            children.push(Node {
                part: "truncated".into(),
                value: Row {
                    item: None,
                    from_ranges: Vec::new(),
                    recursive: false,
                    source_version: 0,
                },
                expandable: false,
                children: None,
            });
        }
        tree.set_children(key, children);
    }

    pub fn failed(&mut self, mode: Mode, key: &Key, error: String) {
        let state = self.mode_mut(mode);
        state.tree.load_failed(key);
        state.error = Some(error);
    }

    pub fn error(&self) -> Option<&str> {
        self.current_mode().error.as_deref()
    }

    pub fn set_error(&mut self, error: Option<String>) {
        self.mode_mut(self.mode).error = error;
    }

    pub fn preview(&self, key: &Key) -> Option<Preview> {
        let (key, ranges, _) = self.source(key)?;
        #[cfg(test)]
        PREVIEWS_CLONED.set(PREVIEWS_CLONED.get() + 1);
        Some(Preview {
            key: key.clone(),
            ranges: ranges.to_vec(),
        })
    }

    pub fn preview_location(&self, key: &Key) -> Option<(&DocumentKey, u64)> {
        let (file, _, version) = self.source(key)?;
        Some((file, version))
    }

    pub fn target(&self, key: &Key) -> Option<(DocumentKey, Position, u64)> {
        let (key, ranges, version) = self.source(key)?;
        Some((key.clone(), ranges.first()?.start, version))
    }

    fn source(&self, key: &Key) -> Option<(&DocumentKey, &[Range], u64)> {
        let tree = self.tree();
        let row = tree.get(key)?;
        let item = row.item.as_ref()?;
        let (_, parent) = key.split_last()?;
        if parent.is_empty() {
            let version = self
                .root_versions
                .get(&item.key)
                .copied()
                .unwrap_or_default();
            return Some((&item.key, std::slice::from_ref(&item.selection), version));
        }
        let caller = match self.mode {
            Mode::Callers => item,
            Mode::Callees => tree.get(&parent.to_vec())?.item.as_ref()?,
        };
        Some((&caller.key, &row.from_ranges, row.source_version))
    }

    fn mode_mut(&mut self, mode: Mode) -> &mut ModeTree {
        match mode {
            Mode::Callers => &mut self.callers,
            Mode::Callees => &mut self.callees,
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static PREVIEWS_CLONED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn identity(item: &CallItem) -> (&DocumentKey, Position, &str) {
    (&item.key, item.selection.start, &item.name)
}

fn call_node(
    index: usize,
    item: CallItem,
    from_ranges: Vec<Range>,
    recursive: bool,
    source_version: u64,
) -> Node<Row> {
    Node {
        part: index.to_string(),
        value: Row {
            item: Some(item),
            from_ranges,
            recursive,
            source_version,
        },
        expandable: !recursive,
        children: None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Message, Mode, Session};
    use crate::state::{
        lsp::{CALL_LIMIT, Call, CallItem},
        virtual_tree::Key,
    };
    use serde_json::json;
    use std::{fs, sync::Arc};
    use tempest_lsp::{
        lifecycle::Encoding,
        sync::{Position, Range},
    };
    use tempest_project::DocumentKey;

    fn span(line: usize) -> Range {
        Range {
            start: Position { line, character: 3 },
            end: Position { line, character: 6 },
        }
    }

    fn item(name: &str, path: &std::path::Path, line: usize) -> CallItem {
        fs::write(path, "").unwrap();
        CallItem {
            name: name.into(),
            detail: None,
            kind: 12,
            deprecated: false,
            key: DocumentKey::new(path).unwrap(),
            range: Range {
                start: Position { line, character: 0 },
                end: span(line + 1).end,
            },
            selection: span(line),
            raw: Arc::new(json!({ "name": name, "data": { "line": line } })),
        }
    }

    fn sample() -> (Session, CallItem, CallItem, tempfile::TempDir) {
        let files = tempfile::tempdir().unwrap();
        let root = item("root", &files.path().join("root.ts"), 2);
        let neighbor = item("neighbor", &files.path().join("neighbor.ts"), 3);
        let session = Session::new(vec![root.clone()], Encoding::Utf16, 42);
        (session, root, neighbor, files)
    }

    fn key(session: &Session, row: usize) -> Key {
        session.tree().rows()[row].key.clone()
    }

    fn call(item: CallItem) -> Call {
        Call {
            item,
            from_ranges: vec![span(9), span(15)],
        }
    }

    #[test]
    fn all_prepared_items_become_roots_in_each_mode() {
        let (_, root, mut other, _files) = sample();
        other.name = root.name.clone();
        let mut session = Session::new(vec![root.clone(), other.clone()], Encoding::Utf8, 7);
        assert_eq!(session.mode, Mode::Callers);
        assert_eq!(session.encoding, Encoding::Utf8);
        assert_eq!(session.generation, 7);
        for mode in [Mode::Callers, Mode::Callees] {
            let requests = session.set_mode(mode);
            let rows = session.tree().rows();
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|row| row.depth == 0));
            assert_ne!(rows[0].key, rows[1].key);
            assert_eq!(requests, [(rows[0].key.clone(), root.raw.clone())]);
            assert!(rows[0].expanded);
            assert!(!rows[1].expanded);
            let second = session.tree().get(&rows[1].key).unwrap();
            assert_eq!(second.item.as_ref().unwrap().key, other.key);
        }
    }

    #[test]
    fn revisiting_a_mode_keeps_expansion_and_selection_without_loading_again() {
        let (mut session, _, neighbor, _files) = sample();
        let (root, _) = session.set_mode(Mode::Callers).pop().unwrap();
        session.loaded(Mode::Callers, &root, vec![call(neighbor)], false);
        let child = key(&session, 1);
        session.tree_mut().select(Some(child.clone()));
        assert_eq!(session.set_mode(Mode::Callees).len(), 1);
        assert_eq!(session.tree().len(), 1);
        assert!(session.set_mode(Mode::Callers).is_empty());
        assert_eq!(session.tree().selected(), Some(&child));
        assert_eq!(key(&session, 1), child);
    }

    #[test]
    fn an_empty_session_requests_nothing_in_either_mode() {
        let mut session = Session::new(Vec::new(), Encoding::Utf16, 0);
        for mode in [Mode::Callers, Mode::Callees] {
            assert!(session.set_mode(mode).is_empty());
            assert!(session.tree().is_empty());
        }
    }

    #[test]
    fn toggling_a_child_uses_its_raw_item_only_once_while_loading() {
        let (mut session, _, neighbor, _files) = sample();
        let (root, _) = session.set_mode(Mode::Callers).pop().unwrap();
        session.loaded(Mode::Callers, &root, vec![call(neighbor.clone())], false);
        let child = key(&session, 1);
        let (requested, raw) = session.toggle(&child).unwrap();
        assert_eq!(requested, child);
        assert!(Arc::ptr_eq(&raw, &neighbor.raw));
        assert!(session.tree().rows()[1].loading);
        assert!(session.toggle(&child).is_none());
        assert!(!session.tree().rows()[1].expanded);
        assert!(session.toggle(&child).is_none());
        assert!(session.tree().rows()[1].expanded);
        assert!(session.tree().rows()[1].loading);
    }

    #[test]
    fn a_reply_populates_the_requested_mode_even_when_hidden() {
        let (mut session, _, neighbor, _files) = sample();
        let (root, _) = session.set_mode(Mode::Callers).pop().unwrap();
        session.set_mode(Mode::Callees);
        session.loaded(Mode::Callers, &root, vec![call(neighbor.clone())], false);
        assert_eq!(session.tree().len(), 1);
        assert!(session.tree().rows()[0].loading);
        assert!(session.set_mode(Mode::Callers).is_empty());
        assert!(!session.tree().rows()[0].loading);
        let child = session.tree().get(&key(&session, 1)).unwrap();
        assert_eq!(child.item.as_ref().unwrap().key, neighbor.key);
        assert!(session.toggle(&root).is_none());
        assert_eq!(session.tree().len(), 1);
        assert!(session.toggle(&root).is_none());
        assert_eq!(session.tree().len(), 2);
    }

    #[test]
    fn a_failed_load_collapses_the_node_and_can_be_retried() {
        let (mut session, _, neighbor, _files) = sample();
        let (root, _) = session.set_mode(Mode::Callers).pop().unwrap();
        session.loaded(Mode::Callers, &root, vec![call(neighbor.clone())], false);
        let child = key(&session, 1);
        assert!(session.toggle(&child).is_some());
        session.failed(Mode::Callers, &child, "server stopped".into());
        assert_eq!(session.error(), Some("server stopped"));
        assert!(session.tree().rows()[0].expanded);
        assert!(!session.tree().rows()[1].expanded);
        assert!(!session.tree().rows()[1].loading);
        assert_eq!(session.toggle(&child), Some((child, neighbor.raw)));
    }

    #[test]
    fn a_load_error_is_visible_only_in_its_own_mode() {
        let (mut session, _, _, _files) = sample();
        let (root, _) = session.set_mode(Mode::Callers).pop().unwrap();
        session.failed(Mode::Callers, &root, "server stopped".into());
        session.set_mode(Mode::Callees);
        assert_eq!(session.error(), None);
        session.set_mode(Mode::Callers);
        assert_eq!(session.error(), Some("server stopped"));
    }

    #[test]
    fn a_call_back_to_a_grandparent_is_recursive_and_cannot_expand() {
        let (mut session, mut root_item, neighbor, _files) = sample();
        let (root, _) = session.set_mode(Mode::Callers).pop().unwrap();
        session.loaded(Mode::Callers, &root, vec![call(neighbor)], false);
        let child = key(&session, 1);
        session.toggle(&child).unwrap();
        root_item.selection.end.character += 1;
        root_item.raw = Arc::new(json!({ "data": "another server payload" }));
        session.loaded(Mode::Callers, &child, vec![call(root_item)], false);
        let recursive = key(&session, 2);
        assert!(session.tree().get(&recursive).unwrap().recursive);
        assert!(!session.tree().rows()[2].expandable);
        assert!(session.toggle(&recursive).is_none());
    }

    #[test]
    fn a_same_named_symbol_in_another_file_is_not_recursive() {
        let (mut session, mut candidate, neighbor, _files) = sample();
        candidate.key = neighbor.key;
        let (root, _) = session.set_mode(Mode::Callers).pop().unwrap();
        session.loaded(Mode::Callers, &root, vec![call(candidate)], false);
        let child = key(&session, 1);
        assert!(!session.tree().get(&child).unwrap().recursive);
        assert!(session.toggle(&child).is_some());
    }

    #[test]
    fn a_same_named_symbol_at_another_position_in_the_same_file_is_not_recursive() {
        let (mut session, mut candidate, _, _files) = sample();
        candidate.selection = span(10);
        let (root, _) = session.set_mode(Mode::Callees).pop().unwrap();
        session.loaded(Mode::Callees, &root, vec![call(candidate)], false);
        let child = key(&session, 1);
        assert!(!session.tree().get(&child).unwrap().recursive);
        assert!(session.toggle(&child).is_some());
    }

    #[test]
    fn a_truncated_reply_ends_with_a_disabled_cap_row() {
        let (mut session, _, neighbor, _files) = sample();
        let (root, _) = session.set_mode(Mode::Callers).pop().unwrap();
        session.loaded(Mode::Callers, &root, vec![call(neighbor); CALL_LIMIT], true);
        let rows = session.tree().rows();
        assert_eq!(rows.len(), CALL_LIMIT + 2);
        assert!(rows[..=CALL_LIMIT].iter().all(|row| row.expandable));
        let notice = rows.last().unwrap();
        assert_eq!(notice.depth, 1);
        assert!(!notice.expandable);
        let notice = notice.key.clone();
        assert!(session.tree().get(&notice).unwrap().item.is_none());
        assert!(session.preview(&notice).is_none());
        assert!(session.target(&notice).is_none());
        assert!(session.toggle(&notice).is_none());
    }

    #[test]
    fn a_caller_previews_its_own_file_and_every_call_site() {
        let (mut session, _, neighbor, _files) = sample();
        let (root, _) = session.set_mode(Mode::Callers).pop().unwrap();
        session.loaded(Mode::Callers, &root, vec![call(neighbor.clone())], false);
        let preview = session.preview(&key(&session, 1)).unwrap();
        assert_eq!(preview.key, neighbor.key);
        assert_eq!(preview.ranges, [span(9), span(15)]);
    }

    #[test]
    fn a_nested_callee_previews_its_immediate_parents_file_and_call_sites() {
        let (mut session, _, neighbor, files) = sample();
        let (root, _) = session.set_mode(Mode::Callees).pop().unwrap();
        session.loaded(Mode::Callees, &root, vec![call(neighbor.clone())], false);
        let parent = key(&session, 1);
        session.toggle(&parent).unwrap();
        let callee = item("callee", &files.path().join("callee.ts"), 6);
        session.loaded(Mode::Callees, &parent, vec![call(callee)], false);
        let child = key(&session, 2);
        let preview = session.preview(&child).unwrap();
        assert_eq!(preview.key, neighbor.key);
        assert_eq!(preview.ranges, [span(9), span(15)]);
        assert_eq!(
            session.target(&child),
            Some((neighbor.key, span(9).start, 0))
        );
    }

    #[test]
    fn a_root_previews_its_own_selection_in_both_modes() {
        let (mut session, root_item, _, _files) = sample();
        for mode in [Mode::Callers, Mode::Callees] {
            let (root, _) = session.set_mode(mode).pop().unwrap();
            let preview = session.preview(&root).unwrap();
            assert_eq!(preview.key, root_item.key);
            assert_eq!(preview.ranges, [root_item.selection]);
        }
    }

    #[test]
    fn a_callers_target_is_the_first_call_site() {
        let (mut session, _, neighbor, _files) = sample();
        let (root, _) = session.set_mode(Mode::Callers).pop().unwrap();
        session.loaded(Mode::Callers, &root, vec![call(neighbor.clone())], false);
        assert_eq!(
            session.target(&key(&session, 1)),
            Some((neighbor.key, span(9).start, 0))
        );
    }

    #[test]
    fn a_roots_target_is_the_declaration_selection_start() {
        let (session, root_item, _, _files) = sample();
        assert_eq!(
            session.target(&key(&session, 0)),
            Some((root_item.key, root_item.selection.start, 0))
        );
    }

    #[test]
    fn messages_use_the_exact_call_hierarchy_text() {
        assert_eq!(Message::NoSymbol.text(), "No symbol at the caret");
        assert_eq!(
            Message::Unavailable.text(),
            "Call hierarchy is not available for this file"
        );
        assert_eq!(Message::NotRunning.text(), "Language server is not running");
        assert_eq!(
            Message::Failed("timed out".into()).text(),
            "Call hierarchy failed: timed out"
        );
    }
}
