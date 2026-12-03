//! Pending index updates and the grouped, flattened TODO list.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use tempest_project::{ChangeKind, ProjectChange};
use tempest_text::Buffer;
use tempest_todo::{TodoIndex, TodoItem};

use super::virtual_tree::{Node, VirtualTree};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Scope {
    #[default]
    Project,
    CurrentFile,
    ChangedFiles,
}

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
    pub(crate) fn rebuild(
        &mut self,
        snapshot: &Snapshot,
        scope: Scope,
        current: Option<&Path>,
        changed: &HashSet<PathBuf>,
    ) {
        let mut expand = Vec::new();
        let roots = snapshot
            .iter()
            .filter(|(path, _)| match scope {
                Scope::Project => true,
                Scope::CurrentFile => current == Some(path.as_path()),
                Scope::ChangedFiles => changed.contains(*path),
            })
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
        let changed = HashSet::from([PathBuf::from("b.ts")]);
        model.rebuild(&snapshot, Scope::Project, None, &changed);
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
        model.rebuild(&snapshot, Scope::Project, None, &changed);
        assert_eq!(summary(&model), ["a.ts (2)", "b.ts (1)", "1: TODO three"]);
        model.rebuild(
            &snapshot,
            Scope::CurrentFile,
            Some(Path::new("b.ts")),
            &changed,
        );
        assert_eq!(summary(&model), ["b.ts (1)", "1: TODO three"]);
        model.rebuild(
            &snapshot,
            Scope::ChangedFiles,
            Some(Path::new("a.ts")),
            &changed,
        );
        assert_eq!(summary(&model), ["b.ts (1)", "1: TODO three"]);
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
