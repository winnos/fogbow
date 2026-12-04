//! Pending index updates and the grouped, flattened TODO list.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use tempest_project::{ChangeKind, ProjectChange};
use tempest_scopes::Membership;
use tempest_text::Buffer;
use tempest_todo::{TodoIndex, TodoItem};

use super::virtual_tree::{Node, VirtualTree};

pub(crate) enum Update {
    Watch(ChangeKind),
    Save(Buffer),
}

#[derive(Default)]
pub(crate) struct Pending {
    pub(crate) rescan: bool,
    pub(crate) files: BTreeMap<PathBuf, Update>,
}

impl Pending {
    pub(crate) fn watch(&mut self, changes: &[ProjectChange]) {
        self.files.extend(
            changes
                .iter()
                .map(|change| (change.path.clone(), Update::Watch(change.kind))),
        );
    }

    pub(crate) fn rescan(&mut self) {
        self.rescan = true;
        self.files.clear();
    }

    pub(crate) fn is_empty(&self) -> bool {
        !self.rescan && self.files.is_empty()
    }

    pub(crate) fn take(&mut self, allowed: bool) -> Option<Self> {
        (allowed && !self.is_empty()).then(|| std::mem::take(self))
    }
}

pub(crate) type Snapshot = BTreeMap<PathBuf, Vec<Arc<TodoItem>>>;

pub(crate) fn snapshot(index: &TodoIndex) -> Snapshot {
    index
        .by_file()
        .into_iter()
        .map(|(path, items)| {
            (
                path.to_owned(),
                items
                    .into_iter()
                    .map(|item| Arc::new(item.clone()))
                    .collect(),
            )
        })
        .collect()
}

pub(crate) enum Row {
    File { path: PathBuf, count: usize },
    Hit(Arc<TodoItem>),
}

#[derive(Default)]
pub(crate) struct Model {
    pub(crate) tree: VirtualTree<Row>,
}

impl Model {
    pub(crate) fn rebuild(&mut self, snapshot: &Snapshot, membership: &Membership) {
        let mut expand = Vec::new();
        let roots = snapshot
            .iter()
            .filter(|(path, _)| membership.contains(path))
            .map(|(path, items)| {
                // Debug formatting distinguishes paths with different non-UTF-8 bytes.
                let part = format!("{path:?}");
                let key = vec![part.clone()];
                if self.tree.get(&key).is_none() {
                    expand.push(key);
                }
                Node {
                    part,
                    value: Row::File {
                        path: path.clone(),
                        count: items.len(),
                    },
                    expandable: true,
                    children: Some(
                        items
                            .iter()
                            .map(|item| Node {
                                part: item.line.to_string(),
                                value: Row::Hit(item.clone()),
                                expandable: false,
                                children: None,
                            })
                            .collect(),
                    ),
                }
            })
            .collect();
        self.tree.set_roots(roots);
        for key in expand {
            self.tree.toggle(&key);
        }
        self.tree.prune();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_scopes::Matcher;
    use tempest_todo::{Patterns, scan_text};

    #[test]
    fn todo_flatten_groups_by_file_with_counts_and_filters_by_scope() {
        let mut snapshot = Snapshot::new();
        let patterns = Patterns::new(&[]).unwrap();
        for (path, text) in [
            ("a.ts", "// TODO one\n// FIXME two"),
            ("b.ts", "// TODO three"),
        ] {
            let path = PathBuf::from(path);
            let hits = scan_text(&path, text, &patterns).unwrap();
            snapshot.insert(path, hits.into_iter().map(Arc::new).collect());
        }
        let mut model = Model::default();
        model.rebuild(&snapshot, &Membership::All);
        let summary = |model: &Model| {
            model
                .tree
                .rows()
                .iter()
                .map(|visible| match model.tree.get(&visible.key).unwrap() {
                    Row::File { path, count } => format!("{} ({count})", path.display()),
                    Row::Hit(hit) => format!("{}: {}", hit.line + 1, hit.text),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            summary(&model),
            [
                "a.ts (2)",
                "1: TODO one",
                "2: FIXME two",
                "b.ts (1)",
                "1: TODO three"
            ]
        );
        let file = model.tree.rows()[0].key.clone();
        model.tree.toggle(&file);
        model.rebuild(&snapshot, &Membership::All);
        assert_eq!(summary(&model), ["a.ts (2)", "b.ts (1)", "1: TODO three"]);
        model.rebuild(
            &snapshot,
            &Membership::Paths(Arc::new([PathBuf::from("b.ts")].into())),
        );
        assert_eq!(summary(&model), ["b.ts (1)", "1: TODO three"]);
    }

    #[test]
    fn todo_flatten_keeps_only_members_of_a_pattern() {
        let patterns = Patterns::new(&[]).unwrap();
        let snapshot = ["src/a.ts", "src/a.test.ts", "docs/a.ts"]
            .into_iter()
            .map(|path| {
                let path = PathBuf::from(path);
                let items = scan_text(&path, "// TODO first", &patterns).unwrap();
                (path, items.into_iter().map(Arc::new).collect())
            })
            .collect();
        let membership = Membership::Pattern(Arc::new(
            Matcher::new("src/**/*.ts && !**/*.test.ts").unwrap(),
        ));
        let mut model = Model::default();
        model.rebuild(&snapshot, &membership);
        let rows = model.tree.rows();
        assert_eq!(rows.len(), 2);
        assert!(matches!(model.tree.get(&rows[1].key), Some(Row::Hit(hit))
            if hit.path == std::path::Path::new("src/a.ts")));
    }

    #[test]
    fn todo_queue_retains_work_under_power_save_and_coalesces_by_path() {
        let mut pending = Pending::default();
        let path = PathBuf::from("a.ts");
        pending.watch(&[ProjectChange {
            path: path.clone(),
            kind: ChangeKind::Changed,
        }]);
        assert!(pending.take(false).is_none());
        pending.watch(&[ProjectChange {
            path: path.clone(),
            kind: ChangeKind::Removed,
        }]);
        let batch = pending.take(true).unwrap();
        assert!(matches!(
            batch.files.get(&path),
            Some(Update::Watch(ChangeKind::Removed))
        ));
        assert!(pending.is_empty());
        pending.watch(&[ProjectChange {
            path,
            kind: ChangeKind::Changed,
        }]);
        pending.rescan();
        let batch = pending.take(true).unwrap();
        assert!(batch.rescan);
        assert!(batch.files.is_empty());
    }
}
