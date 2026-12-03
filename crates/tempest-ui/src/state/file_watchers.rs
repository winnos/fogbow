//! File Watchers state shared by the host and its settings and status surfaces.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::{Duration, Instant},
};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use tempest_watchers::{Failure, Problem, Rule};

use super::documents::DocumentId;

#[derive(Default)]
pub(crate) struct State {
    pub rules: Vec<Rule>,
    pub disabled: HashMap<String, Failure>,
    pub problems: HashMap<String, Vec<Problem>>,
    pub config_error: Option<String>,
    autosave: Vec<AutoSave>,
    edits: HashMap<DocumentId, Edit>,
}

struct AutoSave {
    files: GlobSet,
    exclude: GlobSet,
    debounce: Duration,
}

struct Edit {
    version: u64,
    deadline: Option<Instant>,
}

impl State {
    pub(crate) fn replace_rules(&mut self, rules: Vec<Rule>) {
        if self.rules == rules {
            return;
        }
        let unchanged: HashSet<_> = rules
            .iter()
            .filter(|rule| self.rules.contains(rule))
            .map(|rule| rule.name.as_str())
            .collect();
        self.disabled
            .retain(|name, _| unchanged.contains(name.as_str()));
        self.problems
            .retain(|name, _| unchanged.contains(name.as_str()));
        self.autosave = rules
            .iter()
            .filter(|rule| rule.enabled && rule.auto_save)
            .filter_map(|rule| {
                Some(AutoSave {
                    files: globs(&rule.files)?,
                    exclude: globs(&rule.exclude)?,
                    debounce: Duration::from_millis(rule.debounce_ms),
                })
            })
            .collect();
        self.edits.clear();
        self.rules = rules;
    }

    pub(crate) fn next_saves<'a>(
        &mut self,
        dirty: impl Iterator<Item = (DocumentId, u64, &'a Path)>,
        now: Instant,
        blocked: bool,
    ) -> (Vec<DocumentId>, Option<Instant>) {
        if self.autosave.is_empty() {
            return (Vec::new(), None);
        }
        let mut previous = std::mem::take(&mut self.edits);
        let mut ready = Vec::new();
        let mut wake = None;
        for (id, version, path) in dirty {
            let mut edit =
                if let Some(edit) = previous.remove(&id).filter(|edit| edit.version == version) {
                    edit
                } else {
                    let Some(debounce) = self
                        .autosave
                        .iter()
                        .filter(|rule| rule.files.is_match(path) && !rule.exclude.is_match(path))
                        .map(|rule| rule.debounce)
                        .min()
                    else {
                        continue;
                    };
                    Edit {
                        version,
                        deadline: now.checked_add(debounce),
                    }
                };
            if let Some(deadline) = edit.deadline.filter(|_| !blocked) {
                if deadline <= now {
                    ready.push(id);
                    edit.deadline = None;
                } else {
                    wake = Some(wake.map_or(deadline, |old: Instant| old.min(deadline)));
                }
            }
            self.edits.insert(id, edit);
        }
        (ready, wake)
    }
}

fn globs(patterns: &[String]) -> Option<GlobSet> {
    let mut set = GlobSetBuilder::new();
    for pattern in patterns {
        set.add(
            GlobBuilder::new(pattern)
                .literal_separator(true)
                .build()
                .ok()?,
        );
    }
    set.build().ok()
}
