//! File Watchers state shared by the host and its settings and status surfaces.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use tempest_lsp::lifecycle::ServerId;
use tempest_watchers::{Failure, Problem, Rule};

use super::documents::DocumentId;

pub(crate) const SERVER: ServerId = ServerId(u64::MAX - 5);

#[derive(Default)]
pub(crate) struct State {
    pub rules: Vec<Rule>,
    pub disabled: HashMap<String, Failure>,
    pub problems: HashMap<String, Vec<Problem>>,
    pub config_error: Option<String>,
    autosave: Vec<AutoSave>,
    edits: HashMap<DocumentId, Edit>,
    pub failed: HashMap<String, String>,
    pub problems_revision: u64,
    pub refused: bool,
}

struct AutoSave {
    rule: String,
    files: GlobSet,
    exclude: GlobSet,
    debounce: Duration,
}

impl AutoSave {
    fn matches(&self, path: &Path) -> bool {
        self.files.is_match(path) && !self.exclude.is_match(path)
    }
}

struct Edit {
    version: u64,
    path: PathBuf,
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
        self.failed
            .retain(|name, _| unchanged.contains(name.as_str()));
        let previous_problems = self.problems.len();
        self.problems
            .retain(|name, _| unchanged.contains(name.as_str()));
        if previous_problems != self.problems.len() {
            self.problems_revision = self.problems_revision.wrapping_add(1);
        }
        self.autosave = rules
            .iter()
            .filter(|rule| rule.enabled && rule.auto_save)
            .filter_map(|rule| {
                Some(AutoSave {
                    rule: rule.name.clone(),
                    files: globs(&rule.files)?,
                    exclude: globs(&rule.exclude)?,
                    debounce: Duration::from_millis(rule.debounce_ms),
                })
            })
            .collect();
        self.edits.clear();
        self.rules = rules;
    }

    pub(crate) fn disable(&mut self, rule: String, failure: Failure) {
        self.invalidate_auto_saves(&rule);
        self.disabled.insert(rule, failure);
    }

    pub(crate) fn enable(&mut self, rule: &str) {
        if self.disabled.remove(rule).is_some() {
            self.invalidate_auto_saves(rule);
        }
    }

    fn invalidate_auto_saves(&mut self, rule: &str) {
        if let Some(entry) = self.autosave.iter().find(|entry| entry.rule == rule) {
            self.edits.retain(|_, edit| !entry.matches(&edit.path));
        }
    }

    pub(crate) fn replace_problems(&mut self, rule: &str, problems: Vec<Problem>) {
        if problems.is_empty() {
            if self.problems.remove(rule).is_none() {
                return;
            }
        } else {
            self.problems.insert(rule.to_owned(), problems);
        }
        self.problems_revision = self.problems_revision.wrapping_add(1);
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
            let mut edit = if let Some(edit) = previous
                .remove(&id)
                .filter(|edit| edit.version == version && edit.path == path)
            {
                edit
            } else {
                let Some(debounce) = self
                    .autosave
                    .iter()
                    .filter(|entry| !self.disabled.contains_key(&entry.rule) && entry.matches(path))
                    .map(|rule| rule.debounce)
                    .min()
                else {
                    continue;
                };
                Edit {
                    version,
                    path: path.to_owned(),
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
