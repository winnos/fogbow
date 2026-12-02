//! The Change Signature draft is independent of its input host.
use std::{
    cell::OnceCell,
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use tempest_lsp::{
    lifecycle::Encoding,
    workspace_edit::{Operation, WorkspaceEdit},
};
use tempest_project::DocumentKey;
use tempest_syntax::call_sites::{
    Arguments, Kind, Signature, Site, body_bindings, body_range, call_at, callable_imports,
    forward_default_dependencies, reference_names_callable, signature_at,
};
use tempest_text::{Buffer, Change};

use crate::state::{
    lsp::{Answer, DefinitionTarget, Query, UsageTarget, workspace_edit_offsets},
    refactor::{Conflict, EditPlan, PlanError, Sources, resolve_byte_files_with},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Name,
    Type,
    Default,
    CallValue,
}

impl Column {
    pub const ALL: [Self; 4] = [Self::Name, Self::Type, Self::Default, Self::CallValue];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    Name,
    ReturnType,
    Param(usize, Column),
}

#[derive(Clone, Debug, Default)]
pub struct Param {
    pub name: String,
    pub ty: String,
    pub default: String,
    pub call_value: String,
    pub origin: Option<usize>,
    pub optional: bool,
}

#[derive(Clone, Debug)]
pub struct Form {
    pub name: String,
    pub return_type: String,
    pub original_return_type: String,
    pub rows: Vec<Param>,
    pub focus: Cell,
    pub typescript: bool,
    pub kind: Kind,
}

impl Form {
    pub fn from_signature(signature: &Signature, buffer: &Buffer, typescript: bool) -> Self {
        let text = |range: std::ops::Range<usize>| buffer.slice(range).unwrap().to_string();
        let return_type = signature
            .return_type
            .clone()
            .map(|range| text(range).trim_start_matches(':').trim().to_owned())
            .unwrap_or_default();
        Self {
            name: text(signature.name.clone()),
            original_return_type: return_type.clone(),
            return_type,
            rows: signature
                .parameters
                .iter()
                .enumerate()
                .map(|(origin, param)| Param {
                    name: param.name.as_ref().unwrap().text.clone(),
                    ty: param.annotation.clone().map(text).unwrap_or_default(),
                    default: param.initializer.clone().map(text).unwrap_or_default(),
                    call_value: String::new(),
                    origin: Some(origin),
                    optional: param.optional,
                })
                .collect(),
            focus: if signature.kind == Kind::Constructor {
                Cell::Param(0, Column::Name)
            } else {
                Cell::Name
            },
            typescript,
            kind: signature.kind,
        }
        .fix_focus()
    }

    fn fix_focus(mut self) -> Self {
        if self.kind == Kind::Constructor && self.rows.is_empty() {
            self.focus = Cell::Name;
        }
        self
    }

    pub fn text(&self, cell: Cell) -> &str {
        match cell {
            Cell::Name => &self.name,
            Cell::ReturnType => &self.return_type,
            Cell::Param(row, column) => match column {
                Column::Name => &self.rows[row].name,
                Column::Type => &self.rows[row].ty,
                Column::Default => &self.rows[row].default,
                Column::CallValue => &self.rows[row].call_value,
            },
        }
    }

    pub fn editable(&self, cell: Cell) -> bool {
        match cell {
            Cell::Name => self.kind != Kind::Constructor,
            Cell::ReturnType => self.typescript && self.kind != Kind::Constructor,
            Cell::Param(_, Column::Type) => self.typescript,
            Cell::Param(..) => true,
        }
    }

    pub fn set_text(&mut self, text: String) {
        if !self.editable(self.focus) {
            return;
        }
        *match self.focus {
            Cell::Name => &mut self.name,
            Cell::ReturnType => &mut self.return_type,
            Cell::Param(row, column) => {
                let row = &mut self.rows[row];
                match column {
                    Column::Name => &mut row.name,
                    Column::Type => &mut row.ty,
                    Column::Default => &mut row.default,
                    Column::CallValue => &mut row.call_value,
                }
            }
        } = text;
    }

    pub fn next(&self, backwards: bool) -> Cell {
        let cells: Vec<_> = [Cell::Name, Cell::ReturnType]
            .into_iter()
            .chain(
                (0..self.rows.len())
                    .flat_map(|row| Column::ALL.map(|column| Cell::Param(row, column))),
            )
            .filter(|&cell| self.editable(cell))
            .collect();
        if cells.is_empty() {
            return self.focus;
        }
        let current = cells
            .iter()
            .position(|&cell| cell == self.focus)
            .unwrap_or(0);
        cells[(current + if backwards { cells.len() - 1 } else { 1 }) % cells.len()]
    }

    pub fn row(&self) -> Option<usize> {
        match self.focus {
            Cell::Param(row, _) => Some(row),
            _ => None,
        }
    }

    pub fn add(&mut self) {
        self.focus = Cell::Param(self.rows.len(), Column::Name);
        self.rows.push(Param::default());
    }

    pub fn remove(&mut self) {
        if let Cell::Param(row, column) = self.focus {
            self.rows.remove(row);
            self.focus = if self.rows.is_empty() {
                Cell::Name
            } else {
                Cell::Param(row.min(self.rows.len() - 1), column)
            };
        }
    }

    pub fn move_row(&mut self, offset: isize) {
        if let Cell::Param(row, column) = self.focus
            && let Some(next) = row
                .checked_add_signed(offset)
                .filter(|&next| next < self.rows.len())
        {
            self.rows.swap(row, next);
            self.focus = Cell::Param(next, column);
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.kind != Kind::Constructor && !identifier(&self.name, self.kind == Kind::Method) {
            return Err("Enter a valid function name.");
        }
        for row in &self.rows {
            if !identifier(&row.name, false) {
                return Err("Enter a valid name for every parameter.");
            }
            if row.origin.is_none()
                && row.default.trim().is_empty()
                && row.call_value.trim().is_empty()
            {
                return Err("Enter a default or call-site value for each new parameter.");
            }
        }
        Ok(())
    }

    pub fn warning(&self) -> Option<&'static str> {
        let mut optional = false;
        for row in &self.rows {
            if row.optional || !row.default.trim().is_empty() {
                optional = true;
            } else if optional {
                return Some("Required parameters should precede optional parameters.");
            }
        }
        None
    }

    pub fn preview_line(&self) -> String {
        let parameters = self
            .rows
            .iter()
            .map(|row| row.declaration(self.typescript))
            .collect::<Vec<_>>()
            .join(", ");
        let mut line = format!("{}({parameters})", self.name);
        let annotation = self.return_type.trim();
        let annotation = if annotation.is_empty() {
            &self.original_return_type
        } else {
            annotation
        };
        if self.editable(Cell::ReturnType) && !annotation.is_empty() {
            line.push_str(": ");
            line.push_str(annotation);
        }
        line
    }
}

impl Param {
    pub fn declaration(&self, typescript: bool) -> String {
        let mut text = self.name.trim().to_owned();
        if typescript && self.optional && self.default.trim().is_empty() {
            text.push('?');
        }
        if typescript && !self.ty.trim().is_empty() {
            text.push_str(": ");
            text.push_str(self.ty.trim());
        }
        if !self.default.trim().is_empty() {
            text.push_str(" = ");
            text.push_str(self.default.trim());
        }
        text
    }
}

pub(crate) fn identifier(text: &str, property: bool) -> bool {
    static IDENTIFIER: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\A[\p{ID_Start}$_][\p{ID_Continue}$\u{200C}\u{200D}]*\z")
            .expect("ECMAScript identifier pattern")
    });
    const RESERVED: &str = "await break case catch class const continue debugger default delete do else
        enum export extends false finally for function if implements import in instanceof interface let
        new null package private protected public return static super switch this throw true try typeof
        var void while with yield arguments eval";
    IDENTIFIER.is_match(text)
        && (property || !RESERVED.split_ascii_whitespace().any(|word| word == text))
}

pub const CAPPED: &str = "Too many references to safely change this signature.";
pub const PROJECT_SOURCE: &str = "Change Signature requires a declaration in project source.";

pub(crate) fn project_script(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
        && !path
            .components()
            .any(|component| component.as_os_str() == "node_modules")
        && super::move_symbol::is_script(path)
}

pub struct Rewrite<'a> {
    pub path: &'a Path,
    pub version: Option<u64>,
    pub before: &'a Buffer,
    pub signature: &'a Signature,
    pub form: &'a Form,
}

/// The disk snapshots and callee ranges to verify before using staleable references.
pub struct CallChecks {
    declaration: Option<DefinitionTarget>,
    callers: Vec<(DefinitionTarget, Range<usize>)>,
    files: HashMap<PathBuf, CheckedFile>,
}

struct CheckedFile {
    before: Buffer,
    verified: HashSet<Range<usize>>,
}

impl CallChecks {
    pub fn prepare(
        rewrite: &Rewrite<'_>,
        references: &[UsageTarget],
        sources: &Sources,
        root: &Path,
    ) -> Self {
        let encoding = Encoding::Utf16;
        let declaration = DocumentKey::new(rewrite.path)
            .ok()
            .map(|key| DefinitionTarget {
                key,
                encoding,
                position: source_position(
                    rewrite.before,
                    encoding,
                    rewrite.signature.symbol.start,
                    rewrite.version.is_none(),
                ),
            });
        let mut checks = Self {
            declaration,
            callers: Vec::new(),
            files: HashMap::new(),
        };
        let Ok(root) = root.canonicalize() else {
            return checks;
        };
        let mut files = BTreeMap::<&Path, Vec<_>>::new();
        for reference in references {
            let path = reference.key.path();
            if !sources.is_open(path) && project_script(path, &root) {
                files.entry(path).or_default().push(reference);
            }
        }
        let name = source_text(rewrite.before, rewrite.signature.symbol.clone());
        let paths = files.keys().map(|path| (path.to_path_buf(), None));
        // Planning reports any unreadable or stale sources.
        let _ = resolve_byte_files_with(paths, Vec::new(), sources, &root, |path, before| {
            let Some(tree) = super::move_symbol::parse(path, before) else {
                return Ok(Vec::new());
            };
            let imports = callable_imports(&tree, before);
            let first = checks.callers.len();
            let mut seen = HashSet::new();
            for reference in &files[path] {
                let Some(range) = source_range(before, reference.encoding, reference.range, true)
                else {
                    continue;
                };
                if (imports.get(&range).is_some_and(|import| import.aliased)
                    || !reference_names_callable(&tree, before, &range, &name))
                    && matches!(
                        call_at(&tree, before, range.clone()),
                        Site::Call { .. } | Site::New { .. }
                    )
                    && seen.insert(range.clone())
                {
                    checks.callers.push((
                        DefinitionTarget {
                            key: reference.key.clone(),
                            encoding,
                            position: source_position(before, encoding, range.start, true),
                        },
                        range,
                    ));
                }
            }
            if checks.callers.len() != first {
                checks.files.insert(
                    path.to_owned(),
                    CheckedFile {
                        before: before.snapshot(),
                        verified: HashSet::new(),
                    },
                );
            }
            Ok(Vec::new())
        });
        checks
    }

    pub fn query(&self) -> Option<Query> {
        let declaration = self.declaration.clone()?;
        (!self.callers.is_empty()).then(|| Query::SignatureCallDefinitions {
            callers: self
                .callers
                .iter()
                .map(|(caller, _)| caller.clone())
                .collect(),
            declaration,
        })
    }

    pub fn accept(&mut self, answer: Answer) {
        if let Answer::SignatureCallDefinitions(matches) = answer
            && matches.len() == self.callers.len()
        {
            for ((caller, range), matches) in self.callers.iter().zip(matches) {
                if matches && let Some(file) = self.files.get_mut(caller.key.path()) {
                    file.verified.insert(range.clone());
                }
            }
        }
    }
}

pub fn plan(
    rewrite: Rewrite<'_>,
    references: Vec<UsageTarget>,
    implementations: Vec<DefinitionTarget>,
    sources: &Sources,
    root: &Path,
) -> Result<EditPlan, String> {
    plan_with_renames(
        rewrite,
        references,
        implementations,
        Vec::new(),
        sources,
        root,
    )
}

pub fn plan_with_renames(
    rewrite: Rewrite<'_>,
    references: Vec<UsageTarget>,
    implementations: Vec<DefinitionTarget>,
    renames: Vec<Rename>,
    sources: &Sources,
    root: &Path,
) -> Result<EditPlan, String> {
    plan_with_checked_calls(
        rewrite,
        references,
        implementations,
        renames,
        sources,
        root,
        None,
    )
}

pub fn plan_with_checked_calls(
    rewrite: Rewrite<'_>,
    references: Vec<UsageTarget>,
    implementations: Vec<DefinitionTarget>,
    renames: Vec<Rename>,
    sources: &Sources,
    root: &Path,
    checks: Option<&CallChecks>,
) -> Result<EditPlan, String> {
    rewrite.form.validate().map_err(str::to_owned)?;
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    if !project_script(rewrite.path, &root) {
        return Err(PROJECT_SOURCE.into());
    }
    let mut files = BTreeMap::<PathBuf, Vec<_>>::new();
    files.entry(rewrite.path.to_owned()).or_default();
    let mut conflicts = Vec::new();
    for reference in references {
        let path = reference.key.path();
        if project_script(path, &root) {
            files.entry(path.to_owned()).or_default().push(reference);
        } else {
            conflicts.push(Conflict {
                blocking: false,
                path: if path.starts_with(&root) {
                    path
                } else {
                    rewrite.path
                }
                .to_owned(),
                reason: "A reference outside project source needs a manual update.".into(),
            });
        }
    }
    let mut implementations_by_file = BTreeMap::<PathBuf, Vec<_>>::new();
    for implementation in implementations {
        let path = implementation.key.path();
        if project_script(path, &root) {
            files.entry(path.to_owned()).or_default();
            implementations_by_file
                .entry(path.to_owned())
                .or_default()
                .push(implementation);
        } else {
            conflicts.push(Conflict {
                blocking: false,
                path: rewrite.path.to_owned(),
                reason: "An implementation outside project source needs a manual update.".into(),
            });
        }
    }
    let renames = group_renames(renames, sources, &root, rewrite.path, &mut conflicts)?;
    for path in renames.keys() {
        files.entry(path.clone()).or_default();
    }
    let paths: Vec<_> = files
        .keys()
        .map(|path| {
            let version = (path == rewrite.path).then_some(rewrite.version).flatten();
            (path.clone(), version)
        })
        .collect();
    let callable_name = source_text(rewrite.before, rewrite.signature.symbol.clone());
    let mut plan = resolve_byte_files_with(paths, Vec::new(), sources, &root, |path, before| {
        let declaration = path == rewrite.path;
        if declaration && before.serialize() != rewrite.before.serialize() {
            return Err(PlanError::Stale(path.to_owned()));
        }
        let Some(tree) = super::move_symbol::parse(path, before) else {
            conflicts.push(Conflict {
                blocking: declaration,
                path: path.to_owned(),
                reason: "This file could not be read as project source.".into(),
            });
            return Ok(Vec::new());
        };
        let disk = !sources.is_open(path);
        let imports = OnceCell::new();
        let verified = OnceCell::new();
        let mut sites = Vec::new();
        let mut unsafe_sites = Vec::new();
        let references = files
            .get(path)
            .ok_or_else(|| PlanError::Stale(path.to_owned()))?;
        for reference in references {
            let range = source_range(before, reference.encoding, reference.range, disk)
                .ok_or_else(|| PlanError::InvalidRange(path.to_owned()))?;
            if declaration && (range == rewrite.signature.symbol || range == rewrite.signature.name)
            {
                continue;
            }
            match call_at(&tree, before, range.clone()) {
                Site::Call { arguments } | Site::New { arguments } => {
                    let checked = !disk || {
                        let imported = imports
                            .get_or_init(|| callable_imports(&tree, before))
                            .get(&range);
                        if imported.is_none_or(|import| !import.aliased)
                            && reference_names_callable(&tree, before, &range, &callable_name)
                        {
                            true
                        } else if let Some(checks) = checks {
                            verified
                                .get_or_init(|| {
                                    checks.files.get(path).filter(|file| {
                                        file.before.serialize() == before.serialize()
                                    })
                                })
                                .is_some_and(|file| file.verified.contains(&range))
                        } else {
                            imported.is_some_and(|import| {
                                (import.name == callable_name
                                    || (import.name == "default"
                                        && rewrite.signature.default_export))
                                    && tempest_resolve::probe_relative(path, &import.specifier)
                                        .as_deref()
                                        == Some(rewrite.path)
                            })
                        }
                    };
                    if !checked {
                        let mut conflict = site_conflict(
                            path,
                            before,
                            range.start,
                            "The call no longer names the changed function.",
                        );
                        conflict.blocking = true;
                        conflicts.push(conflict);
                        unsafe_sites.push(range);
                    } else {
                        sites.push(arguments);
                    }
                }
                Site::Ignore => {}
                Site::Unsafe(reason) => {
                    conflicts.push(site_conflict(path, before, range.start, reason));
                    unsafe_sites.push(range);
                }
            }
        }
        for implementation in implementations_by_file.get(path).into_iter().flatten() {
            let position = implementation.position;
            let range = tempest_lsp::sync::Range {
                start: position,
                end: position,
            };
            let range = source_range(before, implementation.encoding, range, disk)
                .ok_or_else(|| PlanError::InvalidRange(path.to_owned()))?;
            if !declaration || !rewrite.signature.name.contains(&range.start) {
                conflicts.push(site_conflict(
                    path,
                    before,
                    range.start,
                    "An overriding or implementing method needs a manual signature update.",
                ));
                unsafe_sites.push(range);
            }
        }
        sites.sort_by_key(|site| (site.range.len(), site.range.start));
        sites.dedup_by(|left, right| left.range == right.range);
        let mut changes = rename_changes(path, before, disk, renames.get(path), &unsafe_sites)?;
        for arguments in sites {
            let prior = changes_in(&changes, &arguments.range);
            if let Some(change) = rewrite_arguments(
                &arguments,
                rewrite.signature.parameters.len(),
                rewrite.form,
                before,
                &prior,
                |reason| conflicts.push(site_conflict(path, before, arguments.range.start, reason)),
            ) {
                replace_nested(&mut changes, change);
            }
        }
        if declaration {
            removed_parameter_conflicts(path, &tree, before, &rewrite, &mut conflicts);
            parameter_name_conflicts(path, &tree, before, &rewrite, &mut conflicts);
            if let Some(change) = jsdoc_changes(rewrite.signature, rewrite.form, before, &changes) {
                replace_nested(&mut changes, change);
            }
            for change in declaration_changes(rewrite.signature, rewrite.form, before, &changes) {
                if change.range == rewrite.signature.parameters_range {
                    default_dependency_conflicts(
                        path,
                        before,
                        &rewrite,
                        change.text(),
                        &mut conflicts,
                    );
                }
                replace_nested(&mut changes, change);
            }
        }
        Ok(changes)
    })
    .map_err(|error| describe_plan_error(error, &root))?;
    for conflict in conflicts {
        if !plan.conflicts.contains(&conflict) {
            plan.conflicts.push(conflict);
        }
    }
    Ok(plan)
}

fn removed_parameter_conflicts(
    path: &Path,
    tree: &tempest_syntax::TreeSnapshot,
    before: &Buffer,
    rewrite: &Rewrite<'_>,
    conflicts: &mut Vec<Conflict>,
) {
    let origins: HashSet<_> = rewrite
        .form
        .rows
        .iter()
        .filter_map(|row| row.origin)
        .collect();
    if origins.len() == rewrite.signature.parameters.len() {
        return;
    }
    let Some(body) = body_range(tree, rewrite.signature) else {
        return;
    };
    let used: HashSet<_> = tempest_syntax::scope::free_identifiers(tree, before, body)
        .into_iter()
        .filter_map(|reference| reference.declaration)
        .collect();
    for (index, parameter) in rewrite.signature.parameters.iter().enumerate() {
        if !origins.contains(&index)
            && let Some(name) = &parameter.name
            && used.contains(&name.range)
        {
            conflicts.push(site_conflict(
                path,
                before,
                name.range.start,
                &format!("Parameter `{}` is still used in the body.", name.text),
            ));
        }
    }
}

fn default_dependency_conflicts(
    path: &Path,
    before: &Buffer,
    rewrite: &Rewrite<'_>,
    parameters: &str,
    conflicts: &mut Vec<Conflict>,
) {
    if !rewrite
        .form
        .rows
        .iter()
        .any(|row| !row.default.trim().is_empty())
    {
        return;
    }
    // Check the actual replacement, including references updated by rename.
    let prefix = "function changed";
    let source = Buffer::new(&format!("{prefix}{parameters} {{}}"));
    let Some(tree) = super::move_symbol::parse(path, &source) else {
        return;
    };
    let Ok(signature) = signature_at(&tree, &source, prefix.len() - 1) else {
        return;
    };
    if signature.parameters.len() != rewrite.form.rows.len() {
        return;
    }
    for (earlier, later) in forward_default_dependencies(&tree, &source, &signature) {
        let row = &rewrite.form.rows[earlier];
        let byte = row
            .origin
            .map_or(rewrite.signature.parameters_range.start, |index| {
                rewrite.signature.parameters[index].range.start
            });
        conflicts.push(site_conflict(
            path,
            before,
            byte,
            &format!(
                "Default of `{}` reads `{}`, which now comes after it.",
                row.name, rewrite.form.rows[later].name
            ),
        ));
    }
}

fn parameter_name_conflicts(
    path: &Path,
    tree: &tempest_syntax::TreeSnapshot,
    before: &Buffer,
    rewrite: &Rewrite<'_>,
    conflicts: &mut Vec<Conflict>,
) {
    let changed: Vec<_> = rewrite
        .form
        .rows
        .iter()
        .enumerate()
        .filter_map(|(index, row)| {
            let original = row
                .origin
                .and_then(|origin| rewrite.signature.parameters[origin].name.as_ref());
            original
                .is_none_or(|name| name.text != row.name)
                .then_some((index, original))
        })
        .collect();
    if changed.is_empty() {
        return;
    }
    let bindings: HashSet<_> = body_bindings(tree, before, rewrite.signature)
        .into_iter()
        .collect();
    for (index, original) in changed {
        let name = &rewrite.form.rows[index].name;
        let duplicate = rewrite
            .form
            .rows
            .iter()
            .enumerate()
            .any(|(other, row)| other != index && row.name == *name);
        if duplicate || bindings.contains(name) {
            conflicts.push(site_conflict(
                path,
                before,
                original.map_or(rewrite.signature.parameters_range.start, |name| {
                    name.range.start
                }),
                &format!("Parameter name `{name}` is already bound in this function."),
            ));
        }
    }
}

fn describe_plan_error(error: PlanError, root: &Path) -> String {
    let relative = |path: PathBuf| path.strip_prefix(root).unwrap_or(&path).to_owned();
    match error {
        PlanError::Stale(path) => PlanError::Stale(relative(path)),
        PlanError::InvalidRange(path) => PlanError::InvalidRange(relative(path)),
        PlanError::Overlap(path) => PlanError::Overlap(relative(path)),
        other => other,
    }
    .to_string()
}

fn source_range(
    before: &Buffer,
    encoding: Encoding,
    mut range: tempest_lsp::sync::Range,
    disk: bool,
) -> Option<Range<usize>> {
    if disk
        && before
            .slice(0..3)
            .is_ok_and(|head| head.to_string() == "\u{feff}")
    {
        for point in [&mut range.start, &mut range.end] {
            if point.line == 0 {
                point.character = point.character.checked_add(match encoding {
                    Encoding::Utf8 => 3,
                    Encoding::Utf16 => 1,
                })?;
            }
        }
    }
    workspace_edit_offsets(before, encoding, std::iter::once(range))?.pop()
}

fn site_conflict(path: &Path, source: &Buffer, byte: usize, reason: &str) -> Conflict {
    Conflict {
        blocking: false,
        path: path.to_owned(),
        reason: {
            let point = source.byte_to_utf16_position(byte);
            format!(
                "Line {}, column {} · {reason}",
                point.row + 1,
                point.column + 1
            )
        },
    }
}

fn source_text(source: &Buffer, range: Range<usize>) -> String {
    source.slice(range).unwrap().to_string()
}

fn contains(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

fn changes_in(changes: &[Change], range: &Range<usize>) -> Vec<Change> {
    changes
        .iter()
        .filter(|change| contains(range, &change.range))
        .cloned()
        .collect()
}

fn replace_nested(changes: &mut Vec<Change>, change: Change) {
    if !change.range.is_empty() {
        changes.retain(|nested| !contains(&change.range, &nested.range));
    }
    changes.push(change);
}

fn fragment(source: &Buffer, range: Range<usize>, changes: &[Change]) -> String {
    let mut text = source_text(source, range.clone());
    let mut inside = changes_in(changes, &range);
    inside.sort_by_key(|change| (change.range.start, change.range.end));
    for change in inside.into_iter().rev() {
        text.replace_range(
            change.range.start - range.start..change.range.end - range.start,
            change.text(),
        );
    }
    text
}

pub fn rewrite_site(
    site: &Site,
    original_count: usize,
    form: &Form,
    source: &Buffer,
) -> Result<Vec<Change>, String> {
    match site {
        Site::Call { arguments } | Site::New { arguments } => {
            Ok(
                rewrite_arguments(arguments, original_count, form, source, &[], |_| {})
                    .into_iter()
                    .collect(),
            )
        }
        Site::Ignore => Ok(Vec::new()),
        Site::Unsafe(reason) => Err((*reason).to_owned()),
    }
}

fn rewrite_arguments(
    arguments: &Arguments,
    original_count: usize,
    form: &Form,
    source: &Buffer,
    prior: &[Change],
    mut warn: impl FnMut(&str),
) -> Option<Change> {
    let mut mapping: Vec<_> = form
        .rows
        .iter()
        .map(|row| {
            let origin = row.origin.filter(|&index| index < arguments.items.len());
            if let Some(index) = origin {
                Some(Argument::Existing(index))
            } else if !row.call_value.trim().is_empty() {
                Some(Argument::New(row.call_value.trim()))
            } else {
                None
            }
        })
        .collect();
    mapping.extend(
        (original_count..arguments.items.len()).map(|index| Some(Argument::Existing(index))),
    );
    while mapping.last().is_some_and(Option::is_none) {
        mapping.pop();
    }
    if mapping.len() == arguments.items.len()
        && mapping
            .iter()
            .enumerate()
            .all(|(index, arg)| *arg == Some(Argument::Existing(index)))
    {
        return None;
    }
    if !arguments.effectful_items.is_empty() {
        let existing = mapping.iter().filter_map(|argument| match argument {
            Some(Argument::Existing(index)) => Some(*index),
            _ => None,
        });
        if !existing.clone().is_sorted() {
            warn("Reordering arguments may change the order of side effects.");
        }
        let retained: HashSet<_> = existing.collect();
        if arguments
            .effectful_items
            .iter()
            .any(|index| !retained.contains(index))
        {
            warn("Removing an argument may discard side effects.");
        }
    }
    let mut text = mapping
        .into_iter()
        .map(|arg| match arg {
            Some(Argument::Existing(index)) => {
                fragment(source, arguments.items[index].clone(), prior)
                    .trim_start()
                    .to_owned()
            }
            Some(Argument::New(text)) => text.to_owned(),
            None => "undefined".to_owned(),
        })
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(comment) = &arguments.trailing_comment {
        if !text.is_empty() {
            text.push(',');
        }
        text.push_str(&source_text(source, comment.clone()));
    }
    if !arguments.parenthesized {
        text = format!("({text})");
    }
    Some(Change::new(arguments.range.clone(), text))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Argument<'a> {
    Existing(usize),
    New(&'a str),
}

pub fn rewrite_declaration(signature: &Signature, form: &Form, source: &Buffer) -> Vec<Change> {
    declaration_changes(signature, form, source, &[])
}

fn declaration_changes(
    signature: &Signature,
    form: &Form,
    source: &Buffer,
    nested: &[Change],
) -> Vec<Change> {
    let mut changes = Vec::new();
    let original = Form::from_signature(signature, source, form.typescript);
    let parameters_changed = form.rows.len() != original.rows.len()
        || form.rows.iter().enumerate().any(|(index, row)| {
            row.origin != Some(index) || !row.same_declaration(&original.rows[index])
        });
    let return_type = form.return_type.trim();
    let set_return_type = form.editable(Cell::ReturnType)
        && !return_type.is_empty()
        && return_type != original.return_type;
    let parameters = &signature.parameters_range;
    if parameters_changed
        || (set_return_type && !source_text(source, parameters.clone()).starts_with('('))
    {
        let values = form
            .rows
            .iter()
            .map(|row| {
                let Some(index) = row.origin else {
                    return row.declaration(form.typescript);
                };
                let parameter = &signature.parameters[index];
                if row.same_declaration(&original.rows[index]) {
                    return fragment(source, parameter.range.clone(), nested);
                }
                let mut text = fragment(
                    source,
                    parameter.range.start..parameter.binding.start,
                    nested,
                );
                let mut row = row.clone();
                let original = &original.rows[index];
                if row.ty == original.ty
                    && let Some(annotation) = &parameter.annotation
                {
                    row.ty = fragment(source, annotation.clone(), nested);
                }
                if row.default == original.default
                    && let Some(initializer) = &parameter.initializer
                {
                    row.default = fragment(source, initializer.clone(), nested);
                }
                text.push_str(&row.declaration(form.typescript));
                text
            })
            .collect::<Vec<_>>()
            .join(", ");
        let mut text = format!("({values})");
        if set_return_type && signature.return_type.is_none() {
            text.push_str(": ");
            text.push_str(return_type);
        }
        changes.push(Change::new(parameters.clone(), text));
    } else if set_return_type && signature.return_type.is_none() {
        changes.push(Change::new(
            parameters.end..parameters.end,
            format!(": {return_type}"),
        ));
    }
    if set_return_type && let Some(range) = &signature.return_type {
        changes.push(Change::new(range.clone(), format!(": {return_type}")));
    }
    changes
}

impl Param {
    fn same_declaration(&self, other: &Self) -> bool {
        self.name == other.name
            && self.ty == other.ty
            && self.default == other.default
            && self.optional == other.optional
    }
}

pub(crate) fn definition_source(
    target: &DefinitionTarget,
    sources: &Sources,
    root: &Path,
) -> Result<(Buffer, Signature, Option<u64>), String> {
    use tempest_syntax::call_sites::{Refusal, signature_at};

    let path = target.key.path();
    if !project_script(path, root) {
        return Err(PROJECT_SOURCE.into());
    }
    let version = sources.open_version(path);
    let mut signature = None;
    let plan = resolve_byte_files_with(
        [(path.to_owned(), version)],
        Vec::new(),
        sources,
        root,
        |path, before| {
            let range = tempest_lsp::sync::Range {
                start: target.position,
                end: target.position,
            };
            let byte = source_range(before, target.encoding, range, version.is_none())
                .ok_or_else(|| PlanError::InvalidRange(path.to_owned()))?
                .start;
            signature = Some(
                super::move_symbol::parse(path, before)
                    .ok_or(Refusal::NoDeclaration)
                    .and_then(|tree| signature_at(&tree, before, byte))
                    .map(|signature| (before.snapshot(), signature, version)),
            );
            Ok(Vec::new())
        },
    )
    .map_err(|error| describe_plan_error(error, root))?;
    if let Some(conflict) = plan.conflicts.first() {
        return Err(conflict.reason.clone());
    }
    signature
        .ok_or(Refusal::NoDeclaration)
        .and_then(|signature| signature)
        .map_err(|error| error.to_string())
}

pub(crate) fn source_position(
    before: &Buffer,
    encoding: Encoding,
    byte: usize,
    disk: bool,
) -> tempest_lsp::sync::Position {
    let mut position = encoding.position(before, byte);
    if disk
        && position.line == 0
        && before
            .slice(0..3)
            .is_ok_and(|head| head.to_string() == "\u{feff}")
    {
        position.character = position.character.saturating_sub(match encoding {
            Encoding::Utf8 => 3,
            Encoding::Utf16 => 1,
        });
    }
    position
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_syntax::call_sites::signature_at;

    fn read(source: &Buffer, path: &str) -> (tempest_syntax::TreeSnapshot, Signature, Form) {
        let tree = super::super::move_symbol::parse(Path::new(path), source).unwrap();
        let byte = source.serialize().find("total").unwrap();
        let signature = signature_at(&tree, source, byte).unwrap();
        let form = Form::from_signature(&signature, source, path.ends_with(".ts"));
        (tree, signature, form)
    }

    fn preview_plan(source: &str, edit: impl FnOnce(&mut Form)) -> EditPlan {
        use tempest_lsp::sync::{Position, Range};
        use tempest_project::DocumentKey;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("a.ts");
        std::fs::write(&path, source).unwrap();
        let before = Buffer::new(source);
        let (_, signature, mut form) = read(&before, "a.ts");
        edit(&mut form);
        let references = source
            .lines()
            .enumerate()
            .skip(1)
            .filter_map(|(line, text)| {
                let start = text.find("total(")?;
                Some(UsageTarget {
                    key: DocumentKey::new(&path).unwrap(),
                    range: Range {
                        start: Position {
                            line,
                            character: start,
                        },
                        end: Position {
                            line,
                            character: start + 5,
                        },
                    },
                    encoding: Encoding::Utf16,
                })
            })
            .collect();
        plan(
            Rewrite {
                path: &path,
                version: None,
                before: &before,
                signature: &signature,
                form: &form,
            },
            references,
            Vec::new(),
            &Sources::capture(&Default::default(), |_| None),
            &root,
        )
        .unwrap()
    }

    #[test]
    fn signature_preview_warns_when_a_removed_parameter_is_still_used() {
        let plan = preview_plan("function total(x: number) { return x * 2; }", |form| {
            form.rows.remove(0);
        });
        let [conflict] = plan.conflicts.as_slice() else {
            panic!(
                "Expected a conflict for the removed binding, got {:?}",
                plan.conflicts
            );
        };
        assert!(!conflict.blocking);
        assert!(
            conflict
                .reason
                .contains("Parameter `x` is still used in the body")
        );
        assert!(!plan.files.is_empty());

        let shadowed = preview_plan(
            "function total(x: number) { return (x => x * 2)(4) + ({ x: 2 }).x; }",
            |form| {
                form.rows.remove(0);
            },
        );
        assert!(shadowed.conflicts.is_empty());
    }

    #[test]
    fn signature_preview_warns_when_a_default_moves_before_its_dependency() {
        let plan = preview_plan("function total(a = 1, b = a) { return b; }", |form| {
            form.rows.swap(0, 1);
        });
        let [conflict] = plan.conflicts.as_slice() else {
            panic!(
                "Expected a default dependency conflict, got {:?}",
                plan.conflicts
            );
        };
        assert!(!conflict.blocking);
        assert!(
            conflict
                .reason
                .contains("Default of `b` reads `a`, which now comes after it")
        );
        assert!(!plan.files.is_empty());

        let edited = preview_plan("function total(a = 1, b = a) { return b; }", |form| {
            form.rows.swap(0, 1);
            form.rows[0].default = "2".into();
        });
        assert!(edited.conflicts.is_empty());
    }

    #[test]
    fn signature_preview_warns_when_reordering_effectful_arguments() {
        let plan = preview_plan(
            "function total(a, b) {}\ntotal(first(), second());",
            |form| {
                form.rows.swap(0, 1);
            },
        );
        let [conflict] = plan.conflicts.as_slice() else {
            panic!(
                "Expected an argument order conflict, got {:?}",
                plan.conflicts
            );
        };
        assert!(!conflict.blocking);
        assert!(conflict.reason.contains("Reordering arguments may change"));
        assert!(
            plan.files[0]
                .changes
                .iter()
                .any(|change| change.text() == "second(), first()")
        );
    }

    #[test]
    fn signature_preview_warns_when_removing_an_effectful_argument() {
        let plan = preview_plan(
            "function total(obsolete, keep) {}\ntotal(recordAudit(), 1);",
            |form| {
                form.rows.remove(0);
            },
        );
        let [conflict] = plan.conflicts.as_slice() else {
            panic!(
                "Expected a removed argument conflict, got {:?}",
                plan.conflicts
            );
        };
        assert!(!conflict.blocking);
        assert!(conflict.reason.contains("Removing an argument may discard"));
        assert!(
            plan.files[0]
                .changes
                .iter()
                .any(|change| change.text() == "1")
        );

        for expression in [
            "new Audit()",
            "value = 2",
            "value += 2",
            "value++",
            "await pending",
            "yield value",
            "delete item.value",
            "tag`audit`",
        ] {
            let source = format!(
                "function total(obsolete, keep) {{}}\nasync function* caller() {{\ntotal({expression}, 1);\n}}"
            );
            let plan = preview_plan(&source, |form| {
                form.rows.remove(0);
            });
            assert_eq!(
                plan.conflicts.len(),
                1,
                "{expression}: {:?}",
                plan.conflicts
            );
            assert!(!plan.conflicts[0].blocking, "{expression}");
            assert!(
                plan.conflicts[0]
                    .reason
                    .contains("Removing an argument may discard"),
                "{expression}"
            );
        }

        let kept = preview_plan(
            "function total(obsolete, keep) {}\ntotal(1, recordAudit());",
            |form| {
                form.rows.remove(0);
            },
        );
        assert!(kept.conflicts.is_empty());
    }

    #[test]
    fn signature_preview_warns_when_a_renamed_parameter_collides_with_a_local() {
        let plan = preview_plan(
            "function total(input: number) { const amount = 10; return input + amount; }",
            |form| {
                form.rows[0].name = "amount".into();
            },
        );
        let [conflict] = plan.conflicts.as_slice() else {
            panic!("Expected a binding collision, got {:?}", plan.conflicts);
        };
        assert!(!conflict.blocking);
        assert!(
            conflict
                .reason
                .contains("Parameter name `amount` is already bound")
        );
        assert!(!plan.files.is_empty());

        let nested = preview_plan(
            "function total(input: number) { { const amount = 10; } return input; }",
            |form| {
                form.rows[0].name = "amount".into();
            },
        );
        assert!(nested.conflicts.is_empty());
    }

    #[test]
    fn signature_preview_warns_when_a_renamed_parameter_collides_with_another_parameter() {
        let plan = preview_plan("function total(input: number, amount: number) {}", |form| {
            form.rows[0].name = "amount".into();
        });
        let [conflict] = plan.conflicts.as_slice() else {
            panic!("Expected a parameter collision, got {:?}", plan.conflicts);
        };
        assert!(!conflict.blocking);
        assert!(
            conflict
                .reason
                .contains("Parameter name `amount` is already bound")
        );
    }

    #[test]
    fn reorder_remove_add_default_and_call_value_fill_only_required_gaps() {
        let source = Buffer::new("function total(a: number, b = 2, c = 3) {}\ntotal(6, 7, 8);\n");
        let (tree, signature, mut form) = read(&source, "a.ts");
        let call = source.serialize().rfind("total").unwrap();
        let site = call_at(&tree, &source, call..call + 5);
        form.rows.swap(0, 2);
        form.rows.remove(1);
        form.rows.insert(
            1,
            Param {
                name: "discount".into(),
                default: "0".into(),
                ..Param::default()
            },
        );
        form.rows.push(Param {
            name: "currency".into(),
            ty: "string".into(),
            call_value: "\"USD\"".into(),
            ..Param::default()
        });
        form.return_type = "number".into();
        assert!(form.validate().is_ok());
        assert!(form.warning().is_some());
        assert_eq!(
            form.preview_line(),
            "total(c = 3, discount = 0, a: number, currency: string): number"
        );
        let edits = rewrite_site(&site, 3, &form, &source).unwrap();
        assert_eq!(edits[0].text(), "8, undefined, 6, \"USD\"");
        assert_eq!(
            rewrite_declaration(&signature, &form, &source)[0].text(),
            "(c = 3, discount = 0, a: number, currency: string): number"
        );
    }

    #[test]
    fn javascript_omits_types_and_trailing_defaults_from_calls() {
        let source = Buffer::new("const total = x => x;\ntotal(6);\n");
        let (tree, signature, mut form) = read(&source, "a.js");
        let call = source.serialize().rfind("total").unwrap();
        let site = call_at(&tree, &source, call..call + 5);
        form.return_type = "number".into();
        form.rows.push(Param {
            name: "tax".into(),
            ty: "number".into(),
            default: "0".into(),
            ..Param::default()
        });
        assert!(rewrite_site(&site, 1, &form, &source).unwrap().is_empty());
        assert_eq!(form.preview_line(), "total(x, tax = 0)");
        assert_eq!(
            rewrite_declaration(&signature, &form, &source)[0].text(),
            "(x, tax = 0)"
        );
    }
}

/// Rename answers share the original snapshots with the argument edits.
pub struct Rename {
    pub edit: WorkspaceEdit,
    pub encoding: Encoding,
}

struct RenameGroup {
    edits: Vec<tempest_lsp::workspace_edit::TextEdit>,
    encoding: Encoding,
}

fn group_renames(
    renames: Vec<Rename>,
    sources: &Sources,
    root: &Path,
    declaration: &Path,
    conflicts: &mut Vec<Conflict>,
) -> Result<BTreeMap<PathBuf, Vec<RenameGroup>>, String> {
    let mut result = BTreeMap::<PathBuf, Vec<_>>::new();
    for rename in renames {
        for operation in rename.edit.operations {
            let Operation::Edit {
                uri,
                version,
                edits,
            } = operation
            else {
                return Err("TypeScript returned a resource operation for a rename.".into());
            };
            let key = tempest_lsp::sync::uri_to_key(&uri).map_err(|error| error.to_string())?;
            let path = key.path();
            if !project_script(path, root) {
                conflicts.push(Conflict {
                    blocking: false,
                    path: declaration.to_owned(),
                    reason: "A rename outside project source needs a manual update.".into(),
                });
                continue;
            }
            sources
                .check_protocol_version(path, version)
                .map_err(|error| describe_plan_error(error, root))?;
            result
                .entry(path.to_owned())
                .or_default()
                .push(RenameGroup {
                    edits,
                    encoding: rename.encoding,
                });
        }
    }
    Ok(result)
}

fn rename_changes(
    path: &Path,
    before: &Buffer,
    disk: bool,
    groups: Option<&Vec<RenameGroup>>,
    unsafe_sites: &[Range<usize>],
) -> Result<Vec<Change>, PlanError> {
    let mut changes = Vec::new();
    for group in groups.into_iter().flatten() {
        for edit in &group.edits {
            let range = source_range(before, group.encoding, edit.range, disk)
                .ok_or_else(|| PlanError::InvalidRange(path.to_owned()))?;
            if !unsafe_sites.iter().any(|site| {
                if site.is_empty() {
                    range.contains(&site.start)
                } else {
                    site.start < range.end && range.start < site.end
                }
            }) {
                changes.push(Change::new(range, &edit.new_text));
            }
        }
    }
    changes.sort_by_key(|change| (change.range.start, change.range.end));
    changes.dedup();
    if changes.windows(2).any(|pair| {
        pair[0].range.end > pair[1].range.start
            || (pair[0].range.start == pair[1].range.start && pair[0].range.is_empty())
    }) {
        return Err(PlanError::Overlap(path.to_owned()));
    }
    Ok(changes)
}

/// Preserve the existing comment, reorder the documented parameters and keep
/// their descriptions with the original parameter each row represents.
pub fn jsdoc(signature: &Signature, form: &Form, source: &Buffer) -> Option<Change> {
    jsdoc_changes(signature, form, source, &[])
}

fn jsdoc_changes(
    signature: &Signature,
    form: &Form,
    source: &Buffer,
    nested: &[Change],
) -> Option<Change> {
    let doc = signature.jsdoc.as_ref()?;
    let original = Form::from_signature(signature, source, form.typescript);
    if original.rows.len() == form.rows.len()
        && form.rows.iter().enumerate().all(|(index, row)| {
            row.origin == Some(index) && row.same_declaration(&original.rows[index])
        })
    {
        return None;
    }

    let line = source.byte_to_line(doc.range.start);
    let indent = source_text(source, source.line_to_byte(line)..doc.range.start);
    let indent = indent
        .chars()
        .take_while(|ch| matches!(ch, ' ' | '\t'))
        .collect::<String>();
    let default_prefix = format!("{indent} * ");
    let mut groups = Vec::with_capacity(original.rows.len());
    for row in &original.rows {
        groups.push(
            doc.params
                .iter()
                .filter(|tag| {
                    tag.binding == row.name
                        || tag
                            .binding
                            .strip_prefix(&row.name)
                            .is_some_and(|tail| tail.starts_with('.'))
                })
                .collect::<Vec<_>>(),
        );
    }
    let mut removed = groups
        .iter()
        .flat_map(|group| group.iter().map(|tag| tag.row.clone()))
        .collect::<Vec<_>>();
    removed.sort_by_key(|range| range.start);

    let mut rows = String::new();
    for row in &form.rows {
        if let Some(index) = row.origin {
            for tag in &groups[index] {
                let mut tag_edits = nested
                    .iter()
                    .filter(|change| !contains(&tag.name, &change.range))
                    .cloned()
                    .collect::<Vec<_>>();
                if row.name != original.rows[index].name {
                    let suffix = tag
                        .binding
                        .strip_prefix(&original.rows[index].name)
                        .unwrap();
                    tag_edits.push(Change::new(
                        tag.name.clone(),
                        format!("{}{suffix}", row.name),
                    ));
                }
                if let Some(ty) = &tag.ty
                    && row.ty != original.rows[index].ty
                    && !row.ty.trim().is_empty()
                {
                    tag_edits.retain(|change| !contains(ty, &change.range));
                    tag_edits.push(Change::new(ty.clone(), row.ty.trim()));
                }
                let mut text = fragment(source, tag.row.clone(), &tag_edits);
                if tag.row.start == tag.tag_start {
                    text = format!("{default_prefix}{}", text.trim());
                }
                rows.push_str(text.trim_end_matches(['\r', '\n']));
                rows.push('\n');
            }
        } else {
            rows.push_str(&default_prefix);
            rows.push_str("@param ");
            if !row.ty.trim().is_empty() {
                rows.push('{');
                rows.push_str(row.ty.trim());
                rows.push_str("} ");
            }
            rows.push_str(&row.name);
            rows.push('\n');
        }
    }

    let tail = doc.range.end - 2;
    let footer_line = source.line_to_byte(source.byte_to_line(tail));
    let footer_has_line =
        footer_line > doc.range.start && source_text(source, footer_line..tail).trim().is_empty();
    let insertion = removed
        .first()
        .map_or(if footer_has_line { footer_line } else { tail }, |row| {
            row.start
        });
    let mut replacement = fragment(source, doc.range.start..insertion, nested);
    if !rows.is_empty() {
        if !replacement.ends_with('\n') {
            while replacement.ends_with([' ', '\t']) {
                replacement.pop();
            }
            replacement.push('\n');
        }
        replacement.push_str(&rows);
    }
    let mut previous = insertion;
    for row in removed {
        replacement.push_str(&fragment(source, previous..row.start, nested));
        previous = row.end;
    }
    if !rows.is_empty() && !footer_has_line && source_text(source, previous..tail).trim().is_empty()
    {
        replacement.push_str(&indent);
        replacement.push_str(" */");
    } else {
        replacement.push_str(&fragment(source, previous..doc.range.end, nested));
    }
    (replacement != source_text(source, doc.range.clone()))
        .then(|| Change::new(doc.range.clone(), replacement))
}

#[cfg(test)]
mod jsdoc_tests {
    use super::*;
    use tempest_syntax::call_sites::signature_at;

    #[test]
    fn jsdoc_updates_parameter_rows_without_losing_multiline_and_other_tags() {
        let source = Buffer::new(
            r#"/**
 * Calculate.
 * @param {number} price - Unit price.
 *   Before discounts.
 * @param {number} tax - Tax.
 * @returns {number} The total.
 */
function total(price: number, tax: number) { return price; }
"#,
        );
        let tree = super::super::move_symbol::parse(Path::new("pricing.ts"), &source).unwrap();
        let signature = signature_at(
            &tree,
            &source,
            source.serialize().find("total(price").unwrap(),
        )
        .unwrap();
        let mut form = Form::from_signature(&signature, &source, true);
        form.rows.remove(1);
        form.rows[0].name = "retail".into();
        form.rows[0].ty = "Price".into();
        form.rows.insert(
            0,
            Param {
                name: "currency".into(),
                ty: "string".into(),
                default: "\"USD\"".into(),
                ..Param::default()
            },
        );
        let change = jsdoc(&signature, &form, &source).unwrap();
        assert_eq!(
            change.text(),
            r#"/**
 * Calculate.
 * @param {string} currency
 * @param {Price} retail - Unit price.
 *   Before discounts.
 * @returns {number} The total.
 */"#
        );
    }

    #[test]
    fn jsdoc_rewrites_an_inline_tag_and_preserves_the_comment_delimiters() {
        let source = Buffer::new("/** @param price - Price. */\nfunction total(price) {}");
        let tree = super::super::move_symbol::parse(Path::new("pricing.js"), &source).unwrap();
        let signature =
            signature_at(&tree, &source, source.serialize().find("total").unwrap()).unwrap();
        let mut form = Form::from_signature(&signature, &source, false);
        form.rows[0].name = "retail".into();
        assert_eq!(
            jsdoc(&signature, &form, &source).unwrap().text(),
            "/**\n * @param retail - Price.\n */"
        );
    }
}
