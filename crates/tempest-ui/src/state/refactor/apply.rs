use super::{
    history::{
        DeletedItem, Direction, Entry, FileRecord, OpenRecord, ReplayMode, ReplayReport,
        ResourceRecord, WorkspaceHistory,
    },
    plan::{
        Conflict, EditPlan, FilePlan, FsOp, Target, TreeCopy, apply_to_buffer, checked_path,
        line_endings_round_trip, vacant,
    },
};
use crate::state::{
    documents::{DocumentId, Documents},
    file_ops,
    file_policy::FILE_THRESHOLDS,
};
use std::{
    collections::BTreeMap,
    fmt, fs,
    hash::{BuildHasher, Hasher, RandomState},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};
use tempest_project::{FileState, SaveError, atomic, open_file_with_limit};
use tempest_text::{Buffer, Change, EditKind, SelectionSet, Transaction};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    modified: SystemTime,
    len: u64,
    directory: bool,
    read_only: bool,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}
impl Stamp {
    pub(super) fn at(path: &Path) -> io::Result<Self> {
        // Also detects a formerly canonical parent replaced by a symlink.
        if path.canonicalize()? != path {
            return Err(io::Error::other("File path changed on disk"));
        }
        Self::at_canonical(path)
    }

    /// Resolve already checked the canonical path. Its bounded loader also
    /// returns the key it opened, so it can compare both observations.
    pub(super) fn at_canonical(path: &Path) -> io::Result<Self> {
        let item = fs::symlink_metadata(path)?;
        if !item.is_file() && !item.is_dir() {
            return Err(io::Error::other("Expected a regular file or directory"));
        }
        #[cfg(unix)]
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        Ok(Self {
            modified: item.modified()?,
            len: item.len(),
            directory: item.is_dir(),
            #[cfg(unix)]
            read_only: item.permissions().mode() & 0o222 == 0,
            #[cfg(not(unix))]
            read_only: item.permissions().readonly(),
            #[cfg(unix)]
            dev: item.dev(),
            #[cfg(unix)]
            ino: item.ino(),
        })
    }

    pub(super) fn writable(path: &Path) -> io::Result<Self> {
        Self::at(path)?.require_writable()
    }

    pub(super) fn require_writable(self) -> io::Result<Self> {
        if self.read_only || self.directory {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "File is read-only or is a directory",
            ));
        }
        Ok(self)
    }

    pub(super) fn modified(&self) -> SystemTime {
        self.modified
    }

    pub(super) fn len(&self) -> u64 {
        self.len
    }

    pub(super) fn same_item(&self, other: &Self) -> bool {
        #[cfg(unix)]
        {
            self.dev == other.dev && self.ino == other.ino
        }
        #[cfg(not(unix))]
        {
            self == other
        }
    }

    pub(super) fn matches_after_child_writes(&self, other: &Self) -> bool {
        if self.directory {
            other.directory && self.same_item(other)
        } else {
            self == other
        }
    }
}

pub(super) fn existing_at(path: &Path, expected: &Stamp) -> io::Result<()> {
    if Stamp::at(path)? != *expected {
        return Err(io::Error::other(SaveError::Conflict));
    }
    Ok(())
}

pub(super) fn read_bytes(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other("File exceeds the refactor byte limit"));
    }
    Ok(bytes)
}

pub(super) fn matches_bytes(path: &Path, expected: &[u8]) -> io::Result<Stamp> {
    let stamp = Stamp::writable(path)?;
    if read_bytes(path, expected.len() as u64)? != expected {
        return Err(io::Error::other(SaveError::Conflict));
    }
    existing_at(path, &stamp)?;
    Ok(stamp)
}

pub(crate) fn write_agent_file(
    root: &Path,
    path: &Path,
    before: Option<&str>,
    text: &str,
) -> io::Result<atomic::WriteOutcome> {
    static WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _write = WRITES
        .lock()
        .map_err(|_| io::Error::other("Agent file writer is unavailable."))?;
    if tempest_agent::confine(root, path).ok().as_deref() != Some(path) {
        return Err(io::Error::other(
            "The file path changed or is outside this project.",
        ));
    }
    match before {
        Some(before) => {
            let bytes = before.as_bytes();
            let original = matches_bytes(path, bytes)?;
            atomic::write_checked_outcome(path, text.as_bytes(), || {
                if matches_bytes(path, bytes)? != original {
                    return Err(io::Error::other(SaveError::Conflict));
                }
                Ok(())
            })
        }
        None => write_new(root, path, text.as_bytes(), None).map(|_| atomic::WriteOutcome::Synced),
    }
}

/// A write can fail while syncing its parent after the atomic replacement.
pub(super) fn write_bytes(
    path: &Path,
    stamp: &mut Stamp,
    before: &[u8],
    after: &[u8],
) -> io::Result<()> {
    existing_at(path, stamp)?;
    let result = atomic::write(path, after);
    if result.is_ok() {
        *stamp = Stamp::writable(path)?;
    } else if let Ok(published) = matches_bytes(path, after)
        && published != *stamp
        && before != after
    {
        *stamp = published;
    }
    result
}

pub(super) fn write_new(
    root: &Path,
    path: &Path,
    bytes: &[u8],
    permissions: Option<&fs::Permissions>,
) -> io::Result<Stamp> {
    check_destination(root, path)?;
    let stage = create_stage(path.parent().unwrap())?;
    let staged = stage.join("file");
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)?;
        file.write_all(bytes)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions.clone())?;
        }
        file.sync_all()?;
        let stamp = Stamp::at(&staged)?;
        check_destination(root, path)?;
        file_ops::exclusive_rename(&staged, path)?;
        Ok(stamp)
    })();
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    let _ = fs::remove_dir(stage);
    result
}

fn create_stage(parent: &Path) -> io::Result<PathBuf> {
    static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    loop {
        let sequence = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let stage = parent.join(format!(
            ".tempest-refactor-{}-{sequence}",
            std::process::id()
        ));
        match builder.create(&stage) {
            Ok(()) => return Ok(stage),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

pub(super) fn check_destination(root: &Path, path: &Path) -> io::Result<()> {
    if checked_path(root, path)? != path || path.parent().is_none_or(|parent| !parent.is_dir()) {
        return Err(io::Error::other("Destination parent changed or is missing"));
    }
    vacant(path)
}

pub(super) fn check_restore_destination(root: &Path, path: &Path) -> io::Result<()> {
    if !path.strip_prefix(root).is_ok_and(|relative| {
        !relative.as_os_str().is_empty()
            && relative
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
    }) || !fs::symlink_metadata(root)?.is_dir()
        || checked_path(root, path)? != path
    {
        return Err(io::Error::other("The restore path changed"));
    }
    vacant(path)
}

fn create_restore_parents(
    root: &Path,
    path: &Path,
    created: &mut Vec<(PathBuf, Stamp)>,
) -> io::Result<()> {
    check_restore_destination(root, path)?;
    let mut parent = root.to_owned();
    let relative = path.parent().unwrap().strip_prefix(root).unwrap();
    for component in relative.components() {
        parent.push(component);
        if checked_path(root, &parent)? != parent {
            return Err(io::Error::other("The restore parent changed"));
        }
        match fs::symlink_metadata(&parent) {
            Ok(metadata) if metadata.is_dir() => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&parent)?;
                created.push((parent.clone(), Stamp::at(&parent)?));
            }
            _ => {
                return Err(io::Error::other(
                    "The restore parent is not a project directory",
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn check_rename_destination(root: &Path, from: &Path, to: &Path) -> io::Result<()> {
    let result = check_destination(root, to);
    if result.is_ok() || from == to || from.parent() != to.parent() {
        return result;
    }
    // A case-only spelling can resolve to the original item on APFS.
    let parent = from
        .parent()
        .ok_or_else(|| io::Error::other("Missing parent"))?;
    if !file_ops::case_insensitive(parent) || checked_path(root, to)? != from {
        return result;
    }
    let entries = tempest_project::list_dir(parent).map_err(io::Error::other)?;
    let name = to.file_name().and_then(|name| name.to_str()).unwrap_or("");
    file_ops::validate_name(name, from.file_name(), &entries, true).map_err(io::Error::other)?;
    Ok(())
}

#[derive(Debug)]
pub struct ApplyError {
    pub conflicts: Vec<Conflict>,
}
impl ApplyError {
    pub(super) fn at(path: &Path, reason: impl ToString) -> Self {
        Self {
            conflicts: vec![Conflict::blocking(path, reason)],
        }
    }
}
impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, conflict) in self.conflicts.iter().enumerate() {
            if index > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{}: {}", conflict.path.display(), conflict.reason)?;
        }
        Ok(())
    }
}
impl std::error::Error for ApplyError {}

pub(crate) struct PublishedSave(pub(super) Stamp);
pub(crate) type SaveCompletion = (Option<PublishedSave>, Result<(), String>);

pub(crate) struct SaveWrite {
    result: Result<FileState, (FileState, SaveError)>,
    published: Option<PublishedSave>,
    durability_error: Option<SaveError>,
}

/// One cleanup-skipping, conflict-checked save. The UI can move the write to
/// its background executor and pass the result to Documents::complete_save.
#[derive(Clone, Debug)]
pub struct SaveRequest {
    pub id: DocumentId,
    pub history_version: u64,
    pub(super) path: PathBuf,
    pub(super) expected: Stamp,
    pub(super) before: Arc<[u8]>,
}
impl SaveRequest {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(
        &self,
        disk: FileState,
        buffer: &Buffer,
    ) -> Result<FileState, (FileState, SaveError)> {
        let mut disk = disk;
        if disk.key().path() != self.path
            || matches_bytes(&self.path, &self.before).ok().as_ref() != Some(&self.expected)
        {
            return Err((disk, SaveError::Conflict));
        }
        match disk.save(buffer, false) {
            Ok(_) => Ok(disk),
            Err(error) => Err((disk, error)),
        }
    }

    pub(crate) fn write_tracked(&self, disk: FileState, buffer: &Buffer) -> SaveWrite {
        let written = buffer.serialize();
        let mut result = self.write(disk, buffer);
        let mut published = None;
        let mut durability_error = None;
        if let Ok(stamp) = matches_bytes(&self.path, written.as_bytes()) {
            if result.is_ok() {
                published = Some(PublishedSave(stamp));
            } else if stamp != self.expected
                && written.as_bytes() != self.before.as_ref()
                && let Err((_, SaveError::Io(_))) = &result
            {
                // The file was atomically replaced even though syncing it
                // failed. Adopt the published baseline so rollback can save.
                let baseline = open_file_with_limit(&self.path, stamp.len())
                    .ok()
                    .filter(|opened| opened.buffer.serialize() == written)
                    .filter(|_| existing_at(&self.path, &stamp).is_ok());
                if let Some(opened) = baseline {
                    durability_error = result.err().map(|(_, error)| error);
                    result = Ok(opened.disk);
                    published = Some(PublishedSave(stamp));
                }
            }
        }
        SaveWrite {
            result,
            published,
            durability_error,
        }
    }

    pub(crate) fn complete(&self, documents: &mut Documents, write: SaveWrite) -> SaveCompletion {
        let saved = documents.complete_save(self.id, self.history_version, write.result);
        let result = match (write.durability_error, saved) {
            (Some(error), _) | (None, Err(error)) => Err(error.to_string()),
            (None, Ok(true)) if write.published.is_some() => Ok(()),
            _ => Err("The document or its disk baseline changed before saving".into()),
        };
        (write.published, result)
    }

    pub(super) fn run(&self, documents: &mut Documents) -> SaveCompletion {
        let loaded = (|| {
            let doc = documents.get_mut(self.id).ok_or("Document closed")?;
            if doc.history.version() != self.history_version
                || doc.key().is_none_or(|key| key.path() != self.path)
            {
                return Err("Document changed before saving");
            }
            let buffer = doc.buffer.as_ref().ok_or("Document is loading")?.snapshot();
            let disk = doc.file.take().ok_or("File baseline is unavailable")?;
            Ok((disk, buffer))
        })();
        match loaded {
            Ok((disk, buffer)) => self.complete(documents, self.write_tracked(disk, &buffer)),
            Err(error) => (None, Err(error.into())),
        }
    }
}

/// Owns the inverses while an apply is between document, disk, save and
/// resource phases. Each phase records only changes it has made.
pub struct Application {
    plan: EditPlan,
    entry: Entry,
    restore_parents: Vec<(PathBuf, Stamp)>,
}

impl Application {
    /// Check every member without modifying documents or files.
    pub(crate) fn validate(plan: &EditPlan, documents: &Documents) -> Result<(), ApplyError> {
        let mut conflicts = plan
            .conflicts
            .iter()
            .filter(|item| item.blocking)
            .cloned()
            .collect::<Vec<_>>();
        conflicts.extend(plan.resource_confirmations.iter().map(|confirmation| {
            Conflict::blocking(
                &confirmation.path,
                format!("Confirmation required: {}", confirmation.reason),
            )
        }));
        for file in &plan.files {
            let path = file.key.path();
            let check = (|| -> io::Result<()> {
                check_merge_paths(documents, path)?;
                match &file.target {
                    Target::Open { id, version } => {
                        let doc = documents
                            .get(*id)
                            .ok_or_else(|| io::Error::other("Document closed"))?;
                        if doc.version != *version
                            || doc.key().is_none_or(|key| key.path() != path)
                            || doc
                                .lsp_edits
                                .as_ref()
                                .is_some_and(|edits| !edits.is_empty())
                        {
                            return Err(io::Error::other("Document version is stale"));
                        }
                        if let Some(reason) = &doc.read_only_reason {
                            return Err(io::Error::other(reason.clone()));
                        }
                        if file.open_mtime.is_some()
                            && (doc.dirty
                                || doc.file.as_ref().map(FileState::known_mtime) != file.open_mtime)
                        {
                            return Err(io::Error::other("Open file baseline changed"));
                        }
                    }
                    Target::Disk { .. } | Target::Created => {
                        if documents
                            .tabs
                            .iter()
                            .any(|doc| doc.view.is_none() && doc.matches_file_path(path))
                        {
                            return Err(io::Error::other("File is now open"));
                        }
                    }
                }
                if let Some(stamp) = &file.stamp {
                    existing_at(path, stamp)?;
                }
                Ok(())
            })();
            if let Err(error) = check {
                conflicts.push(Conflict::blocking(path, error));
            }
        }
        for op in &plan.ops {
            let (path, _) = op.paths();
            let check = (|| -> io::Result<()> {
                match op {
                    FsOp::Rename { to, .. } => {
                        check_merge_paths(documents, to)?;
                        check_rename_destination(&plan.root, path, to)?;
                        let stamp = plan
                            .rename_stamps
                            .get(path)
                            .ok_or_else(|| io::Error::other("Missing rename baseline"))?;
                        existing_at(path, stamp)?;
                        check_open_paths(documents, path)?;
                    }
                    FsOp::Create { .. } => {
                        check_merge_paths(documents, path)?;
                        if plan.restore_bytes.contains_key(path) {
                            check_restore_destination(&plan.root, path)?;
                            if documents
                                .tabs
                                .iter()
                                .any(|doc| doc.view.is_none() && doc.matches_file_path(path))
                            {
                                return Err(io::Error::other("The restore destination is open"));
                            }
                        } else {
                            check_destination(&plan.root, path)?;
                        }
                        if let Some(copy) = &plan.tree_copy {
                            existing_at(&copy.from, &copy.stamp)?;
                            if !copy_tabs(documents, path).is_empty() {
                                return Err(io::Error::other("The copy destination is open"));
                            }
                        }
                    }
                    FsOp::Delete { .. } => {
                        let deletion = plan
                            .deletions
                            .get(path)
                            .ok_or_else(|| io::Error::other("Missing delete baseline"))?;
                        check_delete_tabs(documents, path)?;
                        check_deleted_file(path, &deletion.stamp, &deletion.bytes)?;
                    }
                }
                Ok(())
            })();
            if let Err(error) = check {
                conflicts.push(Conflict::blocking(path, error));
            }
        }
        if !conflicts.is_empty() {
            return Err(ApplyError { conflicts });
        }
        Ok(())
    }

    /// Check exact disk baselines before starting a previewed transaction.
    pub(crate) fn validate_disk(plan: &EditPlan) -> Result<(), ApplyError> {
        for file in &plan.files {
            if file.stamp.is_some() {
                let path = file.key.path();
                matches_bytes(path, file.before.serialize().as_bytes())
                    .map_err(|error| ApplyError::at(path, error))?;
            }
        }
        Ok(())
    }

    /// Check every member before editing the first document.
    pub fn begin(
        plan: EditPlan,
        documents: &mut Documents,
        now: Duration,
    ) -> Result<Self, ApplyError> {
        Self::validate(&plan, documents)?;
        let entry = Entry::new(plan.label.clone(), plan.root.clone());
        let mut application = Self {
            plan,
            entry,
            restore_parents: Vec::new(),
        };
        if let Err(error) = application.apply_open(documents, now) {
            return Err(application.rollback_error(documents, now, error));
        }
        Ok(application)
    }

    pub(crate) fn plan(&self) -> &EditPlan {
        &self.plan
    }

    fn apply_open(&mut self, documents: &mut Documents, now: Duration) -> Result<(), ApplyError> {
        for file in &self.plan.files {
            let Target::Open { id, .. } = file.target else {
                continue;
            };
            let path = file.key.path();
            let doc = documents.get_mut(id).unwrap();
            let before_history = doc.history.version();
            let selections = doc.selections.clone();
            let moved = map_selections(&selections, &file.changes);
            let tx = Transaction::new(file.changes.clone(), selections, moved);
            if let Some(revision) = &file.history_revision {
                let ending = if revision
                    .split_once('\n')
                    .is_some_and(|(first, _)| first.ends_with('\r'))
                {
                    tempest_text::LineEnding::Crlf
                } else {
                    tempest_text::LineEnding::Lf
                };
                doc.apply_joined(&tx, None, Some(ending))
                    .map_err(|reason| ApplyError::at(path, reason))?;
            } else {
                doc.apply(&tx, EditKind::Isolated, now)
                    .map_err(|reason| ApplyError::at(path, reason))?;
            }
            self.entry.files.push(FileRecord {
                path: path.to_owned(),
                before: Arc::from(file.before.serialize().into_bytes()),
                after: Arc::from(doc.buffer.as_ref().unwrap().serialize().into_bytes()),
                disk: None,
                prior: file.stamp.clone(),
                open: Some(OpenRecord {
                    id,
                    before: before_history,
                    after: doc.history.version(),
                    groups: 1,
                    auto_save: file.open_mtime.is_some(),
                    saved: false,
                }),
            });
        }
        Ok(())
    }

    pub fn write_disk(&mut self) -> Result<(), ApplyError> {
        self.write_disk_with(|_, _| None::<fn()>)
    }

    pub(crate) fn write_disk_with<Receipt: FnOnce()>(
        &mut self,
        before_write: impl Fn(&Path, &[u8]) -> Option<Receipt>,
    ) -> Result<(), ApplyError> {
        for file in &self.plan.files {
            let Target::Disk { .. } = &file.target else {
                continue;
            };
            let path = file.key.path();
            let original = file.stamp.clone().unwrap();
            existing_at(path, &original).map_err(|reason| ApplyError::at(path, reason))?;
            let before: Arc<[u8]> = read_bytes(path, original.len())
                .map_err(|reason| ApplyError::at(path, reason))?
                .into();
            if !line_endings_round_trip(&file.before, &before) {
                return Err(ApplyError::at(path, SaveError::Conflict));
            }
            let after: Arc<[u8]> = if let Some(revision) = &file.history_revision {
                Arc::from(revision.as_bytes())
            } else {
                let mut buffer = file.before.snapshot();
                apply_to_buffer(&mut buffer, file.changes.clone())
                    .map_err(|reason| ApplyError::at(path, reason))?;
                buffer.serialize().into_bytes().into()
            };
            let mut stamp = original.clone();
            let receipt = before_write(path, &after);
            let result = write_bytes(path, &mut stamp, &before, &after);
            if result.is_ok() || stamp != original {
                if let Some(receipt) = receipt {
                    receipt();
                }
                self.entry.files.push(FileRecord {
                    path: path.to_owned(),
                    before,
                    after,
                    disk: Some(stamp),
                    prior: Some(original),
                    open: None,
                });
            }
            result.map_err(|reason| ApplyError::at(path, reason))?;
        }
        Ok(())
    }

    pub fn pending_saves(&self) -> Vec<SaveRequest> {
        self.entry
            .files
            .iter()
            .filter_map(|file| {
                let open = file.open.as_ref()?;
                (open.auto_save && !open.saved).then(|| SaveRequest {
                    id: open.id,
                    history_version: open.after,
                    path: file.path.clone(),
                    expected: file.prior.clone().unwrap(),
                    before: file.before.clone(),
                })
            })
            .collect()
    }

    /// Call after complete_save even if the live document has since advanced.
    pub fn note_saved(&mut self, request: &SaveRequest) -> Result<(), ApplyError> {
        let file = self
            .entry
            .files
            .iter()
            .find(|file| file.path == request.path)
            .ok_or_else(|| ApplyError::at(&request.path, "Save is not part of this refactoring"))?;
        let stamp = matches_bytes(&request.path, &file.after)
            .map_err(|reason| ApplyError::at(&request.path, reason))?;
        self.record_saved(request, PublishedSave(stamp));
        Ok(())
    }

    pub(crate) fn record_saved(&mut self, request: &SaveRequest, published: PublishedSave) {
        if let Some(file) = self
            .entry
            .files
            .iter_mut()
            .find(|file| file.path == request.path)
            && let Some(open) = &mut file.open
            && open.id == request.id
            && open.after == request.history_version
        {
            open.saved = true;
            file.disk = Some(published.0);
        }
    }

    pub fn apply_ops(&mut self) -> Result<(), ApplyError> {
        self.apply_ops_with(|_, _| None::<fn()>, |_, _| None::<fn()>, |_| None::<fn()>)
    }

    pub(crate) fn apply_ops_with<Write: FnOnce(), Rename: FnOnce(), Delete: FnOnce()>(
        &mut self,
        before_write: impl Fn(&Path, &[u8]) -> Option<Write>,
        before_rename: impl Fn(&Path, &Path) -> Option<Rename>,
        before_delete: impl Fn(&Path) -> Option<Delete>,
    ) -> Result<(), ApplyError> {
        for op in &self.plan.ops {
            let (path, _) = op.paths();
            if let Some(copy) = &self.plan.tree_copy {
                let copied =
                    publish_copy(&self.plan.root, copy, path, &self.plan.files, &before_write)
                        .map_err(|err| ApplyError::at(path, err))?;
                self.entry.resources.push(ResourceRecord {
                    op: op.clone(),
                    stamp: None,
                    created: None,
                    copied: Some(copied),
                    deleted: None,
                });
                continue;
            }
            let mut deleted = None;
            let (stamp, created) = match op {
                FsOp::Rename { from, to } => {
                    let current = self.rename_baseline(from).verify()?;
                    check_rename_destination(&self.plan.root, from, to)
                        .map_err(|err| ApplyError::at(path, err))?;
                    let receipt = before_rename(from, to);
                    file_ops::exclusive_rename(from, to)
                        .map_err(|err| ApplyError::at(path, err))?;
                    if let Some(receipt) = receipt {
                        receipt();
                    }
                    // Exclusive rename preserves the identity and metadata.
                    (current, None)
                }
                FsOp::Create { path } => {
                    let bytes = if let Some(bytes) = self.plan.restore_bytes.get(path) {
                        create_restore_parents(&self.plan.root, path, &mut self.restore_parents)
                            .map_err(|err| ApplyError::at(path, err))?;
                        bytes.clone()
                    } else {
                        let mut buffer = Buffer::default();
                        if let Some(file) =
                            self.plan.files.iter().find(|file| file.key.path() == path)
                        {
                            apply_to_buffer(&mut buffer, file.changes.clone())
                                .map_err(|err| ApplyError::at(path, err))?;
                        }
                        buffer.serialize().into_bytes().into()
                    };
                    let receipt = before_write(path, &bytes);
                    let stamp = write_new(&self.plan.root, path, &bytes, None)
                        .map_err(|err| ApplyError::at(path, err))?;
                    if let Some(receipt) = receipt {
                        receipt();
                    }
                    (stamp, Some(bytes))
                }
                FsOp::Delete { path } => {
                    let deletion = &self.plan.deletions[path];
                    let receipt = before_delete(path);
                    check_deleted_file(path, &deletion.stamp, &deletion.bytes)
                        .map_err(|err| ApplyError::at(path, err))?;
                    let trashed = crate::trash::move_to_trash(path)
                        .map_err(|err| ApplyError::at(path, err))?;
                    if let Some(receipt) = receipt {
                        receipt();
                    }
                    deleted = Some(DeletedItem {
                        bytes: deletion.bytes.clone(),
                        permissions: deletion.permissions.clone(),
                        trashed,
                    });
                    (deletion.stamp.clone(), None)
                }
            };
            self.entry.resources.push(ResourceRecord {
                op: op.clone(),
                stamp: Some(stamp),
                created,
                copied: None,
                deleted,
            });
        }
        Ok(())
    }

    pub fn retarget_documents(&self, documents: &mut Documents) -> Result<(), ApplyError> {
        retarget(
            documents,
            self.entry.resources.iter().map(|item| &item.op),
            Direction::Redo,
        )?;
        for resource in &self.entry.resources {
            if let FsOp::Delete { path } = &resource.op {
                close_deleted_tabs(documents, path);
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Entry {
        self.entry
    }

    fn rename_baseline(&self, from: &Path) -> RenameBaseline {
        let expected = self
            .entry
            .files
            .iter()
            .find(|file| file.path == from)
            .and_then(|file| file.disk.as_ref())
            .unwrap_or(&self.plan.rename_stamps[from]);
        RenameBaseline {
            path: from.to_owned(),
            expected: expected.clone(),
        }
    }

    pub(crate) fn tree_rename_baseline(&self) -> RenameBaseline {
        let [FsOp::Rename { from, .. }] = self.plan.ops.as_slice() else {
            unreachable!("a tree refactoring has exactly one rename")
        };
        self.rename_baseline(from)
    }

    pub(crate) fn record_tree_rename(&mut self, rename: CompletedRename) {
        self.entry.resources.push(ResourceRecord {
            op: self.plan.ops[0].clone(),
            stamp: Some(rename.0),
            created: None,
            copied: None,
            deleted: None,
        });
    }

    pub fn rollback(self, documents: &mut Documents, now: Duration) -> Vec<Conflict> {
        self.rollback_report(documents, now)
            .map_or_else(|error| error.conflicts, |report| report.conflicts)
    }

    pub(crate) fn rollback_with_history(
        self,
        documents: &mut Documents,
        history: &mut WorkspaceHistory,
        now: Duration,
    ) -> Vec<Conflict> {
        self.rollback_report(documents, now).map_or_else(
            |error| error.conflicts,
            |report| {
                history.rebind_baselines(&report);
                report.conflicts
            },
        )
    }

    fn rollback_report(
        mut self,
        documents: &mut Documents,
        now: Duration,
    ) -> Result<ReplayReport, ApplyError> {
        let result = self
            .entry
            .replay(documents, Direction::Undo, ReplayMode::Rollback, now);
        for (path, created) in self.restore_parents.into_iter().rev() {
            if Stamp::at(&path).is_ok_and(|current| current.same_item(&created)) {
                let _ = fs::remove_dir(path);
            }
        }
        result
    }

    fn rollback_error(
        self,
        documents: &mut Documents,
        now: Duration,
        mut error: ApplyError,
    ) -> ApplyError {
        error.conflicts.extend(self.rollback(documents, now));
        error
    }

    /// Synchronous entry point for non-UI callers. The separate phases let the
    /// app await each write and save without blocking the foreground executor.
    pub fn apply(
        plan: EditPlan,
        documents: &mut Documents,
        now: Duration,
    ) -> Result<Entry, ApplyError> {
        let mut application = Self::begin(plan, documents, now)?;
        let result = (|| {
            application.write_disk()?;
            for request in application.pending_saves() {
                let (published, saved) = request.run(documents);
                if let Some(published) = published {
                    application.record_saved(&request, published);
                }
                saved.map_err(|error| ApplyError::at(request.path(), error))?;
            }
            application.apply_ops()?;
            application.retarget_documents(documents)
        })();
        match result {
            Ok(()) => Ok(application.finish()),
            Err(error) => Err(application.rollback_error(documents, now, error)),
        }
    }
}

pub(crate) struct RenameBaseline {
    path: PathBuf,
    expected: Stamp,
}

pub(crate) struct CompletedRename(Stamp);

impl RenameBaseline {
    fn verify(&self) -> Result<Stamp, ApplyError> {
        let current = Stamp::at(&self.path).map_err(|err| ApplyError::at(&self.path, err))?;
        if !self.expected.matches_after_child_writes(&current) {
            return Err(ApplyError::at(&self.path, SaveError::Conflict));
        }
        Ok(current)
    }

    pub(crate) fn check(&self) -> Result<CompletedRename, ApplyError> {
        self.verify().map(CompletedRename)
    }
}

fn map_selections(selections: &SelectionSet, changes: &[Change]) -> SelectionSet {
    let map = |point| {
        let (mut old, mut new) = (0, 0);
        for change in changes {
            if point < change.range.start {
                break;
            }
            new += change.range.start - old + change.text().len();
            old = change.range.end;
            if !change.range.is_empty() && point <= old {
                return new;
            }
        }
        new + (point - old)
    };
    let mut selections = selections.clone();
    for selection in &mut selections.selections {
        selection.anchor = map(selection.anchor);
        selection.head = map(selection.head);
    }
    selections.normalize();
    selections
}

pub(super) fn check_open_paths(documents: &Documents, from: &Path) -> io::Result<()> {
    check_merge_paths(documents, from)?;
    for doc in &documents.tabs {
        let Some(key) = doc
            .key()
            .filter(|key| doc.view.is_none() && key.path().starts_with(from))
        else {
            continue;
        };
        let disk = doc
            .file
            .as_ref()
            .ok_or_else(|| io::Error::other("Open file baseline is unavailable"))?;
        if Stamp::at(key.path())?.modified() != disk.known_mtime() {
            return Err(io::Error::other(SaveError::Conflict));
        }
    }
    Ok(())
}

pub(super) fn check_merge_paths(documents: &Documents, path: &Path) -> io::Result<()> {
    if documents.tabs.iter().any(|doc| {
        doc.merge().is_some()
            && (doc.path.starts_with(path)
                || doc.key().is_some_and(|key| key.path().starts_with(path)))
    }) {
        return Err(io::Error::other("File is open in a merge resolution tab"));
    }
    Ok(())
}

pub(super) fn copy_tabs(documents: &Documents, path: &Path) -> Vec<DocumentId> {
    documents
        .tabs
        .iter()
        .filter(|doc| {
            !doc.is_diff()
                && (doc.path.starts_with(path)
                    || doc.key().is_some_and(|key| key.path().starts_with(path)))
        })
        .map(|doc| doc.id)
        .collect()
}

type CopyManifest = BTreeMap<PathBuf, (Stamp, fs::Permissions, Option<u64>)>;

pub(super) struct CopiedItem {
    manifest: CopyManifest,
    fingerprints: RandomState,
    pub(super) trashed: Option<PathBuf>,
}

impl CopiedItem {
    pub(super) fn verify(&self, path: &Path) -> io::Result<()> {
        if copy_manifest(path, &self.fingerprints)? != self.manifest {
            return Err(io::Error::other("The copied item changed on disk"));
        }
        Ok(())
    }
}

fn publish_copy<Write: FnOnce()>(
    root: &Path,
    copy: &TreeCopy,
    path: &Path,
    edits: &[FilePlan],
    before_write: &impl Fn(&Path, &[u8]) -> Option<Write>,
) -> io::Result<CopiedItem> {
    check_destination(root, path)?;
    existing_at(&copy.from, &copy.stamp)?;
    let stage = create_stage(path.parent().unwrap())?;
    let result = stage_copy(root, copy, path, edits, &stage.join("item"), before_write);
    let _ = fs::remove_dir_all(stage);
    result
}

fn stage_copy<Write: FnOnce()>(
    root: &Path,
    copy: &TreeCopy,
    path: &Path,
    edits: &[FilePlan],
    staged: &Path,
    before_write: &impl Fn(&Path, &[u8]) -> Option<Write>,
) -> io::Result<CopiedItem> {
    copy_saved_item(&copy.from, staged)?;
    existing_at(&copy.from, &copy.stamp)?;
    let mut receipts = Vec::new();
    for file in edits {
        let item = file_ops::renamed_path(file.key.path(), path, staged)
            .ok_or_else(|| io::Error::other("An import edit is outside the copy"))?;
        let mut buffer = file.before.snapshot();
        let before = buffer.serialize();
        if read_bytes(&item, before.len() as u64)? != before.as_bytes() {
            return Err(io::Error::other(
                "Save the source file before copying its import edits",
            ));
        }
        apply_to_buffer(&mut buffer, file.changes.clone()).map_err(io::Error::other)?;
        let after = buffer.serialize();
        fs::write(item, &after)?;
        receipts.extend(before_write(file.key.path(), after.as_bytes()));
    }
    let fingerprints = RandomState::new();
    let manifest = copy_manifest(staged, &fingerprints)?;
    check_destination(root, path)?;
    file_ops::exclusive_rename(staged, path)?;
    for published in receipts {
        published();
    }
    Ok(CopiedItem {
        manifest,
        fingerprints,
        trashed: None,
    })
}

fn open_copy_file(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Expected a regular file"));
    }
    Ok(file)
}

fn copy_saved_item(from: &Path, to: &Path) -> io::Result<()> {
    let baseline = Stamp::at(from)?;
    if baseline.directory {
        fs::create_dir(to)?;
        for item in fs::read_dir(from)? {
            let item = item?;
            copy_saved_item(&item.path(), &to.join(item.file_name()))?;
        }
    } else {
        let mut file = open_copy_file(from)?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(to)?;
        io::copy(&mut file, &mut output)?;
        output.set_permissions(file.metadata()?.permissions())?;
    }
    existing_at(from, &baseline)
}

fn copy_manifest(root: &Path, fingerprints: &RandomState) -> io::Result<CopyManifest> {
    fn collect(
        path: &Path,
        root: &Path,
        fingerprints: &RandomState,
        manifest: &mut CopyManifest,
    ) -> io::Result<()> {
        let stamp = Stamp::at(path)?;
        let permissions = fs::symlink_metadata(path)?.permissions();
        let digest = if stamp.directory {
            for item in fs::read_dir(path)? {
                collect(&item?.path(), root, fingerprints, manifest)?;
            }
            None
        } else {
            Some(file_fingerprint(path, stamp.len, fingerprints)?)
        };
        existing_at(path, &stamp)?;
        manifest.insert(
            path.strip_prefix(root).unwrap().to_owned(),
            (stamp, permissions, digest),
        );
        Ok(())
    }
    let mut manifest = BTreeMap::new();
    collect(root, root, fingerprints, &mut manifest)?;
    Ok(manifest)
}

fn file_fingerprint(
    path: &Path,
    mut remaining: u64,
    fingerprints: &RandomState,
) -> io::Result<u64> {
    let mut file = open_copy_file(path)?;
    let mut hasher = fingerprints.build_hasher();
    let mut bytes = [0; 16 * 1024];
    while remaining > 0 {
        let count = remaining.min(bytes.len() as u64) as usize;
        file.read_exact(&mut bytes[..count])?;
        hasher.write(&bytes[..count]);
        remaining -= count as u64;
    }
    Ok(hasher.finish())
}

pub(super) fn retarget<'a>(
    documents: &mut Documents,
    ops: impl Iterator<Item = &'a FsOp>,
    direction: Direction,
) -> Result<(), ApplyError> {
    let mut files = Vec::new();
    let mut moved = Vec::new();
    for op in ops {
        let FsOp::Rename { from, to } = op else {
            continue;
        };
        let (old, new) = if direction == Direction::Undo {
            (to, from)
        } else {
            (from, to)
        };
        moved.push((old, new));
        for doc in &documents.tabs {
            let Some(key) = doc.key().filter(|_| doc.view.is_none()) else {
                continue;
            };
            let Some(path) = file_ops::renamed_path(key.path(), old, new) else {
                continue;
            };
            if documents
                .tabs
                .iter()
                .any(|other| other.id != doc.id && other.matches_file_path(&path))
            {
                return Err(ApplyError::at(&path, "The destination is already open"));
            }
            let disk = open_file_with_limit(&path, FILE_THRESHOLDS.max_file_bytes)
                .map_err(|err| ApplyError::at(&path, err))?
                .disk;
            if doc.file.as_ref().map(FileState::known_mtime) != Some(disk.known_mtime()) {
                return Err(ApplyError::at(&path, SaveError::Conflict));
            }
            files.push((doc.id, disk));
        }
    }
    for (id, disk) in files {
        let path = disk.key().path().to_owned();
        documents
            .retarget(id, disk)
            .ok_or_else(|| ApplyError::at(&path, "Could not retarget the document"))?;
    }
    for (old, new) in moved {
        documents.breakpoints.rekey(old, new);
    }
    Ok(())
}

pub(super) fn check_delete_tabs(documents: &Documents, path: &Path) -> io::Result<()> {
    check_merge_paths(documents, path)?;
    if copy_tabs(documents, path).into_iter().any(|id| {
        documents
            .get(id)
            .is_some_and(|doc| doc.dirty || doc.file.is_none())
    }) {
        return Err(io::Error::other(
            "The file has unsaved changes or a pending file operation",
        ));
    }
    Ok(())
}

pub(super) fn close_deleted_tabs(documents: &mut Documents, path: &Path) {
    for id in copy_tabs(documents, path) {
        documents.close(id);
    }
}

pub(super) fn check_deleted_file(path: &Path, stamp: &Stamp, bytes: &[u8]) -> io::Result<()> {
    existing_at(path, stamp)?;
    if read_bytes(path, bytes.len() as u64)? != bytes {
        return Err(io::Error::other(SaveError::Conflict));
    }
    existing_at(path, stamp)
}
