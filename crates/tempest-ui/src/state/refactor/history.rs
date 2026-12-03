use super::{
    apply::{
        ApplyError, CopiedItem, SaveRequest, Stamp, check_delete_tabs, check_deleted_file,
        check_destination, check_merge_paths, check_open_paths, check_rename_destination,
        close_deleted_tabs, copy_tabs, existing_at, matches_bytes, retarget, write_bytes,
        write_new,
    },
    plan::{Conflict, FsOp},
};
use crate::state::{
    documents::{DocumentEdit, DocumentId, Documents},
    file_ops,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tempest_text::EditKind;

#[cfg(test)]
thread_local! {
    pub(super) static TRASHED: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Undo,
    Redo,
}
impl Direction {
    fn opposite(self) -> Self {
        match self {
            Self::Undo => Self::Redo,
            Self::Redo => Self::Undo,
        }
    }
    fn edit(self) -> DocumentEdit<'static> {
        match self {
            Self::Undo => DocumentEdit::Undo,
            Self::Redo => DocumentEdit::Redo,
        }
    }
}

#[derive(Clone)]
pub(super) struct OpenRecord {
    pub id: DocumentId,
    pub before: u64,
    pub after: u64,
    pub groups: usize,
    pub auto_save: bool,
    pub saved: bool,
}
impl OpenRecord {
    fn version(&self, direction: Direction) -> u64 {
        match direction {
            Direction::Undo => self.after,
            Direction::Redo => self.before,
        }
    }
}

#[derive(Clone)]
pub(super) struct FileRecord {
    pub path: PathBuf,
    pub before: Arc<[u8]>,
    pub after: Arc<[u8]>,
    pub disk: Option<Stamp>,
    pub prior: Option<Stamp>,
    pub open: Option<OpenRecord>,
}
impl FileRecord {
    fn bytes(&self, direction: Direction) -> &[u8] {
        match direction {
            Direction::Undo => &self.after,
            Direction::Redo => &self.before,
        }
    }
}

pub(super) struct ResourceRecord {
    pub op: FsOp,
    pub stamp: Option<Stamp>,
    pub created: Option<Arc<[u8]>>,
    pub copied: Option<CopiedItem>,
    pub deleted: Option<DeletedItem>,
}

pub(super) struct DeletedItem {
    pub bytes: Arc<[u8]>,
    pub trashed: Option<PathBuf>,
    pub permissions: fs::Permissions,
}

impl DeletedItem {
    fn available_in_trash(&self, stamp: &Stamp) -> io::Result<Option<&Path>> {
        let Some(path) = &self.trashed else {
            return Ok(None);
        };
        match fs::symlink_metadata(path) {
            Ok(_) => {
                check_deleted_file(path, stamp, &self.bytes)?;
                Ok(Some(path))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

pub struct Entry {
    pub label: String,
    root: PathBuf,
    pub(super) files: Vec<FileRecord>,
    pub(super) resources: Vec<ResourceRecord>,
}

#[derive(Clone)]
enum Member {
    Open { save: bool },
    Disk(Stamp),
}
#[derive(Clone)]
enum Step {
    File(usize, Member),
    Resource(usize),
}
struct BaselineChange {
    path: PathBuf,
    before: Stamp,
    after: Stamp,
}

pub(super) struct ReplayReport {
    pub conflicts: Vec<Conflict>,
    baselines: Vec<BaselineChange>,
}

struct Checked {
    steps: Vec<Step>,
    conflicts: Vec<Conflict>,
}

pub(super) enum ReplayMode {
    All,
    Others,
    Rollback,
}

impl Entry {
    pub(super) fn new(label: String, root: PathBuf) -> Self {
        Self {
            label,
            root,
            files: Vec::new(),
            resources: Vec::new(),
        }
    }

    pub fn touched_paths(&self) -> impl Iterator<Item = &Path> {
        self.files
            .iter()
            .map(|file| file.path.as_path())
            .chain(self.resources.iter().map(|item| item.op.paths().0))
    }

    pub fn has_open_member(&self, documents: &Documents) -> bool {
        self.files
            .iter()
            .filter_map(|file| file.open.as_ref())
            .any(|open| documents.get(open.id).is_some())
    }

    pub fn check(&self, documents: &Documents, direction: Direction) -> Vec<Conflict> {
        self.checked(documents, direction).conflicts
    }

    fn checked(&self, documents: &Documents, direction: Direction) -> Checked {
        let mut checked = Checked {
            steps: Vec::new(),
            conflicts: Vec::new(),
        };
        let mut resource_steps = Vec::new();
        let mut file_steps = Vec::new();
        let mut grouped = vec![false; self.files.len()];
        for (index, resource) in self.resources.iter().enumerate() {
            let current = match &resource.op {
                FsOp::Rename { to, .. } if direction == Direction::Undo => to,
                FsOp::Rename { from, .. } => from,
                FsOp::Create { path } | FsOp::Delete { path } => path,
            };
            let first_error = checked.conflicts.len();
            if let Err(reason) = self.check_resource(index, documents, direction) {
                checked.conflicts.push(Conflict::blocking(current, reason));
            }
            let mut dependent = Vec::new();
            if let FsOp::Rename { from: path, .. } = &resource.op {
                for (file_index, file) in self.files.iter().enumerate() {
                    let Some(location) = file_ops::renamed_path(&file.path, path, current) else {
                        continue;
                    };
                    grouped[file_index] = true;
                    match check_file(file, &location, documents, direction) {
                        Ok(member) => dependent.push(Step::File(file_index, member)),
                        Err(reason) => checked
                            .conflicts
                            .push(Conflict::blocking(&location, reason)),
                    }
                }
            }
            if checked.conflicts.len() == first_error {
                resource_steps.push(Step::Resource(index));
                file_steps.append(&mut dependent);
            }
        }
        for (index, file) in self.files.iter().enumerate().filter(|(i, _)| !grouped[*i]) {
            match check_file(file, &file.path, documents, direction) {
                Ok(member) => file_steps.push(Step::File(index, member)),
                Err(reason) => checked
                    .conflicts
                    .push(Conflict::blocking(&file.path, reason)),
            }
        }
        file_steps.sort_by_key(|step| {
            let Step::File(index, _) = step else {
                unreachable!()
            };
            *index
        });
        // Undo moves resources first so text replay uses the original names.
        if direction == Direction::Undo {
            checked.steps.extend(resource_steps.into_iter().rev());
            checked.steps.extend(file_steps.into_iter().rev());
        } else {
            checked.steps.extend(file_steps);
            checked.steps.extend(resource_steps);
        }
        checked
    }

    fn check_resource(
        &self,
        index: usize,
        documents: &Documents,
        direction: Direction,
    ) -> io::Result<()> {
        let resource = &self.resources[index];
        match &resource.op {
            FsOp::Rename { from: path, to } => {
                let (from, to) = if direction == Direction::Undo {
                    (to, path)
                } else {
                    (path, to)
                };
                check_rename_destination(&self.root, from, to)?;
                existing_at(from, resource.stamp.as_ref().unwrap())?;
                check_open_paths(documents, from)?;
                check_merge_paths(documents, to)?;
                for doc in documents.tabs.iter().filter(|doc| doc.view.is_none()) {
                    if doc.key().is_some_and(|key| key.path().starts_with(to)) {
                        // An interrupted apply can have moved the file before
                        // retargeting its open tab.
                        let path_absent = doc.key().is_some_and(|key| !key.path().exists());
                        if direction != Direction::Undo || !path_absent {
                            return Err(io::Error::other("The rename destination is open"));
                        }
                    }
                }
                Ok(())
            }
            FsOp::Create { path } => {
                if let Some(copy) = &resource.copied {
                    return check_copied_item(copy, &self.root, path, documents, direction);
                }
                if direction == Direction::Redo {
                    check_merge_paths(documents, path)?;
                    check_destination(&self.root, path)
                } else {
                    let bytes = resource.created.as_ref().unwrap();
                    created_tab(documents, path, bytes)?;
                    existing_at(path, resource.stamp.as_ref().unwrap())?;
                    matches_bytes(path, bytes).map(drop)
                }
            }
            FsOp::Delete { path } => {
                let deleted = resource.deleted.as_ref().unwrap();
                let stamp = resource.stamp.as_ref().unwrap();
                if direction == Direction::Undo {
                    check_destination(&self.root, path)?;
                    check_delete_tabs(documents, path)?;
                    deleted.available_in_trash(stamp).map(drop)
                } else {
                    check_delete_tabs(documents, path)?;
                    check_deleted_file(path, stamp, &deleted.bytes)
                }
            }
        }
    }

    /// Replays the entry as a unit. With Undo Others, conflicted members and
    /// their dependent renames are omitted from the entry on the opposite stack.
    pub(super) fn replay(
        &mut self,
        documents: &mut Documents,
        direction: Direction,
        mode: ReplayMode,
        now: Duration,
    ) -> Result<ReplayReport, ApplyError> {
        let mut checked = self.checked(documents, direction);
        if !checked.conflicts.is_empty()
            && (matches!(mode, ReplayMode::All) || checked.steps.is_empty())
        {
            return Err(ApplyError {
                conflicts: checked.conflicts,
            });
        }
        let previous: Vec<_> = self
            .files
            .iter()
            .map(|file| (file.disk.clone(), file.prior.clone()))
            .collect();
        let previous_resources: Vec<_> = self
            .resources
            .iter()
            .map(|resource| resource.stamp.clone())
            .collect();
        let mut completed = Vec::new();
        for mut step in checked.steps {
            let result = self.run(&mut step, documents, direction, now);
            if result.is_ok() {
                completed.push(step);
            } else if let Err((mut error, changed)) = result {
                if changed {
                    completed.push(step);
                }
                if matches!(mode, ReplayMode::Rollback) {
                    // A failed apply has no committed state to return to.
                    // Finish restoring the remaining independent members.
                    checked.conflicts.extend(error.conflicts);
                    continue;
                }
                for mut done in completed.into_iter().rev() {
                    if let Err((rollback, _)) =
                        self.run(&mut done, documents, direction.opposite(), now)
                    {
                        error.conflicts.extend(rollback.conflicts);
                    } else if let Step::Resource(index) = done {
                        self.refresh_rename(index, direction.opposite());
                    }
                }
                error.conflicts.extend(checked.conflicts);
                return Err(error);
            }
        }
        let mut kept_files = vec![false; self.files.len()];
        let mut kept_resources = vec![false; self.resources.len()];
        let mut baselines = Vec::new();
        for step in completed {
            match step {
                Step::Resource(index) => {
                    kept_resources[index] = true;
                    self.refresh_rename(index, direction);
                    let resource = &self.resources[index];
                    if ((direction == Direction::Redo && resource.created.is_some())
                        || (direction == Direction::Undo && resource.deleted.is_some()))
                        && let (Some(before), Some(after)) =
                            (&previous_resources[index], &resource.stamp)
                    {
                        baselines.push(BaselineChange {
                            path: resource.op.paths().0.to_owned(),
                            before: before.clone(),
                            after: after.clone(),
                        });
                    }
                    if direction == Direction::Redo
                        && let FsOp::Delete { path } = &resource.op
                    {
                        close_deleted_tabs(documents, path);
                    }
                    if direction == Direction::Undo
                        && let FsOp::Create { path } = &self.resources[index].op
                    {
                        if self.resources[index].copied.is_some() {
                            for id in copy_tabs(documents, path) {
                                documents.close(id);
                            }
                        } else if let Some(id) = documents
                            .tabs
                            .iter()
                            .find(|doc| doc.view.is_none() && doc.matches_file_path(path))
                            .map(|doc| doc.id)
                        {
                            documents.close(id);
                        }
                    }
                }
                Step::File(index, member) => {
                    kept_files[index] = true;
                    let file = &mut self.files[index];
                    let (disk, prior) = &previous[index];
                    if file.disk != *disk {
                        if let (Some(before), Some(after)) = (prior, &file.disk) {
                            baselines.push(BaselineChange {
                                path: file.path.clone(),
                                before: before.clone(),
                                after: after.clone(),
                            });
                        }
                        file.prior = disk.clone();
                    }
                    if matches!(member, Member::Disk(_)) {
                        file.open = None;
                    }
                }
            }
        }
        let mut keep = kept_files.into_iter();
        self.files.retain(|_| keep.next().unwrap());
        let mut keep = kept_resources.into_iter();
        self.resources.retain(|_| keep.next().unwrap());
        Ok(ReplayReport {
            conflicts: checked.conflicts,
            baselines,
        })
    }

    fn refresh_rename(&mut self, index: usize, direction: Direction) {
        let resource = &mut self.resources[index];
        if let FsOp::Rename { from, to } = &resource.op {
            let current = if direction == Direction::Undo {
                from
            } else {
                to
            };
            if let Ok(stamp) = Stamp::at(current)
                && resource.stamp.as_ref().is_some_and(|old| {
                    old.same_item(&stamp)
                        || self
                            .files
                            .iter()
                            .any(|file| file.path == *from && file.disk.as_ref() == Some(&stamp))
                })
            {
                resource.stamp = Some(stamp);
            }
        }
    }

    // The bool on error means the inverse must also be attempted for this step.
    fn run(
        &mut self,
        step: &mut Step,
        documents: &mut Documents,
        direction: Direction,
        now: Duration,
    ) -> Result<(), (ApplyError, bool)> {
        match step {
            Step::File(index, Member::Open { save }) => {
                replay_open(&mut self.files[*index], documents, direction, save, now)
            }
            Step::File(index, Member::Disk(expected)) => {
                let file = &mut self.files[*index];
                let mut stamp = expected.clone();
                let result = write_bytes(
                    &file.path,
                    &mut stamp,
                    file.bytes(direction),
                    file.bytes(direction.opposite()),
                );
                let changed = stamp != *expected;
                if result.is_ok() || changed {
                    *expected = stamp.clone();
                    file.disk = Some(stamp);
                }
                result.map_err(|error| (ApplyError::at(&file.path, error), changed))
            }
            Step::Resource(index) => {
                let resource = &mut self.resources[*index];
                let (path, _) = resource.op.paths();
                let unmodified = |reason: io::Error| (ApplyError::at(path, reason), false);
                if let Some(copy) = &mut resource.copied {
                    return replay_copied_item(copy, &self.root, path, documents, direction)
                        .map_err(unmodified);
                }
                match &resource.op {
                    FsOp::Rename { to, .. } => {
                        let (from, to) = if direction == Direction::Undo {
                            (to.as_path(), path)
                        } else {
                            (path, to.as_path())
                        };
                        let current = Stamp::at(from).map_err(unmodified)?;
                        let expected = self
                            .files
                            .iter()
                            .find(|file| file.path == from || file.path == to)
                            .and_then(|file| file.disk.as_ref())
                            .unwrap_or(resource.stamp.as_ref().unwrap());
                        if !expected.matches_after_child_writes(&current) {
                            return Err(unmodified(io::Error::other(
                                "Renamed item changed on disk",
                            )));
                        }
                        check_rename_destination(&self.root, from, to)
                            .and_then(|()| file_ops::exclusive_rename(from, to))
                            .map_err(unmodified)?;
                        resource.stamp = Some(current);
                        retarget(documents, std::iter::once(&resource.op), direction)
                            .map_err(|err| (err, true))?;
                    }
                    FsOp::Create { .. } if direction == Direction::Undo => {
                        let bytes = resource.created.as_ref().unwrap();
                        if let Some(id) = created_tab(documents, path, bytes).map_err(unmodified)? {
                            documents.prepare_document(id);
                        }
                        created_tab(documents, path, bytes).map_err(unmodified)?;
                        existing_at(path, resource.stamp.as_ref().unwrap()).map_err(unmodified)?;
                        matches_bytes(path, bytes).map_err(unmodified)?;
                        let _destination = crate::trash::move_to_trash(path).map_err(unmodified)?;
                        #[cfg(test)]
                        TRASHED.with(|path| path.replace(_destination));
                        // Keep the last publication stamp to rebind dependent entries on redo.
                    }
                    FsOp::Create { .. } => {
                        let bytes = resource.created.as_ref().unwrap();
                        resource.stamp =
                            Some(write_new(&self.root, path, bytes, None).map_err(unmodified)?);
                    }
                    FsOp::Delete { .. } => {
                        let deleted = resource.deleted.as_mut().unwrap();
                        let stamp = resource.stamp.as_ref().unwrap();
                        check_delete_tabs(documents, path).map_err(unmodified)?;
                        if direction == Direction::Undo {
                            check_destination(&self.root, path).map_err(unmodified)?;
                            if let Some(trashed) =
                                deleted.available_in_trash(stamp).map_err(unmodified)?
                            {
                                file_ops::exclusive_rename(trashed, path).map_err(unmodified)?;
                            } else {
                                resource.stamp = Some(
                                    write_new(
                                        &self.root,
                                        path,
                                        &deleted.bytes,
                                        Some(&deleted.permissions),
                                    )
                                    .map_err(unmodified)?,
                                );
                            }
                            deleted.trashed = None;
                        } else {
                            check_deleted_file(path, stamp, &deleted.bytes).map_err(unmodified)?;
                            deleted.trashed =
                                crate::trash::move_to_trash(path).map_err(unmodified)?;
                        }
                    }
                }
                Ok(())
            }
        }
    }
}

fn check_copied_item(
    copy: &CopiedItem,
    root: &Path,
    path: &Path,
    documents: &Documents,
    direction: Direction,
) -> io::Result<()> {
    let tabs = copy_tabs(documents, path);
    if direction == Direction::Redo {
        if !tabs.is_empty() {
            return Err(io::Error::other("The copy destination is open"));
        }
        check_destination(root, path)?;
        return copy.verify(copy_in_trash(copy)?);
    }
    for doc in tabs.into_iter().filter_map(|id| documents.get(id)) {
        if doc.dirty || doc.merge().is_some() {
            return Err(io::Error::other("The copied item has unsaved changes"));
        }
        if doc.file.is_none() {
            return Err(io::Error::other(
                "The copied item has a file operation in progress",
            ));
        }
    }
    copy.verify(path)
}

fn copy_in_trash(copy: &CopiedItem) -> io::Result<&Path> {
    copy.trashed
        .as_deref()
        .ok_or_else(|| io::Error::other("The copy is no longer available in the Trash"))
}

fn replay_copied_item(
    copy: &mut CopiedItem,
    root: &Path,
    path: &Path,
    documents: &mut Documents,
    direction: Direction,
) -> io::Result<()> {
    if direction == Direction::Undo {
        for id in copy_tabs(documents, path) {
            documents.prepare_document(id);
        }
    }
    check_copied_item(copy, root, path, documents, direction)?;
    if direction == Direction::Undo {
        copy.trashed = crate::trash::move_to_trash(path)?;
        #[cfg(test)]
        TRASHED.with(|path| path.replace(copy.trashed.clone()));
    } else {
        file_ops::exclusive_rename(copy_in_trash(copy)?, path)?;
        copy.trashed = None;
    }
    Ok(())
}

fn created_tab(documents: &Documents, path: &Path, bytes: &[u8]) -> io::Result<Option<DocumentId>> {
    check_merge_paths(documents, path)?;
    let Some(doc) = documents
        .tabs
        .iter()
        .find(|doc| doc.view.is_none() && doc.matches_file_path(path))
    else {
        return Ok(None);
    };
    if doc.dirty
        || doc
            .buffer
            .as_ref()
            .is_none_or(|buffer| buffer.serialize().as_bytes() != bytes)
    {
        return Err(io::Error::other("The created document was edited"));
    }
    Ok(Some(doc.id))
}

fn check_file(
    file: &FileRecord,
    path: &Path,
    documents: &Documents,
    direction: Direction,
) -> io::Result<Member> {
    check_merge_paths(documents, path)?;
    if let Some(open) = &file.open
        && let Some(doc) = documents.get(open.id)
    {
        if doc.history.version() != open.version(direction)
            || doc.read_only_reason.is_some()
            || doc
                .key()
                .is_none_or(|key| key.path() != path && key.path() != file.path)
            || doc
                .buffer
                .as_ref()
                .is_none_or(|buffer| buffer.serialize().as_bytes() != file.bytes(direction))
        {
            return Err(io::Error::other(
                "Open document changed since the refactoring",
            ));
        }
        let save = open.saved && !doc.dirty;
        if save {
            let baseline = file.disk.as_ref().unwrap();
            if doc.file.as_ref().map(|disk| disk.known_mtime()) != Some(baseline.modified()) {
                return Err(io::Error::other("Open document save baseline changed"));
            }
            existing_at(path, baseline)?;
        }
        return Ok(Member::Open { save });
    }
    if documents
        .tabs
        .iter()
        .any(|doc| doc.view.is_none() && doc.matches_file_path(path))
    {
        return Err(io::Error::other("File was reopened after the refactoring"));
    }
    let stamp = matches_bytes(path, file.bytes(direction))?;
    if file.open.is_none()
        && file
            .disk
            .as_ref()
            .is_some_and(|expected| *expected != stamp)
    {
        return Err(io::Error::other(
            "File changed on disk since the refactoring",
        ));
    }
    Ok(Member::Disk(stamp))
}

fn replay_open(
    file: &mut FileRecord,
    documents: &mut Documents,
    direction: Direction,
    save: &mut bool,
    now: Duration,
) -> Result<(), (ApplyError, bool)> {
    let open = file.open.as_ref().unwrap();
    let doc = documents
        .get_mut(open.id)
        .ok_or_else(|| (ApplyError::at(&file.path, "Document closed"), false))?;
    if doc.history.version() != open.version(direction) {
        return Err((
            ApplyError::at(&file.path, "Document changed before history replay"),
            false,
        ));
    }
    if *save {
        existing_at(&file.path, file.disk.as_ref().unwrap())
            .map_err(|err| (ApplyError::at(&file.path, err), false))?;
    }
    for group in 0..open.groups {
        let result = doc
            .apply(direction.edit(), EditKind::Isolated, now)
            .map_err(|reason| (ApplyError::at(&file.path, reason), group > 0))?;
        if result.is_empty() {
            return Err((
                ApplyError::at(&file.path, "Document history entry is unavailable"),
                group > 0,
            ));
        }
    }
    let version = open.version(direction.opposite());
    if doc.history.version() != version {
        return Err((
            ApplyError::at(&file.path, "Document history changed during replay"),
            true,
        ));
    }
    if *save {
        let request = SaveRequest {
            id: open.id,
            history_version: version,
            path: file.path.clone(),
            expected: file.disk.clone().unwrap(),
            before: match direction {
                Direction::Undo => file.after.clone(),
                Direction::Redo => file.before.clone(),
            },
        };
        let (published, result) = request.run(documents);
        *save = published.is_some();
        if let Some(published) = published {
            file.disk = Some(published.0);
        }
        result.map_err(|error| (ApplyError::at(&file.path, error), true))?;
    }
    Ok(())
}

#[derive(Default)]
pub struct WorkspaceHistory {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    revision: u64,
}
impl WorkspaceHistory {
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub fn record(&mut self, entry: Entry) {
        if entry.touched_paths().next().is_some() {
            self.undo.push(entry);
            self.redo.clear();
            self.revision += 1;
        }
    }

    pub(crate) fn can_continue_plan(
        &self,
        revision: u64,
        plan: &super::EditPlan,
        documents: &Documents,
    ) -> bool {
        self.revision == revision
            && self.undo.last().is_some_and(|previous| {
                previous.root == plan.root
                    && previous.resources.is_empty()
                    && plan.ops.is_empty()
                    && plan.files.iter().all(|file| {
                        let Some(old) = previous
                            .files
                            .iter()
                            .find(|old| old.path == file.key.path())
                        else {
                            return true;
                        };
                        let before = file.before.serialize();
                        old.after.as_ref() == before.as_bytes()
                            && match (&old.open, &file.target) {
                                (Some(old), super::Target::Open { id, .. }) => {
                                    old.id == *id
                                        && old.saved == file.open_mtime.is_some()
                                        && documents
                                            .get(*id)
                                            .is_some_and(|doc| old.after == doc.history.version())
                                }
                                (None, super::Target::Disk { .. }) => true,
                                _ => false,
                            }
                    })
            })
    }

    /// Continue the last transaction (extract followed immediately by rename).
    /// Fall back to recording a separate step when intervening edits broke it.
    pub fn continue_entry(&mut self, mut next: Entry) -> bool {
        let Some(previous) = self.undo.last_mut() else {
            self.record(next);
            return false;
        };
        if previous.root != next.root
            || !previous.resources.is_empty()
            || !next.resources.is_empty()
            || next.files.iter().any(|new| {
                previous
                    .files
                    .iter()
                    .find(|old| old.path == new.path)
                    .is_some_and(|old| !can_continue(old, new))
            })
        {
            self.record(next);
            return false;
        }
        for new in next.files.drain(..) {
            if let Some(old) = previous.files.iter_mut().find(|old| old.path == new.path) {
                old.after = new.after;
                old.disk = new.disk;
                if let (Some(old), Some(new)) = (&mut old.open, new.open) {
                    old.after = new.after;
                    old.groups += new.groups;
                    old.saved |= new.saved;
                }
            } else {
                previous.files.push(new);
            }
        }
        self.redo.clear();
        self.revision += 1;
        true
    }

    pub fn newest(&self, direction: Direction) -> Option<&Entry> {
        match direction {
            Direction::Undo => self.undo.last(),
            Direction::Redo => self.redo.last(),
        }
    }

    pub fn candidate(
        &self,
        doc: DocumentId,
        history_version: u64,
        direction: Direction,
    ) -> Option<&Entry> {
        let stack = match direction {
            Direction::Undo => &self.undo,
            Direction::Redo => &self.redo,
        };
        stack.iter().rev().find(|entry| {
            entry.files.iter().any(|file| {
                file.open.as_ref().is_some_and(|open| {
                    open.id == doc && open.version(direction) == history_version
                })
            })
        })
    }

    pub fn replay(
        &mut self,
        documents: &mut Documents,
        direction: Direction,
        others: bool,
        now: Duration,
    ) -> Result<Vec<Conflict>, ApplyError> {
        let (from, to) = match direction {
            Direction::Undo => (&mut self.undo, &mut self.redo),
            Direction::Redo => (&mut self.redo, &mut self.undo),
        };
        let Some(entry) = from.last_mut() else {
            return Ok(Vec::new());
        };
        let mode = if others {
            ReplayMode::Others
        } else {
            ReplayMode::All
        };
        let report = entry.replay(documents, direction, mode, now)?;
        to.push(from.pop().unwrap());
        self.rebind_baselines(&report);
        self.revision += 1;
        Ok(report.conflicts)
    }

    pub(crate) fn replayed_renames(&self, direction: Direction) -> Vec<(PathBuf, PathBuf)> {
        // The replay moved the entry to the opposite stack and dropped skipped resources.
        let Some(entry) = self.newest(direction.opposite()) else {
            return Vec::new();
        };
        let mut renames = entry
            .resources
            .iter()
            .filter_map(|resource| {
                let FsOp::Rename { from, to } = &resource.op else {
                    return None;
                };
                Some(match direction {
                    Direction::Undo => (to.clone(), from.clone()),
                    Direction::Redo => (from.clone(), to.clone()),
                })
            })
            .collect::<Vec<_>>();
        if direction == Direction::Undo {
            renames.reverse();
        }
        renames
    }

    pub(super) fn rebind_baselines(&mut self, report: &ReplayReport) {
        for change in &report.baselines {
            for entry in self.undo.iter_mut().chain(self.redo.iter_mut()) {
                for file in entry
                    .files
                    .iter_mut()
                    .filter(|file| file.path == change.path)
                {
                    for baseline in [&mut file.disk, &mut file.prior] {
                        if baseline.as_ref() == Some(&change.before) {
                            *baseline = Some(change.after.clone());
                        }
                    }
                }
                for resource in &mut entry.resources {
                    let (path, to) = resource.op.paths();
                    if (path == change.path || to == Some(change.path.as_path()))
                        && resource.stamp.as_ref() == Some(&change.before)
                    {
                        resource.stamp = Some(change.after.clone());
                    }
                }
            }
        }
    }
}

fn can_continue(old: &FileRecord, new: &FileRecord) -> bool {
    old.after == new.before
        && match (&old.open, &new.open) {
            (Some(old), Some(new)) => {
                old.id == new.id && old.after == new.before && old.saved == new.saved
            }
            (None, None) => true,
            _ => false,
        }
}
