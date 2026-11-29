use crate::{
    HistoryError, HistoryStore, Retention, Revision,
    store::{Entry, MAX_FILE_BYTES, create_durable_dir, read_index, valid_hash, write_index},
    worker::Observation,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap, HashSet, hash_map},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    time::SystemTime,
};
use tempest_project::path_key;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Save,
    Baseline,
    External,
    Refactor,
    Vcs,
    Revert,
    Label,
    Delete,
    Rename,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Event {
    pub id: u64,
    pub at_ms: u64,
    pub kind: EventKind,
    pub group: u64,
    pub path: Option<PathBuf>,
    pub index: Option<String>,
    pub object: Option<String>,
    pub len: u64,
    pub label: Option<String>,
    pub from: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileRevision {
    pub revision: Revision,
    pub object: String,
    pub path: PathBuf,
    pub kind: Option<EventKind>,
    pub label: Option<String>,
    pub group: Option<u64>,
}

#[derive(Clone, Copy)]
pub enum Capture<'a> {
    Content { path: &'a Path, bytes: &'a [u8] },
    Baseline { path: &'a Path, bytes: &'a [u8] },
    Existing { path: &'a Path, id: u64 },
    Deleted { path: &'a Path },
    Renamed { from: &'a Path, to: &'a Path },
    ExternalPath { path: &'a Path },
}

/// A project log backed by the shared per-user index and object store.
pub struct ProjectHistory {
    store: HistoryStore,
    root: PathBuf,
    log: PathBuf,
}

struct PendingIndex {
    entries: Vec<Entry>,
    changed: bool,
}

impl ProjectHistory {
    pub fn open(
        app_support: &Path,
        canonical_root: &Path,
        retention: Retention,
    ) -> Result<Self, HistoryError> {
        Self::open_with_clock(app_support, canonical_root, retention, SystemTime::now)
    }

    pub fn open_with_clock(
        app_support: &Path,
        canonical_root: &Path,
        retention: Retention,
        clock: fn() -> SystemTime,
    ) -> Result<Self, HistoryError> {
        let root = canonical_root.canonicalize()?;
        let store = HistoryStore::open_with_clock(app_support, retention, clock)?;
        let log = store
            .root
            .join("projects")
            .join(path_key(&root))
            .join("events.jsonl");
        Ok(Self { store, root, log })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn storable(bytes: &[u8]) -> bool {
        Self::storable_len(bytes.len() as u64)
            && !bytes.contains(&0)
            && std::str::from_utf8(bytes).is_ok()
    }

    pub fn storable_len(len: u64) -> bool {
        len <= MAX_FILE_BYTES
    }

    pub fn record(
        &self,
        kind: EventKind,
        label: Option<&str>,
        captures: &[Capture<'_>],
    ) -> Result<Option<u64>, HistoryError> {
        let lock = self.store.lock_file()?;
        lock.lock()?;
        self.record_locked(kind, label, captures)
    }

    /// Record a save and preserve any disk change that preceded it.
    pub fn record_save(
        &self,
        path: &Path,
        before: Option<&[u8]>,
        post: &[u8],
    ) -> Result<(), HistoryError> {
        let path = &checked_path(path)?;
        let lock = self.store.lock_file()?;
        lock.lock()?;
        let mut captures = Vec::new();
        if let Some(before) = before {
            let object = format!("{:x}", Sha256::digest(before));
            match self.revision_object_at(path, u64::MAX)? {
                None => captures.push(Capture::Baseline {
                    path,
                    bytes: before,
                }),
                Some(newest) if newest != object => {
                    self.record_locked(
                        EventKind::External,
                        None,
                        &[Capture::Content {
                            path,
                            bytes: before,
                        }],
                    )?;
                }
                Some(_) => {}
            }
        }
        captures.push(Capture::Content { path, bytes: post });
        self.record_locked(EventKind::Save, None, &captures)?;
        Ok(())
    }

    fn record_locked(
        &self,
        kind: EventKind,
        label: Option<&str>,
        captures: &[Capture<'_>],
    ) -> Result<Option<u64>, HistoryError> {
        let group = self.store.next_id(self.store.last_id()?)?;
        let at_ms = self.store.now_ms();
        let mut last = group;
        let mut events = Vec::new();
        let mut indexes = HashMap::new();

        if captures.is_empty() && kind == EventKind::Label && label.is_some() {
            events.push(Event::new(group, at_ms, kind, label));
        }

        for capture in captures {
            let (path, bytes, kind, id) = match *capture {
                Capture::Content { path, bytes } => (path, Some(bytes), kind, None),
                Capture::Baseline { path, bytes } => (path, Some(bytes), EventKind::Baseline, None),
                Capture::Existing { path, id } => (path, None, kind, Some(id)),
                Capture::Deleted { path } => (path, None, EventKind::Delete, None),
                Capture::Renamed { from, to } => {
                    let mut event = Event::new(group, at_ms, EventKind::Rename, label);
                    event.from = Some(checked_path(from)?);
                    event.path = Some(checked_path(to)?);
                    events.push(event);
                    continue;
                }
                Capture::ExternalPath { path } => {
                    let mut event = Event::new(group, at_ms, EventKind::External, label);
                    event.path = Some(checked_path(path)?);
                    events.push(event);
                    continue;
                }
            };
            if bytes.is_some_and(|bytes| !Self::storable(bytes)) {
                continue;
            }
            let path = checked_path(path)?;
            let index = self.file_index(&path)?;
            let pending = match indexes.entry(index.clone()) {
                hash_map::Entry::Occupied(slot) => slot.into_mut(),
                hash_map::Entry::Vacant(slot) => {
                    let entries = self.store.index_for_record(&index)?;
                    slot.insert(PendingIndex {
                        entries,
                        changed: false,
                    })
                }
            };
            if let Some(bytes) = bytes {
                let object = self.store.store_blob(bytes)?;
                if pending
                    .entries
                    .first()
                    .is_some_and(|entry| entry.object == object)
                {
                    if !matches!(
                        kind,
                        EventKind::External
                            | EventKind::Refactor
                            | EventKind::Vcs
                            | EventKind::Revert
                    ) {
                        continue;
                    }
                } else {
                    last = self.store.next_id(last)?;
                    let revision = Revision {
                        id: last,
                        saved_at_ms: at_ms,
                        len: bytes.len() as u64,
                    };
                    pending.entries.insert(0, Entry { revision, object });
                    pending.changed = true;
                }
            }
            let entry = match id {
                Some(id) => pending.entries.iter().find(|entry| entry.revision.id == id),
                None => pending.entries.first(),
            };
            if let Some(entry) = entry {
                let mut event = Event::new(group, at_ms, kind, label);
                event.attach(path, &index, entry);
                events.push(event);
            } else if kind == EventKind::Delete {
                let mut event = Event::new(group, at_ms, kind, label);
                event.path = Some(path);
                events.push(event);
            }
        }

        if events.is_empty() {
            return Ok(None);
        }
        // Publish indexes before the log so each appended line points to a durable revision.
        self.store.reserve_through(last)?;
        for (path, index) in indexes {
            if index.changed {
                write_index(&path, &index.entries)?;
            }
        }
        self.append_locked(&events)?;
        self.store.prune_if_due_locked()?;
        Ok(Some(group))
    }

    pub(crate) fn watcher_revision(
        &self,
        path: &Path,
        renames: &mut Option<Vec<(Event, u64)>>,
    ) -> Result<Option<String>, HistoryError> {
        if let Some(object) = self.revision_object_at(path, u64::MAX)? {
            return Ok(Some(object));
        }
        if renames.is_none() {
            let bytes = match fs::read(&self.log) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
                Err(error) => return Err(error.into()),
            };
            let mut group = 0;
            let mut through = 0;
            *renames = Some(
                bytes
                    .split(|byte| *byte == b'\n')
                    .filter_map(Event::parse_line)
                    .filter_map(|event| {
                        if group != event.group {
                            group = event.group;
                            through = group;
                        }
                        through = through.max(event.id);
                        (event.kind == EventKind::Rename).then_some((event, through))
                    })
                    .collect(),
            );
        }
        let mut path = path.to_owned();
        for (rename, through) in renames.as_ref().unwrap().iter().rev() {
            if let Some(from) = rename.renamed_from(&path) {
                if let Some(object) = self.revision_object_at(&from, *through)? {
                    return Ok(Some(object));
                }
                path = from;
            }
        }
        Ok(None)
    }

    fn revision_object_at(
        &self,
        path: &Path,
        through: u64,
    ) -> Result<Option<String>, HistoryError> {
        match read_index(&self.file_index(path)?) {
            Ok(entries) => Ok(entries
                .into_iter()
                .flatten()
                .find(|entry| entry.revision.id <= through)
                .map(|entry| entry.object)),
            Err(HistoryError::Corrupt(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn record_observed(
        &self,
        observed: &[Observation<'_>],
    ) -> Result<Option<u64>, HistoryError> {
        if observed.is_empty() {
            return Ok(None);
        }
        let lock = self.store.lock_file()?;
        lock.lock()?;
        let known_files: BTreeSet<_> = if observed
            .iter()
            .any(|item| matches!(item, Observation::Removed(_)))
        {
            self.events_locked()?
                .into_iter()
                .filter_map(|event| event.index.and(event.path))
                .collect()
        } else {
            BTreeSet::new()
        };

        let mut captures = Vec::new();
        let mut deletions = HashSet::new();
        for observation in observed {
            match observation {
                Observation::PathOnly(path) => captures.push(Capture::ExternalPath { path }),
                Observation::Changed {
                    path,
                    before,
                    bytes,
                    object,
                } => {
                    let index = self.file_index(path)?;
                    let entries = self.store.index_for_record(&index)?;
                    if entries.first().is_some_and(|entry| entry.object == *object) {
                        continue;
                    }
                    if entries.is_empty()
                        && let Some(bytes) = before
                    {
                        captures.push(Capture::Baseline { path, bytes });
                    }
                    captures.push(Capture::Content { path, bytes });
                }
                Observation::Removed(path) => {
                    let mut matching = known_files
                        .range(path.to_path_buf()..)
                        .map(PathBuf::as_path)
                        .take_while(|file| file.starts_with(path))
                        .peekable();
                    if matching.peek().is_none() && deletions.insert(*path) {
                        captures.push(Capture::Deleted { path });
                    }
                    for file in matching {
                        if deletions.insert(file) {
                            captures.push(Capture::Deleted { path: file });
                        }
                    }
                }
            }
        }
        self.record_locked(EventKind::External, None, &captures)
    }

    pub fn tag_newest(
        &self,
        kind: EventKind,
        label: &str,
        path: &Path,
    ) -> Result<bool, HistoryError> {
        self.tag(kind, label, path, None)
    }

    /// Label the revision captured by an operation, even if a later one exists.
    pub fn tag_revision(
        &self,
        kind: EventKind,
        label: &str,
        path: &Path,
        id: u64,
    ) -> Result<bool, HistoryError> {
        self.tag(kind, label, path, Some(id))
    }

    fn tag(
        &self,
        kind: EventKind,
        label: &str,
        path: &Path,
        id: Option<u64>,
    ) -> Result<bool, HistoryError> {
        let path = checked_path(path)?;
        let lock = self.store.lock_file()?;
        lock.lock()?;
        let index = self.file_index(&path)?;
        let entries = read_index(&index)?.unwrap_or_default();
        let entry = match id {
            None => entries.first(),
            Some(id) => entries.iter().find(|entry| entry.revision.id == id),
        };
        let Some(entry) = entry else {
            return Ok(false);
        };
        let group = self.store.next_id(self.store.last_id()?)?;
        let mut event = Event::new(group, self.store.now_ms(), kind, Some(label));
        event.attach(path, &index, entry);
        self.store.reserve_through(group)?;
        self.append_locked(&[event])?;
        self.store.prune_if_due_locked()?;
        Ok(true)
    }

    /// List events in order of recording.
    pub fn events(&self) -> Result<Vec<Event>, HistoryError> {
        let lock = self.store.lock_file()?;
        lock.lock_shared()?;
        self.events_locked()
    }

    fn events_locked(&self) -> Result<Vec<Event>, HistoryError> {
        let bytes = match fs::read(&self.log) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut events = Vec::new();
        let mut indexes = HashMap::new();
        for event in bytes
            .split(|byte| *byte == b'\n')
            .filter_map(Event::parse_line)
        {
            if let Some(index) = &event.index {
                let entries = match indexes.entry(index.clone()) {
                    hash_map::Entry::Occupied(slot) => slot.into_mut(),
                    hash_map::Entry::Vacant(slot) => {
                        let entries = match read_index(&self.store.index_path_for_key(index)) {
                            Ok(entries) => entries.unwrap_or_default(),
                            Err(HistoryError::Corrupt(_)) => Vec::new(),
                            Err(error) => return Err(error),
                        };
                        slot.insert(entries)
                    }
                };
                if !event.references(entries) {
                    continue;
                }
            }
            events.push(event);
        }
        Ok(events)
    }

    /// List newest revisions first, following each recorded rename back in time.
    pub fn revisions(&self, path: &Path) -> Result<Vec<FileRevision>, HistoryError> {
        let mut path = checked_path(path)?;
        let lock = self.store.lock_file()?;
        lock.lock_shared()?;
        let events = self.events_locked()?;
        let mut earlier = events.as_slice();
        let mut through_id = u64::MAX;
        let mut revisions = Vec::new();

        loop {
            let mut tags = HashMap::new();
            let mut key = None;
            for event in earlier
                .iter()
                .filter(|event| event.path.as_deref() == Some(&path))
            {
                if let Some(index) = event.index.as_deref() {
                    key = Some(index);
                    tags.insert(event.id, event);
                }
            }
            let index = match key {
                Some(key) => self.store.index_path_for_key(key),
                None => self.file_index(&path)?,
            };
            if let Some(entries) = read_index(&index)? {
                revisions.extend(
                    entries
                        .into_iter()
                        .filter(|entry| entry.revision.id <= through_id)
                        .map(|entry| {
                            let event = tags.get(&entry.revision.id);
                            FileRevision {
                                revision: entry.revision,
                                object: entry.object,
                                path: path.clone(),
                                kind: event.map(|event| event.kind),
                                label: event.and_then(|event| event.label.clone()),
                                group: event.map(|event| event.group),
                            }
                        }),
                );
            }
            let Some((position, from)) =
                earlier
                    .iter()
                    .enumerate()
                    .rev()
                    .find_map(|(position, event)| {
                        event.renamed_from(&path).map(|from| (position, from))
                    })
            else {
                break;
            };
            let group = earlier[position].group;
            earlier = &earlier[..position];
            // Captures before the rename in its own group can have IDs beyond the group ID.
            through_id = earlier
                .iter()
                .rev()
                .take_while(|event| event.group == group)
                .fold(group, |last, event| last.max(event.id));
            path = from;
        }

        revisions.sort_by_key(|file| std::cmp::Reverse(file.revision.id));
        revisions.dedup_by_key(|file| file.revision.id);
        Ok(revisions)
    }

    pub fn content(&self, object: &str, len: u64) -> Result<Vec<u8>, HistoryError> {
        if !valid_hash(object) || !Self::storable_len(len) {
            return Err(HistoryError::Corrupt(
                "invalid object key or length".to_owned(),
            ));
        }
        let lock = self.store.lock_file()?;
        lock.lock_shared()?;
        self.store.read_blob(object, len)
    }

    pub fn prune(&self) -> Result<(), HistoryError> {
        self.store.prune()
    }

    fn file_index(&self, path: &Path) -> io::Result<PathBuf> {
        let absolute = self.root.join(path);
        match self.store.index_path(&absolute) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Ok(self.store.index_path_for_key(&path_key(&absolute)))
            }
            result => result,
        }
    }

    fn append_locked(&self, events: &[Event]) -> io::Result<()> {
        let parent = self.log.parent().expect("log has a project directory");
        if !parent.is_dir() {
            create_durable_dir(parent, 0o700)?;
        }
        let new_log = !self.log.exists();
        let mut log = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&self.log)?;
        let mut bytes = Vec::new();
        if log.metadata()?.len() != 0 {
            log.seek(SeekFrom::End(-1))?;
            let mut tail = [0];
            log.read_exact(&mut tail)?;
            if tail[0] != b'\n' {
                bytes.push(b'\n');
            }
        }
        for event in events {
            serde_json::to_writer(&mut bytes, event)?;
            bytes.push(b'\n');
        }
        log.write_all(&bytes)?;
        log.sync_all()?;
        if new_log {
            File::open(parent)?.sync_all()?;
        }
        Ok(())
    }
}

impl Event {
    pub(crate) fn parse_line(line: &[u8]) -> Option<Self> {
        serde_json::from_slice::<Self>(line)
            .ok()
            .filter(Self::valid)
    }

    pub(crate) fn references(&self, entries: &[Entry]) -> bool {
        entries
            .binary_search_by(|entry| self.id.cmp(&entry.revision.id))
            .is_ok_and(|position| {
                let entry = &entries[position];
                self.object.as_deref() == Some(&entry.object) && self.len == entry.revision.len
            })
    }

    fn new(group: u64, at_ms: u64, kind: EventKind, label: Option<&str>) -> Self {
        Self {
            id: 0,
            at_ms,
            kind,
            group,
            path: None,
            index: None,
            object: None,
            len: 0,
            label: label.map(str::to_owned),
            from: None,
        }
    }

    fn attach(&mut self, path: PathBuf, index: &Path, entry: &Entry) {
        self.id = entry.revision.id;
        self.path = Some(path);
        self.index = index
            .file_stem()
            .and_then(|name| name.to_str())
            .map(str::to_owned);
        self.object = Some(entry.object.clone());
        self.len = entry.revision.len;
    }

    fn valid(&self) -> bool {
        if self.group == 0
            || self.path.as_deref().is_some_and(|path| !relative(path))
            || self.from.as_deref().is_some_and(|path| !relative(path))
        {
            return false;
        }
        if self.id != 0 {
            return self.path.is_some()
                && self.from.is_none()
                && self.index.as_deref().is_some_and(valid_hash)
                && self.object.as_deref().is_some_and(valid_hash);
        }
        self.len == 0
            && self.index.is_none()
            && self.object.is_none()
            && match self.kind {
                EventKind::Label => self.path.is_none() && self.from.is_none(),
                EventKind::Rename => self.path.is_some() && self.from.is_some(),
                EventKind::External | EventKind::Delete => {
                    self.path.is_some() && self.from.is_none()
                }
                _ => false,
            }
    }

    fn renamed_from(&self, path: &Path) -> Option<PathBuf> {
        let suffix = path.strip_prefix(self.path.as_deref()?).ok()?;
        Some(self.from.as_deref()?.join(suffix))
    }
}

fn relative(path: &Path) -> bool {
    path.to_str()
        .is_some_and(|text| !text.is_empty() && !text.contains('\0'))
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

pub(crate) fn checked_path(path: &Path) -> io::Result<PathBuf> {
    if relative(path) {
        Ok(path.components().collect())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a project-relative history path",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::test_atomic_writes;

    #[test]
    fn saving_reads_only_the_target_index() {
        let support = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let history =
            ProjectHistory::open(support.path(), project.path(), Retention::default()).unwrap();
        let paths: Vec<_> = (0..2000)
            .map(|n| PathBuf::from(format!("{n}.ts")))
            .collect();
        let captures: Vec<_> = paths
            .iter()
            .map(|path| Capture::Content {
                path,
                bytes: b"old",
            })
            .collect();
        history.record(EventKind::Save, None, &captures).unwrap();

        let reads = crate::store::test_index_reads(|| {
            history
                .record_save(&paths[0], Some(b"old"), b"new")
                .unwrap();
        });
        assert!(
            reads <= 3,
            "saving should read at most three indexes, read {reads}"
        );
        let events = history.events().unwrap();
        assert_eq!(events.len(), 2001);
        assert_eq!(events.last().unwrap().kind, EventKind::Save);
    }

    #[test]
    fn grouped_capture_writes_the_counter_once_and_each_index_and_blob_once() {
        let app_support = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let history =
            ProjectHistory::open(app_support.path(), project.path(), Retention::default()).unwrap();

        let writes = test_atomic_writes(|| {
            history
                .record(
                    EventKind::Refactor,
                    None,
                    &[
                        Capture::Baseline {
                            path: Path::new("a.ts"),
                            bytes: b"shared",
                        },
                        Capture::Content {
                            path: Path::new("a.ts"),
                            bytes: b"changed",
                        },
                        Capture::Content {
                            path: Path::new("b.ts"),
                            bytes: b"shared",
                        },
                    ],
                )
                .unwrap()
                .unwrap();
        });

        assert_eq!(writes.len(), 5);
        assert_eq!(
            writes
                .iter()
                .filter(|path| path.ends_with("last-id"))
                .count(),
            1
        );
        let indexes: Vec<_> = writes
            .iter()
            .filter(|path| path.parent().unwrap().ends_with("files"))
            .collect();
        assert_eq!(indexes.len(), 2);
        assert_ne!(indexes[0], indexes[1]);
        assert_eq!(history.events().unwrap().len(), 3);
    }
}
