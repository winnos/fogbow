use std::path::{Path, PathBuf};

use tempest_project::DirectoryEntry;

use super::{
    label::single_line,
    outline::Outline,
    popup::{Item, Popup},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Project,
    Folder(PathBuf),
    File(PathBuf),
    Symbol {
        node: u32,
        version: u64,
        generation: u64,
    },
    Scratches(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Crumb {
    pub label: String,
    pub target: Target,
}

impl Crumb {
    pub fn symbol(outline: &Outline, node: u32) -> Self {
        Self {
            label: single_line(&outline.data.nodes[node as usize].name),
            target: Target::Symbol {
                node,
                version: outline.version,
                generation: outline.generation,
            },
        }
    }
}

#[derive(Default)]
pub(crate) struct KeyboardFocus {
    index: usize,
    pub temporary: bool,
}

impl KeyboardFocus {
    pub fn start(crumbs: &[Crumb], temporary: bool) -> Self {
        let index = crumbs
            .iter()
            .position(|crumb| matches!(crumb.target, Target::File(_)))
            .unwrap_or(0);
        Self { index, temporary }
    }

    pub fn selected(&self, count: usize) -> Option<usize> {
        count.checked_sub(1).map(|last| self.index.min(last))
    }

    pub fn step(&mut self, count: usize, left: bool) {
        if let Some(index) = self.selected(count) {
            self.index = if left {
                index.saturating_sub(1)
            } else {
                (index + 1).min(count - 1)
            };
        }
    }
}

pub(crate) fn crumbs(
    root: &Path,
    canonical_root: Option<&Path>,
    file: Option<&Path>,
) -> Vec<Crumb> {
    let mut crumbs = vec![Crumb {
        label: root
            .file_name()
            .unwrap_or(root.as_os_str())
            .to_string_lossy()
            .into_owned(),
        target: Target::Project,
    }];
    let Some(relative) = file.and_then(|path| {
        path.strip_prefix(root)
            .ok()
            .or_else(|| path.strip_prefix(canonical_root?).ok())
    }) else {
        return crumbs;
    };
    let mut path = PathBuf::new();
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        path.push(component);
        crumbs.push(Crumb {
            label: single_line(&component.as_os_str().to_string_lossy()),
            target: if components.peek().is_some() {
                Target::Folder(path.clone())
            } else {
                Target::File(path.clone())
            },
        });
    }
    crumbs
}

pub(crate) fn scratch_crumbs(root: &Path, file: &Path) -> Option<Vec<Crumb>> {
    let name = super::scratch::relative(root, file)?;
    Some(vec![
        Crumb {
            label: super::scratch::NAME.into(),
            target: Target::Scratches(root.into()),
        },
        Crumb {
            label: single_line(&name.to_string_lossy()),
            target: Target::File(file.into()),
        },
    ])
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Folder {
    pub path: PathBuf,
    pub selected: Option<PathBuf>,
}

impl Folder {
    pub fn for_crumb(target: &Target) -> Option<Self> {
        match target {
            Target::Project => Some(Self {
                path: PathBuf::new(),
                selected: None,
            }),
            Target::Folder(path) | Target::File(path) => Some(Self {
                path: path.parent()?.to_owned(),
                selected: Some(path.clone()),
            }),
            Target::Symbol { .. } => None,
            Target::Scratches(path) => Some(Self {
                path: path.clone(),
                selected: None,
            }),
        }
    }

    pub fn rows(&self, entries: &[DirectoryEntry]) -> Vec<Crumb> {
        // Project listings already put folders first and sort names within each group.
        entries
            .iter()
            .map(|entry| {
                let path = self.path.join(&entry.name);
                Crumb {
                    label: single_line(&entry.name.to_string_lossy()),
                    target: if entry.is_dir {
                        Target::Folder(path)
                    } else {
                        Target::File(path)
                    },
                }
            })
            .collect()
    }
}

#[derive(Default)]
pub(crate) struct Trail(Vec<Folder>);

impl Trail {
    pub fn start(&mut self, folder: Folder) {
        self.0 = vec![folder];
    }

    pub fn current(&self) -> Option<&Folder> {
        self.0.last()
    }

    pub fn drill(&mut self, path: PathBuf) {
        self.0.last_mut().expect("folder to drill from").selected = Some(path.clone());
        self.0.push(Folder {
            path,
            selected: None,
        });
    }

    pub fn back(&mut self) -> bool {
        if self.0.len() <= 1 {
            return false;
        }
        self.0.pop();
        true
    }
}

pub(crate) fn picker(rows: &[Crumb], selected: Option<&Target>, max: usize) -> Popup {
    let mut popup = Popup::new(
        rows.iter()
            .map(|row| Item {
                text: row.label.clone(),
                enabled: true,
            })
            .collect(),
        max,
    );
    if let Some(row) = popup
        .filtered
        .iter()
        .position(|row| Some(&rows[row.index].target) == selected)
    {
        popup.select(row);
    }
    popup
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(crumbs: Vec<Crumb>) -> Vec<String> {
        crumbs.into_iter().map(|crumb| crumb.label).collect()
    }

    #[test]
    fn project_paths_become_crumbs() {
        let root = Path::new("/projects/demo");
        assert_eq!(
            labels(crumbs(root, None, Some(&root.join("src/ui/main.ts")))),
            ["demo", "src", "ui", "main.ts"]
        );
        assert_eq!(
            labels(crumbs(root, None, Some(&root.join("main.ts")))),
            ["demo", "main.ts"]
        );
        assert_eq!(labels(crumbs(root, None, None)), ["demo"]);
    }

    #[test]
    fn canonical_document_paths_keep_the_opened_root_name() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let canonical = alias.canonicalize().unwrap();
        assert_eq!(
            labels(crumbs(
                &alias,
                Some(&canonical),
                Some(&canonical.join("src/a.ts"))
            )),
            ["alias", "src", "a.ts"]
        );
    }

    #[test]
    fn directory_rows_preserve_project_tree_order() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("a.ts"), "").unwrap();
        std::fs::write(temp.path().join("b.ts"), "").unwrap();
        std::fs::create_dir(temp.path().join("z")).unwrap();
        let folder = Folder::for_crumb(&Target::Project).unwrap();
        assert_eq!(
            labels(folder.rows(&tempest_project::list_dir(temp.path()).unwrap())),
            ["z", "a.ts", "b.ts"]
        );
    }

    #[test]
    fn backing_out_of_a_drill_selects_the_folder_again() {
        let mut trail = Trail::default();
        trail.start(Folder::for_crumb(&Target::File("src/a.ts".into())).unwrap());
        assert!(!trail.back());
        trail.drill("src/nested".into());
        assert_eq!(trail.current().unwrap().path, Path::new("src/nested"));
        assert!(trail.back());
        assert_eq!(
            trail.current().unwrap().selected.as_deref(),
            Some(Path::new("src/nested"))
        );
        assert!(!trail.back());
    }

    #[test]
    fn keyboard_traversal_starts_on_the_file_and_clamps_at_both_ends() {
        let mut crumbs = crumbs(
            Path::new("/project"),
            None,
            Some(Path::new("/project/src/a.ts")),
        );
        crumbs.push(Crumb {
            label: "symbol".into(),
            target: Target::Symbol {
                node: 0,
                version: 0,
                generation: 0,
            },
        });
        let mut focus = KeyboardFocus::start(&crumbs, true);
        assert_eq!(focus.selected(crumbs.len()), Some(2));
        focus.step(crumbs.len(), false);
        focus.step(crumbs.len(), false);
        assert_eq!(focus.selected(crumbs.len()), Some(3));
        assert_eq!(focus.selected(1), Some(0));
        for _ in 0..crumbs.len() {
            focus.step(crumbs.len(), true);
        }
        assert_eq!(focus.selected(crumbs.len()), Some(0));
        assert_eq!(focus.selected(0), None);
    }
}
