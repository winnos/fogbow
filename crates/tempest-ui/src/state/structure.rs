use super::{
    outline::{OutlineData, SYMBOL_LIMIT},
    virtual_tree::{Key, Node, VirtualTree},
};
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub sort_alphabetically: bool,
    pub show_fields: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            sort_alphabetically: false,
            show_fields: true,
        }
    }
}

pub struct Row {
    /// The truncation notice has no symbol to navigate to.
    pub node: Option<u32>,
    pub name: String,
    pub detail: Option<String>,
    pub kind: u32,
    pub deprecated: bool,
    pub positions: Vec<usize>,
}

pub struct Built {
    tree: VirtualTree<Row>,
    keys: Vec<Option<Key>>,
}

pub struct Structure {
    pub options: Options,
    pub autoscroll: bool,
    tree: VirtualTree<Row>,
    keys: Vec<Option<Key>>,
    collapsed: BTreeSet<Key>,
    filtered: bool,
    selection_before_filter: Option<Key>,
}

impl Default for Structure {
    fn default() -> Self {
        Self {
            options: Options::default(),
            autoscroll: true,
            tree: VirtualTree::default(),
            keys: Vec::new(),
            collapsed: BTreeSet::new(),
            filtered: false,
            selection_before_filter: None,
        }
    }
}

impl Structure {
    pub fn build(
        data: &OutlineData,
        options: Options,
        matches: Option<&[(u32, Vec<usize>)]>,
    ) -> Built {
        let matches = matches.map(|matches| {
            matches
                .iter()
                .map(|(node, positions)| (*node, positions.as_slice()))
                .collect()
        });
        let mut builder = Builder {
            data,
            options,
            matches,
            keys: vec![None; data.nodes.len()],
            branches: Vec::new(),
        };
        let mut roots = builder.level(None, &mut Vec::new());
        if data.truncated {
            roots.push(Node {
                part: "truncated".into(),
                value: Row {
                    node: None,
                    name: format!("First {SYMBOL_LIMIT} symbols"),
                    detail: None,
                    kind: 0,
                    deprecated: false,
                    positions: Vec::new(),
                },
                expandable: false,
                children: None,
            });
        }
        let mut tree = VirtualTree::default();
        tree.set_roots(roots);
        for key in &builder.branches {
            tree.toggle(key);
        }
        Built {
            tree,
            keys: builder.keys,
        }
    }

    pub fn adopt(&mut self, mut built: Built, filtered: bool) {
        let mut selected = self.tree.selected().cloned();
        if filtered && !self.filtered {
            self.selection_before_filter = selected.clone();
        } else if !filtered && self.filtered {
            selected = self.selection_before_filter.take();
        }
        if !filtered {
            if self.options.show_fields {
                self.collapsed.retain(|key| built.tree.get(key).is_some());
            }
            for key in &self.collapsed {
                if built.tree.expanded().contains(key) {
                    built.tree.toggle(key);
                }
            }
        }
        built.tree.select(selected);
        self.tree = built.tree;
        self.keys = built.keys;
        self.filtered = filtered;
    }

    pub fn clear(&mut self) {
        *self = Self {
            options: self.options,
            autoscroll: self.autoscroll,
            ..Self::default()
        };
    }

    pub fn visible(&self) -> &VirtualTree<Row> {
        &self.tree
    }

    pub fn visible_mut(&mut self) -> &mut VirtualTree<Row> {
        &mut self.tree
    }

    pub fn toggle(&mut self, key: &Key) {
        let expanded = self.tree.expanded().contains(key);
        self.tree.toggle(key);
        if !self.filtered {
            if expanded {
                self.collapsed.insert(key.clone());
            } else if self.tree.expanded().contains(key) {
                self.collapsed.remove(key);
            }
        }
    }

    pub fn reveal(&mut self, node: u32) -> Option<usize> {
        let key = self.keys.get(node as usize)?.as_ref()?.clone();
        for len in 1..key.len() {
            if !self.tree.expanded().contains(&key[..len]) {
                self.tree.toggle(&key[..len].to_vec());
            }
        }
        let index = self.tree.rows().iter().position(|row| row.key == key)?;
        self.tree.select(Some(key));
        Some(index)
    }
}

struct Builder<'a> {
    data: &'a OutlineData,
    options: Options,
    matches: Option<HashMap<u32, &'a [usize]>>,
    keys: Vec<Option<Key>>,
    branches: Vec<Key>,
}

impl Builder<'_> {
    fn level(&mut self, parent: Option<u32>, path: &mut Key) -> Vec<Node<Row>> {
        let mut result = Vec::new();
        let mut ordinals = HashMap::new();
        for &index in self.data.child_indices(parent) {
            let node = &self.data.nodes[index as usize];
            // Number siblings in source order even when filtering or sorting hides one.
            let ordinal = ordinals.entry((node.kind, node.name.as_str())).or_insert(0);
            *ordinal += 1;
            if !self.options.show_fields && matches!(node.kind, 7 | 8) {
                continue;
            }
            let part = format!("{}:{ordinal}:{}", node.kind, node.name);
            path.push(part.clone());
            let children = self.level(Some(index), path);
            let positions = self
                .matches
                .as_ref()
                .and_then(|matches| matches.get(&index));
            let expandable = !children.is_empty();
            if self.matches.is_none() || positions.is_some() || expandable {
                self.keys[index as usize] = Some(path.clone());
                if expandable {
                    self.branches.push(path.clone());
                }
                result.push(Node {
                    part,
                    value: Row {
                        node: Some(index),
                        name: node.name.clone(),
                        detail: node.detail.clone(),
                        kind: node.kind,
                        deprecated: node.deprecated,
                        positions: positions.map_or_else(Vec::new, |positions| positions.to_vec()),
                    },
                    expandable,
                    children: expandable.then_some(children),
                });
            }
            path.pop();
        }
        if self.options.sort_alphabetically {
            result.sort_by_cached_key(|node| node.value.name.to_lowercase());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{lsp::SymbolNode, outline::OutlineData};

    fn outline(symbols: &[(&str, u16, u32)], truncated: bool) -> OutlineData {
        OutlineData::new(
            symbols
                .iter()
                .enumerate()
                .map(|(i, (name, depth, kind))| SymbolNode {
                    name: (*name).into(),
                    detail: None,
                    kind: *kind,
                    deprecated: false,
                    range: i..symbols.len(),
                    selection: i..i,
                    depth: *depth,
                })
                .collect(),
            truncated,
        )
    }

    fn rebuild(tree: &mut Structure, data: &OutlineData, matches: Option<&[(u32, Vec<usize>)]>) {
        tree.adopt(
            Structure::build(data, tree.options, matches),
            matches.is_some(),
        );
    }

    fn rows(tree: &Structure) -> Vec<&Row> {
        tree.visible()
            .rows()
            .iter()
            .map(|row| tree.visible().get(&row.key).unwrap())
            .collect()
    }

    fn names(tree: &Structure) -> Vec<&str> {
        rows(tree)
            .into_iter()
            .map(|row| row.name.as_str())
            .collect()
    }

    fn sample() -> OutlineData {
        outline(
            &[
                ("Zebra", 0, 5),
                ("Zed", 1, 6),
                ("bee", 1, 6),
                ("apple", 0, 12),
            ],
            false,
        )
    }

    #[test]
    fn symbols_follow_position_order_by_default() {
        let mut tree = Structure::default();
        rebuild(&mut tree, &sample(), None);
        assert_eq!(names(&tree), ["Zebra", "Zed", "bee", "apple"]);
        assert!(tree.autoscroll);
    }

    #[test]
    fn alphabetical_sort_ignores_case_at_each_level() {
        let mut tree = Structure::default();
        tree.options.sort_alphabetically = true;
        rebuild(&mut tree, &sample(), None);
        assert_eq!(names(&tree), ["apple", "Zebra", "bee", "Zed"]);
    }

    #[test]
    fn hiding_fields_keeps_their_siblings() {
        let data = outline(
            &[
                ("Class", 0, 5),
                ("prop", 1, 7),
                ("field", 1, 8),
                ("run", 1, 6),
            ],
            false,
        );
        let mut tree = Structure::default();
        rebuild(&mut tree, &data, None);
        assert_eq!(names(&tree), ["Class", "prop", "field", "run"]);
        tree.options.show_fields = false;
        rebuild(&mut tree, &data, None);
        assert_eq!(names(&tree), ["Class", "run"]);
    }

    #[test]
    fn a_match_keeps_and_expands_every_ancestor() {
        let data = outline(
            &[
                ("Class", 0, 5),
                ("run", 1, 6),
                ("target", 2, 13),
                ("other", 1, 6),
            ],
            false,
        );
        let mut tree = Structure::default();
        rebuild(&mut tree, &data, None);
        let root = tree.visible().rows()[0].key.clone();
        tree.toggle(&root);
        rebuild(&mut tree, &data, Some(&[(2, vec![0, 1])]));
        assert_eq!(names(&tree), ["Class", "run", "target"]);
        assert!(tree.visible().rows()[..2].iter().all(|row| row.expanded));
    }

    #[test]
    fn only_matches_carry_highlight_positions() {
        let mut tree = Structure::default();
        rebuild(&mut tree, &sample(), Some(&[(2, vec![0, 2])]));
        let rows = rows(&tree);
        assert_eq!(rows[0].name, "Zebra");
        assert!(rows[0].positions.is_empty());
        assert_eq!(rows[1].positions, [0, 2]);
    }

    #[test]
    fn every_branch_starts_expanded() {
        let data = outline(&[("Class", 0, 5), ("run", 1, 6), ("local", 2, 13)], false);
        let mut tree = Structure::default();
        rebuild(&mut tree, &data, None);
        assert_eq!(names(&tree), ["Class", "run", "local"]);
        assert_eq!(tree.visible().expanded().len(), 2);
    }

    #[test]
    fn a_user_collapse_survives_rebuilding() {
        let mut tree = Structure::default();
        rebuild(&mut tree, &sample(), None);
        let root = tree.visible().rows()[0].key.clone();
        tree.toggle(&root);
        rebuild(&mut tree, &sample(), None);
        assert_eq!(names(&tree), ["Zebra", "apple"]);
        assert!(!tree.visible().expanded().contains(&root));
    }

    #[test]
    fn a_new_branch_starts_expanded_after_rebuilding() {
        let mut tree = Structure::default();
        rebuild(&mut tree, &sample(), None);
        let data = outline(
            &[
                ("Zebra", 0, 5),
                ("bee", 1, 6),
                ("apple", 0, 12),
                ("local", 1, 13),
            ],
            false,
        );
        rebuild(&mut tree, &data, None);
        assert_eq!(names(&tree), ["Zebra", "bee", "apple", "local"]);
    }

    #[test]
    fn overload_keys_are_distinct_and_survive_filtering() {
        let data = outline(&[("Class", 0, 5), ("run", 1, 6), ("run", 1, 6)], false);
        let mut tree = Structure::default();
        rebuild(&mut tree, &data, None);
        let first = tree.visible().rows()[1].key.clone();
        let second = tree.visible().rows()[2].key.clone();
        assert_ne!(first, second);
        rebuild(&mut tree, &data, Some(&[(2, vec![0])]));
        assert_eq!(tree.visible().rows()[1].key, second);
    }

    #[test]
    fn truncation_adds_a_non_symbol_row_at_the_end() {
        let data = outline(&[("Zebra", 0, 5)], true);
        let mut tree = Structure::default();
        tree.options.sort_alphabetically = true;
        rebuild(&mut tree, &data, Some(&[(0, vec![0])]));
        assert_eq!(names(&tree), ["Zebra", "First 50000 symbols"]);
        assert_eq!(rows(&tree)[1].node, None);
        assert!(!tree.visible().rows()[1].expandable);
    }

    #[test]
    fn clearing_the_filter_restores_the_selection_and_collapses() {
        let mut tree = Structure::default();
        rebuild(&mut tree, &sample(), None);
        let root = tree.visible().rows()[0].key.clone();
        let selected = tree.visible().rows()[3].key.clone();
        tree.toggle(&root);
        tree.visible_mut().select(Some(selected.clone()));
        rebuild(&mut tree, &sample(), Some(&[(2, vec![0])]));
        assert!(tree.visible().selected().is_none());
        assert!(tree.visible().expanded().contains(&root));
        tree.reveal(2);
        rebuild(&mut tree, &sample(), None);
        assert_eq!(tree.visible().selected(), Some(&selected));
        assert!(!tree.visible().expanded().contains(&root));
    }

    #[test]
    fn reveal_expands_ancestors_and_returns_the_selected_row() {
        let data = outline(&[("Class", 0, 5), ("run", 1, 6), ("local", 2, 13)], false);
        let mut tree = Structure::default();
        rebuild(&mut tree, &data, None);
        let root = tree.visible().rows()[0].key.clone();
        let method = tree.visible().rows()[1].key.clone();
        let local = tree.visible().rows()[2].key.clone();
        tree.toggle(&method);
        tree.toggle(&root);
        assert_eq!(tree.reveal(2), Some(2));
        assert_eq!(tree.visible().selected(), Some(&local));
        assert_eq!(tree.reveal(3), None);
    }
}
