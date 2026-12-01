//! Opt-in clipboard history storage, with serialized saves and deletes.

use std::{
    fs,
    io::{self, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "clipboard-history.json";
const VERSION: u32 = 1;

type Entries = Vec<(String, Option<String>)>;

#[derive(Deserialize, Serialize)]
struct Snapshot {
    version: u32,
    entries: Vec<Entry>,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    text: String,
    metadata: Option<String>,
}

impl Snapshot {
    fn new(entries: Entries) -> Self {
        Self {
            version: VERSION,
            entries: entries
                .into_iter()
                .map(|(text, metadata)| Entry { text, metadata })
                .collect(),
        }
    }
}

pub fn load(directory: &Path) -> io::Result<Entries> {
    let file = match fs::File::open(directory.join(FILE_NAME)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let entries = serde_json::from_reader::<_, Snapshot>(BufReader::new(file))
        .ok()
        .filter(|snapshot| snapshot.version == VERSION)
        .map(|snapshot| {
            snapshot
                .entries
                .into_iter()
                .map(|entry| (entry.text, entry.metadata))
                .collect()
        })
        .unwrap_or_default();
    Ok(entries)
}

enum Change {
    Save(Snapshot),
    Delete,
}

struct State {
    persist: Option<bool>,
    generation: u64,
    pending: Option<Change>,
}

pub(crate) struct Store {
    directory: PathBuf,
    state: Mutex<State>,
    serial: Mutex<()>,
}

impl Store {
    pub(crate) fn new(directory: PathBuf, persist: Option<bool>) -> Self {
        Self {
            directory,
            state: Mutex::new(State {
                persist,
                generation: 0,
                pending: (persist == Some(false)).then_some(Change::Delete),
            }),
            serial: Mutex::new(()),
        }
    }

    pub(crate) fn is_unconfigured(&self) -> bool {
        self.state.lock().unwrap().persist.is_none()
    }

    pub(crate) fn load(&self) -> io::Result<Entries> {
        let _serial = self.serial.lock().unwrap();
        load(&self.directory)
    }

    pub(crate) fn queue_save(&self, entries: impl FnOnce() -> Entries) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.persist != Some(true) {
            return false;
        }
        state.pending = Some(Change::Save(Snapshot::new(entries())));
        true
    }

    pub(crate) fn configure(
        &self,
        persist: bool,
        trimmed: bool,
        entries: impl FnOnce() -> Entries,
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.persist == Some(persist) && !(persist && trimmed) {
            return false;
        }
        state.persist = Some(persist);
        state.generation += 1;
        state.pending = Some(if persist {
            Change::Save(Snapshot::new(entries()))
        } else {
            Change::Delete
        });
        true
    }

    pub(crate) fn flush(&self) -> io::Result<()> {
        self.flush_with(|| {})
    }

    pub(crate) fn flush_with(&self, before_rename: impl FnOnce()) -> io::Result<()> {
        // Hold the serial lock through a save or delete. Settings can change
        // during staging because they use the separate state lock.
        let _serial = self.serial.lock().unwrap();
        let (generation, pending) = {
            let mut state = self.state.lock().unwrap();
            (state.generation, state.pending.take())
        };
        let Some(change) = pending else {
            return Ok(());
        };
        let result = match &change {
            Change::Save(snapshot) => self.save(generation, snapshot, before_rename),
            Change::Delete => delete(&self.directory.join(FILE_NAME)),
        };
        if result.is_err() {
            let mut state = self.state.lock().unwrap();
            if state.generation == generation && state.pending.is_none() {
                state.pending = Some(change);
            }
        }
        result
    }

    fn save(
        &self,
        generation: u64,
        snapshot: &Snapshot,
        before_rename: impl FnOnce(),
    ) -> io::Result<()> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&self.directory)?;
        let (path, file) = create_temporary_file(&self.directory)?;
        let result = (|| {
            let mut writer = BufWriter::new(file);
            serde_json::to_writer(&mut writer, snapshot).map_err(|error| {
                io::Error::from(error.io_error_kind().unwrap_or(io::ErrorKind::InvalidData))
            })?;
            writer.flush()?;
            writer.get_ref().sync_all()?;
            drop(writer);

            before_rename();
            let state = self.state.lock().unwrap();
            if state.persist == Some(true) && state.generation == generation {
                fs::rename(&path, self.directory.join(FILE_NAME))?;
            }
            Ok(())
        })();
        result.and(delete(&path))
    }
}

fn create_temporary_file(directory: &Path) -> io::Result<(PathBuf, fs::File)> {
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    loop {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            ".{FILE_NAME}.{}.{sequence}.tmp",
            std::process::id()
        ));
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

fn delete(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Entries {
        vec![
            ("newer fixture".into(), Some("metadata".into())),
            ("older fixture".into(), None),
        ]
    }

    fn save_fixture(directory: &Path) -> Store {
        let store = Store::new(directory.to_owned(), Some(true));
        assert!(store.queue_save(entries));
        store.flush().unwrap();
        store
    }

    #[test]
    fn save_then_load_round_trips_text_and_metadata_in_order() {
        let directory = tempfile::tempdir().unwrap();
        save_fixture(directory.path());
        assert!(
            load(directory.path()).unwrap() == entries(),
            "saved text or metadata differed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_saved_file_is_readable_by_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("application-support").join("Tempest");
        save_fixture(&directory);
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&directory), 0o700);
        assert_eq!(mode(&directory.join("clipboard-history.json")), 0o600);
    }

    #[test]
    fn a_missing_or_malformed_file_loads_as_empty() {
        let directory = tempfile::tempdir().unwrap();
        assert!(load(directory.path()).unwrap().is_empty());
        for input in ["{", r#"{"version":2,"entries":[{"text":"fixture"}]}"#] {
            fs::write(directory.path().join(FILE_NAME), input).unwrap();
            assert!(load(directory.path()).unwrap().is_empty());
        }
    }

    #[test]
    fn delete_removes_the_file_and_tolerates_its_absence() {
        let directory = tempfile::tempdir().unwrap();
        let store = save_fixture(directory.path());
        assert!(store.configure(false, false, entries));
        store.flush().unwrap();
        let path = directory.path().join(FILE_NAME);
        assert!(!path.exists());
        delete(&path).unwrap();
    }

    #[test]
    fn save_leaves_no_temporary_file_behind() {
        let directory = tempfile::tempdir().unwrap();
        save_fixture(directory.path());
        save_fixture(directory.path());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
        assert!(directory.path().join(FILE_NAME).is_file());
    }

    #[test]
    fn a_save_from_an_old_settings_generation_discards_its_temporary_file() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_owned(), Some(true));
        assert!(store.queue_save(entries));
        store
            .flush_with(|| {
                assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
                assert!(store.configure(false, false, Vec::new));
                assert!(store.configure(true, false, Vec::new));
            })
            .unwrap();
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);

        store.flush().unwrap();
        assert!(directory.path().join(FILE_NAME).is_file());
        assert!(load(directory.path()).unwrap().is_empty());
    }
}
