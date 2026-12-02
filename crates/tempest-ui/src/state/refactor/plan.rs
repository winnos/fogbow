use super::apply::{Stamp, check_destination, existing_at, read_bytes};
use crate::state::{
    completion::grapheme_boundary,
    documents::{DocumentId, Documents},
    file_policy::FILE_THRESHOLDS,
    lsp::{edits_conflict, workspace_edit_offsets},
};
use std::{
    collections::{HashMap, HashSet},
    fmt, fs, io,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};
use tempest_lsp::{
    code_action::EditSource,
    lifecycle::Encoding,
    workspace_edit::{Operation, WorkspaceEdit},
};
use tempest_project::{DocumentKey, FileState, open_file_with_limit};
use tempest_text::{Buffer, Change, SelectionSet, Transaction};

const MAX_EDITS: usize = 50_000;
const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct EditPlan {
    pub label: String,
    pub source: EditSource,
    pub files: Vec<FilePlan>,
    pub ops: Vec<FsOp>,
    pub conflicts: Vec<Conflict>,
    pub(super) root: PathBuf,
    pub(super) rename_stamps: HashMap<PathBuf, Stamp>,
    pub(super) tree_copy: Option<TreeCopy>,
    pub(super) resource_confirmations: Vec<Conflict>,
    pub(super) restore_bytes: HashMap<PathBuf, Arc<[u8]>>,
    pub(super) deletions: HashMap<PathBuf, Deletion>,
}

#[derive(Clone, Debug)]
pub(super) struct TreeCopy {
    pub from: PathBuf,
    pub stamp: Stamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileKey {
    Existing(DocumentKey),
    Created(PathBuf),
}
impl FileKey {
    pub fn path(&self) -> &Path {
        match self {
            Self::Existing(key) => key.path(),
            Self::Created(path) => path,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FilePlan {
    pub key: FileKey,
    pub target: Target,
    pub changes: Vec<Change>,
    pub annotation: Option<String>,
    pub annotations: Vec<Option<String>>,
    pub(crate) before: Buffer,
    pub(crate) history_revision: Option<Arc<str>>,
    pub(super) stamp: Option<Stamp>,
    pub(super) open_mtime: Option<SystemTime>,
}

#[derive(Clone, Debug)]
pub enum Target {
    Open {
        id: DocumentId,
        version: u64,
    },
    Disk {
        state: Arc<FileState>,
        buffer: Buffer,
    },
    Created,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsOp {
    Rename { from: PathBuf, to: PathBuf },
    Create { path: PathBuf },
    Delete { path: PathBuf },
}
impl FsOp {
    pub(super) fn paths(&self) -> (&Path, Option<&Path>) {
        match self {
            Self::Rename { from, to } => (from, Some(to)),
            Self::Create { path } => (path, None),
            Self::Delete { path } => (path, None),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub blocking: bool,
    pub path: PathBuf,
    pub reason: String,
}
impl Conflict {
    pub(super) fn blocking(path: &Path, reason: impl ToString) -> Self {
        Self {
            blocking: true,
            path: path.to_owned(),
            reason: reason.to_string(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PlanError {
    Root(String),
    InvalidUri(String),
    InvalidResourceAnnotation,
    Stale(PathBuf),
    InvalidRange(PathBuf),
    Overlap(PathBuf),
    Limit,
}
impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root(error) => write!(f, "Project root: {error}"),
            Self::InvalidUri(uri) => write!(f, "Expected a local file URI: {uri}"),
            Self::InvalidResourceAnnotation => {
                f.write_str("Expected an annotated resource operation")
            }
            Self::Stale(path) => write!(f, "Document version is stale: {}", path.display()),
            Self::InvalidRange(path) => {
                write!(f, "Edit is not on grapheme boundaries: {}", path.display())
            }
            Self::Overlap(path) => write!(f, "Edits overlap: {}", path.display()),
            Self::Limit => f.write_str("Workspace edit exceeds the edit or byte limit"),
        }
    }
}
impl std::error::Error for PlanError {}

struct OpenSource {
    key: DocumentKey,
    id: DocumentId,
    version: u64,
    protocol: Option<(u64, i32)>,
    pending: bool,
    buffer: Option<Buffer>,
    read_only: Option<String>,
    clean: bool,
    mtime: Option<SystemTime>,
}

/// Capture on the UI thread. The snapshot can be sent to a worker for resolution.
/// For linked rename, capture after reverting session edits and dropping their
/// queued changes. The caller verifies the restored text against the rename base.
#[derive(Default)]
pub struct Sources {
    open: HashMap<PathBuf, OpenSource>,
    merging: HashSet<PathBuf>,
    stale: HashSet<PathBuf>,
}

#[derive(Default)]
pub(crate) struct SourceVersions(HashMap<PathBuf, OpenVersion>);

struct OpenVersion {
    id: DocumentId,
    local: u64,
    protocol: Option<(u64, i32)>,
}

impl OpenVersion {
    fn matches(&self, current: &Self) -> bool {
        self.id == current.id
            && self.local == current.local
            // Acknowledgement may catch up with the text already queued
            // before the request. Compare versions for the captured text.
            && self.protocol.is_none_or(|version| {
                version.0 != self.local || Some(version) == current.protocol
            })
    }
}

impl Sources {
    pub fn capture(
        documents: &Documents,
        mut acknowledged: impl FnMut(&DocumentKey) -> Option<(u64, i32)>,
    ) -> Self {
        let open = documents
            .tabs
            .iter()
            .filter_map(|doc| {
                let key = doc.key()?;
                if doc.view.is_some() {
                    return None;
                }
                Some((
                    key.path().to_owned(),
                    OpenSource {
                        key: key.clone(),
                        id: doc.id,
                        version: doc.version,
                        protocol: acknowledged(key),
                        pending: doc
                            .lsp_edits
                            .as_ref()
                            .is_some_and(|edits| !edits.is_empty()),
                        buffer: doc.buffer.as_ref().map(Buffer::snapshot),
                        read_only: doc.read_only_reason.clone(),
                        clean: !doc.dirty,
                        mtime: doc.file.as_ref().map(FileState::known_mtime),
                    },
                ))
            })
            .collect();
        let merging = documents
            .tabs
            .iter()
            .filter(|doc| doc.merge().is_some())
            .map(|doc| {
                doc.key()
                    .map(|key| key.path().to_owned())
                    .or_else(|| doc.path.canonicalize().ok())
                    .unwrap_or_else(|| doc.path.clone())
            })
            .collect();
        Self {
            open,
            merging,
            stale: HashSet::new(),
        }
    }

    pub(crate) fn versions(&self) -> SourceVersions {
        SourceVersions(
            self.open
                .iter()
                .map(|(path, source)| {
                    (
                        path.clone(),
                        OpenVersion {
                            id: source.id,
                            local: source.version,
                            protocol: source.protocol,
                        },
                    )
                })
                .collect(),
        )
    }

    pub(crate) fn at_request(mut self, request: &SourceVersions, rebased: Option<&Path>) -> Self {
        let current = self.versions();
        self.stale = request
            .0
            .keys()
            .chain(current.0.keys())
            .filter(|path| {
                Some(path.as_path()) != rebased
                    && !matches!((request.0.get(*path), current.0.get(*path)), (Some(requested), Some(current)) if requested.matches(current))
            })
            .cloned()
            .collect();
        self
    }

    pub(crate) fn stale_paths(&self) -> impl Iterator<Item = &Path> {
        self.stale.iter().map(PathBuf::as_path)
    }
}

impl EditPlan {
    /// Open history targets stay unsaved while retaining their disk conflict stamp.
    pub(crate) fn keep_open_edits_unsaved(&mut self) {
        for file in &mut self.files {
            file.open_mtime = None;
        }
    }

    pub(crate) fn push_tree_rename(&mut self, from: PathBuf, to: PathBuf) -> Result<(), Conflict> {
        if to.starts_with(&from) {
            return Err(Conflict::blocking(&to, "Cannot move this item into itself"));
        }
        super::apply::check_rename_destination(&self.root, &from, &to)
            .map_err(|error| Conflict::blocking(&to, error))?;
        let stamp = Stamp::at(&from).map_err(|error| Conflict::blocking(&from, error))?;
        self.rename_stamps.insert(from.clone(), stamp);
        self.ops.push(FsOp::Rename { from, to });
        Ok(())
    }

    pub fn empty(
        label: impl Into<String>,
        source: EditSource,
        root: &Path,
    ) -> Result<Self, PlanError> {
        let root = root
            .canonicalize()
            .map_err(|error| PlanError::Root(error.to_string()))?;
        if !root.is_dir() {
            return Err(PlanError::Root("Expected a directory".into()));
        }
        Ok(Self {
            label: label.into(),
            source,
            root,
            files: Vec::new(),
            ops: Vec::new(),
            conflicts: Vec::new(),
            rename_stamps: HashMap::new(),
            tree_copy: None,
            resource_confirmations: Vec::new(),
            restore_bytes: HashMap::new(),
            deletions: HashMap::new(),
        })
    }

    pub(crate) fn push_restore(&mut self, path: PathBuf, bytes: Arc<[u8]>) -> Result<(), Conflict> {
        self.push_op_checked(FsOp::Create { path: path.clone() }, true)?;
        self.restore_bytes.insert(path, bytes);
        Ok(())
    }

    pub(crate) fn push_tree_copy(&mut self, from: PathBuf, to: PathBuf) -> Result<(), Conflict> {
        if !from.starts_with(&self.root) || from == self.root || to.starts_with(&from) {
            return Err(Conflict::blocking(&from, "Invalid project copy paths"));
        }
        let stamp = Stamp::at(&from).map_err(|error| Conflict::blocking(&from, error))?;
        self.push_op(FsOp::Create { path: to })?;
        self.tree_copy = Some(TreeCopy { from, stamp });
        Ok(())
    }

    pub(crate) fn is_tree_copy(&self) -> bool {
        self.tree_copy.is_some()
    }

    /// Resolve the server's positions against the original files, then place
    /// only those edits under the new copy. Both URI spellings can refer to
    /// the same original file before the copy exists.
    pub(crate) fn resolve_copy_edits(
        &mut self,
        mut edit: WorkspaceEdit,
        encoding: Encoding,
        sources: &Sources,
    ) -> Result<(), String> {
        use crate::state::file_ops::{rename_uri, renamed_path};
        let Some(copy) = &self.tree_copy else {
            return Err("Missing copy source".into());
        };
        let [FsOp::Create { path: to }] = self.ops.as_slice() else {
            return Err("Missing copy destination".into());
        };
        edit.operations = edit
            .operations
            .into_iter()
            .filter_map(|mut operation| {
                let Operation::Edit { uri, .. } = &mut operation else {
                    return None;
                };
                let path = uri_path(uri).ok()?;
                if path.starts_with(&copy.from) {
                    return Some(Ok(operation));
                }
                let old = renamed_path(&path, to, &copy.from)?;
                *uri = match rename_uri(&old) {
                    Ok(uri) => uri,
                    Err(error) => return Some(Err(error.to_string())),
                };
                Some(Ok(operation))
            })
            .collect::<Result<_, _>>()?;
        let edits = resolve(&edit, encoding, sources, &self.root).map_err(|err| err.to_string())?;
        for mut file in edits.files {
            let Some(target) = renamed_path(file.key.path(), &copy.from, to) else {
                return Err("The copy's import edit resolves outside its source".into());
            };
            file.key = FileKey::Created(target);
            file.target = Target::Created;
            file.stamp = None;
            file.open_mtime = None;
            self.files.push(file);
        }
        self.conflicts = edits.conflicts;
        Ok(())
    }

    /// Add a resource operation from the tree or the server to this plan.
    pub fn push_op(&mut self, op: FsOp) -> Result<(), Conflict> {
        self.push_op_checked(op, false)
    }

    fn push_op_checked(&mut self, op: FsOp, restore: bool) -> Result<(), Conflict> {
        let (from, to) = match &op {
            FsOp::Rename { from, to } => (from.as_path(), Some(to.as_path())),
            FsOp::Create { path } => (path.as_path(), None),
            FsOp::Delete { path } => {
                return Err(Conflict::blocking(
                    path,
                    "Use the checked file deletion planner",
                ));
            }
        };
        let canonical = |path: &Path| {
            checked_path(&self.root, path).map_err(|reason| Conflict::blocking(path, reason))
        };
        let first = if restore {
            super::apply::check_restore_destination(&self.root, from)
                .map_err(|reason| Conflict::blocking(from, reason))?;
            from.to_owned()
        } else {
            canonical(from)?
        };
        let second = to.map(canonical).transpose()?;
        let dest = second.as_deref().unwrap_or(&first);
        if !restore {
            check_destination(&self.root, dest)
                .map_err(|reason| Conflict::blocking(dest, reason))?;
        }
        if let Some(to) = &second
            && (first == self.root || to.starts_with(&first))
        {
            return Err(Conflict::blocking(to, "Cannot move this item into itself"));
        }
        // Resource operations run after their document edits. Reject intersecting
        // resource operations whose intermediate names would change that order.
        for prior in &self.ops {
            let (a, b) = prior.paths();
            if [a, b.unwrap_or(a)].into_iter().any(|path| {
                related(path, &first) || second.as_ref().is_some_and(|to| related(path, to))
            }) {
                return Err(Conflict::blocking(
                    dest,
                    "File operations have overlapping paths",
                ));
            }
        }
        let op = if let Some(to) = second {
            if fs::symlink_metadata(from).is_ok_and(|metadata| metadata.is_symlink()) {
                return Err(Conflict::blocking(
                    from,
                    "Cannot rename a symbolic link through a refactoring",
                ));
            }
            let stamp = Stamp::at(&first).map_err(|reason| Conflict::blocking(&first, reason))?;
            self.rename_stamps.insert(first.clone(), stamp);
            FsOp::Rename { from: first, to }
        } else {
            FsOp::Create { path: first }
        };
        self.ops.push(op);
        Ok(())
    }

    pub fn has_blocking_conflict(&self) -> bool {
        self.conflicts.iter().any(|conflict| conflict.blocking)
    }

    /// Refresh document versions and file fingerprints for the same source text.
    /// A different snapshot needs fresh edits from the initiating refactoring.
    pub(crate) fn refresh_snapshots(mut self, sources: &Sources) -> Result<Self, Conflict> {
        for file in &mut self.files {
            let path = file.key.path();
            if matches!(file.target, Target::Created) {
                continue;
            }
            let checked =
                checked_path(&self.root, path).map_err(|error| Conflict::blocking(path, error))?;
            if checked != path {
                return Err(Conflict::blocking(path, "The source path changed"));
            }
            check_version(sources, path, None).map_err(|error| Conflict::blocking(path, error))?;
            let mut snapshot = load(path, false, sources, MAX_BYTES)
                .map_err(|error| Conflict::blocking(path, error))?;
            if snapshot.before.serialize() != file.before.serialize() {
                return Err(Conflict::blocking(
                    path,
                    "Run the refactoring again to get fresh edits",
                ));
            }
            snapshot.changes = std::mem::take(&mut file.changes);
            snapshot.annotation = file.annotation.take();
            snapshot.annotations = std::mem::take(&mut file.annotations);
            *file = snapshot;
        }
        Ok(self)
    }
}

pub(super) fn related(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub(super) fn vacant(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Destination already exists",
        )),
    }
}

/// Canonicalize an existing path, or its parent before creating a new leaf.
pub(super) fn checked_path(root: &Path, path: &Path) -> io::Result<PathBuf> {
    fn canonical_candidate(path: &Path) -> io::Result<PathBuf> {
        match path.canonicalize() {
            Ok(path) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // A dangling symlink is an existing item, not a new leaf.
                if fs::symlink_metadata(path).is_ok() {
                    return Err(error);
                }
            }
            Err(error) => return Err(error),
        }
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("Missing parent directory"))?;
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("Missing file name"))?;
        match parent.canonicalize() {
            Ok(parent) => Ok(parent.join(name)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Ok(canonical_candidate(parent)?.join(name))
            }
            Err(error) => Err(error),
        }
    }
    let candidate = canonical_candidate(path)?;
    if candidate == root || !candidate.starts_with(root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Path is outside the project root",
        ));
    }
    Ok(candidate)
}

/// Decode file URIs even when their leaf doesn't exist yet. Reject escaped
/// separators and dot components so they cannot change filesystem traversal.
fn uri_path(uri: &str) -> Result<PathBuf, PlanError> {
    let invalid = || PlanError::InvalidUri(uri.to_owned());
    let raw = uri.strip_prefix("file://").ok_or_else(invalid)?;
    let raw = raw
        .strip_prefix("localhost/")
        .map_or_else(|| raw.strip_prefix('/'), Some)
        .ok_or_else(invalid)?;
    let mut path = PathBuf::from("/");
    for segment in raw.split('/') {
        if segment.is_empty() {
            continue;
        }
        let mut bytes = segment.bytes();
        let mut name = Vec::new();
        while let Some(byte) = bytes.next() {
            let decoded = if byte == b'%' {
                let hex = |byte: u8| (byte as char).to_digit(16).map(|digit| digit as u8);
                let high = bytes.next().and_then(hex).ok_or_else(invalid)?;
                let low = bytes.next().and_then(hex).ok_or_else(invalid)?;
                high * 16 + low
            } else if matches!(byte, b'?' | b'#') {
                return Err(invalid());
            } else {
                byte
            };
            if matches!(decoded, 0 | b'/') {
                return Err(invalid());
            }
            name.push(decoded);
        }
        if name == b"." || name == b".." {
            return Err(invalid());
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            path.push(std::ffi::OsStr::from_bytes(&name));
        }
        #[cfg(not(unix))]
        path.push(std::str::from_utf8(&name).map_err(|_| invalid())?);
    }
    Ok(path)
}

pub fn resolve(
    edit: &WorkspaceEdit,
    encoding: Encoding,
    sources: &Sources,
    root: &Path,
) -> Result<EditPlan, PlanError> {
    resolve_with_source(edit, encoding, sources, root, EditSource::Inline)
}

/// Resolve a delivered edit against the snapshot used by its producer.
pub fn resolve_with_source(
    edit: &WorkspaceEdit,
    encoding: Encoding,
    sources: &Sources,
    root: &Path,
    source: EditSource,
) -> Result<EditPlan, PlanError> {
    let mut plan = EditPlan::empty("Refactor", source, root)?;
    let mut slots = HashMap::new();
    let mut resolved: Vec<Composition> = Vec::new();
    let mut blocked = HashSet::new();
    let (mut count, mut bytes) = (edit.operations.len(), 0usize);
    let mut confirmations = HashSet::new();
    for op in &edit.operations {
        check_budget(count, bytes)?;
        let (op, resource_annotation) = match op {
            Operation::AnnotatedResource {
                operation,
                annotation_id,
            } => (operation.as_ref(), Some(annotation_id)),
            op => (op, None),
        };
        let previous_ops = plan.ops.len();
        match op {
            Operation::AnnotatedResource { .. } => {
                return Err(PlanError::InvalidResourceAnnotation);
            }
            Operation::Delete { uri } => {
                plan.conflicts.push(Conflict::blocking(
                    &uri_path(uri)?,
                    "Delete operations are unsupported",
                ));
            }
            Operation::Rename {
                old_uri,
                new_uri,
                overwrite,
                ignore_if_exists,
            } => {
                let op = FsOp::Rename {
                    from: uri_path(old_uri)?,
                    to: uri_path(new_uri)?,
                };
                plan_resource(&mut plan, op, *ignore_if_exists && !*overwrite);
            }
            Operation::Create {
                uri,
                overwrite,
                ignore_if_exists,
            } => {
                let op = FsOp::Create {
                    path: uri_path(uri)?,
                };
                plan_resource(&mut plan, op, *ignore_if_exists && !*overwrite);
            }
            Operation::Edit {
                uri,
                version,
                edits,
            } => {
                if resource_annotation.is_some() {
                    return Err(PlanError::InvalidResourceAnnotation);
                }
                count = count.saturating_add(edits.len());
                bytes = edits
                    .iter()
                    .fold(bytes, |size, edit| size.saturating_add(edit.new_text.len()));
                check_budget(count, bytes)?;
                let raw = uri_path(uri)?;
                let path = match checked_path(&plan.root, &raw) {
                    Ok(path) => path,
                    Err(reason) => {
                        plan.conflicts.push(Conflict::blocking(&raw, reason));
                        continue;
                    }
                };
                let mut original = path.clone();
                let mut created = false;
                for op in plan.ops.iter().rev() {
                    match op {
                        FsOp::Rename { from, to } => {
                            if let Some(previous) =
                                crate::state::file_ops::renamed_path(&original, to, from)
                            {
                                original = previous;
                            } else if original.starts_with(from) {
                                plan.conflicts.push(Conflict::blocking(
                                    &path,
                                    "The edit targets the old name of a renamed file",
                                ));
                                blocked.insert(original.clone());
                            }
                        }
                        FsOp::Create { path } => created |= *path == original,
                        FsOp::Delete { .. } => unreachable!("LSP deletes are blocked"),
                    }
                }
                if blocked.contains(&original) {
                    continue;
                }
                check_version(sources, &original, *version)?;
                let slot = match slots.entry(original.clone()) {
                    std::collections::hash_map::Entry::Occupied(slot) => *slot.get(),
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        match load(&original, created, sources, MAX_BYTES - bytes) {
                            Ok(file) => {
                                bytes += file.snapshot_bytes();
                                slot.insert(resolved.len());
                                resolved.push(Composition::new(file));
                                resolved.len() - 1
                            }
                            Err(reason) => {
                                plan.conflicts.push(Conflict::blocking(&original, reason));
                                blocked.insert(original);
                                continue;
                            }
                        }
                    }
                };
                let composer = &mut resolved[slot];
                // Language servers read unopened files without the UTF-8
                // signature. Keep it in the buffer and on disk, but exclude
                // it from the server's first-line coordinate space.
                let bom = composer.bom_width(encoding);
                let with_bom = |mut point: tempest_lsp::sync::Position| {
                    if point.line == 0 {
                        point.character = point.character.saturating_add(bom);
                    }
                    point
                };
                let disk = matches!(composer.file.target, Target::Disk { .. });
                let buffer = composer.current()?;
                let edit_end = |point| {
                    let mut point = with_bom(point);
                    if source == EditSource::TsserverRequest
                        && point.line.checked_add(2) == Some(buffer.line_count())
                        && buffer.line_to_byte(point.line + 1) == buffer.len_bytes()
                        && let Some(line) = buffer.line(point.line)
                    {
                        // The pinned server can report EOF after the final newline
                        // as an offset on the preceding line.
                        let cr = usize::from(
                            disk && buffer.line_ending() == tempest_text::LineEnding::Crlf,
                        );
                        let after_newline = cr
                            + line
                                .chunks()
                                .map(|chunk| chunk.encode_utf16().count())
                                .sum::<usize>();
                        if point.character == after_newline {
                            point.line += 1;
                            point.character = 0;
                        }
                    }
                    point
                };
                let offsets = workspace_edit_offsets(
                    buffer,
                    encoding,
                    edits.iter().map(|edit| tempest_lsp::sync::Range {
                        start: with_bom(edit.range.start),
                        end: edit_end(edit.range.end),
                    }),
                )
                .ok_or_else(|| PlanError::InvalidRange(original.clone()))?;
                let mut annotated = Vec::with_capacity(offsets.len());
                for (range, text_edit) in offsets.into_iter().zip(edits) {
                    let change = Change::new(range, &text_edit.new_text);
                    let annotation = text_edit
                        .annotation
                        .as_ref()
                        .and_then(|id| edit.annotations.get(id).map(|annotation| (id, annotation)));
                    if let Some((id, annotation)) = annotation
                        && annotation.needs_confirmation
                        && confirmations.insert((original.clone(), id))
                    {
                        plan.conflicts.push(Conflict {
                            blocking: false,
                            path: original.clone(),
                            reason: annotation
                                .description
                                .clone()
                                .unwrap_or_else(|| annotation.label.clone()),
                        });
                    }
                    annotated.push((
                        change,
                        annotation.map(|(_, annotation)| annotation.label.clone()),
                    ));
                }
                composer.add(annotated)?;
            }
        }
        if let Some(id) = resource_annotation
            && let Some(op) = plan.ops.get(previous_ops)
        {
            let path = match op {
                FsOp::Rename { to, .. } => to,
                FsOp::Create { path } | FsOp::Delete { path } => path,
            };
            match edit.annotations.get(id) {
                Some(annotation) if annotation.needs_confirmation => {
                    let confirmation = Conflict {
                        blocking: false,
                        path: path.to_owned(),
                        reason: annotation
                            .description
                            .clone()
                            .unwrap_or_else(|| annotation.label.clone()),
                    };
                    plan.conflicts.push(confirmation.clone());
                    plan.resource_confirmations.push(confirmation);
                }
                Some(_) => (),
                None => plan.conflicts.push(Conflict::blocking(
                    path,
                    "Missing resource change annotation",
                )),
            }
        }
    }
    plan.files = resolved
        .into_iter()
        .map(|item| item.file)
        .filter(|file| !file.changes.is_empty())
        .collect();
    Ok(plan)
}

fn plan_resource(plan: &mut EditPlan, op: FsOp, ignore_exists: bool) {
    let destination = match &op {
        FsOp::Rename { to, .. } => to,
        FsOp::Create { path } => path,
        FsOp::Delete { .. } => unreachable!("LSP deletes are blocked"),
    };
    if ignore_exists
        && checked_path(&plan.root, destination)
            .is_ok_and(|path| fs::symlink_metadata(path).is_ok())
    {
        return;
    }
    if let Err(conflict) = plan.push_op(op) {
        plan.conflicts.push(conflict);
    }
}

fn check_version(sources: &Sources, path: &Path, expected: Option<i32>) -> Result<(), PlanError> {
    let open = sources.open.get(path);
    if sources.stale.contains(path)
        || open.is_some_and(|source| source.pending)
        || expected.is_some_and(|expected| {
            open.is_none_or(|source| source.protocol != Some((source.version, expected)))
        })
    {
        return Err(PlanError::Stale(path.to_owned()));
    }
    Ok(())
}

/// Byte-coordinate edits (e.g. from ESLint) target the same snapshot and use
/// the same validation and conflict rules as protocol edits.
pub fn resolve_bytes(
    key: &DocumentKey,
    version: Option<u64>,
    changes: Vec<Change>,
    sources: &Sources,
    root: &Path,
) -> Result<EditPlan, PlanError> {
    let mut plan = EditPlan::empty("Refactor", EditSource::Inline, root)?;
    let path = key.path();
    let bytes = changes.iter().fold(0usize, |size, change| {
        size.saturating_add(change.text().len())
    });
    check_budget(changes.len(), bytes)?;
    check_version(sources, path, None)?;
    if version.is_some_and(|version| {
        sources
            .open
            .get(path)
            .is_none_or(|open| open.version != version)
    }) {
        return Err(PlanError::Stale(path.to_owned()));
    }
    match checked_path(&plan.root, path)
        .and_then(|checked| load(&checked, false, sources, MAX_BYTES - bytes))
    {
        Ok(file) => {
            if changes.iter().any(|change| {
                change.range.start > change.range.end
                    || !grapheme_boundary(&file.before, change.range.start)
                    || !grapheme_boundary(&file.before, change.range.end)
            }) {
                return Err(PlanError::InvalidRange(path.to_owned()));
            }
            let mut composer = Composition::new(file);
            composer.add(changes.into_iter().map(|change| (change, None)).collect())?;
            if !composer.file.changes.is_empty() {
                plan.files.push(composer.file);
            }
        }
        Err(reason) => plan.conflicts.push(Conflict::blocking(path, reason)),
    }
    Ok(plan)
}

fn check_budget(count: usize, bytes: usize) -> Result<(), PlanError> {
    if count > MAX_EDITS || bytes > MAX_BYTES {
        return Err(PlanError::Limit);
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    pub(super) static FILE_RESOLVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn load(path: &Path, created: bool, sources: &Sources, remaining: usize) -> io::Result<FilePlan> {
    #[cfg(test)]
    FILE_RESOLVES.with(|count| count.set(count.get() + 1));
    if sources.merging.contains(path) {
        return Err(io::Error::other("File is open in a merge resolution tab"));
    }
    let mut stamp = None;
    let mut open_mtime = None;
    let (key, target, before) = if created {
        (
            FileKey::Created(path.to_owned()),
            Target::Created,
            Buffer::default(),
        )
    } else if let Some(open) = sources.open.get(path) {
        if let Some(reason) = &open.read_only {
            return Err(io::Error::other(reason.clone()));
        }
        let buffer = open
            .buffer
            .as_ref()
            .ok_or_else(|| io::Error::other("File is still loading"))?
            .snapshot();
        if open.clean {
            let disk = Stamp::at_canonical(path)?.require_writable()?;
            if Some(disk.modified()) != open.mtime {
                return Err(io::Error::other("Open file changed on disk"));
            }
            if disk.len() > remaining as u64 {
                return Err(io::Error::other("Workspace edit exceeds the byte limit"));
            }
            let bytes = read_bytes(path, disk.len())?;
            existing_at(path, &disk)?;
            if !line_endings_round_trip(&buffer, &bytes) {
                return Err(io::Error::other(
                    "The open buffer cannot reproduce the exact bytes on disk",
                ));
            }
            open_mtime = open.mtime;
            stamp = Some(disk);
        }
        (
            FileKey::Existing(open.key.clone()),
            Target::Open {
                id: open.id,
                version: open.version,
            },
            buffer,
        )
    } else {
        let before_load = Stamp::at_canonical(path)?.require_writable()?;
        let max_file_bytes = FILE_THRESHOLDS.max_file_bytes;
        let limit = if before_load.len() > max_file_bytes {
            max_file_bytes
        } else {
            max_file_bytes.min(remaining as u64)
        };
        let opened = open_file_with_limit(path, limit).map_err(io::Error::other)?;
        if opened.disk.key().path() != path || opened.disk.known_mtime() != before_load.modified() {
            return Err(io::Error::other("File changed while resolving"));
        }
        if let Some(reason) = opened.disk.read_only_reason() {
            return Err(io::Error::other(reason.to_owned()));
        }
        if Stamp::at_canonical(path)? != before_load {
            return Err(io::Error::other("File changed while resolving"));
        }
        let serialized = opened.buffer.serialize();
        // Buffer only removes CRs before LF, then writes every LF with the
        // first newline's style. In either style, mixed endings change the
        // byte count in one direction. Lone CRs survive and need their own check.
        if serialized.len() as u64 != opened.size_bytes || has_lone_cr(serialized.as_bytes()) {
            return Err(io::Error::other(
                "Mixed or lone-CR line endings. Save with consistent line endings before refactoring",
            ));
        }
        stamp = Some(before_load);
        (
            FileKey::Existing(opened.disk.key().clone()),
            Target::Disk {
                state: Arc::new(opened.disk),
                buffer: opened.buffer.snapshot(),
            },
            opened.buffer,
        )
    };
    if before.len_bytes() > remaining {
        return Err(io::Error::other("Workspace edit exceeds the byte limit"));
    }
    Ok(FilePlan {
        key,
        target,
        before,
        history_revision: None,
        stamp,
        open_mtime,
        changes: Vec::new(),
        annotation: None,
        annotations: Vec::new(),
    })
}

impl FilePlan {
    fn snapshot_bytes(&self) -> usize {
        if let Target::Disk { .. } = self.target {
            return self.stamp.as_ref().unwrap().len() as usize;
        }
        self.before.len_bytes()
    }
}

/// A lone CR can survive Buffer serialization and still be an LSP line break.
pub fn line_endings_round_trip(buffer: &Buffer, bytes: &[u8]) -> bool {
    !has_lone_cr(bytes) && buffer.serialize().as_bytes() == bytes
}

fn has_lone_cr(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .enumerate()
        .any(|(i, byte)| *byte == b'\r' && bytes.get(i + 1) != Some(&b'\n'))
}

struct Composition {
    file: FilePlan,
    current: Buffer,
    pending: Vec<Change>,
}
impl Composition {
    fn new(file: FilePlan) -> Self {
        let current = file.before.snapshot();
        Self {
            file,
            current,
            pending: Vec::new(),
        }
    }

    fn current(&mut self) -> Result<&Buffer, PlanError> {
        // A subsequent protocol batch alone needs an intermediate buffer.
        if !self.pending.is_empty() {
            apply_to_buffer(&mut self.current, std::mem::take(&mut self.pending))
                .map_err(|_| PlanError::InvalidRange(self.file.key.path().to_owned()))?;
        }
        Ok(&self.current)
    }

    fn bom_width(&self, encoding: Encoding) -> usize {
        if matches!(self.file.target, Target::Disk { .. })
            && self
                .file
                .before
                .slice(0..3)
                .is_ok_and(|text| text.chunks().any(|chunk| chunk == "\u{feff}"))
        {
            match encoding {
                Encoding::Utf8 => 3,
                Encoding::Utf16 => 1,
            }
        } else {
            0
        }
    }

    fn add(&mut self, mut next: Vec<(Change, Option<String>)>) -> Result<(), PlanError> {
        let path = self.file.key.path();
        next.retain(|(change, _)| !change.range.is_empty() || !change.text().is_empty());
        // Keep the server's order within a position: inserts may precede
        // one replacement at that position in a single batch.
        next.sort_by_key(|(change, _)| change.range.start);
        if next.windows(2).any(batch_overlap) {
            return Err(PlanError::Overlap(path.to_owned()));
        }
        if next.is_empty() {
            return Ok(());
        }

        // Map the next snapshot's ranges back through untouched gaps in the
        // original. A change touching previously edited text is ambiguous
        // when the preview excludes either change.
        self.pending = next.iter().map(|(change, _)| change.clone()).collect();
        let mut previous = self.file.changes.iter().peekable();
        let (mut original, mut current) = (0, 0);
        for (change, _) in &mut next {
            while let Some(prior) = previous.peek() {
                let start = current + (prior.range.start - original);
                let edited = start..start + prior.text().len();
                if edits_conflict(&change.range, &edited) {
                    return Err(PlanError::Overlap(path.to_owned()));
                }
                if change.range.end <= start {
                    break;
                }
                original = prior.range.end;
                current = edited.end;
                previous.next();
            }
            change.range = map_gap(&change.range, original, current);
        }

        let mut prior = std::mem::take(&mut self.file.changes)
            .into_iter()
            .zip(std::mem::take(&mut self.file.annotations))
            .peekable();
        let mut combined = Vec::with_capacity(prior.len() + next.len());
        for item in next {
            while prior
                .peek()
                .is_some_and(|(change, _)| change.range.start <= item.0.range.start)
            {
                combined.push(prior.next().unwrap());
            }
            combined.push(item);
        }
        combined.extend(prior);
        if combined.windows(2).any(batch_overlap) {
            return Err(PlanError::Overlap(path.to_owned()));
        }
        (self.file.changes, self.file.annotations) = combined.into_iter().unzip();
        self.file.annotation = self.file.annotations.iter().find_map(Clone::clone);
        Ok(())
    }
}

fn batch_overlap(pair: &[(Change, Option<String>)]) -> bool {
    let left = &pair[0].0.range;
    let right = &pair[1].0.range;
    !(left.is_empty() && left.start == right.start) && edits_conflict(left, right)
}

fn map_gap(range: &Range<usize>, original: usize, current: usize) -> Range<usize> {
    (original + (range.start - current))..(original + (range.end - current))
}

pub(super) fn apply_to_buffer(
    buffer: &mut Buffer,
    changes: Vec<Change>,
) -> Result<(), tempest_text::TransactionError> {
    let mut selections = SelectionSet::default();
    Transaction::new(changes, selections.clone(), selections.clone())
        .apply(buffer, &mut selections)?;
    Ok(())
}

impl EditPlan {
    pub(crate) fn synthetic_for_measurement(root: &Path) -> Self {
        use crate::state::measurement::RefactorReadings;

        let edits_per_file = RefactorReadings::PREVIEW_EDITS / RefactorReadings::PREVIEW_FILES;
        let source = "const original = calculate();\n";
        let before = Buffer::new(&source.repeat(edits_per_file));
        let changes = before
            .to_string()
            .match_indices("original")
            .map(|(start, name)| Change::new(start..start + name.len(), "renamed"))
            .collect::<Vec<_>>();
        let files = (0..RefactorReadings::PREVIEW_FILES)
            .map(|file| FilePlan {
                key: FileKey::Created(root.join(format!("measure-refactor/file-{file:03}.ts"))),
                target: Target::Created,
                before: before.snapshot(),
                history_revision: None,
                changes: changes.clone(),
                annotations: vec![None; changes.len()],
                annotation: None,
                stamp: None,
                open_mtime: None,
            })
            .collect();
        Self {
            label: "Rename original to renamed".into(),
            source: EditSource::Inline,
            files,
            ops: Vec::new(),
            // These snapshots exist only for display. The normal apply guard
            // must refuse the plan even if it is taken out of the preview.
            conflicts: vec![Conflict::blocking(root, "Synthetic measurement snapshots")],
            root: root.to_owned(),
            rename_stamps: HashMap::new(),
            tree_copy: None,
            resource_confirmations: Vec::new(),
            restore_bytes: HashMap::new(),
            deletions: HashMap::new(),
        }
    }
}

/// Read each target once and compute edits against the buffer the coordinator
/// stamps. All edits returned for a file use coordinates in that same buffer.
pub fn resolve_byte_files_with(
    paths: impl IntoIterator<Item = (PathBuf, Option<u64>)>,
    creates: Vec<(PathBuf, String)>,
    sources: &Sources,
    root: &Path,
    mut changes_for: impl FnMut(&Path, &Buffer) -> Result<Vec<Change>, PlanError>,
) -> Result<EditPlan, PlanError> {
    let mut plan = EditPlan::empty("Refactor", EditSource::Inline, root)?;
    let mut seen = HashSet::new();
    let (mut count, mut bytes) = (creates.len(), 0usize);
    for (path, version) in paths {
        let checked = match checked_path(&plan.root, &path) {
            Ok(path) => path,
            Err(error) => {
                plan.conflicts.push(Conflict::blocking(&path, error));
                continue;
            }
        };
        check_version(sources, &checked, None)?;
        if version.is_some_and(|version| {
            sources
                .open
                .get(&checked)
                .is_none_or(|open| open.version != version)
        }) {
            return Err(PlanError::Stale(checked));
        }
        if !seen.insert(checked.clone()) {
            continue;
        }
        let file = match load(&checked, false, sources, MAX_BYTES - bytes) {
            Ok(file) => file,
            Err(error) => {
                plan.conflicts.push(Conflict::blocking(&checked, error));
                continue;
            }
        };
        bytes = bytes.saturating_add(file.snapshot_bytes());
        check_budget(count, bytes)?;
        let changes = changes_for(&checked, &file.before)?;
        push_byte_file(&mut plan, file, changes, &mut count, &mut bytes)?;
    }
    for (path, content) in creates {
        let operation = FsOp::Create { path };
        if let Err(conflict) = plan.push_op(operation) {
            plan.conflicts.push(conflict);
            continue;
        }
        let (path, _) = plan.ops.last().unwrap().paths();
        if seen.contains(path) {
            plan.conflicts
                .push(Conflict::blocking(path, "File is also an edit target"));
            plan.ops.pop();
            continue;
        }
        let file = match load(path, true, sources, MAX_BYTES - bytes) {
            Ok(file) => file,
            Err(error) => {
                plan.conflicts.push(Conflict::blocking(path, error));
                plan.ops.pop();
                continue;
            }
        };
        let changes = if content.is_empty() {
            Vec::new()
        } else {
            vec![Change::new(0..0, content)]
        };
        push_byte_file(&mut plan, file, changes, &mut count, &mut bytes)?;
    }
    Ok(plan)
}

fn push_byte_file(
    plan: &mut EditPlan,
    file: FilePlan,
    changes: Vec<Change>,
    count: &mut usize,
    bytes: &mut usize,
) -> Result<(), PlanError> {
    *count = count.saturating_add(changes.len());
    for change in &changes {
        *bytes = bytes.saturating_add(change.text().len());
    }
    check_budget(*count, *bytes)?;
    if changes.iter().any(|change| {
        change.range.start > change.range.end
            || !grapheme_boundary(&file.before, change.range.start)
            || !grapheme_boundary(&file.before, change.range.end)
    }) {
        return Err(PlanError::InvalidRange(file.key.path().to_owned()));
    }
    let mut composer = Composition::new(file);
    composer.add(changes.into_iter().map(|change| (change, None)).collect())?;
    if !composer.file.changes.is_empty() {
        plan.files.push(composer.file);
    }
    Ok(())
}

impl Sources {
    pub(crate) fn open_version(&self, path: &Path) -> Option<u64> {
        self.open.get(path).map(|source| source.version)
    }

    pub(crate) fn is_open(&self, path: &Path) -> bool {
        self.open.contains_key(path)
    }
}

impl Sources {
    pub(crate) fn check_protocol_version(
        &self,
        path: &Path,
        version: Option<i32>,
    ) -> Result<(), PlanError> {
        check_version(self, path, version)
    }
}

pub(crate) struct DeleteBaseline {
    path: PathBuf,
    stamp: Stamp,
}

#[derive(Clone, Debug)]
pub(super) struct Deletion {
    pub stamp: Stamp,
    pub bytes: Arc<[u8]>,
    pub permissions: fs::Permissions,
}

impl DeleteBaseline {
    pub(crate) fn capture(root: &Path, path: &Path) -> Result<Self, Conflict> {
        let reject = |reason: io::Error| Conflict::blocking(path, reason);
        let target =
            crate::state::file_ops::checked_project_item(Some(root), path).map_err(reject)?;
        let stamp = Stamp::at(&target).map_err(reject)?;
        Ok(Self {
            path: target,
            stamp,
        })
    }
}

impl EditPlan {
    /// Plan a Tempest-initiated file deletion against the current disk and tab snapshots.
    pub fn push_delete(&mut self, path: &Path, sources: &Sources) -> Result<(), Conflict> {
        self.push_delete_from(DeleteBaseline::capture(&self.root, path)?, sources)
    }

    pub(crate) fn push_delete_from(
        &mut self,
        baseline: DeleteBaseline,
        sources: &Sources,
    ) -> Result<(), Conflict> {
        let DeleteBaseline {
            path: target,
            stamp,
        } = baseline;
        let path = target.as_path();
        let reject = |reason: io::Error| Conflict::blocking(path, reason);
        if !path.starts_with(&self.root) {
            return Err(Conflict::blocking(
                path,
                "The item is outside the project folder",
            ));
        }
        existing_at(path, &stamp).map_err(reject)?;
        let metadata = fs::symlink_metadata(&target).map_err(reject)?;
        if !metadata.is_file() {
            return Err(Conflict::blocking(
                path,
                "Expected a regular file to delete",
            ));
        }
        if sources.open.get(&target).is_some_and(|open| !open.clean)
            || sources.merging.contains(&target)
        {
            return Err(Conflict::blocking(path, "The file has unsaved changes"));
        }
        if self.files.iter().any(|file| file.key.path() == target)
            || self.ops.iter().any(|op| {
                let (from, to) = op.paths();
                related(from, &target) || to.is_some_and(|to| related(to, &target))
            })
        {
            return Err(Conflict::blocking(
                path,
                "File operations have overlapping paths",
            ));
        }
        let remaining = self.deletions.values().fold(MAX_BYTES, |left, deletion| {
            left.saturating_sub(deletion.bytes.len())
        });
        let bytes = read_bytes(&target, remaining as u64).map_err(reject)?;
        existing_at(&target, &stamp).map_err(reject)?;
        self.deletions.insert(
            target.clone(),
            Deletion {
                stamp,
                bytes: bytes.into(),
                permissions: metadata.permissions(),
            },
        );
        self.ops.push(FsOp::Delete { path: target });
        Ok(())
    }
}

impl Sources {
    pub(crate) fn open_buffer(&self, path: &Path, version: u64) -> Option<&Buffer> {
        self.open
            .get(path)
            .filter(|source| source.version == version)?
            .buffer
            .as_ref()
    }
}
