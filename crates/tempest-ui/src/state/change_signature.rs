//! The Change Signature draft is independent of its input host.
use std::collections::HashSet;

use tempest_syntax::call_sites::{Kind, Signature};
use tempest_text::Buffer;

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
        if self.kind != Kind::Constructor && !identifier(&self.name) {
            return Err("Enter a valid function name.");
        }
        let mut names = HashSet::new();
        for row in &self.rows {
            if !identifier(&row.name) {
                return Err("Enter a valid name for every parameter.");
            }
            if !names.insert(&row.name) {
                return Err("Parameter names must be unique.");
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
        if self.editable(Cell::ReturnType) && !self.return_type.trim().is_empty() {
            line.push_str(": ");
            line.push_str(self.return_type.trim());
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

fn identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|ch| ch == '_' || ch == '$' || ch.is_alphabetic())
        && chars.all(|ch| ch == '_' || ch == '$' || ch.is_alphanumeric())
}

use std::{
    collections::BTreeMap,
    ops::Range,
    path::{Path, PathBuf},
};

use tempest_lsp::lifecycle::Encoding;
use tempest_syntax::call_sites::{Arguments, Site, call_at};
use tempest_text::Change;

use crate::state::{
    lsp::{DefinitionTarget, UsageTarget, workspace_edit_offsets},
    refactor::{Conflict, EditPlan, PlanError, Sources, resolve_byte_files_with},
};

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

pub fn plan(
    rewrite: Rewrite<'_>,
    references: Vec<UsageTarget>,
    implementations: Vec<DefinitionTarget>,
    sources: &Sources,
    root: &Path,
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
    let paths: Vec<_> = files
        .keys()
        .map(|path| {
            let version = (path == rewrite.path).then_some(rewrite.version).flatten();
            (path.clone(), version)
        })
        .collect();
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
        let mut sites = Vec::new();
        let references = files
            .get(path)
            .ok_or_else(|| PlanError::Stale(path.to_owned()))?;
        for reference in references {
            let range = source_range(
                before,
                reference.encoding,
                reference.range,
                !sources.is_open(path),
            )
            .ok_or_else(|| PlanError::InvalidRange(path.to_owned()))?;
            if declaration && (range == rewrite.signature.symbol || range == rewrite.signature.name)
            {
                continue;
            }
            match call_at(&tree, before, range.clone()) {
                Site::Call { arguments } | Site::New { arguments } => sites.push(arguments),
                Site::Ignore => {}
                Site::Unsafe(reason) => {
                    conflicts.push(site_conflict(path, before, range.start, reason));
                }
            }
        }
        for implementation in implementations_by_file.get(path).into_iter().flatten() {
            let position = implementation.position;
            let range = tempest_lsp::sync::Range {
                start: position,
                end: position,
            };
            let range = source_range(
                before,
                implementation.encoding,
                range,
                !sources.is_open(path),
            )
            .ok_or_else(|| PlanError::InvalidRange(path.to_owned()))?;
            if !declaration || !rewrite.signature.name.contains(&range.start) {
                conflicts.push(site_conflict(
                    path,
                    before,
                    range.start,
                    "An overriding or implementing method needs a manual signature update.",
                ));
            }
        }
        sites.sort_by_key(|site| (site.range.len(), site.range.start));
        sites.dedup_by(|left, right| left.range == right.range);
        let mut changes = Vec::new();
        for arguments in sites {
            let prior = changes_in(&changes, &arguments.range);
            if let Some(change) = rewrite_arguments(
                &arguments,
                rewrite.signature.parameters.len(),
                rewrite.form,
                before,
                &prior,
            ) {
                replace_nested(&mut changes, change);
            }
        }
        if declaration {
            for change in declaration_changes(rewrite.signature, rewrite.form, before, &changes) {
                replace_nested(&mut changes, change);
            }
        }
        Ok(changes)
    })
    .map_err(|error| error.to_string())?;
    for conflict in conflicts {
        if !plan.conflicts.contains(&conflict) {
            plan.conflicts.push(conflict);
        }
    }
    Ok(plan)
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
                rewrite_arguments(arguments, original_count, form, source, &[])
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
    .map_err(|error| error.to_string())?;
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
