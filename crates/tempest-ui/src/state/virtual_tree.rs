use std::{
    cell::{Cell, OnceCell},
    collections::{BTreeMap, BTreeSet},
};

pub type Key = Vec<String>;

pub struct Node<T> {
    pub part: String,
    pub value: T,
    pub expandable: bool,
    pub children: Option<Vec<Node<T>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibleRow {
    pub key: Key,
    pub depth: usize,
    pub expandable: bool,
    pub expanded: bool,
    pub loading: bool,
}

struct Entry<T> {
    value: T,
    expandable: bool,
    children: Option<Vec<Key>>,
}

pub struct VirtualTree<T> {
    roots: Vec<Key>,
    entries: BTreeMap<Key, Entry<T>>,
    expanded: BTreeSet<Key>,
    loading: BTreeSet<Key>,
    selected: Option<Key>,
    rows: OnceCell<Vec<VisibleRow>>,
    rebuilds: Cell<usize>,
}

impl<T> Default for VirtualTree<T> {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            entries: BTreeMap::new(),
            expanded: BTreeSet::new(),
            loading: BTreeSet::new(),
            selected: None,
            rows: OnceCell::new(),
            rebuilds: Cell::new(0),
        }
    }
}

impl<T> VirtualTree<T> {
    pub fn set_roots(&mut self, nodes: Vec<Node<T>>) {
        self.entries.clear();
        self.loading.clear();
        self.roots = self.insert_level(&[], nodes);
        self.rows.take();
    }

    pub(super) fn replace_roots_from(&mut self, start: usize, nodes: Vec<Node<T>>) {
        let replaced = self.roots.split_off(start);
        self.remove_level(replaced);
        let roots = self.insert_level(&[], nodes);
        self.roots.extend(roots);
        self.rows.take();
    }

    pub(super) fn insert_root(&mut self, index: usize, node: Node<T>) {
        let key = self.insert_level(&[], vec![node]).pop().unwrap();
        self.roots.insert(index, key);
        self.rows.take();
    }

    pub(super) fn remove_root(&mut self, index: usize, forget: bool) {
        let key = self.roots.remove(index);
        if forget {
            self.expanded.retain(|path| !path.starts_with(&key));
            if self
                .selected
                .as_ref()
                .is_some_and(|path| path.starts_with(&key))
            {
                self.selected = None;
            }
        }
        self.remove_level(vec![key]);
        self.rows.take();
    }

    pub fn set_children(&mut self, key: &Key, nodes: Vec<Node<T>>) {
        let Some(entry) = self.entries.get_mut(key).filter(|entry| entry.expandable) else {
            return;
        };
        if let Some(children) = entry.children.take() {
            self.remove_level(children);
        }
        let children = self.insert_level(key, nodes);
        self.entries.get_mut(key).unwrap().children = Some(children);
        self.loading.remove(key);
        self.rows.take();
    }

    /// Returns an unloaded key once, even if it is collapsed and reopened in flight.
    pub fn toggle(&mut self, key: &Key) -> Option<Key> {
        let entry = self.entries.get(key).filter(|entry| entry.expandable)?;
        self.rows.take();
        if self.expanded.remove(key) {
            if self
                .selected
                .as_ref()
                .is_some_and(|selected| selected.starts_with(key))
            {
                self.selected = Some(key.clone());
            }
            return None;
        }
        self.expanded.insert(key.clone());
        (entry.children.is_none() && self.loading.insert(key.clone())).then(|| key.clone())
    }

    /// After replacing roots or loading children, request visible restored expansions.
    pub fn load_expanded(&mut self) -> Vec<Key> {
        self.load_expanded_where(|_| true)
    }

    pub(super) fn load_expanded_where(&mut self, ready: impl Fn(&T) -> bool) -> Vec<Key> {
        let mut pending = Vec::new();
        self.visit(&self.roots, &mut |key, entry| {
            if entry.expandable
                && self.expanded.contains(key)
                && entry.children.is_none()
                && !self.loading.contains(key)
                && ready(&entry.value)
            {
                pending.push(key.clone());
            }
        });
        if !pending.is_empty() {
            self.loading.extend(pending.iter().cloned());
            self.rows.take();
        }
        pending
    }

    pub fn load_failed(&mut self, key: &Key) {
        if self.loading.remove(key) {
            self.expanded.remove(key);
            self.rows.take();
        }
    }

    pub fn expanded(&self) -> &BTreeSet<Key> {
        &self.expanded
    }

    /// Keep unknown descendants until their nearest unloaded ancestor is fetched.
    pub fn prune(&mut self) {
        let entries = &self.entries;
        let count = self.expanded.len();
        self.expanded.retain(|key| {
            key.split_last().is_some_and(|(_, parent)| {
                entries.get(key).map_or_else(
                    || {
                        (1..=parent.len())
                            .rev()
                            .find_map(|len| entries.get(&parent[..len]))
                            .is_some_and(|entry| entry.expandable && entry.children.is_none())
                    },
                    |entry| entry.expandable,
                )
            })
        });
        if self.expanded.len() != count {
            self.rows.take();
        }
        if self.selected.as_ref().is_some_and(|key| {
            !entries.contains_key(key)
                || (1..key.len()).any(|len| !self.expanded.contains(&key[..len]))
        }) {
            self.selected = None;
        }
    }

    pub fn rows(&self) -> &[VisibleRow] {
        self.rows.get_or_init(|| {
            self.rebuilds.set(self.rebuilds.get() + 1);
            let mut rows = Vec::new();
            self.visit(&self.roots, &mut |key, entry| {
                rows.push(VisibleRow {
                    key: key.clone(),
                    depth: key.len() - 1,
                    expandable: entry.expandable,
                    expanded: self.expanded.contains(key),
                    loading: self.loading.contains(key),
                });
            });
            rows
        })
    }

    pub fn len(&self) -> usize {
        self.rows().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, key: &Key) -> Option<&T> {
        self.entries.get(key).map(|entry| &entry.value)
    }

    pub fn selected(&self) -> Option<&Key> {
        self.selected.as_ref()
    }

    pub fn select(&mut self, key: Option<Key>) {
        self.selected = key.filter(|key| self.rows().iter().any(|row| &row.key == key));
    }

    pub fn move_selection(&mut self, delta: isize) {
        let rows = self.rows();
        if rows.is_empty() {
            self.selected = None;
            return;
        }
        let current = rows
            .iter()
            .position(|row| Some(&row.key) == self.selected.as_ref());
        let index = current.map_or_else(
            || if delta < 0 { rows.len() - 1 } else { 0 },
            |index| index.saturating_add_signed(delta).min(rows.len() - 1),
        );
        self.selected = Some(rows[index].key.clone());
    }

    pub fn rebuilds(&self) -> usize {
        self.rebuilds.get()
    }

    fn visit(&self, keys: &[Key], visit: &mut impl FnMut(&Key, &Entry<T>)) {
        for key in keys {
            let entry = &self.entries[key];
            visit(key, entry);
            if self.expanded.contains(key)
                && let Some(children) = &entry.children
            {
                self.visit(children, visit);
            }
        }
    }

    fn insert_level(&mut self, parent: &[String], nodes: Vec<Node<T>>) -> Vec<Key> {
        let reserved: BTreeSet<_> = nodes.iter().map(|node| node.part.clone()).collect();
        let mut ordinals = BTreeMap::new();
        nodes
            .into_iter()
            .map(|node| {
                let ordinal = ordinals.entry(node.part.clone()).or_insert(0);
                *ordinal += 1;
                let part = if *ordinal == 1 {
                    node.part
                } else {
                    loop {
                        let part = format!("{}#{}", node.part, ordinal);
                        if !reserved.contains(&part) {
                            break part;
                        }
                        *ordinal += 1;
                    }
                };
                let mut key = parent.to_vec();
                key.push(part);
                let children = node
                    .children
                    .map(|children| self.insert_level(&key, children));
                self.entries.insert(
                    key.clone(),
                    Entry {
                        value: node.value,
                        expandable: node.expandable,
                        children,
                    },
                );
                key
            })
            .collect()
    }

    fn remove_level(&mut self, keys: Vec<Key>) {
        for key in keys {
            self.loading.remove(&key);
            if let Some(children) = self.entries.remove(&key).and_then(|entry| entry.children) {
                self.remove_level(children);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(parts: &[&str]) -> Key {
        parts.iter().map(|part| (*part).into()).collect()
    }

    fn branch(part: &str, children: Option<Vec<Node<()>>>) -> Node<()> {
        Node {
            part: part.into(),
            value: (),
            expandable: true,
            children,
        }
    }

    fn tree(children: Option<Vec<Node<()>>>) -> VirtualTree<()> {
        let mut tree = VirtualTree::default();
        tree.set_roots(vec![branch("root", children)]);
        tree
    }

    #[test]
    fn rows_flatten_only_expanded_branches() {
        let mut tree = tree(Some(vec![branch(
            "child",
            Some(vec![branch("grandchild", None)]),
        )]));
        assert_eq!(tree.len(), 1);
        tree.toggle(&key(&["root"]));
        assert_eq!(tree.len(), 2);
        assert_eq!(tree.rows()[1].key, key(&["root", "child"]));
        assert_eq!(tree.rows()[1].depth, 1);
        assert!(!tree.rows()[1].expanded);
    }

    #[test]
    fn expanding_an_unloaded_node_asks_for_one_fetch() {
        let root = key(&["root"]);
        let mut tree = tree(None);
        assert_eq!(tree.toggle(&root), Some(root));
        assert!(tree.rows()[0].loading);
        assert!(tree.load_expanded().is_empty());
    }

    #[test]
    fn a_second_toggle_while_loading_asks_for_nothing() {
        let root = key(&["root"]);
        let mut tree = tree(None);
        tree.toggle(&root);
        assert_eq!(tree.toggle(&root), None);
        assert!(!tree.rows()[0].expanded);
        assert_eq!(tree.toggle(&root), None);
        assert!(tree.rows()[0].expanded);
    }

    #[test]
    fn collapse_keeps_loaded_children() {
        let root = key(&["root"]);
        let mut tree = tree(None);
        tree.toggle(&root);
        tree.toggle(&root);
        tree.set_children(&root, vec![branch("child", None)]);
        assert_eq!(tree.len(), 1);
        assert_eq!(tree.toggle(&root), None);
        assert_eq!(tree.len(), 2);
    }

    #[test]
    fn duplicate_sibling_names_get_ordinals() {
        let mut tree = VirtualTree::default();
        tree.set_roots(vec![
            branch("a", None),
            branch("a", None),
            branch("a#2", None),
            branch("a", None),
        ]);
        let keys = tree
            .rows()
            .iter()
            .map(|row| &row.key[0])
            .collect::<Vec<_>>();
        assert_eq!(keys, ["a", "a#3", "a#2", "a#4"]);
    }

    #[test]
    fn several_changes_rebuild_rows_once() {
        let root = key(&["root"]);
        let mut tree = tree(None);
        assert_eq!(tree.len(), 1);
        tree.toggle(&root);
        tree.set_children(&root, vec![branch("child", None)]);
        assert_eq!(tree.rebuilds(), 1);
        assert_eq!(tree.len(), 2);
        assert_eq!(tree.rows().len(), 2);
        assert_eq!(tree.rebuilds(), 2);
    }

    #[test]
    fn expansion_survives_replacing_the_roots() {
        let root = key(&["root"]);
        let mut tree = tree(None);
        tree.toggle(&root);
        tree.set_roots(vec![branch("root", None)]);
        assert!(tree.rows()[0].expanded);
        assert_eq!(tree.load_expanded(), [root]);
        assert!(tree.load_expanded().is_empty());
    }

    #[test]
    fn keys_that_no_longer_exist_are_pruned() {
        let root = key(&["root"]);
        let child = key(&["root", "child"]);
        let mut tree = tree(Some(vec![branch("child", None)]));
        tree.toggle(&root);
        tree.toggle(&child);
        tree.set_roots(vec![branch("root", None)]);
        tree.prune();
        assert!(tree.expanded().contains(&child));
        tree.set_children(&root, Vec::new());
        tree.prune();
        assert_eq!(tree.expanded(), &BTreeSet::from([root]));
    }

    #[test]
    fn selection_moves_over_visible_rows_only() {
        let root = key(&["root"]);
        let mut tree = tree(Some(vec![branch("hidden", None)]));
        tree.move_selection(1);
        tree.move_selection(1);
        assert_eq!(tree.selected(), Some(&root));
        tree.toggle(&root);
        tree.move_selection(1);
        assert_eq!(tree.selected(), Some(&key(&["root", "hidden"])));
        tree.toggle(&root);
        assert_eq!(tree.selected(), Some(&root));
    }
}
