use std::path::{Path, PathBuf};

use super::line_input::LineInput;

pub(crate) struct Row {
    pub path: PathBuf,
    pub name: String,
    pub parent: Option<String>,
}

#[derive(Default)]
pub(crate) struct State {
    pub selected: usize,
    pub query: LineInput,
    pub focused_link: Option<usize>,
    last_query: String,
}

impl State {
    pub fn rows(&self, paths: &[PathBuf], home: Option<&Path>) -> Vec<Row> {
        let query = self.query.text().to_lowercase();
        paths
            .iter()
            .filter_map(|path| {
                let (name, parent) = super::recent_projects::parts(path, home);
                let found = query.is_empty()
                    || name.to_lowercase().contains(&query)
                    || parent
                        .as_ref()
                        .is_some_and(|parent| parent.to_lowercase().contains(&query));
                found.then(|| Row {
                    path: path.clone(),
                    name,
                    parent,
                })
            })
            .collect()
    }

    pub fn sync_query(&mut self) -> bool {
        let text = self.query.text();
        if text == self.last_query {
            return false;
        }
        self.last_query = text;
        self.selected = 0;
        true
    }

    pub fn tab(&mut self, reverse: bool, links: usize) {
        self.focused_link = match self.focused_link {
            None => Some(if reverse { links - 1 } else { 0 }),
            Some(index) if reverse => index.checked_sub(1),
            Some(index) => (index + 1 < links).then_some(index + 1),
        };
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

    pub fn empty_message(&self, has_recents: bool) -> &'static str {
        if has_recents {
            "No matching projects"
        } else {
            "No recent projects"
        }
    }
}
