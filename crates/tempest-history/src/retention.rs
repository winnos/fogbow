use crate::{
    Event, HistoryError, HistoryStore,
    store::{Entry, corrupt, read_index, write_index},
};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    ops::Range,
    path::PathBuf,
    time::{Duration, Instant},
};
use tempest_project::atomic;

const DAY_MS: u64 = 86_400_000;
const PRUNE_INTERVAL: Duration = Duration::from_secs(10 * 60);

struct Index {
    path: PathBuf,
    entries: Vec<Entry>,
    original_len: usize,
    quarantined: bool,
}

struct Log {
    path: PathBuf,
    bytes: Vec<u8>,
    lines: Vec<(u64, Range<usize>)>,
}

impl HistoryStore {
    /// Apply retention immediately. If any index is unreadable, preserve all objects
    /// and return `Corrupt` after applying retention to readable active indexes.
    pub fn prune(&self) -> Result<(), HistoryError> {
        let lock = self.lock_file()?;
        lock.lock()?;
        self.start_prune(false)?;
        self.prune_locked()
    }

    pub(crate) fn prune_if_due_locked(&self) -> Result<(), HistoryError> {
        if self.start_prune(true)? {
            match self.prune_locked() {
                // Explicit prune reports the problem; open and record must stay usable
                // so callers can still access healthy indexes and quarantine broken ones.
                Err(HistoryError::Corrupt(_)) => Ok(()),
                result => result,
            }
        } else {
            Ok(())
        }
    }

    fn start_prune(&self, throttle: bool) -> io::Result<bool> {
        let mut last = self
            .last_prune
            .lock()
            .map_err(|_| io::Error::other("history prune timer lock poisoned"))?;
        let now = Instant::now();
        if throttle && last.is_some_and(|then| now.duration_since(then) < PRUNE_INTERVAL) {
            return Ok(false);
        }
        *last = Some(now);
        Ok(true)
    }

    fn prune_locked(&self) -> Result<(), HistoryError> {
        let mut indexes = Vec::new();
        let mut unreadable = None;
        for file in fs::read_dir(self.root.join("files"))? {
            let path = file?.path();
            let quarantined = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(".json.corrupt-"));
            if !quarantined && path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            match read_index(&path) {
                Ok(Some(entries)) => indexes.push(Index {
                    path,
                    original_len: entries.len(),
                    entries,
                    quarantined,
                }),
                Ok(None) => {
                    unreadable.get_or_insert_with(|| corrupt(&path, "index disappeared"));
                }
                Err(error @ HistoryError::Corrupt(_)) => {
                    unreadable.get_or_insert(error);
                }
                Err(error) => return Err(error),
            }
        }

        let cutoff = if self.retention.max_age_days == 0 {
            0
        } else {
            self.now_ms()
                .saturating_sub(u64::from(self.retention.max_age_days) * DAY_MS)
        };
        let (referenced, object_bytes) = self.retain_revisions(&mut indexes, cutoff)?;
        for index in &indexes {
            if index.entries.len() != index.original_len {
                write_index(&index.path, &index.entries)?;
            }
        }
        if let Some(error) = unreadable {
            return Err(error);
        }
        self.prune_logs(&indexes, cutoff, object_bytes)?;
        self.sweep_objects(referenced)?;
        Ok(())
    }

    fn retain_revisions(
        &self,
        indexes: &mut [Index],
        cutoff: u64,
    ) -> Result<(HashSet<PathBuf>, u64), HistoryError> {
        if cutoff != 0 {
            for index in indexes.iter_mut().filter(|index| !index.quarantined) {
                index
                    .entries
                    .retain(|entry| entry.revision.saved_at_ms >= cutoff);
            }
        }

        let cap = self.retention.max_total_bytes;
        let mut total = 0;
        let mut referenced = HashMap::new();
        let mut candidates = Vec::new();
        for (file, index) in indexes.iter().enumerate() {
            for (position, entry) in index.entries.iter().enumerate() {
                let (count, len) = referenced.entry(entry.object.clone()).or_insert_with(|| {
                    total += entry.revision.len;
                    (0, entry.revision.len)
                });
                if *len != entry.revision.len {
                    return Err(corrupt(
                        &index.path,
                        "inconsistent lengths for a shared object",
                    ));
                }
                *count += 1;
                if cap != 0 && !index.quarantined {
                    candidates.push((
                        entry.revision.saved_at_ms,
                        entry.revision.id,
                        file,
                        position,
                    ));
                }
            }
        }
        if cap != 0 && total > cap {
            candidates.sort_unstable();
            let mut evicted = HashSet::new();
            for (_, id, file, position) in candidates {
                let entry = &indexes[file].entries[position];
                let (count, _) = referenced.get_mut(&entry.object).expect("counted above");
                *count -= 1;
                if *count == 0 {
                    referenced.remove(&entry.object);
                    total -= entry.revision.len;
                }
                evicted.insert((file, id));
                if total <= cap {
                    break;
                }
            }
            for (file, index) in indexes.iter_mut().enumerate() {
                index
                    .entries
                    .retain(|entry| !evicted.contains(&(file, entry.revision.id)));
            }
        }
        let objects = referenced
            .into_keys()
            .map(|hash| self.object_path(&hash))
            .collect();
        Ok((objects, total))
    }

    fn prune_logs(&self, indexes: &[Index], cutoff: u64, object_bytes: u64) -> io::Result<()> {
        let projects = match fs::read_dir(self.root.join("projects")) {
            Ok(projects) => projects,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let active: HashMap<_, _> = indexes
            .iter()
            .filter(|index| !index.quarantined)
            .filter_map(|index| Some((index.path.file_stem()?.to_str()?, index.entries.as_slice())))
            .collect();
        let mut logs = Vec::new();
        let mut log_bytes = 0;
        for project in projects {
            let project = project?;
            if !project.file_type()?.is_dir() {
                continue;
            }
            let path = project.path().join("events.jsonl");
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let mut offset = 0;
            let mut lines = Vec::new();
            for line in bytes.split_inclusive(|byte| *byte == b'\n') {
                let range = offset..offset + line.len();
                offset = range.end;
                if let Some(event) = Event::parse_line(line)
                    && event.at_ms >= cutoff
                    && event.index.as_deref().is_none_or(|key| {
                        active
                            .get(key)
                            .is_some_and(|entries| event.references(entries))
                    })
                {
                    log_bytes += range.len() as u64;
                    lines.push((event.group, range));
                }
            }
            logs.push(Log { path, bytes, lines });
        }

        let cap = self.retention.max_total_bytes;
        let available = cap.saturating_sub(object_bytes);
        if cap != 0 && log_bytes > available {
            // Revisions keep their existing retention priority. Spend the remaining
            // budget on event lines, evicting the oldest groups across projects first.
            let mut oldest = Vec::new();
            for (project, log) in logs.iter().enumerate() {
                oldest.extend(
                    log.lines
                        .iter()
                        .enumerate()
                        .map(|(line, (group, _))| (*group, project, line)),
                );
            }
            oldest.sort_unstable();
            for (_, project, line) in oldest {
                let range = &mut logs[project].lines[line].1;
                log_bytes -= std::mem::take(range).len() as u64;
                if log_bytes <= available {
                    break;
                }
            }
        }

        for log in logs {
            let retained_len: usize = log.lines.iter().map(|(_, range)| range.len()).sum();
            if retained_len != log.bytes.len() {
                let mut retained = Vec::with_capacity(retained_len);
                for (_, range) in log.lines {
                    retained.extend_from_slice(&log.bytes[range]);
                }
                atomic::write(&log.path, &retained)?;
            }
        }
        Ok(())
    }

    fn sweep_objects(&self, keep: HashSet<PathBuf>) -> io::Result<()> {
        for shard in fs::read_dir(self.root.join("objects"))? {
            let shard = shard?;
            if shard.file_type()?.is_dir() {
                for object in fs::read_dir(shard.path())? {
                    let object = object?;
                    if object.file_type()?.is_file() && !keep.contains(&object.path()) {
                        fs::remove_file(object.path())?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Retention;
    use sha2::{Digest, Sha256};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn day<const N: u64>() -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(N * DAY_MS)
    }

    #[test]
    fn project_retention_evicts_single_revisions_by_size_and_age() {
        use crate::{Capture, EventKind, ProjectHistory};
        use std::path::Path;
        use std::sync::atomic::{AtomicU64, Ordering};

        static DAY: AtomicU64 = AtomicU64::new(1);
        let clock = || UNIX_EPOCH + Duration::from_millis(DAY.load(Ordering::Relaxed) * DAY_MS);
        let support = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let history = ProjectHistory::open_with_clock(
            support.path(),
            root.path(),
            Retention {
                max_age_days: 7,
                max_total_bytes: 16 * 1024 * 1024,
            },
            clock,
        )
        .unwrap();
        let paths = ["oldest.txt", "middle.txt", "latest.txt"].map(Path::new);
        for (index, path) in paths.iter().enumerate() {
            DAY.store(index as u64 + 1, Ordering::Relaxed);
            let bytes = vec![b'a' + index as u8; 7 * 1024 * 1024];
            history
                .record(
                    EventKind::Save,
                    None,
                    &[Capture::Content {
                        path,
                        bytes: &bytes,
                    }],
                )
                .unwrap();
        }

        history.prune().unwrap();
        assert!(
            history.revisions(paths[0]).unwrap().is_empty(),
            "size cap must evict the oldest file's only revision"
        );
        assert_eq!(history.revisions(paths[1]).unwrap().len(), 1);
        assert_eq!(history.revisions(paths[2]).unwrap().len(), 1);
        DAY.store(11, Ordering::Relaxed);
        history.prune().unwrap();
        for path in paths {
            assert!(
                history.revisions(path).unwrap().is_empty(),
                "age cap must evict {path:?}"
            );
        }
        assert!(history.events().unwrap().is_empty());
    }

    #[test]
    fn expires_only_old_revisions_when_size_limit_is_disabled() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("file.txt");
        let other_path = directory.path().join("other.txt");
        let mut store = HistoryStore::open(
            directory.path(),
            Retention {
                max_age_days: 7,
                max_total_bytes: 0,
            },
        )
        .unwrap();
        store.clock = day::<0>;
        store
            .record(&other_path, b"old only revision")
            .unwrap()
            .unwrap();
        store.clock = day::<22>;
        let old = store.record(&path, b"eight days back").unwrap().unwrap();
        store.clock = day::<24>;
        let recent = store.record(&path, b"six days back").unwrap().unwrap();
        store.clock = day::<30>;
        let latest = store.record(&path, b"today").unwrap().unwrap();

        store.prune().unwrap();

        assert_eq!(store.revisions(&path).unwrap(), [latest, recent]);
        assert!(store.revisions(&other_path).unwrap().is_empty());
        assert!(matches!(
            store.content(&path, old.id),
            Err(HistoryError::NoSuchRevision)
        ));
        let old_hash = format!("{:x}", Sha256::digest(b"eight days back"));
        assert!(!store.object_path(&old_hash).exists());
    }

    #[test]
    fn size_limit_works_with_age_limit_disabled_and_record_prunes_on_interval() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("file.txt");
        let mut store = HistoryStore::open(
            directory.path(),
            Retention {
                max_age_days: 0,
                max_total_bytes: 2,
            },
        )
        .unwrap();
        store.clock = day::<0>;
        let old = store.record(&path, b"a").unwrap().unwrap();
        store.clock = day::<30>;
        let recent = store.record(&path, b"b").unwrap().unwrap();
        store.prune().unwrap();
        assert_eq!(store.revisions(&path).unwrap(), [recent, old]);

        let newest = store.record(&path, b"c").unwrap().unwrap();
        assert_eq!(store.revisions(&path).unwrap(), [newest, recent, old]);
        *store.last_prune.get_mut().unwrap() = Some(Instant::now() - PRUNE_INTERVAL);
        assert_eq!(store.record(&path, b"c").unwrap(), None);
        assert_eq!(store.revisions(&path).unwrap(), [newest, recent]);
    }

    #[test]
    fn zero_limits_keep_every_revision_and_object() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("file.txt");
        let mut store = HistoryStore::open(
            directory.path(),
            Retention {
                max_age_days: 0,
                max_total_bytes: 0,
            },
        )
        .unwrap();
        store.clock = day::<0>;
        let ancient = store.record(&path, b"ancient").unwrap().unwrap();
        store.clock = day::<400>;
        let older = store.record(&path, b"older").unwrap().unwrap();
        store.clock = day::<800>;
        let latest = store.record(&path, b"latest").unwrap().unwrap();

        store.prune().unwrap();

        assert_eq!(store.revisions(&path).unwrap(), [latest, older, ancient]);
        assert_eq!(store.content(&path, ancient.id).unwrap(), b"ancient");
        for bytes in [&b"ancient"[..], b"older", b"latest"] {
            let hash = format!("{:x}", Sha256::digest(bytes));
            assert!(store.object_path(&hash).exists());
        }
    }
}
