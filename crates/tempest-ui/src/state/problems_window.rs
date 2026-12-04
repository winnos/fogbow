//! The Problems tree is cached by its inputs, independently of the dock renderer.
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

use tempest_format::TscDiagnostic;
use tempest_lsp::{
    lifecycle::{Encoding, ServerId},
    sync::Position,
};
use tempest_scopes::{BuiltIn, Membership, ScopeRef};
use tempest_text::Buffer;

use super::{
    diagnostics::{Diagnostic, Severity},
    documents::DocumentId,
    project_problems::{ProjectProblems, Source},
    virtual_tree::{Node, VirtualTree},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    File,
    Project,
}

impl Tab {
    pub fn title(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Project => "Project Errors",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Errors,
    Warnings,
    Info,
}

impl Filter {
    pub const ALL: [Self; 3] = [Self::Errors, Self::Warnings, Self::Info];

    pub fn title(self) -> &'static str {
        match self {
            Self::Errors => "Errors",
            Self::Warnings => "Warnings",
            Self::Info => "Info and hints",
        }
    }

    pub fn severity(self) -> Severity {
        match self {
            Self::Errors => Severity::Error,
            Self::Warnings => Severity::Warning,
            Self::Info => Severity::Info,
        }
    }

    fn for_severity(severity: Severity) -> Self {
        match severity {
            Severity::Error => Self::Errors,
            Severity::Warning => Self::Warnings,
            Severity::Info | Severity::Hint => Self::Info,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filters([bool; 3]);

impl Default for Filters {
    fn default() -> Self {
        Self([true; 3])
    }
}

impl Filters {
    pub fn includes(self, filter: Filter) -> bool {
        self.0[filter as usize]
    }

    pub fn toggle(&mut self, filter: Filter) {
        self.0[filter as usize] = !self.includes(filter);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts([usize; 3]);

impl Counts {
    pub fn get(self, filter: Filter) -> usize {
        self.0[filter as usize]
    }

    fn add_errors(&mut self, count: usize) {
        self.0[Filter::Errors as usize] += count;
    }

    fn add(&mut self, severity: Severity) {
        self.0[Filter::for_severity(severity) as usize] += 1;
    }
}

pub enum ProblemNode {
    File { label: String, counts: Counts },
    Problem(Problem),
    Compiler(TscDiagnostic),
}

#[derive(Clone)]
pub struct Problem {
    pub document: DocumentId,
    pub version: u64,
    pub revision: u64,
    pub diagnostic: Diagnostic,
    occurrence: usize,
}

impl Problem {
    pub fn start_in(&self, version: u64, revision: u64, entries: &[Diagnostic]) -> Option<usize> {
        if self.version == version && self.revision == revision {
            return Some(self.diagnostic.range.start);
        }
        let original = diagnostic_identity(&self.diagnostic);
        entries
            .iter()
            .filter(|diagnostic| diagnostic_identity(diagnostic) == original)
            .nth(self.occurrence)
            .map(|diagnostic| diagnostic.range.start)
    }
}

pub struct DocumentInput<'a> {
    pub id: DocumentId,
    pub canonical_path: Option<&'a Path>,
    pub path: &'a Path,
    pub version: u64,
    pub revision: u64,
    pub entries: &'a [Diagnostic],
    pub buffer: Option<&'a Buffer>,
    pub typescript_published: bool,
}

pub struct Inputs<'a> {
    pub canonical_root: Option<&'a Path>,
    pub scratches_root: Option<&'a Path>,
    pub active: Option<DocumentId>,
    pub documents: &'a [DocumentInput<'a>],
    pub project: &'a ProjectProblems,
    pub scope: Option<ProjectScope<'a>>,
}

pub struct ProjectScope<'a> {
    pub selection: &'a ScopeRef,
    pub membership: &'a Membership,
    pub registry_generation: u64,
    pub git_status_generation: Option<u64>,
}

impl ProjectScope<'_> {
    fn contains(&self, root: Option<&Path>, path: &Path) -> bool {
        matches!(self.membership, Membership::All)
            || root
                .and_then(|root| path.strip_prefix(root).ok())
                .is_some_and(|relative| self.membership.contains(relative))
    }
}

#[derive(PartialEq, Eq)]
struct Stamp {
    tab: Tab,
    filters: Filters,
    active: Option<DocumentId>,
    root: Option<PathBuf>,
    scratches_root: Option<PathBuf>,
    documents: Vec<(DocumentId, Option<PathBuf>, u64, bool)>,
    project_revision: u64,
    explicit_compile: bool,
    scope: Option<ScopeRef>,
    registry_generation: Option<u64>,
    git_status_generation: Option<u64>,
}

pub(crate) type ServerGeneration = (u64, Option<ServerId>, Option<u64>);

#[derive(Default)]
pub struct Model {
    pub tab: Tab,
    pub filters: Filters,
    pub counts: Counts,
    file: VirtualTree<ProblemNode>,
    project: VirtualTree<ProblemNode>,
    stamp: Option<Stamp>,
    known_groups: HashSet<String>,
    published: Option<(ServerGeneration, HashSet<DocumentId>)>,
}

impl Model {
    pub(crate) fn note_publish(&mut self, generation: ServerGeneration, document: DocumentId) {
        if self
            .published
            .as_ref()
            .is_none_or(|(previous, _)| *previous != generation)
        {
            self.published = Some((generation, HashSet::new()));
        }
        self.published.as_mut().unwrap().1.insert(document);
    }

    pub(crate) fn has_published(&self, generation: ServerGeneration, document: DocumentId) -> bool {
        self.published
            .as_ref()
            .is_some_and(|(published, documents)| {
                *published == generation && documents.contains(&document)
            })
    }

    pub(crate) fn retain_publishes(
        &mut self,
        generation: ServerGeneration,
        is_open: impl Fn(DocumentId) -> bool,
    ) {
        if let Some((published, documents)) = &mut self.published {
            if *published == generation {
                documents.retain(|id| is_open(*id));
            } else {
                self.published = None;
            }
        }
    }

    pub fn tree(&self) -> &VirtualTree<ProblemNode> {
        match self.tab {
            Tab::File => &self.file,
            Tab::Project => &self.project,
        }
    }

    pub fn tree_mut(&mut self) -> &mut VirtualTree<ProblemNode> {
        match self.tab {
            Tab::File => &mut self.file,
            Tab::Project => &mut self.project,
        }
    }

    pub fn rebuild(&mut self, inputs: &Inputs<'_>) -> bool {
        let root = inputs.canonical_root;
        let scope = inputs.scope.as_ref().filter(|_| self.tab == Tab::Project);
        let selection = scope.map(|scope| scope.selection);
        let registry_generation = scope.map(|scope| scope.registry_generation);
        let git_status_generation = scope.and_then(|scope| scope.git_status_generation);
        let active = if self.tab == Tab::File
            || selection == Some(&ScopeRef::BuiltIn(BuiltIn::CurrentFile))
        {
            inputs.active
        } else {
            None
        };
        let project_revision = inputs.project.revision;
        let explicit_compile = matches!(inputs.project.source, Source::Compile(_));
        if self.stamp.as_ref().is_some_and(|stamp| {
            stamp.tab == self.tab
                && stamp.filters == self.filters
                && stamp.active == active
                && stamp.root.as_deref() == root
                && stamp.scratches_root.as_deref() == inputs.scratches_root
                && stamp.project_revision == project_revision
                && stamp.explicit_compile == explicit_compile
                && stamp.scope.as_ref() == selection
                && stamp.registry_generation == registry_generation
                && stamp.git_status_generation == git_status_generation
                && stamp
                    .documents
                    .iter()
                    .map(|(id, path, revision, published)| {
                        (*id, path.as_deref(), *revision, *published)
                    })
                    .eq(inputs.documents.iter().map(|doc| {
                        (
                            doc.id,
                            doc.canonical_path,
                            doc.revision,
                            doc.typescript_published,
                        )
                    }))
        }) {
            return false;
        }
        if self
            .stamp
            .as_ref()
            .is_some_and(|stamp| stamp.root.as_deref() != root)
        {
            self.file = VirtualTree::default();
            self.project = VirtualTree::default();
            self.known_groups.clear();
        }
        self.stamp = Some(Stamp {
            tab: self.tab,
            filters: self.filters,
            active,
            root: root.map(Path::to_owned),
            scratches_root: inputs.scratches_root.map(Path::to_owned),
            project_revision,
            explicit_compile,
            scope: selection.cloned(),
            registry_generation,
            git_status_generation,
            documents: inputs
                .documents
                .iter()
                .map(|doc| {
                    (
                        doc.id,
                        doc.canonical_path.map(Path::to_owned),
                        doc.revision,
                        doc.typescript_published,
                    )
                })
                .collect(),
        });

        let mut counts = Counts::default();
        let mut roots = Vec::new();
        let mut groups = Vec::new();
        let mut expand = Vec::new();
        let mut open_paths = HashSet::new();
        for doc in inputs.documents {
            if self.tab == Tab::File && Some(doc.id) != inputs.active {
                continue;
            }
            if scope
                .is_some_and(|scope| !scope.contains(root, doc.canonical_path.unwrap_or(doc.path)))
            {
                continue;
            }
            let mut file_counts = Counts::default();
            for diagnostic in doc.entries {
                counts.add(diagnostic.severity);
                file_counts.add(diagnostic.severity);
            }
            let mut children = problem_rows(doc, self.filters);
            let mut worst = doc
                .entries
                .iter()
                .map(|diagnostic| diagnostic.severity)
                .min();
            if let Some(path) = doc.canonical_path {
                open_paths.insert(path);
                if (explicit_compile || !doc.typescript_published)
                    && let Some(rows) = inputs.project.rows.get(&Some(path.to_owned()))
                {
                    let live = if explicit_compile {
                        live_compiler_positions(doc)
                    } else {
                        HashSet::new()
                    };
                    let rows = rows.iter().filter(|row| {
                        !row.location.as_ref().is_some_and(|location| {
                            live.contains(&(
                                typescript_code(&row.code),
                                Position {
                                    line: location.line.saturating_sub(1),
                                    character: location.column.saturating_sub(1),
                                },
                            ))
                        })
                    });
                    let count = rows.clone().count();
                    if count > 0 {
                        worst = Some(Severity::Error);
                        counts.add_errors(count);
                        file_counts.add_errors(count);
                        children.extend(compiler_rows(rows, self.filters));
                    }
                }
            }
            if self.tab == Tab::File {
                roots = children;
                continue;
            }
            if !children.is_empty() {
                let label = relative_label(inputs, doc.canonical_path.unwrap_or(doc.path));
                let part = doc
                    .canonical_path
                    .map_or_else(|| doc.id.to_string(), file_group_key);
                groups.push(problem_group(
                    worst.unwrap(),
                    part,
                    label,
                    file_counts,
                    children,
                ));
            }
        }
        if self.tab == Tab::Project {
            for (path, rows) in &inputs.project.rows {
                if path.as_deref().is_some_and(|path| {
                    open_paths.contains(path)
                        || scope.is_some_and(|scope| !scope.contains(root, path))
                }) {
                    continue;
                }
                counts.add_errors(rows.len());
                let children = compiler_rows(rows.iter(), self.filters);
                if children.is_empty() {
                    continue;
                }
                let mut file_counts = Counts::default();
                file_counts.add_errors(rows.len());
                let (part, label) = path.as_deref().map_or_else(
                    || ("project".into(), "Project".into()),
                    |path| (file_group_key(path), relative_label(inputs, path)),
                );
                groups.push(problem_group(
                    Severity::Error,
                    part,
                    label,
                    file_counts,
                    children,
                ));
            }
            for (_, _, group) in &groups {
                if self.known_groups.insert(group.part.clone()) {
                    expand.push(vec![group.part.clone()]);
                }
            }
            groups.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
            roots = groups.into_iter().map(|(_, _, node)| node).collect();
        }
        self.counts = counts;
        let tree = self.tree_mut();
        tree.set_roots(roots);
        for key in expand {
            tree.toggle(&key);
        }
        if let Some(previous) = tree.selected().cloned() {
            tree.select(Some(previous));
        }
        true
    }
}

fn file_group_key(path: &Path) -> String {
    format!("file:{path:?}")
}

fn problem_group(
    severity: Severity,
    part: String,
    label: String,
    counts: Counts,
    children: Vec<Node<ProblemNode>>,
) -> (Severity, String, Node<ProblemNode>) {
    (
        severity,
        label.clone(),
        Node {
            part,
            value: ProblemNode::File { label, counts },
            expandable: true,
            children: Some(children),
        },
    )
}

fn typescript_code(code: &str) -> &str {
    code.strip_prefix("TS").unwrap_or(code)
}

fn live_compiler_positions<'a>(doc: &DocumentInput<'a>) -> HashSet<(&'a str, Position)> {
    let Some(buffer) = doc.buffer else {
        return HashSet::new();
    };
    doc.entries
        .iter()
        .filter_map(|entry| {
            Some((
                typescript_code(entry.code.as_deref()?),
                Encoding::Utf16.position(buffer, entry.range.start),
            ))
        })
        .collect()
}

fn compiler_rows<'a>(
    rows: impl Iterator<Item = &'a TscDiagnostic>,
    filters: Filters,
) -> Vec<Node<ProblemNode>> {
    if !filters.includes(Filter::Errors) {
        return Vec::new();
    }
    let mut occurrences = BTreeMap::new();
    rows.map(|row| {
        let location = row
            .location
            .as_ref()
            .map(|location| (location.path.as_path(), location.line, location.column));
        let identity = (location, row.code.as_str(), row.message.as_str());
        let occurrence = occurrences.entry(identity).or_insert(0);
        let part = format!("tsc/{identity:?}/{occurrence}");
        *occurrence += 1;
        Node {
            part,
            value: ProblemNode::Compiler(row.clone()),
            expandable: false,
            children: None,
        }
    })
    .collect()
}

fn problem_rows(doc: &DocumentInput<'_>, filters: Filters) -> Vec<Node<ProblemNode>> {
    let mut entries = doc
        .entries
        .iter()
        .filter(|entry| filters.includes(Filter::for_severity(entry.severity)))
        .collect::<Vec<_>>();
    entries.sort_by_key(|diagnostic| diagnostic.range.start);

    let mut occurrences = BTreeMap::new();
    entries
        .into_iter()
        .map(|diagnostic| {
            let identity = diagnostic_identity(diagnostic);
            let occurrence = occurrences.entry(identity).or_insert(0);
            let node = Node {
                part: format!("{}/{identity:?}/{occurrence}", doc.id),
                value: ProblemNode::Problem(Problem {
                    document: doc.id,
                    version: doc.version,
                    revision: doc.revision,
                    diagnostic: diagnostic.clone(),
                    occurrence: *occurrence,
                }),
                expandable: false,
                children: None,
            };
            *occurrence += 1;
            node
        })
        .collect()
}

fn diagnostic_identity(
    diagnostic: &Diagnostic,
) -> (u64, Severity, Option<&str>, Option<&str>, &str) {
    (
        diagnostic.server.0,
        diagnostic.severity,
        diagnostic.source.as_deref(),
        diagnostic.code.as_deref(),
        &diagnostic.message,
    )
}

fn relative_label(inputs: &Inputs<'_>, canonical_path: &Path) -> String {
    if let Some(label) = inputs
        .scratches_root
        .and_then(|root| super::scratch::display(root, canonical_path))
    {
        return label;
    }
    inputs
        .canonical_root
        .and_then(|root| canonical_path.strip_prefix(root).ok())
        .unwrap_or_else(|| canonical_path.file_name().map_or(canonical_path, Path::new))
        .to_string_lossy()
        .into_owned()
}

/// The one line a Problems row shows for a diagnostic message; the model keeps the full text.
pub fn row_message(message: &str) -> String {
    crate::state::label::single_line(message.lines().next().unwrap_or_default())
}

#[cfg(test)]
mod tests;
