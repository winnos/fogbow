use std::{
    collections::HashSet,
    fmt,
    path::PathBuf,
    sync::{Arc, LazyLock},
};

use tempest_scopes::{
    BuiltIn, LoadedScope, Matcher, Membership, ScopeFile, ScopeRef, ScopesError, TESTS_PATTERN,
};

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
