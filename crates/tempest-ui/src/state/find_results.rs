//! Find sessions and indexed result rows, independent of the dock renderer.
use super::find_usages::{UsageFile, UsageQuery};
use super::{documents::DocumentId, line_input::LineInput};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::Path,
    sync::Arc,
};
use tempest_project::FileFingerprint;
use tempest_scopes::ScopeRef;
use tempest_syntax::UsageKind;
use tempest_text::{Buffer, SearchOptions, SelectionSet};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SessionId(u64);

#[derive(Default)]
pub struct FindWindow {
    pub sessions: Vec<FindSession>,
    pub active: usize,
    next_id: u64,
}

impl FindWindow {
    pub fn begin(&mut self, source: Source) -> SessionId {
        let id = SessionId(self.next_id);
        self.next_id += 1;
        let session = FindSession::new(id, source);
        let reuse = self
            .active()
            .filter(|session| !session.pinned)
            .map(|_| self.active)
            .or_else(|| self.sessions.iter().rposition(|session| !session.pinned));
        self.active = reuse.unwrap_or(self.sessions.len());
        if let Some(index) = reuse {
            self.sessions[index] = session;
        } else {
            self.sessions.push(session);
        }
        id
    }

    pub fn active(&self) -> Option<&FindSession> {
        self.sessions.get(self.active)
    }

    pub fn active_mut(&mut self) -> Option<&mut FindSession> {
        self.sessions.get_mut(self.active)
    }

    pub fn session_mut(&mut self, id: SessionId) -> Option<&mut FindSession> {
        self.sessions.iter_mut().find(|session| session.id == id)
    }

    pub fn close(&mut self, id: SessionId) {
        if let Some(index) = self.sessions.iter().position(|session| session.id == id) {
            self.sessions.remove(index);
            self.active = self
                .active
                .saturating_sub(usize::from(index < self.active))
                .min(self.sessions.len().saturating_sub(1));
        }
    }
}

pub enum Source {
    Text(TextQuery),
    Usages(UsageQuery),
}

#[derive(Clone, Default, PartialEq)]
pub struct TextQuery {
    pub pattern: String,
    pub options: SearchOptions,
    pub masks: String,
    pub directory: Option<String>,
    pub scope: Option<ScopeRef>,
    pub replace: Option<String>,
}

impl TextQuery {
    pub fn changed_only_replacement(&self, previous: &Self) -> bool {
        self.replace != previous.replace
            && self.pattern == previous.pattern
            && self.options == previous.options
            && self.masks == previous.masks
            && self.directory == previous.directory
            && self.scope == previous.scope
    }
}

#[derive(Default)]
pub struct Header {
    pub query: LineInput,
    pub replace: LineInput,
    pub masks: LineInput,
    pub directory: LineInput,
    pub replace_shown: bool,
    pub directory_shown: bool,
    pub scope: Option<ScopeRef>,
    pub error: Option<String>,
}

impl Header {
    fn new(source: &Source) -> Self {
        let Source::Text(query) = source else {
            return Self::default();
        };
        fn input(text: &str) -> LineInput {
            LineInput {
                buffer: Buffer::new(text),
                selections: SelectionSet::caret(text.len()),
                ..LineInput::default()
            }
        }
        Self {
            query: input(&query.pattern),
            replace: input(query.replace.as_deref().unwrap_or_default()),
            masks: input(&query.masks),
            directory: input(query.directory.as_deref().unwrap_or_default()),
            replace_shown: query.replace.is_some(),
            directory_shown: query.directory.is_some() && query.scope.is_none(),
            scope: query.scope.clone(),
            error: None,
        }
    }
}

#[derive(Default)]
pub struct Run {
    pub epoch: u64,
    pub status: Status,
}

#[derive(Default)]
pub enum Status {
    #[default]
    Idle,
    Searching,
    Done(Summary),
    Failed(String),
    Cancelled,
}

#[derive(Default)]
pub struct Summary {
    pub files: usize,
    pub matches: usize,
    pub capped: bool,
    pub skipped: usize,
}

pub struct FindSession {
    pub id: SessionId,
    pub pinned: bool,
    pub source: Source,
    pub run: Run,
    pub header: Header,
    pub(crate) usage_answer: Option<(Arc<[UsageFile]>, bool)>,
    pub tree: ResultTree,
    pub selected: Option<RowKey>,
    pub excluded: HashSet<OccurrenceKey>,
    pub stale_usages: HashSet<OccurrenceKey>,
    excluded_counts: HashMap<Arc<Path>, usize>,
    pub dropped_exclusions: usize,
    pub replace_outcome: Option<ReplaceOutcome>,
    receiving: bool,
    pending_exclusions: HashMap<Arc<Path>, Vec<Exclusion>>,
    expansion: HashMap<(GroupKind, Arc<Path>), bool>,
}

impl FindSession {
    fn new(id: SessionId, source: Source) -> Self {
        Self {
            id,
            pinned: false,
            header: Header::new(&source),
            source,
            run: Run::default(),
            usage_answer: None,
            tree: ResultTree::default(),
            selected: None,
            excluded: HashSet::new(),
            stale_usages: HashSet::new(),
            excluded_counts: HashMap::new(),
            dropped_exclusions: 0,
            replace_outcome: None,
            receiving: false,
            pending_exclusions: HashMap::new(),
            expansion: HashMap::new(),
        }
    }

    pub fn restart(&mut self) -> u64 {
        self.run.epoch += 1;
        self.run.status = Status::Searching;
        self.header.error = None;
        self.replace_outcome = None;
        self.receiving = false;
        self.run.epoch
    }

    pub fn accepts(&self, epoch: u64) -> bool {
        self.run.epoch == epoch && matches!(self.run.status, Status::Searching)
    }

    pub fn cancel(&mut self) {
        if matches!(self.run.status, Status::Searching) {
            self.run.status = Status::Cancelled;
        }
    }

    /// Retain the last successful rows until the replacement run has data.
    pub fn receive(&mut self, mut files: Vec<(GroupKind, FileNode)>) {
        if !self.receiving {
            self.expansion.extend(self.tree.file_expansion());
            for file in self.tree.files() {
                for occurrence in &file.occurrences {
                    let key = file.key(occurrence);
                    if self.excluded.contains(&key) {
                        self.pending_exclusions
                            .entry(file.path.clone())
                            .or_default()
                            .push(Exclusion {
                                revision: file.revision(),
                                range: key.range,
                                anchor: occurrence.anchor,
                            });
                    }
                }
            }
            self.tree.clear_files();
            self.excluded.clear();
            self.stale_usages.clear();
            self.excluded_counts.clear();
            self.receiving = true;
        }
        for (kind, file) in &mut files {
            if let Some(expanded) = self.expansion.remove(&(*kind, file.path.clone())) {
                file.expanded = expanded;
            }
            self.restore_exclusions(file);
        }
        self.tree.insert_files(files);
        self.count_exclusions();
    }

    fn restore_exclusions(&mut self, file: &FileNode) {
        let Some(exclusions) = self.pending_exclusions.get_mut(&file.path) else {
            return;
        };
        let revision = file.revision();
        let unchanged = |excluded: &Exclusion| revision.is_some() && excluded.revision == revision;
        let anchors: HashSet<_> = exclusions
            .iter()
            .filter(|excluded| !unchanged(excluded))
            .map(|excluded| excluded.anchor)
            .collect();
        let mut restored = HashSet::new();
        for occurrence in &file.occurrences {
            if anchors.contains(&occurrence.anchor) {
                self.excluded.insert(file.key(occurrence));
                restored.insert(occurrence.anchor);
            }
        }
        exclusions.retain(|excluded| {
            if !unchanged(excluded) {
                return !restored.contains(&excluded.anchor);
            }
            let Some(index) = file
                .occurrence(&excluded.range)
                .filter(|&i| file.occurrences[i].anchor == excluded.anchor)
            else {
                return true;
            };
            self.excluded.insert(file.key(&file.occurrences[index]));
            false
        });
    }

    /// Keep the existing rows and their indexes when only the preview text changed.
    pub fn receive_replacement_previews(&mut self, mut files: Vec<(GroupKind, FileNode)>) {
        files.sort_by(|(a_kind, a), (b_kind, b)| (a_kind, &a.path).cmp(&(b_kind, &b.path)));
        let current = self
            .tree
            .groups
            .iter()
            .flat_map(|group| group.files.iter().map(move |file| (group.kind, file)));
        let same_matches = self.tree.counts().0 == files.len()
            && current.zip(&files).all(|((kind, old), (new_kind, new))| {
                kind == *new_kind
                    && old.path == new.path
                    && old.revision() == new.revision()
                    && old.read_only == new.read_only
                    && old.unavailable_open == new.unavailable_open
                    && old.occurrences.len() == new.occurrences.len()
                    && old
                        .occurrences
                        .iter()
                        .zip(&new.occurrences)
                        .all(|(old, new)| old.range == new.range)
            });
        if !same_matches {
            self.receive(files);
            return;
        }
        for (old, (_, new)) in self
            .tree
            .groups
            .iter_mut()
            .flat_map(|group| &mut group.files)
            .zip(files)
        {
            for (old, new) in old.occurrences.iter_mut().zip(new.occurrences) {
                old.replacement = new.replacement;
            }
        }
        self.receiving = true;
    }

    pub fn clear_replacement_previews(&mut self) {
        for file in self
            .tree
            .groups
            .iter_mut()
            .flat_map(|group| &mut group.files)
        {
            for hit in &mut file.occurrences {
                hit.replacement = None;
            }
        }
    }

    pub fn finish(&mut self, mut summary: Summary) {
        if !self.receiving {
            self.receive(Vec::new());
        }
        self.prune_exclusions();
        self.expansion.clear();
        self.reconcile_selection();
        summary.files = if matches!(self.source, Source::Usages(_)) {
            self.tree
                .files()
                .map(|file| &file.path)
                .collect::<HashSet<_>>()
                .len()
        } else {
            self.tree.counts().0
        };
        self.run.status = Status::Done(summary);
    }

    pub fn reconcile_selection(&mut self) {
        while let Some(key) = self.selected.as_ref() {
            if self.tree.index_of(key).is_some() {
                return;
            }
            self.selected = self.tree.parent(key);
        }
    }

    pub fn prune_exclusions(&mut self) {
        self.dropped_exclusions = self.pending_exclusions.values().map(Vec::len).sum();
        self.pending_exclusions.clear();
        self.excluded.retain(|key| self.tree.contains(key));
        self.count_exclusions();
    }

    pub fn toggle_excluded(&mut self, row: &RowKey) {
        let keys = self.tree.occurrence_keys(row);
        let exclude = keys.iter().any(|key| !self.excluded.contains(key));
        for key in keys {
            if exclude {
                self.excluded.insert(key);
            } else {
                self.excluded.remove(&key);
            }
        }
        self.count_exclusions();
    }

    fn count_exclusions(&mut self) {
        self.excluded_counts.clear();
        for key in &self.excluded {
            *self.excluded_counts.entry(key.path.clone()).or_default() += 1;
        }
    }

    pub fn file_excluded(&self, file: &FileNode) -> bool {
        !file.occurrences.is_empty()
            && self.excluded_counts.get(&file.path).copied() == Some(file.occurrences.len())
    }

    pub fn can_replace(&self) -> bool {
        matches!(&self.source, Source::Text(query) if query.replace.is_some())
            && matches!(&self.run.status, Status::Done(summary) if summary.matches > self.excluded.len())
    }

    pub fn results_capped(&self) -> bool {
        matches!(&self.run.status, Status::Done(summary) if summary.capped)
    }

    pub fn can_replace_selected(&self) -> bool {
        let Some(row) = self.selected.as_ref() else {
            return false;
        };
        if !self.replace_scope_allowed(Some(row)) {
            return false;
        }
        let Some((g, f, o)) = self.tree.locate(row) else {
            return false;
        };
        let Some(f) = f else {
            return self.can_replace();
        };
        let file = &self.tree.groups[g].files[f];
        match o {
            Some(o) => !self.excluded.contains(&file.key(&file.occurrences[o])),
            None => !self.file_excluded(file),
        }
    }

    fn replace_scope_allowed(&self, scope: Option<&RowKey>) -> bool {
        !self.results_capped() || matches!(scope, Some(RowKey::Occurrence(_)))
    }

    pub fn plan_replacements(
        &self,
        scope: Option<&RowKey>,
        open_document: impl Fn(&Path) -> Option<DocumentId>,
    ) -> ReplacePlan {
        let mut plan = ReplacePlan::default();
        if !self.replace_scope_allowed(scope) {
            return plan;
        }
        let files: Box<dyn Iterator<Item = &FileNode> + '_> = if let Some(scope) = scope {
            let Some((g, file, _)) = self.tree.locate(scope) else {
                return plan;
            };
            let files = &self.tree.groups[g].files;
            Box::new(file.map_or(files.as_slice(), |f| &files[f..=f]).iter())
        } else {
            Box::new(self.tree.files())
        };
        for file in files {
            let ranges: Vec<_> = file
                .occurrences
                .iter()
                .filter_map(|hit| {
                    let key = file.key(hit);
                    (!self.excluded.contains(&key)
                        && !matches!(scope, Some(RowKey::Occurrence(selected)) if *selected != key))
                    .then_some(key.range)
                })
                .collect();
            if ranges.is_empty() {
                continue;
            }
            let target = ReplaceFile {
                path: file.path.clone(),
                ranges,
                read_only: file.read_only,
                fingerprint: file.fingerprint,
                overlay_version: file.overlay_version,
                unavailable_open: file.unavailable_open,
            };
            if let Some(id) = open_document(&file.path) {
                plan.open.push((id, target));
            } else {
                plan.closed.push(target);
            }
        }
        plan.sort();
        plan
    }

    pub fn refresh_after_replace(&mut self, mut files: HashMap<Arc<Path>, ReplacedFile>) {
        let index = self
            .selected
            .as_ref()
            .and_then(|key| self.tree.index_of(key));
        for group in &mut self.tree.groups {
            for file in &mut group.files {
                let Some(refresh) = files.remove(&file.path) else {
                    continue;
                };
                let path = file.path.clone();
                let mut remaining = HashSet::new();
                let mut survivors = HashSet::new();
                let mut remapped_selection = None;
                let mut edits = refresh.edits.iter().peekable();
                let (mut old_end, mut new_end) = (0, 0);
                file.occurrences.retain(|hit| {
                    let old = file_key(&path, hit.range.clone());
                    if refresh
                        .edits
                        .binary_search_by_key(&(hit.range.start, hit.range.end), |(range, _)| {
                            (range.start, range.end)
                        })
                        .is_ok()
                    {
                        if self.selected.as_ref() == Some(&RowKey::Occurrence(old)) {
                            self.selected = None;
                        }
                        return false;
                    }
                    if !refresh.scanned {
                        return true;
                    }
                    while let Some((range, length)) =
                        edits.next_if(|(range, _)| range.end <= hit.range.start)
                    {
                        new_end += range.start - old_end + length;
                        old_end = range.end;
                    }
                    let start = new_end + hit.range.start - old_end;
                    let mapped = start..start + hit.range.len();
                    let survives = refresh
                        .file
                        .as_ref()
                        .is_some_and(|new| new.occurrence(&mapped).is_some());
                    if survives {
                        survivors.insert(mapped.clone());
                    }
                    if self.excluded.remove(&old) {
                        if survives {
                            remaining.insert(file_key(&path, mapped.clone()));
                        } else {
                            self.dropped_exclusions += 1;
                        }
                    }
                    if self.selected.as_ref() == Some(&RowKey::Occurrence(old)) {
                        remapped_selection =
                            Some(survives.then(|| RowKey::Occurrence(file_key(&path, mapped))));
                    }
                    false
                });
                self.excluded.extend(remaining);
                if let Some(selection) = remapped_selection {
                    self.selected = selection;
                }
                if let Some(mut new) = refresh.file {
                    new.expanded = file.expanded;
                    new.occurrences.retain(|hit| survivors.contains(&hit.range));
                    *file = new;
                }
            }
            group.files.retain(|file| !file.occurrences.is_empty());
            group.reindex();
        }
        self.tree.reindex();
        self.count_exclusions();
        self.reconcile_selection();
        if self.selected.is_none()
            && let Some(index) = index
        {
            self.selected = self
                .tree
                .row(index.min(self.tree.len().saturating_sub(1)))
                .map(|row| row.key());
        }
        if let Status::Done(summary) = &mut self.run.status {
            (summary.files, summary.matches) = self.tree.counts();
        }
    }
}

fn file_key(path: &Arc<Path>, range: Range<usize>) -> OccurrenceKey {
    OccurrenceKey {
        path: path.clone(),
        range,
    }
}

#[derive(Default, PartialEq)]
pub struct ReplacePlan {
    pub open: Vec<(DocumentId, ReplaceFile)>,
    pub closed: Vec<ReplaceFile>,
}

impl ReplacePlan {
    fn sort(&mut self) {
        self.open.sort_by(|(_, a), (_, b)| a.path.cmp(&b.path));
        self.closed.sort_by(|a, b| a.path.cmp(&b.path));
    }

    pub fn counts(&self) -> (usize, usize) {
        let matches = self
            .open
            .iter()
            .map(|(_, file)| file)
            .chain(&self.closed)
            .map(|file| file.ranges.len())
            .sum();
        (matches, self.open.len() + self.closed.len())
    }
}

#[derive(PartialEq)]
pub struct ReplaceFile {
    pub path: Arc<Path>,
    pub ranges: Vec<Range<usize>>,
    pub read_only: bool,
    pub fingerprint: Option<FileFingerprint>,
    pub overlay_version: Option<(DocumentId, u64)>,
    pub unavailable_open: Option<DocumentId>,
}

pub struct ReplacedFile {
    pub edits: Vec<(Range<usize>, usize)>,
    pub file: Option<FileNode>,
    pub scanned: bool,
}

#[derive(Default)]
pub struct ReplaceOutcome {
    pub replaced: usize,
    pub files: usize,
    pub stale: usize,
    pub read_only: usize,
    pub no_history: usize,
    pub failed: Vec<(Arc<Path>, String)>,
    pub save_all: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum GroupKind {
    All,
    Read,
    Write,
    Import,
    Other,
    TextOccurrences,
}

impl GroupKind {
    pub const OTHER_LABEL: &str = "Other";
}

/// A compact identity for the complete trimmed line and the match within it.
/// The rendered preview can be truncated and never determines this identity.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Anchor {
    pub line_hash: u64,
    pub ordinal: usize,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum FileRevision {
    Disk(FileFingerprint),
    Overlay(DocumentId, u64),
}

struct Exclusion {
    revision: Option<FileRevision>,
    range: Range<usize>,
    anchor: Anchor,
}

pub struct FileNode {
    pub path: Arc<Path>,
    pub label: Arc<str>,
    pub expanded: bool,
    pub read_only: bool,
    pub fingerprint: Option<FileFingerprint>,
    pub overlay_version: Option<(DocumentId, u64)>,
    pub unavailable_open: Option<DocumentId>,
    pub occurrences: Vec<Occurrence>,
}

impl FileNode {
    fn revision(&self) -> Option<FileRevision> {
        self.overlay_version
            .map(|(id, version)| FileRevision::Overlay(id, version))
            .or_else(|| self.fingerprint.map(FileRevision::Disk))
    }

    pub(crate) fn key(&self, occurrence: &Occurrence) -> OccurrenceKey {
        OccurrenceKey {
            path: self.path.clone(),
            range: occurrence.range.clone(),
        }
    }

    fn occurrence(&self, range: &Range<usize>) -> Option<usize> {
        self.occurrences
            .binary_search_by_key(&(range.start, range.end), |item| {
                (item.range.start, item.range.end)
            })
            .ok()
    }
}

#[derive(Clone)]
pub struct Occurrence {
    pub range: Range<usize>,
    pub line: usize,
    pub column: usize,
    pub preview: Arc<str>,
    pub preview_match: Range<usize>,
    pub matched: Arc<str>,
    pub replacement: Option<Arc<str>>,
    pub truncated: bool,
    pub kind: Option<UsageKind>,
    pub anchor: Anchor,
    pub usage_validity: UsageValidity,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UsageValidity {
    Current,
    Stale,
    /// The range is only a row identifier when the source could not be read.
    Unreadable,
}

impl Occurrence {
    pub fn replacement_label(&self) -> Option<String> {
        let replacement = self.replacement.as_deref()?;
        Some(if replacement.is_empty() {
            "(delete)".into()
        } else {
            super::label::single_line(replacement)
        })
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct OccurrenceKey {
    pub path: Arc<Path>,
    pub range: Range<usize>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum RowKey {
    Group(GroupKind),
    File(GroupKind, Arc<Path>),
    Occurrence(OccurrenceKey),
}

pub enum Row<'a> {
    Group(GroupKind, bool),
    File(GroupKind, &'a FileNode),
    Occurrence(&'a FileNode, &'a Occurrence),
}

impl Row<'_> {
    pub fn key(&self) -> RowKey {
        match self {
            Self::Group(kind, _) => RowKey::Group(*kind),
            Self::File(kind, file) => RowKey::File(*kind, file.path.clone()),
            Self::Occurrence(file, occurrence) => RowKey::Occurrence(file.key(occurrence)),
        }
    }
}

#[derive(Default)]
pub struct ResultTree {
    groups: Vec<Group>,
    ends: Vec<usize>,
}

struct Group {
    kind: GroupKind,
    expanded: bool,
    files: Vec<FileNode>,
    ends: Vec<usize>,
    occurrences: usize,
}

impl Group {
    fn has_header(&self) -> bool {
        self.kind != GroupKind::All
    }

    fn reindex(&mut self) {
        self.ends.clear();
        self.occurrences = 0;
        let mut end = 0;
        for file in &self.files {
            self.occurrences += file.occurrences.len();
            end += 1 + if file.expanded {
                file.occurrences.len()
            } else {
                0
            };
            self.ends.push(end);
        }
    }

    fn len(&self) -> usize {
        usize::from(self.has_header())
            + if self.expanded {
                self.ends.last().copied().unwrap_or(0)
            } else {
                0
            }
    }

    fn file_index(&self, path: &Path) -> Option<usize> {
        self.files
            .binary_search_by(|file| file.path.as_ref().cmp(path))
            .ok()
    }
}

fn start(ends: &[usize], index: usize) -> usize {
    index.checked_sub(1).map_or(0, |i| ends[i])
}

impl ResultTree {
    pub fn group_count(&self, kind: GroupKind) -> usize {
        self.groups
            .iter()
            .find(|group| group.kind == kind)
            .map_or(0, |group| group.occurrences)
    }

    pub fn len(&self) -> usize {
        self.ends.last().copied().unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn files(&self) -> impl Iterator<Item = &FileNode> {
        self.groups.iter().flat_map(|group| &group.files)
    }

    fn file_expansion(&self) -> impl Iterator<Item = ((GroupKind, Arc<Path>), bool)> + '_ {
        self.groups.iter().flat_map(|group| {
            group
                .files
                .iter()
                .map(|file| ((group.kind, file.path.clone()), file.expanded))
        })
    }

    fn clear_files(&mut self) {
        for group in &mut self.groups {
            group.files.clear();
            group.ends.clear();
            group.occurrences = 0;
        }
        self.ends.clear();
    }

    fn reindex(&mut self) {
        self.ends.clear();
        let mut end = 0;
        for group in &self.groups {
            end += if group.files.is_empty() {
                0
            } else {
                group.len()
            };
            self.ends.push(end);
        }
    }

    pub fn row(&self, index: usize) -> Option<Row<'_>> {
        if index >= self.len() {
            return None;
        }
        let g = self.ends.partition_point(|end| *end <= index);
        let group = self.groups.get(g)?;
        let within = index - start(&self.ends, g);
        if within == 0 && group.has_header() {
            return Some(Row::Group(group.kind, group.expanded));
        }
        let within = within - usize::from(group.has_header());
        let f = group.ends.partition_point(|end| *end <= within);
        let file = &group.files[f];
        let within = within - start(&group.ends, f);
        Some(if within == 0 {
            Row::File(group.kind, file)
        } else {
            Row::Occurrence(file, &file.occurrences[within - 1])
        })
    }

    fn locate(&self, key: &RowKey) -> Option<(usize, Option<usize>, Option<usize>)> {
        match key {
            RowKey::Group(kind) => {
                let g = self.groups.iter().position(|group| group.kind == *kind)?;
                (!self.groups[g].files.is_empty()).then_some((g, None, None))
            }
            RowKey::File(kind, path) => {
                let g = self.groups.iter().position(|group| group.kind == *kind)?;
                Some((g, Some(self.groups[g].file_index(path)?), None))
            }
            RowKey::Occurrence(key) => self.groups.iter().enumerate().find_map(|(g, group)| {
                let f = group.file_index(&key.path)?;
                let o = group.files[f].occurrence(&key.range)?;
                Some((g, Some(f), Some(o)))
            }),
        }
    }

    pub fn index_of(&self, key: &RowKey) -> Option<usize> {
        let (g, file, occurrence) = self.locate(key)?;
        let group = &self.groups[g];
        let group_start = start(&self.ends, g);
        let Some(f) = file else {
            return group.has_header().then_some(group_start);
        };
        if !group.expanded {
            return None;
        }
        let file_start = group_start + usize::from(group.has_header()) + start(&group.ends, f);
        match occurrence {
            Some(o) => group.files[f].expanded.then_some(file_start + o + 1),
            None => Some(file_start),
        }
    }

    pub fn insert_file(&mut self, kind: GroupKind, file: FileNode) {
        self.insert_files(vec![(kind, file)]);
    }

    pub fn insert_files(&mut self, files: Vec<(GroupKind, FileNode)>) {
        let mut batches = std::collections::BTreeMap::<_, Vec<_>>::new();
        for (kind, mut file) in files {
            file.occurrences
                .sort_by_key(|item| (item.range.start, item.range.end));
            batches.entry(kind).or_default().push(file);
        }
        for (kind, mut files) in batches {
            let g = self.groups.partition_point(|group| group.kind < kind);
            if self.groups.get(g).is_none_or(|group| group.kind != kind) {
                self.groups.insert(
                    g,
                    Group {
                        kind,
                        expanded: true,
                        files: Vec::new(),
                        ends: Vec::new(),
                        occurrences: 0,
                    },
                );
            }
            let group = &mut self.groups[g];
            files.sort_by(|a, b| a.path.cmp(&b.path));
            files.dedup_by(|a, b| a.path == b.path);
            let mut old = std::mem::take(&mut group.files).into_iter().peekable();
            let mut incoming = files.into_iter().peekable();
            group.files = Vec::with_capacity(old.len() + incoming.len());
            while let (Some(before), Some(after)) = (old.peek(), incoming.peek()) {
                match before.path.cmp(&after.path) {
                    std::cmp::Ordering::Less => group.files.extend(old.next()),
                    std::cmp::Ordering::Greater => group.files.extend(incoming.next()),
                    std::cmp::Ordering::Equal => {
                        old.next();
                        group.files.extend(incoming.next());
                    }
                }
            }
            group.files.extend(old);
            group.files.extend(incoming);
            group.reindex();
        }
        self.reindex();
    }

    pub fn set_expanded(&mut self, key: &RowKey, expanded: bool) {
        let Some((g, file, None)) = self.locate(key) else {
            return;
        };
        let group = &mut self.groups[g];
        if let Some(f) = file {
            group.files[f].expanded = expanded;
            group.reindex();
        } else if group.has_header() {
            group.expanded = expanded;
        }
        self.reindex();
    }

    pub fn toggle(&mut self, key: &RowKey) {
        if let Some(expanded) = self.expanded(key) {
            self.set_expanded(key, !expanded);
        }
    }

    pub fn expanded(&self, key: &RowKey) -> Option<bool> {
        let (g, file, None) = self.locate(key)? else {
            return None;
        };
        let group = &self.groups[g];
        Some(file.map_or(group.expanded, |f| group.files[f].expanded))
    }

    pub fn expand_all(&mut self) {
        self.set_all_expanded(true);
    }

    pub fn collapse_all(&mut self) {
        self.set_all_expanded(false);
    }

    fn set_all_expanded(&mut self, expanded: bool) {
        for group in &mut self.groups {
            group.expanded = expanded || !group.has_header();
            for file in &mut group.files {
                file.expanded = expanded;
            }
            group.reindex();
        }
        self.reindex();
    }

    pub fn parent(&self, key: &RowKey) -> Option<RowKey> {
        let (g, file, occurrence) = self.locate(key)?;
        let group = &self.groups[g];
        match (file, occurrence) {
            (Some(f), Some(_)) => Some(RowKey::File(group.kind, group.files[f].path.clone())),
            (Some(_), None) if group.has_header() => Some(RowKey::Group(group.kind)),
            _ => None,
        }
    }

    pub fn step_occurrence(&mut self, from: Option<&RowKey>, forward: bool) -> Option<RowKey> {
        let position = from.and_then(|key| self.locate(key));
        let edge = |g: usize, f: usize| {
            let len = self.groups[g].files[f].occurrences.len();
            len.checked_sub(1)
                .map(|last| (g, f, if forward { 0 } else { last }))
        };
        let across = |groups: Range<usize>| {
            ordered(groups, forward).find_map(|g| {
                ordered(0..self.groups[g].files.len(), forward).find_map(|f| edge(g, f))
            })
        };
        let target = position.and_then(|(g, f, o)| {
            let files = &self.groups[g].files;
            if let Some(f) = f {
                let next = match o {
                    Some(o) if forward => (o + 1 < files[f].occurrences.len()).then_some(o + 1),
                    Some(o) => o.checked_sub(1),
                    None => return edge(g, f),
                };
                if let Some(o) = next {
                    return Some((g, f, o));
                }
            }
            let files = match (forward, f) {
                (true, Some(f)) => f + 1..files.len(),
                (false, Some(f)) => 0..f,
                _ => 0..files.len(),
            };
            ordered(files, forward)
                .find_map(|f| edge(g, f))
                .or_else(|| {
                    across(if forward {
                        g + 1..self.groups.len()
                    } else {
                        0..g
                    })
                })
        });
        let (g, f, o) = target.or_else(|| across(0..self.groups.len()))?;
        let group = &mut self.groups[g];
        let file = &mut group.files[f];
        let key = file.key(&file.occurrences[o]);
        if !group.expanded || !file.expanded {
            group.expanded = true;
            file.expanded = true;
            group.reindex();
            self.reindex();
        }
        Some(RowKey::Occurrence(key))
    }

    pub fn remove_occurrences(&mut self, keys: &[OccurrenceKey]) {
        let keys: HashSet<_> = keys.iter().collect();
        for group in &mut self.groups {
            for file in &mut group.files {
                let path = &file.path;
                file.occurrences.retain(|o| {
                    !keys.contains(&OccurrenceKey {
                        path: path.clone(),
                        range: o.range.clone(),
                    })
                });
            }
            group.files.retain(|file| !file.occurrences.is_empty());
            group.reindex();
        }
        self.reindex();
    }

    pub fn counts(&self) -> (usize, usize) {
        self.files().fold((0, 0), |(files, matches), file| {
            (files + 1, matches + file.occurrences.len())
        })
    }

    fn contains(&self, key: &OccurrenceKey) -> bool {
        self.groups.iter().any(|group| {
            group
                .file_index(&key.path)
                .is_some_and(|f| group.files[f].occurrence(&key.range).is_some())
        })
    }

    pub fn occurrence_keys(&self, key: &RowKey) -> Vec<OccurrenceKey> {
        let Some((g, f, o)) = self.locate(key) else {
            return Vec::new();
        };
        let group = &self.groups[g];
        if let (Some(f), Some(o)) = (f, o) {
            let file = &group.files[f];
            return vec![file.key(&file.occurrences[o])];
        }
        let files = f.map_or(group.files.as_slice(), |f| &group.files[f..=f]);
        files
            .iter()
            .flat_map(|file| file.occurrences.iter().map(|o| file.key(o)))
            .collect()
    }
}

fn ordered(range: Range<usize>, forward: bool) -> impl Iterator<Item = usize> {
    let start = range.start;
    let end = range.end;
    range.map(move |index| {
        if forward {
            index
        } else {
            start + end - 1 - index
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, positions: &[(usize, u64)]) -> FileNode {
        FileNode {
            path: Arc::from(Path::new(path)),
            label: Arc::from(path),
            expanded: true,
            read_only: false,
            fingerprint: None,
            overlay_version: None,
            unavailable_open: None,
            occurrences: positions
                .iter()
                .map(|&(byte, line_hash)| Occurrence {
                    usage_validity: UsageValidity::Current,
                    range: byte..byte + 1,
                    line: byte / 4,
                    column: byte % 4,
                    preview: Arc::from("some text"),
                    preview_match: 0..1,
                    matched: Arc::from("s"),
                    replacement: None,
                    truncated: false,
                    kind: None,
                    anchor: Anchor {
                        line_hash,
                        ordinal: 0,
                    },
                })
                .collect(),
        }
    }

    fn source() -> Source {
        Source::Text(TextQuery::default())
    }

    fn session() -> FindSession {
        FindSession::new(SessionId(0), source())
    }

    #[test]
    fn changing_only_the_replacement_ignores_nothing_but_the_replacement() {
        let previous = TextQuery::default();
        let mut query = TextQuery {
            replace: Some("new".into()),
            ..previous.clone()
        };
        assert!(query.changed_only_replacement(&previous));
        query.scope = Some(ScopeRef::User("Source".into()));
        assert!(!query.changed_only_replacement(&previous));
    }

    #[test]
    fn a_replace_plan_splits_open_and_closed_files_and_drops_exclusions() {
        let mut session = session();
        session
            .tree
            .insert_file(GroupKind::All, file("a.ts", &[(0, 1), (12, 2)]));
        session
            .tree
            .insert_file(GroupKind::All, file("b.ts", &[(3, 1)]));
        let excluded = session.tree.row(1).unwrap().key();
        session.toggle_excluded(&excluded);
        let plan = session.plan_replacements(None, |path| (path == Path::new("a.ts")).then_some(1));
        assert_eq!(plan.counts(), (2, 2));
        assert_eq!(plan.open[0].0, 1);
        assert_eq!(plan.open[0].1.ranges[0].start, 12);
        assert_eq!(&*plan.closed[0].path, Path::new("b.ts"));
    }

    #[test]
    fn a_replace_plan_for_one_occurrence_names_one_range() {
        let mut session = session();
        session
            .tree
            .insert_file(GroupKind::All, file("a.ts", &[(0, 1), (12, 2)]));
        let selected = session.tree.row(2).unwrap().key();
        let plan = session.plan_replacements(Some(&selected), |_| None);
        assert_eq!(plan.counts(), (1, 1));
        assert_eq!(plan.closed[0].ranges[0].start, 12);
    }

    #[test]
    fn a_row_index_maps_to_group_file_and_occurrence_rows() {
        let mut tree = ResultTree::default();
        tree.insert_file(GroupKind::Write, file("a.ts", &[(0, 0), (4, 1)]));
        assert!(matches!(
            tree.row(0),
            Some(Row::Group(GroupKind::Write, true))
        ));
        assert!(matches!(tree.row(1), Some(Row::File(GroupKind::Write, _))));
        assert!(matches!(tree.row(3), Some(Row::Occurrence(_, o)) if o.range == (4..5)));
        assert!(tree.row(4).is_none());
    }

    #[test]
    fn files_are_kept_in_path_order_whatever_the_arrival_order() {
        let mut tree = ResultTree::default();
        tree.insert_file(GroupKind::All, file("z", &[(0, 0)]));
        tree.insert_files(vec![
            (GroupKind::All, file("d", &[(0, 0)])),
            (GroupKind::All, file("a", &[(0, 0)])),
        ]);
        let paths: Vec<_> = tree.files().map(|file| file.label.as_ref()).collect();
        assert_eq!(paths, ["a", "d", "z"]);
    }

    #[test]
    fn a_streamed_insert_above_the_selection_keeps_the_selected_key() {
        let mut session = session();
        session.restart();
        session.receive(vec![(GroupKind::All, file("z", &[(0, 0)]))]);
        let key = session.tree.row(1).unwrap().key();
        session.selected = Some(key.clone());
        session.receive(vec![(GroupKind::All, file("a", &[(0, 0)]))]);
        assert_eq!(session.selected, Some(key.clone()));
        assert_eq!(session.tree.index_of(&key), Some(3));
    }

    #[test]
    fn collapsing_a_file_hides_its_occurrences_and_updates_later_indices() {
        let mut tree = ResultTree::default();
        tree.insert_file(GroupKind::All, file("a", &[(0, 0), (4, 1)]));
        tree.insert_file(GroupKind::All, file("z", &[(0, 0)]));
        let first = tree.row(0).unwrap().key();
        let last = tree.row(4).unwrap().key();
        tree.toggle(&first);
        assert_eq!(tree.len(), 3);
        assert_eq!(tree.index_of(&last), Some(2));
    }

    #[test]
    fn expand_all_and_collapse_all_keep_the_selection_or_move_it_to_the_parent() {
        let mut session = session();
        session
            .tree
            .insert_file(GroupKind::Read, file("a", &[(0, 0), (4, 1)]));
        session
            .tree
            .insert_file(GroupKind::Write, file("z", &[(0, 0)]));
        let key = session.tree.row(6).unwrap().key();
        session.selected = Some(key.clone());
        session.tree.expand_all();
        session.reconcile_selection();
        assert_eq!(session.selected, Some(key));
        session.tree.collapse_all();
        session.reconcile_selection();
        assert_eq!(session.selected, Some(RowKey::Group(GroupKind::Write)));
        assert_eq!(session.tree.len(), 2);
        session.tree.expand_all();
        assert_eq!(session.tree.len(), 7);
    }

    #[test]
    fn stepping_wraps_across_files_and_expands_the_file_it_lands_in() {
        let mut tree = ResultTree::default();
        tree.insert_file(GroupKind::All, file("a", &[(0, 0), (4, 1)]));
        tree.insert_file(GroupKind::All, file("z", &[(0, 0)]));
        let first = tree.row(1).unwrap().key();
        let last = tree.row(4).unwrap().key();
        tree.collapse_all();
        assert_eq!(tree.step_occurrence(Some(&last), true), Some(first.clone()));
        assert_eq!(tree.index_of(&first), Some(1));
        assert_eq!(
            tree.step_occurrence(Some(&first), false),
            Some(last.clone())
        );
        assert_eq!(tree.index_of(&last), Some(4));
        assert!(matches!(
            tree.step_occurrence(Some(&first), true),
            Some(RowKey::Occurrence(key)) if key.range == (4..5)
        ));
    }

    #[test]
    fn left_on_an_occurrence_selects_its_file() {
        let mut tree = ResultTree::default();
        tree.insert_file(GroupKind::All, file("a", &[(0, 0)]));
        assert_eq!(
            tree.parent(&tree.row(1).unwrap().key()),
            Some(tree.row(0).unwrap().key())
        );
    }

    #[test]
    fn excluding_a_file_row_excludes_every_occurrence_under_it_and_restores_them() {
        let mut session = session();
        session
            .tree
            .insert_file(GroupKind::All, file("a", &[(0, 0), (4, 1)]));
        let row = session.tree.row(0).unwrap().key();
        session.toggle_excluded(&row);
        assert_eq!(session.excluded.len(), 2);
        session.toggle_excluded(&row);
        assert!(session.excluded.is_empty());
    }

    #[test]
    fn an_exclusion_survives_a_line_inserted_above_it() {
        let mut session = session();
        session
            .tree
            .insert_file(GroupKind::All, file("a", &[(4, 1)]));
        session.toggle_excluded(&session.tree.row(1).unwrap().key());
        session.restart();
        session.receive(vec![(GroupKind::All, file("a", &[(4, 0), (8, 1)]))]);
        session.finish(Summary::default());
        assert_eq!(session.dropped_exclusions, 0);
        assert_eq!(session.excluded.iter().next().unwrap().range, 8..9);
    }

    #[test]
    fn an_unmatchable_exclusion_is_reported_not_silently_dropped() {
        let mut session = session();
        session
            .tree
            .insert_file(GroupKind::All, file("a", &[(0, 0)]));
        session.toggle_excluded(&session.tree.row(1).unwrap().key());
        session.restart();
        session.receive(vec![(GroupKind::All, file("a", &[(0, 9)]))]);
        session.finish(Summary::default());
        assert!(session.excluded.is_empty());
        assert_eq!(session.dropped_exclusions, 1);
    }

    #[test]
    fn unchanged_overlay_reuses_the_range_even_when_two_lines_match_the_anchor() {
        let mut session = session();
        let mut before = file("a", &[(0, 0), (4, 0)]);
        before.overlay_version = Some((1, 5));
        session.tree.insert_file(GroupKind::All, before);
        session.toggle_excluded(&session.tree.row(2).unwrap().key());
        session.restart();
        let mut after = file("a", &[(0, 0), (4, 0)]);
        after.overlay_version = Some((1, 5));
        session.receive(vec![(GroupKind::All, after)]);
        session.finish(Summary::default());
        assert_eq!(session.excluded.iter().next().unwrap().range, 4..5);
    }

    #[test]
    fn a_new_search_replaces_an_unpinned_active_tab() {
        let mut window = FindWindow::default();
        let first = window.begin(source());
        let second = window.begin(source());
        assert_eq!(window.sessions.len(), 1);
        assert_ne!(first, second);
        assert_eq!(window.active().unwrap().id, second);
    }

    #[test]
    fn a_new_search_skips_a_pinned_tab_and_reuses_the_newest_unpinned_one() {
        let mut window = FindWindow::default();
        let pinned = window.begin(source());
        window.active_mut().unwrap().pinned = true;
        window.begin(source());
        window.active = 0;
        let next = window.begin(source());
        assert_eq!(window.sessions.len(), 2);
        assert_eq!(window.sessions[0].id, pinned);
        assert_eq!(window.active().unwrap().id, next);
    }

    #[test]
    fn a_new_search_opens_a_tab_when_every_tab_is_pinned() {
        let mut window = FindWindow::default();
        window.begin(source());
        window.active_mut().unwrap().pinned = true;
        let next = window.begin(source());
        assert_eq!(window.sessions.len(), 2);
        assert_eq!(window.active().unwrap().id, next);
    }

    #[test]
    fn closing_the_last_tab_empties_the_window() {
        let mut window = FindWindow::default();
        let id = window.begin(source());
        window.close(id);
        assert!(window.active().is_none());
        assert!(window.sessions.is_empty());
    }

    #[test]
    fn a_batch_from_an_older_epoch_is_rejected() {
        let mut session = session();
        let stale = session.restart();
        let live = session.restart();
        assert!(!session.accepts(stale));
        assert!(session.accepts(live));
        session.cancel();
        assert!(!session.accepts(live));
    }

    #[test]
    fn restart_keeps_the_tree_until_the_next_drain() {
        let mut session = session();
        session
            .tree
            .insert_file(GroupKind::All, file("a", &[(0, 0)]));
        let key = session.tree.row(1).unwrap().key();
        session.selected = Some(key.clone());
        session.restart();
        assert_eq!(session.tree.index_of(&key), Some(1));
        session.receive(vec![(GroupKind::All, file("a", &[(0, 0)]))]);
        assert_eq!(session.selected, Some(key.clone()));
        assert_eq!(session.tree.index_of(&key), Some(1));
    }

    #[test]
    fn the_text_group_header_is_not_a_row_and_kind_groups_are() {
        let mut tree = ResultTree::default();
        tree.insert_file(GroupKind::All, file("a", &[(0, 0)]));
        tree.insert_file(GroupKind::Import, file("b", &[(1, 1)]));
        assert!(matches!(tree.row(0), Some(Row::File(GroupKind::All, _))));
        assert!(matches!(
            tree.row(2),
            Some(Row::Group(GroupKind::Import, _))
        ));
    }

    #[test]
    fn twenty_thousand_occurrences_in_two_thousand_files_index_every_row() {
        let positions: Vec<_> = (0..10).map(|i| (i, i as u64)).collect();
        let mut tree = ResultTree::default();
        tree.insert_files(
            (0..2_000)
                .rev()
                .map(|i| (GroupKind::All, file(&format!("{i:04}.ts"), &positions)))
                .collect(),
        );
        assert_eq!(tree.counts(), (2_000, 20_000));
        assert_eq!(tree.len(), 22_000);
        for (i, file) in tree.files().enumerate() {
            assert!(matches!(tree.row(i * 11), Some(Row::File(_, row)) if row.path == file.path));
            for (j, item) in file.occurrences.iter().enumerate() {
                let index = i * 11 + j + 1;
                let row = tree.row(index).unwrap();
                assert!(
                    matches!(&row, Row::Occurrence(row, o) if row.path == file.path && o.range == item.range)
                );
                assert_eq!(tree.index_of(&row.key()), Some(index));
            }
        }
    }
}
