use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, HashSet},
    fmt,
    path::PathBuf,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};

use tempest_scopes::{
    BuiltIn, LoadedScope, Matcher, Membership, PatternError, Scope, ScopeFile, ScopeRef,
    ScopesError, TESTS_PATTERN,
};

use tempest_text::{Buffer, SelectionSet};

use super::line_input::LineInput;

#[derive(Debug, Default)]
pub struct Registry {
    pub users: Vec<LoadedScope>,
    pub file_error: Option<String>,
}

impl From<&ScopeFile> for Registry {
    fn from(file: &ScopeFile) -> Self {
        Self {
            users: file.scopes().to_vec(),
            file_error: None,
        }
    }
}

impl From<Result<ScopeFile, ScopesError>> for Registry {
    fn from(file: Result<ScopeFile, ScopesError>) -> Self {
        match file {
            Ok(file) => Self::from(&file),
            Err(error) => Self {
                users: Vec::new(),
                file_error: Some(error.to_string()),
            },
        }
    }
}

#[derive(Debug, Default)]
pub struct Dynamic {
    pub open: Arc<HashSet<PathBuf>>,
    pub current: Option<PathBuf>,
    pub changed: Option<Arc<HashSet<PathBuf>>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Unavailable {
    Missing(String),
    Invalid(String),
    NoGit,
}

impl fmt::Display for Unavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(name) => write!(formatter, "Scope '{name}' no longer exists"),
            Self::Invalid(name) => write!(formatter, "Scope '{name}' has an invalid pattern"),
            Self::NoGit => formatter.write_str("No Git repository"),
        }
    }
}

static TESTS: LazyLock<Arc<Matcher>> =
    LazyLock::new(|| Arc::new(Matcher::new(TESTS_PATTERN).expect("built-in Tests pattern")));

pub fn resolve(
    registry: &Registry,
    selection: &ScopeRef,
    dynamic: &Dynamic,
) -> Result<Membership, Unavailable> {
    match selection {
        ScopeRef::BuiltIn(BuiltIn::ProjectFiles) => Ok(Membership::All),
        ScopeRef::BuiltIn(BuiltIn::OpenFiles) => Ok(Membership::Paths(Arc::clone(&dynamic.open))),
        ScopeRef::BuiltIn(BuiltIn::CurrentFile) => Ok(Membership::Paths(Arc::new(
            dynamic.current.iter().cloned().collect(),
        ))),
        ScopeRef::BuiltIn(BuiltIn::ChangedFiles) => dynamic
            .changed
            .clone()
            .map(Membership::Paths)
            .ok_or(Unavailable::NoGit),
        ScopeRef::BuiltIn(BuiltIn::Tests) => Ok(Membership::Pattern(Arc::clone(&TESTS))),
        ScopeRef::User(name) => {
            let entry = registry
                .users
                .iter()
                .find(|entry| entry.scope.name == *name)
                .ok_or_else(|| Unavailable::Missing(name.clone()))?;
            entry
                .matcher
                .as_ref()
                .map(|matcher| Membership::Pattern(Arc::clone(matcher)))
                .map_err(|_| Unavailable::Invalid(name.clone()))
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PickerChoice<T> {
    Extra(T),
    Scope(ScopeRef),
    EditScopes,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PickerRow<T> {
    pub choice: PickerChoice<T>,
    pub label: String,
    pub enabled: bool,
    pub reason: Option<&'static str>,
    pub checked: bool,
    pub section_start: bool,
}

pub fn picker_rows<T: Clone + PartialEq>(
    registry: &Registry,
    dynamic: &Dynamic,
    extras: &[(T, &str)],
    selected: Option<&PickerChoice<T>>,
) -> Vec<PickerRow<T>> {
    let mut rows = Vec::with_capacity(extras.len() + BuiltIn::ALL.len() + registry.users.len() + 1);
    let mut push = |choice, label: &str, reason: Option<&'static str>, section_start| {
        let checked = selected == Some(&choice);
        rows.push(PickerRow {
            choice,
            label: label.to_owned(),
            enabled: reason.is_none(),
            reason,
            checked,
            section_start,
        });
    };
    for (index, (extra, label)) in extras.iter().enumerate() {
        push(PickerChoice::Extra(extra.clone()), label, None, index == 0);
    }
    for (index, scope) in BuiltIn::ALL.into_iter().enumerate() {
        let reason = (scope == BuiltIn::ChangedFiles && dynamic.changed.is_none())
            .then_some("No Git repository");
        push(
            PickerChoice::Scope(ScopeRef::BuiltIn(scope)),
            scope.label(),
            reason,
            index == 0,
        );
    }
    for (index, entry) in registry.users.iter().enumerate() {
        let reason = entry.matcher.is_err().then_some("Invalid pattern");
        let name = &entry.scope.name;
        push(
            PickerChoice::Scope(ScopeRef::User(name.clone())),
            name,
            reason,
            index == 0,
        );
    }
    push(PickerChoice::EditScopes, "Edit Scopes…", None, true);
    rows
}

pub fn rename(selection: &mut ScopeRef, renames: &[(String, String)]) {
    if let ScopeRef::User(name) = selection
        && let Some((_, renamed)) = renames.iter().find(|(previous, _)| previous == name)
    {
        name.clone_from(renamed);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Name,
    Pattern,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Focus {
    #[default]
    List,
    Field(Field),
}

type CompiledPattern = Result<Arc<Matcher>, PatternError>;

pub struct Draft {
    original: Option<usize>,
    name: LineInput,
    pattern: LineInput,
    compiled: RefCell<(u64, CompiledPattern)>,
}

impl Draft {
    fn new(original: Option<usize>, scope: &Scope, compiled: CompiledPattern) -> Self {
        let line = |text: &str| {
            let buffer = Buffer::new(text);
            LineInput {
                selections: SelectionSet::caret(buffer.len_bytes()),
                buffer,
                ..LineInput::default()
            }
        };
        Self {
            original,
            name: line(&scope.name),
            pattern: line(&scope.pattern),
            compiled: RefCell::new((0, compiled)),
        }
    }

    pub fn input(&self, field: Field) -> &LineInput {
        match field {
            Field::Name => &self.name,
            Field::Pattern => &self.pattern,
        }
    }

    pub fn name(&self) -> String {
        self.name.buffer.serialize()
    }

    pub fn matcher(&self) -> CompiledPattern {
        let mut cached = self.compiled.borrow_mut();
        if cached.0 != self.pattern.revision {
            *cached = (
                self.pattern.revision,
                Matcher::new(&self.pattern.buffer.serialize()).map(Arc::new),
            );
        }
        cached.1.clone()
    }

    fn scope(&self) -> Scope {
        Scope {
            name: self.name(),
            pattern: self.pattern.buffer.serialize(),
        }
    }
}

pub struct ScopeSettings {
    pub loaded: Arc<ScopeFile>,
    pub drafts: Vec<Draft>,
    pub selected: Option<usize>,
    pub focus: Focus,
    pub write_error: Option<String>,
    pub text_scroll: Cell<f32>,
    validation: OnceCell<Validation>,
}

pub struct ScopeEdits {
    pub entries: Vec<(Option<usize>, Scope)>,
    pub renames: Vec<(String, String)>,
}

struct Validation {
    names: HashMap<String, usize>,
    first_invalid: Option<usize>,
    changed: bool,
}

impl ScopeSettings {
    pub fn new(loaded: Arc<ScopeFile>) -> Self {
        let drafts = loaded
            .scopes()
            .iter()
            .enumerate()
            .map(|(index, scope)| Draft::new(Some(index), &scope.scope, scope.matcher.clone()))
            .collect();
        Self {
            loaded,
            drafts,
            selected: None,
            focus: Focus::List,
            write_error: None,
            text_scroll: Cell::default(),
            validation: OnceCell::new(),
        }
    }

    pub fn row_count(&self) -> usize {
        BuiltIn::ALL.len() + self.drafts.len()
    }

    fn user_index(&self) -> Option<usize> {
        self.selected?.checked_sub(BuiltIn::ALL.len())
    }

    pub fn selected_user(&self) -> Option<&Draft> {
        self.drafts.get(self.user_index()?)
    }

    pub fn select(&mut self, row: usize) {
        self.selected = (row < self.row_count()).then_some(row);
        self.focus = Focus::List;
    }

    pub fn input(&self) -> Option<&LineInput> {
        let Focus::Field(field) = self.focus else {
            return None;
        };
        Some(self.selected_user()?.input(field))
    }

    pub fn input_mut(&mut self) -> Option<&mut LineInput> {
        let Focus::Field(field) = self.focus else {
            return None;
        };
        let index = self.user_index()?;
        let draft = self.drafts.get_mut(index)?;
        self.validation.take();
        match field {
            Field::Name => Some(&mut draft.name),
            Field::Pattern => Some(&mut draft.pattern),
        }
    }

    pub fn add(&mut self) {
        let scope = Scope {
            name: self.unique_name("New scope"),
            pattern: "**".into(),
        };
        let matcher = Matcher::new(&scope.pattern).map(Arc::new);
        self.append(&scope, matcher);
    }

    pub fn duplicate(&mut self) {
        let Some(draft) = self.selected_user() else {
            return;
        };
        let mut scope = draft.scope();
        scope.name = self.unique_name(&format!("{} copy", scope.name));
        self.append(&scope, draft.matcher());
    }

    fn append(&mut self, scope: &Scope, matcher: CompiledPattern) {
        self.drafts.push(Draft::new(None, scope, matcher));
        self.validation.take();
        self.select(self.row_count() - 1);
    }

    pub fn remove(&mut self) {
        let Some(index) = self.user_index() else {
            return;
        };
        self.drafts.remove(index);
        self.validation.take();
        self.select((BuiltIn::ALL.len() + index).min(self.row_count() - 1));
    }

    pub fn selected_error(&self, field: Field) -> Option<String> {
        let draft = self.selected_user()?;
        match field {
            Field::Name => name_error(&self.validation().names, &draft.name()).map(str::to_owned),
            Field::Pattern => draft.matcher().err().map(|error| error.to_string()),
        }
    }

    pub fn first_invalid(&self) -> Option<usize> {
        self.validation().first_invalid
    }

    pub fn can_apply(&self) -> bool {
        self.first_invalid().is_none() && self.validation().changed
    }

    pub fn edits(&self) -> Option<ScopeEdits> {
        if !self.can_apply() {
            return None;
        }
        let mut renames = Vec::new();
        let entries = self
            .drafts
            .iter()
            .map(|draft| {
                let scope = draft.scope();
                if let Some(index) = draft.original {
                    let old = &self.loaded.scopes()[index].scope.name;
                    if *old != scope.name {
                        renames.push((old.clone(), scope.name.clone()));
                    }
                }
                (draft.original, scope)
            })
            .collect();
        Some(ScopeEdits { entries, renames })
    }

    pub fn accept(&mut self, saved: Arc<ScopeFile>) {
        for (index, draft) in self.drafts.iter_mut().enumerate() {
            draft.original = Some(index);
        }
        self.loaded = saved;
        self.write_error = None;
        self.validation.take();
    }

    fn validation(&self) -> &Validation {
        self.validation.get_or_init(|| {
            let mut names = HashMap::new();
            for draft in &self.drafts {
                *names.entry(draft.name()).or_default() += 1;
            }
            let loaded = self.loaded.scopes();
            let mut changed = loaded.len() != self.drafts.len();
            let mut first_invalid = None;
            for (index, draft) in self.drafts.iter().enumerate() {
                let scope = draft.scope();
                if first_invalid.is_none()
                    && (name_error(&names, &scope.name).is_some() || draft.matcher().is_err())
                {
                    first_invalid = Some(BuiltIn::ALL.len() + index);
                }
                changed |= loaded.get(index).is_none_or(|old| old.scope != scope);
            }
            Validation {
                names,
                first_invalid,
                changed,
            }
        })
    }

    fn unique_name(&self, base: &str) -> String {
        let names = &self.validation().names;
        if !names.contains_key(base) {
            return base.into();
        }
        (2..)
            .map(|index| format!("{base} {index}"))
            .find(|name| !names.contains_key(name))
            .unwrap()
    }
}

fn name_error(names: &HashMap<String, usize>, name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("Enter a scope name")
    } else if BuiltIn::ALL.iter().any(|built_in| built_in.label() == name) {
        Some("A built-in scope uses this name")
    } else if names.get(name).is_some_and(|count| *count > 1) {
        Some("A scope already uses this name")
    } else {
        None
    }
}

#[derive(Default)]
pub struct Preview {
    generation: u64,
    counting: bool,
    count: Option<(usize, usize)>,
}

impl Preview {
    pub fn start(&mut self) -> u64 {
        self.generation += 1;
        self.counting = true;
        self.count = None;
        self.generation
    }

    pub fn is_counting(&self) -> bool {
        self.counting
    }

    pub fn finish(&mut self, generation: u64, count: Option<(usize, usize)>) -> bool {
        if self.generation != generation || !self.counting {
            return false;
        }
        self.counting = false;
        self.count = count;
        true
    }

    pub fn clear(&mut self) {
        self.counting = false;
        self.count = None;
    }

    pub fn message(&self) -> Option<String> {
        if self.counting {
            Some("Counting…".into())
        } else {
            let (matching, total) = self.count?;
            Some(format!(
                "Matches {} of {} project files",
                grouped_digits(matching),
                grouped_digits(total),
            ))
        }
    }
}

fn grouped_digits(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.char_indices() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

pub fn count_matches(
    membership: &Membership,
    files: &[PathBuf],
    cancelled: &AtomicBool,
) -> Option<(usize, usize)> {
    let mut matching = 0;
    for path in files {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        matching += usize::from(membership.contains(path));
    }
    (!cancelled.load(Ordering::Relaxed)).then_some((matching, files.len()))
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    #[test]
    fn count_matches_stops_when_cancelled() {
        let membership = Membership::Pattern(Arc::new(Matcher::new("*.ts").unwrap()));
        let paths = ["src/main.ts".into(), "README.md".into()];
        let cancelled = AtomicBool::new(true);
        assert_eq!(count_matches(&membership, &paths, &cancelled), None);
        assert_eq!(count_matches(&membership, &[], &cancelled), None);
        cancelled.store(false, Ordering::Relaxed);
        assert_eq!(count_matches(&membership, &paths, &cancelled), Some((1, 2)));
    }

    #[test]
    fn the_preview_generation_discards_an_older_result() {
        let mut preview = Preview::default();
        let old = preview.start();
        let latest = preview.start();
        assert!(!preview.finish(old, Some((1, 4))));
        assert!(preview.is_counting());
        assert!(preview.finish(latest, Some((1234, 5678))));
        assert!(!preview.finish(old, Some((1, 4))));
        assert_eq!(
            preview.message().as_deref(),
            Some("Matches 1,234 of 5,678 project files")
        );
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use tempest_scopes::CONFIG_PATH;

    use super::*;

    fn registry(source: &str) -> Registry {
        let project = tempfile::tempdir().unwrap();
        let file = project.path().join(CONFIG_PATH);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, source).unwrap();
        Registry::from(ScopeFile::load(project.path()))
    }

    fn user(name: &str) -> ScopeRef {
        ScopeRef::User(name.to_owned())
    }

    #[test]
    fn picker_rows_list_extras_built_ins_user_scopes_then_edit_scopes() {
        let registry = registry(
            r#"{ "scopes": [
            { "name": "Z Source", "pattern": "src/**" },
            { "name": "A Tools", "pattern": "tools/**" }
        ] }"#,
        );
        let rows = picker_rows(
            &registry,
            &Dynamic::default(),
            &[(0, "All places"), (1, "Directory…")],
            None,
        );
        let labels: Vec<_> = rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "All places",
                "Directory…",
                "Project Files",
                "Open Files",
                "Current File",
                "Changed Files",
                "Tests",
                "Z Source",
                "A Tools",
                "Edit Scopes…",
            ]
        );
        let sections: Vec<_> = rows
            .iter()
            .filter(|row| row.section_start)
            .map(|row| row.label.as_str())
            .collect();
        assert_eq!(
            sections,
            ["All places", "Project Files", "Z Source", "Edit Scopes…"]
        );
        assert_eq!(rows[1].choice, PickerChoice::Extra(1));
        assert_eq!(rows[9].choice, PickerChoice::EditScopes);
    }

    #[test]
    fn changed_files_is_disabled_without_git() {
        let registry = Registry::default();
        let changed = ScopeRef::BuiltIn(BuiltIn::ChangedFiles);
        let choice = PickerChoice::<()>::Scope(changed.clone());
        let dynamic = Dynamic::default();
        let rows = picker_rows(&registry, &dynamic, &[], Some(&choice));
        let row = rows.iter().find(|row| row.choice == choice).unwrap();
        assert!(!row.enabled);
        assert_eq!(row.reason, Some("No Git repository"));
        assert_eq!(
            resolve(&registry, &changed, &dynamic).unwrap_err(),
            Unavailable::NoGit
        );

        let dynamic = Dynamic {
            changed: Some(Arc::default()),
            ..Dynamic::default()
        };
        let rows = picker_rows(&registry, &dynamic, &[], Some(&choice));
        let row = rows.iter().find(|row| row.choice == choice).unwrap();
        assert!(row.enabled);
        assert_eq!(row.reason, None);
    }

    #[test]
    fn an_invalid_user_scope_is_disabled_with_a_reason() {
        let registry = registry(
            r#"{ "scopes": [
            { "name": "Broken", "pattern": "src/** && (" }
        ] }"#,
        );
        let rows = picker_rows::<()>(&registry, &Dynamic::default(), &[], None);
        let row = rows
            .iter()
            .find(|row| row.choice == PickerChoice::Scope(user("Broken")))
            .unwrap();
        assert!(!row.enabled);
        assert_eq!(row.reason, Some("Invalid pattern"));
    }

    #[test]
    fn the_selected_scope_is_checked() {
        let registry = registry(r#"{ "scopes": [{ "name": "Source", "pattern": "src/**" }] }"#);
        let selected = PickerChoice::<()>::Scope(user("Source"));
        let rows = picker_rows(&registry, &Dynamic::default(), &[], Some(&selected));
        let checked: Vec<_> = rows
            .iter()
            .filter(|row| row.checked)
            .map(|row| &row.choice)
            .collect();
        assert_eq!(checked, [&selected]);
    }

    #[test]
    fn resolve_maps_dynamic_built_ins_to_path_sets() {
        let registry = Registry::default();
        let dynamic = Dynamic {
            open: Arc::new(HashSet::from(["open.ts".into()])),
            current: Some("current.ts".into()),
            changed: Some(Arc::new(HashSet::from(["changed.ts".into()]))),
        };
        for (scope, expected) in [
            (BuiltIn::OpenFiles, "open.ts"),
            (BuiltIn::CurrentFile, "current.ts"),
            (BuiltIn::ChangedFiles, "changed.ts"),
        ] {
            let membership = resolve(&registry, &ScopeRef::BuiltIn(scope), &dynamic).unwrap();
            let Membership::Paths(paths) = membership else {
                panic!("expected a path set");
            };
            assert_eq!(*paths, HashSet::from([expected.into()]));
        }
        let current = resolve(
            &registry,
            &ScopeRef::BuiltIn(BuiltIn::CurrentFile),
            &Dynamic::default(),
        )
        .unwrap();
        assert!(!current.contains(Path::new("current.ts")));
        assert!(matches!(
            resolve(
                &registry,
                &ScopeRef::BuiltIn(BuiltIn::ProjectFiles),
                &dynamic
            )
            .unwrap(),
            Membership::All,
        ));
        let tests = resolve(&registry, &ScopeRef::BuiltIn(BuiltIn::Tests), &dynamic).unwrap();
        assert!(matches!(tests, Membership::Pattern(_)));
        assert!(tests.contains(Path::new("src/file.test.ts")));
    }

    #[test]
    fn resolve_reports_missing_and_invalid_user_scopes() {
        let registry = registry(
            r#"{ "scopes": [
            { "name": "Source", "pattern": "src/**" },
            { "name": "Broken", "pattern": "src/** && (" }
        ] }"#,
        );
        let dynamic = Dynamic::default();
        let missing = resolve(&registry, &user("Gone"), &dynamic).unwrap_err();
        assert_eq!(missing, Unavailable::Missing("Gone".into()));
        assert_eq!(missing.to_string(), "Scope 'Gone' no longer exists");
        let invalid = resolve(&registry, &user("Broken"), &dynamic).unwrap_err();
        assert_eq!(invalid, Unavailable::Invalid("Broken".into()));
        assert_eq!(invalid.to_string(), "Scope 'Broken' has an invalid pattern");
        let source = resolve(&registry, &user("Source"), &dynamic).unwrap();
        assert!(matches!(source, Membership::Pattern(_)));
        assert!(source.contains(Path::new("src/main.ts")));
        assert!(!source.contains(Path::new("tests/main.ts")));
    }

    #[test]
    fn a_file_error_leaves_built_ins_only() {
        let registry = registry(
            r#"{ "scopes": [
            { "name": "Source", "pattern": "src/**" },
            { "name": "Missing pattern" }
        ] }"#,
        );
        assert!(registry.users.is_empty());
        assert!(
            registry
                .file_error
                .as_deref()
                .unwrap()
                .contains("Missing key 'pattern'")
        );
        let rows = picker_rows::<()>(&registry, &Dynamic::default(), &[], None);
        let expected = BuiltIn::ALL
            .into_iter()
            .map(|scope| PickerChoice::Scope(ScopeRef::BuiltIn(scope)))
            .chain([PickerChoice::EditScopes])
            .collect::<Vec<_>>();
        assert_eq!(
            rows.into_iter().map(|row| row.choice).collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn a_rename_map_moves_a_user_selection() {
        let changes = [("Old".into(), "New".into()), ("New".into(), "Old".into())];
        let mut selection = user("Old");
        rename(&mut selection, &changes);
        assert_eq!(selection, user("New"));
        let mut builtin = ScopeRef::BuiltIn(BuiltIn::Tests);
        rename(&mut builtin, &changes);
        assert_eq!(builtin, ScopeRef::BuiltIn(BuiltIn::Tests));
    }
}

#[cfg(test)]
mod draft_tests {
    use std::{fs, time::Duration};

    use tempest_scopes::{CONFIG_PATH, save_scopes};
    use tempest_text::{EditCommand, EditKind, Selection};
    use tempfile::TempDir;

    use super::*;

    const FIRST: usize = BuiltIn::ALL.len();

    fn settings() -> (TempDir, ScopeSettings) {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join(CONFIG_PATH);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            file,
            r#"{"scopes":[{"name":"Source","pattern":"src/**"},{"name":"Notes","pattern":"*.md"}]}"#,
        )
        .unwrap();
        let settings = ScopeSettings::new(Arc::new(ScopeFile::load(root.path()).unwrap()));
        (root, settings)
    }

    fn edit(settings: &mut ScopeSettings, row: usize, field: Field, text: &str) {
        settings.select(row);
        settings.focus = Focus::Field(field);
        let input = settings.input_mut().unwrap();
        input.selections = SelectionSet {
            selections: vec![Selection {
                anchor: 0,
                head: input.buffer.len_bytes(),
            }],
        };
        assert!(input.edit(
            EditCommand::Insert(text),
            EditKind::Isolated,
            Duration::ZERO
        ));
    }

    #[test]
    fn add_duplicate_and_remove_act_on_user_scopes_only() {
        let (_, mut settings) = settings();
        settings.select(0);
        settings.duplicate();
        settings.remove();
        assert_eq!(settings.row_count(), FIRST + 2);
        assert!(settings.selected_user().is_none());
        settings.add();
        assert_eq!(settings.selected_user().unwrap().name(), "New scope");
        settings.duplicate();
        assert_eq!(settings.selected_user().unwrap().name(), "New scope copy");
        settings.remove();
        assert_eq!(settings.selected_user().unwrap().name(), "New scope");
        assert_eq!(settings.row_count(), FIRST + 3);
    }

    #[test]
    fn a_new_scope_gets_a_unique_name() {
        let (_, mut settings) = settings();
        settings.add();
        settings.add();
        assert_eq!(settings.selected_user().unwrap().name(), "New scope 2");
        settings.select(FIRST);
        settings.duplicate();
        settings.select(FIRST);
        settings.duplicate();
        assert_eq!(settings.selected_user().unwrap().name(), "Source copy 2");
    }

    #[test]
    fn empty_duplicate_and_built_in_names_block_apply() {
        let (_, mut settings) = settings();
        for (name, message) in [
            (" ", "Enter a scope name"),
            ("Notes", "A scope already uses this name"),
            ("Project Files", "A built-in scope uses this name"),
        ] {
            edit(&mut settings, FIRST, Field::Name, name);
            assert_eq!(
                settings.selected_error(Field::Name).as_deref(),
                Some(message)
            );
            assert!(!settings.can_apply());
            assert!(settings.edits().is_none());
        }
        edit(&mut settings, FIRST, Field::Name, "Code");
        assert!(settings.can_apply());
    }

    #[test]
    fn a_pattern_error_is_reported_as_column_n() {
        let (_, mut settings) = settings();
        edit(&mut settings, FIRST, Field::Pattern, "src/** && (");
        let error = settings.selected_error(Field::Pattern).unwrap();
        assert!(error.starts_with("Column 12:"), "{error}");
        assert!(!settings.can_apply());
    }

    #[test]
    fn edits_keep_original_indices_and_report_renames() {
        let (root, mut settings) = settings();
        settings.select(FIRST);
        settings.remove();
        edit(&mut settings, FIRST, Field::Name, "Reading");
        settings.add();
        let edits = settings.edits().unwrap();
        assert_eq!(
            edits
                .entries
                .iter()
                .map(|(index, _)| *index)
                .collect::<Vec<_>>(),
            [Some(1), None]
        );
        assert_eq!(edits.renames, [("Notes".into(), "Reading".into())]);
        let saved = save_scopes(root.path(), &settings.loaded, &edits.entries).unwrap();
        settings.accept(Arc::new(saved));
        assert!(!settings.can_apply());
        edit(&mut settings, FIRST + 1, Field::Name, "New");
        let edits = settings.edits().unwrap();
        assert_eq!(edits.entries[1].0, Some(1));
        assert_eq!(edits.renames, [("New scope".into(), "New".into())]);
    }

    #[test]
    fn the_first_invalid_draft_is_found_when_apply_is_refused() {
        let (_, mut settings) = settings();
        edit(&mut settings, FIRST + 1, Field::Name, "Tests");
        edit(&mut settings, FIRST, Field::Pattern, "!");
        assert_eq!(settings.first_invalid(), Some(FIRST));
        assert!(!settings.can_apply());
        edit(&mut settings, FIRST, Field::Pattern, "**");
        assert_eq!(settings.first_invalid(), Some(FIRST + 1));
        assert!(settings.edits().is_none());
    }

    #[test]
    fn validation_reruns_only_for_the_edited_draft() {
        let (_, mut settings) = settings();
        let before: Vec<_> = settings
            .drafts
            .iter()
            .map(|draft| draft.matcher().unwrap())
            .collect();
        edit(&mut settings, FIRST, Field::Pattern, "lib/**");
        assert!(settings.can_apply());
        assert!(!Arc::ptr_eq(
            &before[0],
            &settings.drafts[0].matcher().unwrap()
        ));
        assert!(Arc::ptr_eq(
            &before[1],
            &settings.drafts[1].matcher().unwrap()
        ));
    }
}
