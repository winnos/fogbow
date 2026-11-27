use std::path::{Path, PathBuf};

pub(crate) struct Row {
    pub path: PathBuf,
    pub name: String,
    pub parent: Option<String>,
}

#[derive(Default)]
pub(crate) struct State {
    pub selected: usize,
}

impl State {
    pub fn rows(&self, paths: &[PathBuf], home: Option<&Path>) -> Vec<Row> {
        paths
            .iter()
            .map(|path| {
                let (name, parent) = super::recent_projects::parts(path, home);
                Row {
                    path: path.clone(),
                    name,
                    parent,
                }
            })
            .collect()
    }

    pub fn move_selection(&mut self, count: usize, down: bool) -> usize {
        let selected = self.selected.min(count.saturating_sub(1));
        self.selected = if down {
            (selected + 1).min(count.saturating_sub(1))
        } else {
            selected.saturating_sub(1)
        };
        self.selected
    }

    pub fn empty_message(&self) -> &'static str {
        "No recent projects"
    }
}
