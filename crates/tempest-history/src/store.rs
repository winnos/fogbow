use crate::{HistoryError, Retention, Revision, Side};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tempest_diff::{Hunk, diff_lines};
use tempest_project::{atomic, path_key};

pub(crate) const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// A per-user history store shared by all projects under the given app-support directory.
pub struct HistoryStore {
    pub(crate) root: PathBuf,
    pub(crate) retention: Retention,
    pub(crate) clock: fn() -> SystemTime,
    pub(crate) last_prune: Mutex<Option<Instant>>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Entry {
    #[serde(flatten)]
    pub(crate) revision: Revision,
    pub(crate) object: String,
}

impl HistoryStore {
    pub fn open(app_support: &Path, retention: Retention) -> Result<Self, HistoryError> {
        Self::open_with_clock(app_support, retention, SystemTime::now)
    }

    pub(crate) fn open_with_clock(
        app_support: &Path,
        retention: Retention,
        clock: fn() -> SystemTime,
    ) -> Result<Self, HistoryError> {
        create_durable_dir(app_support, 0o777)?;
        let history = app_support.join("local-history");
        create_durable_dir(&history, 0o700)?;
        let root = history.join("v1");
        create_durable_dir(&root, 0o777)?;
        create_durable_dir(&root.join("files"), 0o777)?;
        create_durable_dir(&root.join("objects"), 0o777)?;
        let store = Self {
            root: root.canonicalize()?,
            retention,
            clock,
            last_prune: Mutex::new(None),
        };
        let lock = store.lock_file()?;
        lock.lock()?;
        store.prune_if_due_locked()?;
        Ok(store)
    }

    pub fn accepts_size(size: usize) -> bool {
        size as u64 <= MAX_FILE_BYTES
    }

    pub fn record(&self, path: &Path, bytes: &[u8]) -> Result<Option<Revision>, HistoryError> {
        if !Self::accepts_size(bytes.len()) {
            return Ok(None);
        }
        let index = self.index_path(path)?;
        let lock = self.lock_file()?;
        lock.lock()?;
        let recorded = self.record_locked(&index, bytes)?;
        self.prune_if_due_locked()?;
        Ok(recorded)
    }

    fn record_locked(&self, index: &Path, bytes: &[u8]) -> Result<Option<Revision>, HistoryError> {
        let mut entries = self.index_for_record(index)?;
        let object = self.store_blob(bytes)?;
        if entries.first().is_some_and(|entry| entry.object == object) {
            return Ok(None);
        }
        let revision = Revision {
            id: self.allocate_id()?,
            saved_at_ms: self.now_ms(),
            len: bytes.len() as u64,
        };
        entries.insert(0, Entry { revision, object });
        write_index(index, &entries)?;
        Ok(Some(revision))
    }

    pub(crate) fn index_for_record(&self, index: &Path) -> Result<Vec<Entry>, HistoryError> {
        match read_index(index) {
            Ok(entries) => Ok(entries.unwrap_or_default()),
            Err(HistoryError::Corrupt(_)) => {
                quarantine(index, self.now_ms())?;
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn store_blob(&self, bytes: &[u8]) -> Result<String, HistoryError> {
        let object = hash(bytes);
        match self.read_blob(&object, bytes.len() as u64) {
            Ok(_) => {}
            Err(HistoryError::Corrupt(_)) => {
                let shard = self.root.join("objects").join(&object[..2]);
                create_durable_dir(&shard, 0o777)?;
                atomic_write(&shard.join(&object[2..]), bytes)?;
            }
            Err(error) => return Err(error),
        }
        Ok(object)
    }

    /// List revisions in reverse order of recording.
    pub fn revisions(&self, path: &Path) -> Result<Vec<Revision>, HistoryError> {
        let index = self.index_path(path)?;
        let lock = self.lock_file()?;
        lock.lock_shared()?;
        Ok(read_index(&index)?
            .unwrap_or_default()
            .into_iter()
            .map(|entry| entry.revision)
            .collect())
    }

    pub fn content(&self, path: &Path, id: u64) -> Result<Vec<u8>, HistoryError> {
        let index = self.index_path(path)?;
        let lock = self.lock_file()?;
        lock.lock_shared()?;
        self.content_locked(&index, id)
    }

    fn content_locked(&self, index: &Path, id: u64) -> Result<Vec<u8>, HistoryError> {
        let entries = read_index(index)?.unwrap_or_default();
        let entry = entries
            .iter()
            .find(|entry| entry.revision.id == id)
            .ok_or(HistoryError::NoSuchRevision)?;
        self.read_blob(&entry.object, entry.revision.len)
    }

    /// Restore the selected bytes, snapshotting the current file first if it exists.
    pub fn restore(&self, path: &Path, id: u64) -> Result<(), HistoryError> {
        let index = self.index_path(path)?;
        let lock = self.lock_file()?;
        lock.lock()?;
        let selected = self.content_locked(&index, id)?;
        match File::open(path) {
            Ok(file) => {
                let mut current = Vec::new();
                file.take(MAX_FILE_BYTES + 1).read_to_end(&mut current)?;
                if current.len() as u64 > MAX_FILE_BYTES {
                    return Err(HistoryError::TooLarge);
                }
                self.record_locked(&index, &current)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        atomic::write(path, &selected)?;
        Ok(())
    }

    /// Compare revisions or caller-supplied bytes as text lines.
    pub fn diff(
        &self,
        path: &Path,
        old: Side<'_>,
        new: Side<'_>,
    ) -> Result<Vec<Hunk>, HistoryError> {
        let (old, new) = match (old, new) {
            (Side::Content(old), Side::Content(new)) => return diff_contents(old, new),
            (old, new) => {
                let index = self.index_path(path)?;
                let lock = self.lock_file()?;
                lock.lock_shared()?;
                let load = |side| match side {
                    Side::Revision(id) => self.content_locked(&index, id).map(Cow::Owned),
                    Side::Content(bytes) => Ok(Cow::Borrowed(bytes)),
                };
                (load(old)?, load(new)?)
            }
        };
        diff_contents(&old, &new)
    }

    pub(crate) fn lock_file(&self) -> io::Result<File> {
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.root.join("history.lock"))
    }

    pub(crate) fn now_ms(&self) -> u64 {
        (self.clock)()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }

    pub(crate) fn index_path(&self, path: &Path) -> io::Result<PathBuf> {
        let name = path.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "history path has no file name")
        })?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        Ok(self.index_path_for_key(&path_key(&parent.canonicalize()?.join(name))))
    }

    pub(crate) fn index_path_for_key(&self, key: &str) -> PathBuf {
        self.root.join("files").join(format!("{key}.json"))
    }

    pub(crate) fn object_path(&self, object: &str) -> PathBuf {
        self.root
            .join("objects")
            .join(&object[..2])
            .join(&object[2..])
    }

    pub(crate) fn read_blob(&self, object: &str, len: u64) -> Result<Vec<u8>, HistoryError> {
        let blob = self.object_path(object);
        let file = match File::open(&blob) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(corrupt(&blob, error));
            }
            Err(error) => return Err(error.into()),
        };
        if file.metadata()?.len() != len {
            return Err(corrupt(&blob, "incorrect object length"));
        }
        let mut bytes = Vec::new();
        file.take(len + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != len || hash(&bytes) != object {
            return Err(corrupt(&blob, "object hash or length mismatch"));
        }
        Ok(bytes)
    }

    fn allocate_id(&self) -> Result<u64, HistoryError> {
        let id = self.next_id(self.last_id()?)?;
        self.reserve_through(id)?;
        Ok(id)
    }

    pub(crate) fn last_id(&self) -> Result<u64, HistoryError> {
        let counter = self.root.join("last-id");
        match fs::read(&counter) {
            Ok(bytes) => std::str::from_utf8(&bytes)
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|id| *id > 0)
                .ok_or_else(|| corrupt(&counter, "invalid revision counter")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // Existing indexes may contain IDs even if their contents are unreadable.
                if fs::read_dir(self.root.join("files"))?
                    .next()
                    .transpose()?
                    .is_some()
                {
                    Err(corrupt(&counter, "missing revision counter"))
                } else {
                    Ok(0)
                }
            }
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn next_id(&self, last: u64) -> Result<u64, HistoryError> {
        last.checked_add(1)
            .ok_or_else(|| corrupt(&self.root.join("last-id"), "revision IDs exhausted"))
    }

    pub(crate) fn reserve_through(&self, id: u64) -> io::Result<()> {
        // Reserve the ID durably before publishing any revision that uses it.
        atomic_write(&self.root.join("last-id"), id.to_string().as_bytes())
    }
}

// Publish a directory entry durably before using it to publish children.
pub(crate) fn create_durable_dir(path: &Path, mode: u32) -> io::Result<()> {
    let Some(parent) = path.parent() else {
        return fs::create_dir_all(path);
    };
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    if !parent.is_dir() {
        create_durable_dir(parent, mode)?;
    }
    let parent = File::open(parent)?;
    match fs::DirBuilder::new().mode(mode).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => {}
        Err(error) => return Err(error),
    }
    parent.sync_all()
}

fn diff_contents(old: &[u8], new: &[u8]) -> Result<Vec<Hunk>, HistoryError> {
    if old.contains(&0) || new.contains(&0) {
        return Err(HistoryError::Binary);
    }
    Ok(diff_lines(old, new))
}

#[cfg(test)]
thread_local! {
    static INDEX_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn test_index_reads(run: impl FnOnce()) -> usize {
    INDEX_READS.set(0);
    run();
    INDEX_READS.get()
}

pub(crate) fn read_index(path: &Path) -> Result<Option<Vec<Entry>>, HistoryError> {
    #[cfg(test)]
    INDEX_READS.update(|reads| reads + 1);
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(corrupt(path, "expected a regular index file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(corrupt(path, error)),
    }
    let bytes = fs::read(path).map_err(|error| corrupt(path, error))?;
    let entries: Vec<Entry> =
        serde_json::from_slice(&bytes).map_err(|error| corrupt(path, error))?;
    if entries.iter().any(|entry| {
        !valid_hash(&entry.object) || entry.revision.id == 0 || entry.revision.len > MAX_FILE_BYTES
    }) || entries
        .windows(2)
        .any(|pair| pair[0].revision.id <= pair[1].revision.id)
    {
        return Err(corrupt(path, "invalid index entry or revision order"));
    }
    Ok(Some(entries))
}

pub(crate) fn write_index(path: &Path, entries: &[Entry]) -> io::Result<()> {
    let bytes = serde_json::to_vec(entries)?;
    atomic_write(path, &bytes)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    ATOMIC_WRITES.with_borrow_mut(|writes| {
        if let Some(writes) = writes {
            writes.push(path.to_owned());
        }
    });
    atomic::write(path, bytes)
}

#[cfg(test)]
thread_local! {
    static ATOMIC_WRITES: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn test_atomic_writes(run: impl FnOnce()) -> Vec<PathBuf> {
    ATOMIC_WRITES.with(|writes| {
        writes.replace(Some(Vec::new()));
        run();
        writes.take().unwrap()
    })
}

fn quarantine(path: &Path, now_ms: u64) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".corrupt-{now_ms}"));
    let mut backup = PathBuf::from(&name);
    // Fast consecutive failures can share a millisecond. Preserve every copy.
    for suffix in 1u64.. {
        match fs::symlink_metadata(&backup) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
            Ok(_) => {
                let mut unique = name.clone();
                unique.push(format!("-{suffix}"));
                backup = PathBuf::from(unique);
            }
        }
    }
    fs::rename(path, backup)?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing index directory"))?;
    File::open(parent)?.sync_all()
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn corrupt(path: &Path, detail: impl std::fmt::Display) -> HistoryError {
    HistoryError::Corrupt(format!("{}: {detail}", path.display()))
}
