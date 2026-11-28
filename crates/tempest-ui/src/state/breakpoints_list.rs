//! The exception filters, file groups and line rows in the Debug Breakpoints tab.
use std::{
    cell::OnceCell,
    path::{Path, PathBuf},
};

use tempest_dap::protocol::ExceptionFilter;

use super::{
    breakpoints::{BreakpointId, Lines, Options},
    virtual_tree::{Node, VirtualTree},
};

pub(crate) const EXCEPTION_GROUP: &str = "exceptions";

pub(crate) enum Row {
    File { path: PathBuf, count: usize },
    Line(Line),
    Exceptions,
    ExceptionFilter(ExceptionFilter),
}

#[derive(Clone)]
pub(crate) struct Line {
    pub(crate) path: PathBuf,
    pub(crate) row: usize,
    pub(crate) id: BreakpointId,
    pub(crate) enabled: bool,
    pub(crate) summary: String,
    pub(crate) message: Option<String>,
}

pub(crate) fn exception_group(filters: &[ExceptionFilter]) -> Node<Row> {
    Node {
        part: EXCEPTION_GROUP.into(),
        value: Row::Exceptions,
        expandable: true,
        children: Some(
            filters
                .iter()
                .map(|filter| Node {
                    part: filter.filter.clone(),
                    value: Row::ExceptionFilter(filter.clone()),
                    expandable: false,
                    children: None,
                })
                .collect(),
        ),
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Counts {
    pub(crate) files: usize,
    pub(crate) breakpoints: usize,
}

pub(crate) fn rebuild<'a>(
    tree: &mut VirtualTree<Row>,
    root: Option<&Path>,
    sources: impl IntoIterator<Item = (&'a Path, &'a Lines)>,
    leading: Option<Node<Row>>,
    mut message: impl FnMut(&Path, usize) -> Option<String>,
) -> Counts {
    let canonical_root = OnceCell::new();
    let home = OnceCell::new();
    let mut files: Vec<_> = sources
        .into_iter()
        .filter(|(_, lines)| !lines.rows().is_empty())
        .map(|(path, lines)| {
            let relative = root.and_then(|root| {
                // Document keys are canonical. Resolve a root alias once if needed.
                path.strip_prefix(root).ok().or_else(|| {
                    let root = canonical_root.get_or_init(|| root.canonicalize().ok());
                    path.strip_prefix(root.as_ref()?).ok()
                })
            });
            let label = relative.map_or_else(
                || {
                    home.get_or_init(std::env::home_dir)
                        .as_ref()
                        .and_then(|home| path.strip_prefix(home).ok())
                        .map_or_else(|| path.to_owned(), |rest| Path::new("~").join(rest))
                },
                Path::to_owned,
            );
            (relative.is_none(), label, path, lines)
        })
        .collect();
    let counts = Counts {
        files: files.len(),
        breakpoints: files
            .iter()
            .map(|(_, _, _, lines)| lines.rows().len())
            .sum(),
    };
    files.sort_unstable_by(|(outside_a, label_a, ..), (outside_b, label_b, ..)| {
        (outside_a, label_a).cmp(&(outside_b, label_b))
    });
    let groups = files.into_iter().map(|(_, label, path, lines)| {
        let mut enabled_index = 0;
        let children = lines
            .rows()
            .iter()
            .map(|line| {
                let message = line
                    .enabled
                    .then(|| {
                        let result = message(path, enabled_index);
                        enabled_index += 1;
                        result
                    })
                    .flatten();
                Node {
                    part: format!("{:?}", line.id),
                    value: Row::Line(Line {
                        path: path.to_owned(),
                        row: line.row,
                        id: line.id,
                        enabled: line.enabled,
                        summary: summary(&line.options),
                        message,
                    }),
                    expandable: false,
                    children: None,
                }
            })
            .collect();
        Node {
            part: format!("file:{path:?}"),
            value: Row::File {
                path: label,
                count: lines.rows().len(),
            },
            expandable: true,
            children: Some(children),
        }
    });
    let roots: Vec<_> = leading.into_iter().chain(groups).collect();
    let new_groups: Vec<_> = roots
        .iter()
        .filter(|node| node.expandable)
        .map(|node| vec![node.part.clone()])
        .filter(|key| tree.get(key).is_none())
        .collect();
    tree.set_roots(roots);
    for key in new_groups {
        tree.toggle(&key);
    }
    tree.prune();
    counts
}

fn summary(options: &Options) -> String {
    [
        options
            .condition
            .as_deref()
            .filter(|text| !text.is_empty())
            .map(|text| format!("if {text}")),
        options
            .hit_condition
            .as_deref()
            .filter(|text| !text.is_empty())
            .map(|text| format!("hit {text}")),
        options
            .log_message
            .as_deref()
            .filter(|text| !text.is_empty())
            .map(|text| format!("log \"{text}\"")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(rows: &[usize]) -> Lines {
        let mut lines = Lines::default();
        for &row in rows {
            lines.toggle(row);
        }
        lines
    }

    fn build<'a>(
        tree: &mut VirtualTree<Row>,
        root: &'a Path,
        files: impl IntoIterator<Item = (&'a Path, &'a Lines)>,
    ) {
        rebuild(tree, Some(root), files, None, |_, _| None);
    }

    fn labels(tree: &VirtualTree<Row>) -> Vec<String> {
        tree.rows()
            .iter()
            .map(|row| match tree.get(&row.key).unwrap() {
                Row::File { path, count } => format!("{} ({count})", path.display()),
                Row::Line(line) => format!("Line {}", line.row + 1),
                Row::Exceptions => "Exception Breakpoints".into(),
                Row::ExceptionFilter(filter) => filter.label.clone(),
            })
            .collect()
    }

    #[test]
    fn groups_follow_path_order_and_rows_follow_line_order() {
        let mut tree = VirtualTree::default();
        build(
            &mut tree,
            Path::new("/project"),
            [
                (Path::new("/project/z.js"), &lines(&[4, 1])),
                (Path::new("/project/lib/a.js"), &lines(&[3])),
            ],
        );
        assert_eq!(
            labels(&tree),
            ["lib/a.js (1)", "Line 4", "z.js (2)", "Line 2", "Line 5"]
        );
    }

    #[test]
    fn paths_are_project_relative_through_a_symlinked_root() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("real");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/index.js"), "debugger;").unwrap();
        let link = temporary.path().join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        let path = link.join("src/index.js").canonicalize().unwrap();
        let mut tree = VirtualTree::default();
        build(&mut tree, &link, [(path.as_path(), &lines(&[0]))]);
        assert_eq!(labels(&tree), ["src/index.js (1)", "Line 1"]);
    }

    #[test]
    fn summaries_show_the_condition_hit_count_and_log_message() {
        assert_eq!(
            summary(&Options {
                condition: Some("ready".into()),
                hit_condition: Some(">= 3".into()),
                log_message: Some("count: {count}".into()),
            }),
            "if ready · hit >= 3 · log \"count: {count}\""
        );
        assert!(
            summary(&Options {
                condition: Some(String::new()),
                ..Options::default()
            })
            .is_empty()
        );
    }

    #[test]
    fn open_parked_and_external_files_are_listed() {
        let project = Path::new("/project");
        let active = project.join("active.js");
        let empty = project.join("empty.js");
        let parked = project.join("parked.js");
        let mut disabled = lines(&[1]);
        disabled.toggle_enabled(1);
        let mut store = super::super::breakpoints::Breakpoints::default();
        store.park(parked, disabled);
        let home = std::env::home_dir().unwrap();
        store.park(home.join("outside.js"), lines(&[3]));
        store.park("/elsewhere/other.js".into(), lines(&[4]));
        let mut tree = VirtualTree::default();
        build(
            &mut tree,
            project,
            [
                (active.as_path(), &lines(&[0])),
                (empty.as_path(), &Lines::default()),
            ]
            .into_iter()
            .chain(store.parked()),
        );
        assert_eq!(
            labels(&tree),
            [
                "active.js (1)",
                "Line 1",
                "parked.js (1)",
                "Line 2",
                "/elsewhere/other.js (1)",
                "Line 5",
                "~/outside.js (1)",
                "Line 4",
            ]
        );
        assert!(matches!(
            tree.get(&tree.rows()[3].key),
            Some(Row::Line(line)) if !line.enabled
        ));
    }

    #[test]
    fn collapse_state_and_selection_survive_a_rebuild() {
        let root = Path::new("/project");
        let a = Path::new("/project/a.js");
        let b = Path::new("/project/b.js");
        let mut first = lines(&[1]);
        let second = lines(&[2]);
        let mut tree = VirtualTree::default();
        build(&mut tree, root, [(a, &first), (b, &second)]);
        assert_eq!(tree.len(), 4);
        let selected = tree.rows()[1].key.clone();
        let collapsed = tree.rows()[2].key.clone();
        tree.select(Some(selected.clone()));
        tree.toggle(&collapsed);
        first.toggle_enabled(1);
        build(&mut tree, root, [(a, &first), (b, &second)]);
        assert_eq!(tree.selected(), Some(&selected));
        assert!(!tree.rows()[2].expanded);
        assert_eq!(tree.len(), 3);
    }
}
