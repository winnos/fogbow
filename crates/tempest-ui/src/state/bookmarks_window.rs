//! Group the default bookmark list into file and bookmark rows.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use tempest_bookmarks::{Bookmark, BookmarkStore, Target};

use super::virtual_tree::{Node, VirtualTree};

pub(crate) enum Row {
    File { path: PathBuf, count: usize },
    Bookmark(Bookmark),
}

impl Row {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::File { path, .. } => path,
            Self::Bookmark(mark) => &mark.path,
        }
    }
}

#[derive(Default)]
pub(crate) struct Model {
    marks: Vec<Bookmark>,
    pub(crate) tree: VirtualTree<Row>,
}

impl Model {
    pub(crate) fn update(&mut self, store: &BookmarkStore) -> bool {
        let list = store.default_list();
        let marks = store.bookmarks().iter().filter(|mark| mark.list == list);
        if marks.clone().eq(&self.marks) {
            return false;
        }
        self.marks = marks.cloned().collect();
        let mut expand = Vec::new();
        let roots = store
            .grouped(list)
            .into_iter()
            .map(|(path, marks)| {
                let part = path.to_string_lossy().into_owned();
                let key = vec![part.clone()];
                if self.tree.get(&key).is_none() {
                    expand.push(key);
                }
                Node {
                    part,
                    value: Row::File {
                        path,
                        count: marks.len(),
                    },
                    expandable: true,
                    children: Some(
                        marks
                            .into_iter()
                            .map(|mark| Node {
                                part: format!("{:?}", mark.id),
                                value: Row::Bookmark(mark.clone()),
                                expandable: false,
                                children: None,
                            })
                            .collect(),
                    ),
                }
            })
            .collect();
        let selected = self.selected_index();
        self.tree.set_roots(roots);
        for key in expand {
            self.tree.toggle(&key);
        }
        self.tree.prune();
        if self.tree.selected().is_none() && !self.tree.is_empty() {
            let index = selected.unwrap_or(0).min(self.tree.len() - 1);
            self.tree.select(Some(self.tree.rows()[index].key.clone()));
        }
        true
    }

    pub(crate) fn selected_index(&self) -> Option<usize> {
        self.tree
            .rows()
            .iter()
            .position(|row| Some(&row.key) == self.tree.selected())
    }

    pub(crate) fn file_lines(&self) -> BTreeMap<PathBuf, Vec<usize>> {
        let mut files = BTreeMap::<_, Vec<_>>::new();
        for mark in &self.marks {
            let lines = files.entry(mark.path.clone()).or_default();
            if let Target::Line(row) = mark.target
                && mark.description.trim().is_empty()
            {
                lines.push(row);
            }
        }
        files
    }
}

pub(crate) fn target_label(target: Target) -> String {
    match target {
        Target::File => "File".into(),
        Target::Line(row) => format!("line {}", row.saturating_add(1)),
    }
}

pub(crate) fn detail(mark: &Bookmark, missing: bool, line: Option<&str>) -> String {
    let text = if missing {
        "file not found"
    } else if mark.description.trim().is_empty() {
        line.unwrap_or_default().trim()
    } else {
        &mark.description
    };
    super::label::single_line(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_bookmarks::{Mnemonic, NewBookmark};

    #[test]
    fn bookmarks_window_groups_the_default_list_with_relative_paths_through_a_symlink() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let alias = temp.path().join("alias");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        std::fs::write(root.join("src/notes.txt"), "    sample  \n").unwrap();
        std::fs::write(root.join("other.txt"), "other").unwrap();
        let mut store = BookmarkStore::open(&temp.path().join("config"), &alias).unwrap();
        let path = alias.join("src/notes.txt");
        for (path, target, description) in [
            (path.as_path(), Target::Line(0), ""),
            (Path::new("other.txt"), Target::File, "Other"),
            (path.as_path(), Target::File, "  File notes  "),
        ] {
            store
                .add(NewBookmark {
                    path,
                    target,
                    text: Some("    sample  \n"),
                    mnemonic: None,
                    description,
                    replace: false,
                })
                .unwrap();
        }
        let line = store.bookmarks()[0].id;
        store.set_mnemonic(line, Mnemonic::new('3'), false).unwrap();
        let mut model = Model::default();
        assert!(model.update(&store));
        assert!(!model.update(&store));
        let nodes: Vec<_> = model
            .tree
            .rows()
            .iter()
            .map(|row| model.tree.get(&row.key).unwrap())
            .collect();
        let [
            Row::File { path, count: 2 },
            Row::Bookmark(line),
            Row::Bookmark(file),
            Row::File {
                path: other,
                count: 1,
            },
            Row::Bookmark(_),
        ] = nodes.as_slice()
        else {
            panic!("expected two ordered files and three bookmarks");
        };
        assert_eq!(path, Path::new("src/notes.txt"));
        assert_eq!(other, Path::new("other.txt"));
        assert_eq!(target_label(line.target), "line 1");
        assert_eq!(target_label(file.target), "File");
        assert_eq!(detail(line, false, Some("    sample  ")), "sample");
        assert_eq!(detail(file, false, None), "  File notes  ");
        assert_eq!(detail(file, true, None), "file not found");
    }
}
