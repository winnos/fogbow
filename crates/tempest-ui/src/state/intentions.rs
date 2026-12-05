//! Context action ordering and selection, independent of the workbench.
use super::actions::ActionId;
use super::popup::{Effect, Item, Popup};
use std::collections::HashSet;
use tempest_format::TextEdit;
use tempest_lsp::code_action::Action;
use tempest_lsp::web::ServerKind;

#[derive(Clone)]
pub(crate) struct EslintAction {
    pub identity: String,
    pub title: String,
    pub fix: TextEdit,
}

#[derive(Clone)]
pub(crate) struct StylelintAction {
    pub identity: String,
    pub title: String,
    pub change: Option<tempest_text::Change>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Section {
    Preferred,
    QuickFix,
    Extract,
    Inline,
    Rewrite,
    Refactor,
    Source,
    Rename,
    Project,
    Eslint,
    MoreRefactorings,
    Stylelint,
}

impl Section {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Preferred => "Preferred Quick Fixes",
            Self::QuickFix => "Quick Fixes",
            Self::Extract => "Extract",
            Self::Inline => "Inline",
            Self::Rewrite => "Rewrite",
            Self::Refactor => "Other Refactorings",
            Self::Source => "Source Actions",
            Self::Rename => "Rename",
            Self::Project => "Project",
            Self::Eslint => "ESLint",
            Self::MoreRefactorings => "More Refactorings",
            Self::Stylelint => "Stylelint",
        }
    }

    fn of(action: &Action) -> Self {
        let kind = action.kind.as_deref().unwrap_or("quickfix");
        let mut parts = kind.split('.');
        match (parts.next(), parts.next()) {
            (Some("quickfix"), _) if action.preferred => Self::Preferred,
            (Some("quickfix"), _) => Self::QuickFix,
            (Some("refactor"), Some("extract")) => Self::Extract,
            (Some("refactor"), Some("inline")) => Self::Inline,
            (Some("refactor"), Some("rewrite")) => Self::Rewrite,
            (Some("source"), _) => Self::Source,
            _ => Self::Refactor,
        }
    }
}

fn severity(action: &Action) -> u64 {
    action.raw["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|diagnostic| diagnostic["severity"].as_u64())
        .min()
        .unwrap_or(u64::MAX)
}

fn family(action: &Action) -> Option<&'static str> {
    match action.kind.as_deref()? {
        "refactor.extract.constant" => Some("Extract Constant…"),
        "refactor.extract.function" => Some("Extract Function…"),
        "refactor.move.file" => Some(super::move_symbol::TITLE),
        _ => None,
    }
}

pub(crate) struct Entry {
    pub title: String,
    pub section: Section,
    pub choices: Vec<Action>,
    pub eslint: Option<EslintAction>,
    pub local: Option<ActionId>,
    pub stylelint: Option<StylelintAction>,
}

impl Entry {
    fn kind(&self) -> Option<&str> {
        if let Some(action) = self.local {
            Some(action.spec().identifier)
        } else if let Some(action) = &self.eslint {
            Some(&action.identity)
        } else if let Some(action) = &self.stylelint {
            Some(&action.identity)
        } else {
            self.choices
                .first()
                .and_then(|action| action.kind.as_deref())
        }
    }

    pub(crate) fn identity(&self) -> (Option<String>, String) {
        (self.kind().map(str::to_owned), self.title.clone())
    }

    fn matches_identity(&self, (kind, title): &(Option<String>, String)) -> bool {
        self.kind() == kind.as_deref() && &self.title == title
    }
}

fn entries(
    actions: &[Action],
    collapse: bool,
    label_families: bool,
    server: Option<ServerKind>,
) -> Vec<Entry> {
    let mut seen = HashSet::new();
    let mut ordered: Vec<_> = actions
        .iter()
        .filter(|action| {
            let raw = &action.raw;
            let payload = raw
                .get("edit")
                .or_else(|| raw.get("command"))
                .or_else(|| raw.get("data"));
            let arguments = raw.get("arguments").filter(|_| raw["command"].is_string());
            action.is_supported_for(server)
                && seen.insert((
                    action.kind.as_deref(),
                    action.title.as_str(),
                    payload,
                    arguments,
                ))
        })
        .collect();
    ordered.sort_by_key(|action| {
        let section = Section::of(action);
        let severity = if section == Section::Preferred {
            severity(action)
        } else {
            0
        };
        (section, severity)
    });
    let mut families = std::collections::HashMap::new();
    let mut entries: Vec<Entry> = Vec::new();
    for action in ordered {
        if collapse && let Some(family) = family(action) {
            let index = *families.entry(family).or_insert(entries.len());
            if let Some(entry) = entries.get_mut(index) {
                entry.choices.push(action.clone());
                entry.title = family.into();
                continue;
            }
        }
        entries.push(Entry {
            title: if label_families && collapse {
                family(action).unwrap_or(&action.title).to_owned()
            } else {
                action.title.clone()
            },
            section: Section::of(action),
            choices: vec![action.clone()],
            eslint: None,
            local: None,
            stylelint: None,
        });
    }
    entries
}

#[derive(Clone, Copy)]
pub(crate) enum Row {
    Section(Section),
    Action(usize),
}

pub(crate) struct ActionList {
    entries: Vec<Entry>,
    picker: Popup,
    pub rows: Vec<Row>,
    pub loaded: bool,
    scopes: bool,
    lost_selection: bool,
    pub(crate) rename: bool,
    pub(crate) refactor_families: bool,
    pub(crate) project_file: bool,
    pub(crate) eslint_loading: bool,
    pub(crate) local: Vec<ActionId>,
    pub(crate) server: Option<ServerKind>,
}

impl ActionList {
    pub(crate) fn new(max_rows: usize, scopes: bool) -> Self {
        Self {
            entries: Vec::new(),
            picker: Popup::new(Vec::new(), max_rows),
            rows: Vec::new(),
            loaded: false,
            scopes,
            lost_selection: false,
            rename: false,
            refactor_families: false,
            project_file: false,
            eslint_loading: false,
            local: Vec::new(),
            server: None,
        }
    }

    pub(crate) fn replace(&mut self, actions: Vec<Action>, query: &str) {
        let selected = self.selected().map(Entry::identity);
        let eslint = self.entries.split_off(self.eslint_start());
        self.entries = entries(&actions, !self.scopes, self.refactor_families, self.server);
        if self.rename {
            self.entries.push(Entry {
                title: super::actions::ActionId::RenameSymbol.spec().title.into(),
                section: Section::Rename,
                choices: Vec::new(),
                eslint: None,
                local: None,
                stylelint: None,
            });
        }
        if self.project_file {
            use super::refactor_menu::{COPY_FILE_TITLE, MOVE_FILE_TITLE};
            self.entries
                .extend([MOVE_FILE_TITLE, COPY_FILE_TITLE].map(|title| Entry {
                    title: title.into(),
                    section: Section::Project,
                    choices: Vec::new(),
                    eslint: None,
                    local: None,
                    stylelint: None,
                }));
        }
        self.entries.extend(self.local.iter().map(|&action| Entry {
            title: action.spec().title.into(),
            section: Section::MoreRefactorings,
            choices: Vec::new(),
            eslint: None,
            local: Some(action),
            stylelint: None,
        }));
        self.entries.extend(eslint);
        let preserve = self.loaded || self.lost_selection || selected.is_some();
        self.update_items(query, selected, preserve);
        self.loaded = true;
    }

    pub(crate) fn begin_eslint(&mut self) {
        self.eslint_loading = true;
        self.rows.push(Row::Section(Section::Eslint));
    }

    pub(crate) fn replace_eslint(&mut self, actions: Vec<EslintAction>, query: &str) -> bool {
        let selected = self.selected().map(Entry::identity);
        self.eslint_loading = false;
        self.entries.truncate(self.eslint_start());
        self.entries.extend(actions.into_iter().map(|action| Entry {
            title: action.title.clone(),
            section: Section::Eslint,
            choices: Vec::new(),
            eslint: Some(action),
            local: None,
            stylelint: None,
        }));
        self.update_items(
            query,
            selected.clone(),
            selected.is_some() || self.lost_selection,
        );
        selected != self.selected().map(Entry::identity)
    }

    pub(crate) fn has_eslint(&self) -> bool {
        self.eslint_loading || self.eslint_start() < self.entries.len()
    }

    fn eslint_start(&self) -> usize {
        self.entries
            .partition_point(|entry| entry.section != Section::Eslint)
    }

    fn update_items(
        &mut self,
        query: &str,
        selected: Option<(Option<String>, String)>,
        preserve: bool,
    ) {
        self.picker.set_items(
            self.entries
                .iter()
                .map(|entry| Item {
                    text: entry.title.clone(),
                    enabled: true,
                })
                .collect(),
        );
        self.picker.filter(query);
        self.rebuild_rows();
        if preserve {
            self.picker.selected = None;
            let keep_empty = selected.is_some() || self.lost_selection;
            if let Some(row) = selected
                .as_ref()
                .and_then(|identity| self.find_identity(identity))
            {
                self.picker.select(row);
            }
            self.lost_selection = keep_empty && self.picker.selected.is_none();
        }
    }

    pub(crate) fn filter(&mut self, query: &str) -> Option<bool> {
        if self.picker.query() == query {
            return None;
        }
        let index = self
            .selected_index()
            .map(|row| self.picker.filtered[row].index);
        let before = self.selected().map(Entry::identity);
        self.picker.filter(query);
        self.rebuild_rows();
        if self.lost_selection {
            self.picker.selected = None;
        } else if let Some(row) = before
            .as_ref()
            .and_then(|identity| self.find_identity(identity))
        {
            self.picker.select(row);
        }
        let current = self
            .selected_index()
            .map(|row| self.picker.filtered[row].index);
        Some(index != current)
    }

    fn rebuild_rows(&mut self) {
        // The fuzzy filter decides membership. Keep server order within each section.
        let mut matches = self.picker.filtered.to_vec();
        matches.sort_unstable_by_key(|hit| hit.index);
        let query = self.picker.query().to_owned();
        self.picker.set_ranked(&query, matches);
        self.rows.clear();
        let mut previous = None;
        for (index, hit) in self.picker.filtered.iter().enumerate() {
            let section = self.entries[hit.index].section;
            if !self.scopes && previous != Some(section) {
                self.rows.push(Row::Section(section));
                previous = Some(section);
            }
            self.rows.push(Row::Action(index));
        }
        if self.eslint_loading {
            self.rows.push(Row::Section(Section::Eslint));
        }
    }

    fn find_identity(&self, identity: &(Option<String>, String)) -> Option<usize> {
        let mut matches = self
            .picker
            .filtered
            .iter()
            .enumerate()
            .filter(|(_, hit)| self.entries[hit.index].matches_identity(identity));
        let (row, _) = matches.next()?;
        matches.next().is_none().then_some(row)
    }

    pub(crate) fn is_scope(&self) -> bool {
        self.scopes
    }

    pub(crate) fn get(&self, index: usize) -> Option<&Entry> {
        self.picker
            .filtered
            .get(index)
            .map(|hit| &self.entries[hit.index])
    }

    pub(crate) fn entry(&self, index: usize) -> &Entry {
        &self.entries[self.picker.filtered[index].index]
    }

    pub(crate) fn selected_index(&self) -> Option<usize> {
        self.picker.selected
    }

    pub(crate) fn selected(&self) -> Option<&Entry> {
        self.selected_index().map(|index| self.entry(index))
    }

    pub(crate) fn selected_row(&self) -> Option<usize> {
        let selected = self.selected_index()?;
        self.rows
            .iter()
            .position(|row| matches!(row, Row::Action(index) if *index == selected))
    }

    pub(crate) fn select(&mut self, index: usize, identity: &(Option<String>, String)) -> bool {
        // A click can arrive after the list changed but before the next paint.
        let index = if self
            .picker
            .filtered
            .get(index)
            .is_some_and(|hit| self.entries[hit.index].matches_identity(identity))
        {
            Some(index)
        } else {
            self.find_identity(identity)
        };
        let moved = index.is_some_and(|row| self.picker.select(row) == Effect::Move);
        self.lost_selection &= !moved;
        moved
    }

    pub(crate) fn move_selection(&mut self, key: &str) -> bool {
        let moved = self.picker.key(key) == Effect::Move;
        self.lost_selection &= !moved;
        moved
    }

    pub(crate) fn replace_stylelint(&mut self, actions: Vec<StylelintAction>, query: &str) {
        self.entries = actions
            .into_iter()
            .map(|action| Entry {
                title: action.title.clone(),
                section: Section::Stylelint,
                choices: Vec::new(),
                eslint: None,
                local: None,
                stylelint: Some(action),
            })
            .collect();
        self.update_items(query, None, false);
        self.loaded = true;
    }
}
