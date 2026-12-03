//! Draft rules for the File Watchers Settings page.
use std::{
    cell::{Cell, OnceCell},
    collections::HashMap,
    path::{Path, PathBuf},
};

use globset::GlobBuilder;
use tempest_text::{Buffer, SelectionSet};
use tempest_watchers::{Rule, RuleFile, expand_output_paths, validate_output_filter};

use super::line_input::LineInput;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Field {
    Name,
    Files,
    Exclude,
    Program,
    Arguments,
    Directory,
    Outputs,
    Debounce,
    Filter,
}

impl Field {
    pub(crate) const ALL: [Self; 9] = [
        Self::Name,
        Self::Files,
        Self::Exclude,
        Self::Program,
        Self::Arguments,
        Self::Directory,
        Self::Outputs,
        Self::Debounce,
        Self::Filter,
    ];

    pub(crate) fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Name => ("Name", "watcher-name"),
            Self::Files => ("File globs", "watcher-files"),
            Self::Exclude => ("Exclude globs", "watcher-exclude"),
            Self::Program => ("Program", "watcher-program"),
            Self::Arguments => ("Arguments", "watcher-arguments"),
            Self::Directory => ("Working directory", "watcher-directory"),
            Self::Outputs => ("Output paths", "watcher-outputs"),
            Self::Debounce => ("Debounce (ms)", "watcher-debounce"),
            Self::Filter => ("Output filter", "watcher-output-filter"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Focus {
    #[default]
    None,
    List,
    Field(Field),
}

pub(crate) struct WatcherSettings {
    pub(crate) root: PathBuf,
    pub(crate) loaded: Result<RuleFile, String>,
    pub(crate) drafts: Vec<Draft>,
    pub(crate) selected: Option<usize>,
    pub(crate) focus: Focus,
    pub(crate) write_error: Option<String>,
    pub(crate) text_scroll: Cell<f32>,
    validation: OnceCell<Validation>,
}

pub(crate) struct Draft {
    index: Option<usize>,
    pub(crate) rule: Rule,
    pub(crate) form: Option<[LineInput; Field::ALL.len()]>,
    pub(crate) read_only: bool,
    parsed: OnceCell<Result<Rule, Box<Errors>>>,
    output_overlap: OnceCell<bool>,
}

type Errors = [Option<String>; Field::ALL.len()];
type RuleEdits = Vec<(Option<usize>, Rule)>;

struct Validation {
    names: HashMap<String, usize>,
    valid: bool,
    changed: bool,
}

#[cfg(test)]
thread_local! {
    pub(crate) static DRAFT_VALIDATIONS: Cell<usize> = const { Cell::new(0) };
}

impl WatcherSettings {
    pub(crate) fn load(root: PathBuf) -> Self {
        let loaded = RuleFile::load(&root).map_err(|error| error.to_string());
        let drafts = loaded.as_ref().map_or_else(
            |_| Vec::new(),
            |file| {
                file.rules()
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(index, rule)| Draft::new(Some(index), rule))
                    .collect()
            },
        );
        Self {
            root,
            loaded,
            drafts,
            selected: None,
            focus: Focus::None,
            write_error: None,
            text_scroll: Cell::default(),
            validation: OnceCell::new(),
        }
    }

    pub(crate) fn selected(&self) -> Option<&Draft> {
        self.drafts.get(self.selected?)
    }

    pub(crate) fn select(&mut self, row: usize) {
        if let Some(draft) = self.drafts.get_mut(row) {
            if draft.form.is_none() {
                draft.open();
                draft.invalidate();
                self.validation.take();
            }
            self.selected = Some(row);
        }
        self.focus = Focus::List;
    }

    pub(crate) fn input(&self) -> Option<&LineInput> {
        let Focus::Field(field) = self.focus else {
            return None;
        };
        Some(&self.selected()?.form.as_ref()?[field as usize])
    }

    pub(crate) fn input_mut(&mut self) -> Option<&mut LineInput> {
        let Focus::Field(field) = self.focus else {
            return None;
        };
        let draft = self.drafts.get_mut(self.selected?)?;
        draft.invalidate();
        self.validation.take();
        Some(&mut draft.form.as_mut()?[field as usize])
    }

    pub(crate) fn toggle_enabled(&mut self, row: usize) {
        if let Some(draft) = self.drafts.get_mut(row).filter(|draft| !draft.read_only) {
            draft.rule.enabled = !draft.rule.enabled;
            draft.invalidate();
            self.validation.take();
        }
    }

    pub(crate) fn toggle_auto_save(&mut self) {
        if let Some(draft) = self.selected.and_then(|row| self.drafts.get_mut(row)) {
            draft.rule.auto_save = !draft.rule.auto_save;
            draft.invalidate();
            self.validation.take();
        }
    }

    pub(crate) fn add(&mut self) {
        let rule = Rule {
            name: self.unique_name("New watcher"),
            enabled: true,
            files: Vec::new(),
            exclude: Vec::new(),
            program: String::new(),
            args: Vec::new(),
            cwd: "$ProjectRoot$".into(),
            debounce_ms: 300,
            output_filter: None,
            output_paths: Vec::new(),
            auto_save: false,
        };
        self.drafts.push(Draft::new(None, rule));
        self.select(self.drafts.len() - 1);
    }

    pub(crate) fn duplicate(&mut self) {
        if let Some(draft) = self.selected().filter(|draft| !draft.read_only) {
            let Ok(rule) = draft.parse() else { return };
            let mut rule = rule.clone();
            rule.name = self.unique_name(&format!("{} copy", rule.name));
            self.drafts.push(Draft::new(None, rule));
            self.select(self.drafts.len() - 1);
        }
    }

    pub(crate) fn remove(&mut self) {
        if self.selected().is_some_and(|draft| !draft.read_only) {
            let row = self.selected.take().unwrap();
            self.drafts.remove(row);
            self.validation.take();
            self.select(row.min(self.drafts.len().saturating_sub(1)));
        }
    }

    pub(crate) fn selected_errors(&self) -> Errors {
        let Some(draft) = self.selected() else {
            return Errors::default();
        };
        let mut errors = draft.parse().err().cloned().unwrap_or_default();
        if self
            .validation()
            .names
            .get(&draft.name())
            .is_some_and(|count| *count > 1)
        {
            errors[Field::Name as usize] = Some("A watcher already uses this name".into());
        }
        errors
    }

    pub(crate) fn can_apply(&self) -> bool {
        let validation = self.validation();
        self.loaded.is_ok() && validation.valid && validation.changed
    }

    pub(crate) fn validate(&self) -> (Option<RuleEdits>, Errors) {
        let edits = self.validation().valid.then(|| {
            self.drafts
                .iter()
                .map(|draft| (draft.index, draft.parse().expect("validated rule").clone()))
                .collect()
        });
        (edits, self.selected_errors())
    }

    fn validation(&self) -> &Validation {
        self.validation.get_or_init(|| {
            let names = self.names();
            let mut valid = names.values().all(|count| *count == 1);
            let loaded = self.loaded.as_ref().map_or(&[][..], RuleFile::rules);
            let mut changed = loaded.len() != self.drafts.len();
            for (row, draft) in self.drafts.iter().enumerate() {
                match draft.parse() {
                    Ok(rule) => changed |= loaded.get(row) != Some(rule),
                    Err(_) => valid = false,
                }
            }
            Validation {
                names,
                valid,
                changed,
            }
        })
    }

    pub(crate) fn accept(&mut self, saved: RuleFile) {
        for (index, (draft, rule)) in self.drafts.iter_mut().zip(saved.rules()).enumerate() {
            draft.index = Some(index);
            draft.rule = rule.clone();
        }
        self.loaded = Ok(saved);
        self.write_error = None;
        self.validation.take();
    }

    fn names(&self) -> HashMap<String, usize> {
        let mut names = HashMap::new();
        for draft in &self.drafts {
            *names.entry(draft.name()).or_default() += 1;
        }
        names
    }

    fn unique_name(&self, base: &str) -> String {
        let names = self.names();
        if !names.contains_key(base) {
            return base.into();
        }
        (2..)
            .map(|n| format!("{base} {n}"))
            .find(|name| !names.contains_key(name))
            .unwrap()
    }
}

impl Draft {
    fn new(index: Option<usize>, rule: Rule) -> Self {
        let read_only = rule
            .files
            .iter()
            .chain(&rule.exclude)
            .chain(&rule.output_paths)
            .any(|value| value.contains(';'))
            || shlex::try_join(rule.args.iter().map(String::as_str)).is_err()
            || Self::values(&rule)
                .iter()
                .any(|value| value.contains(['\r', '\n']));
        Self {
            index,
            rule,
            form: None,
            read_only,
            parsed: OnceCell::new(),
            output_overlap: OnceCell::new(),
        }
    }

    fn values(rule: &Rule) -> [String; Field::ALL.len()] {
        [
            rule.name.clone(),
            rule.files.join("; "),
            rule.exclude.join("; "),
            rule.program.clone(),
            shlex::try_join(rule.args.iter().map(String::as_str))
                .unwrap_or_else(|_| rule.args.join(" ")),
            rule.cwd.clone(),
            rule.output_paths.join("; "),
            rule.debounce_ms.to_string(),
            rule.output_filter.clone().unwrap_or_default(),
        ]
    }

    fn open(&mut self) {
        self.form.get_or_insert_with(|| {
            Self::values(&self.rule).map(|text| LineInput {
                buffer: Buffer::new(&text),
                selections: SelectionSet::caret(text.len()),
                ..LineInput::default()
            })
        });
    }

    pub(crate) fn name(&self) -> String {
        self.form.as_ref().map_or_else(
            || self.rule.name.clone(),
            |form| form[Field::Name as usize].buffer.serialize(),
        )
    }

    fn invalidate(&mut self) {
        self.parsed.take();
        self.output_overlap.take();
    }

    fn parse(&self) -> Result<&Rule, &Errors> {
        let Some(form) = self.form.as_ref().filter(|_| !self.read_only) else {
            return Ok(&self.rule);
        };
        self.parsed
            .get_or_init(|| self.parse_fields(form))
            .as_ref()
            .map_err(Box::as_ref)
    }

    fn parse_fields(&self, form: &[LineInput; Field::ALL.len()]) -> Result<Rule, Box<Errors>> {
        #[cfg(test)]
        DRAFT_VALIDATIONS.with(|count| count.set(count.get() + 1));
        let original = Self::values(&self.rule);
        let [
            name,
            files,
            exclude,
            program,
            args,
            cwd,
            outputs,
            debounce,
            filter,
        ] = form.each_ref().map(|input| input.buffer.serialize());
        let mut errors = Errors::default();
        if name.trim().is_empty() {
            errors[Field::Name as usize] = Some("Enter a watcher name".into());
        }
        if program.trim().is_empty() {
            errors[Field::Program as usize] = Some("Enter a program".into());
        }
        let paths = |field: Field, text: &str, stored: &[String]| {
            if text == original[field as usize] {
                stored.to_vec()
            } else {
                text.split(';')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(str::to_owned)
                    .collect()
            }
        };
        let files = paths(Field::Files, &files, &self.rule.files);
        let exclude = paths(Field::Exclude, &exclude, &self.rule.exclude);
        let output_paths = paths(Field::Outputs, &outputs, &self.rule.output_paths);
        if files.is_empty() {
            errors[Field::Files as usize] = Some("Enter at least one file glob".into());
        }
        for (field, patterns) in [(Field::Files, &files), (Field::Exclude, &exclude)] {
            if let Some(error) = patterns.iter().find_map(|pattern| {
                GlobBuilder::new(pattern)
                    .literal_separator(true)
                    .build()
                    .err()
            }) {
                errors[field as usize] = Some(error.to_string());
            }
        }
        let args = shlex::split(&args).unwrap_or_else(|| {
            errors[Field::Arguments as usize] =
                Some("Close the quote or escape in the arguments".into());
            Vec::new()
        });
        let debounce_ms = debounce.parse().unwrap_or_else(|_| {
            errors[Field::Debounce as usize] = Some("Enter a whole number of milliseconds".into());
            0
        });
        let output_filter = (!filter.is_empty()).then_some(filter);
        if let Some(filter) = &output_filter {
            errors[Field::Filter as usize] = validate_output_filter(filter).err();
        }
        if errors.iter().any(Option::is_some) {
            return Err(Box::new(errors));
        }
        Ok(Rule {
            name,
            program,
            files,
            exclude,
            args,
            cwd,
            debounce_ms,
            output_filter,
            output_paths,
            enabled: self.rule.enabled,
            auto_save: self.rule.auto_save,
        })
    }

    pub(crate) fn output_matches_input(&self, root: &Path) -> bool {
        *self
            .output_overlap
            .get_or_init(|| self.check_output_overlap(root))
    }

    fn check_output_overlap(&self, root: &Path) -> bool {
        let Ok(rule) = self.parse() else { return false };
        if rule.output_paths.is_empty() {
            return false;
        }
        let compile = |patterns: &[String]| {
            patterns
                .iter()
                .filter_map(|pattern| {
                    GlobBuilder::new(pattern)
                        .literal_separator(true)
                        .build()
                        .ok()
                        .map(|glob| glob.compile_matcher())
                })
                .collect::<Vec<_>>()
        };
        let includes = compile(&rule.files);
        let excludes = compile(&rule.exclude);
        let matches = |path: &Path| {
            includes.iter().any(|glob| glob.is_match(path))
                && !excludes.iter().any(|glob| glob.is_match(path))
        };
        let output_matches = |path: Option<&Path>| {
            expand_output_paths(rule, root, path).is_ok_and(|paths| {
                paths
                    .iter()
                    .any(|path| path.strip_prefix(root).is_ok_and(matches))
            })
        };
        output_matches(None)
            || rule
                .files
                .iter()
                .map(|glob| {
                    glob.replace("**/", "example/")
                        .replace('*', "sample")
                        .replace('?', "x")
                })
                .filter(|sample| matches(Path::new(sample)))
                .any(|sample| output_matches(Some(&root.join(sample))))
    }
}
