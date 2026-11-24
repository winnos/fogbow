use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempest_project::atomic;

pub const HISTORY_LIMIT: usize = 50;
const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Script,
    Command,
    Config,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HistoryEntry {
    pub line: String,
    pub kind: EntryKind,
    /// Root-relative directory of a script, absent in older history entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_dir: Option<PathBuf>,
    pub last_run_ms: u64,
    pub count: u32,
}

#[derive(Deserialize, Serialize)]
struct StoredHistory {
    version: u32,
    entries: Vec<HistoryEntry>,
}

pub struct History {
    file: PathBuf,
    #[cfg(unix)]
    pub(crate) root: PathBuf,
}

impl History {
    pub fn open(app_support: &Path, project_root: &Path) -> io::Result<Self> {
        let root = project_root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a project directory",
            ));
        }
        fs::create_dir_all(app_support)?;
        let history = app_support.join("run-anything");
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&history) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && history.is_dir() => {}
            Err(error) => return Err(error),
        }
        let directory = history.join("v1");
        fs::create_dir_all(&directory)?;
        let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
        Ok(Self {
            file: directory.join(format!("{hash:x}.json")),
            #[cfg(unix)]
            root,
        })
    }

    /// Read from disk, most recent first. Missing or unreadable history reads as empty.
    pub fn entries(&self) -> Vec<HistoryEntry> {
        self.read_entries().unwrap_or_default()
    }

    pub fn record(&self, line: &str, kind: EntryKind, at: SystemTime) -> io::Result<()> {
        self.record_with_package(line, kind, None, at)
    }

    pub(crate) fn record_with_package(
        &self,
        line: &str,
        kind: EntryKind,
        package_dir: Option<&Path>,
        at: SystemTime,
    ) -> io::Result<()> {
        if line.starts_with(' ')
            || line.trim().is_empty()
            || contains_assignment(line)
            || contains_credentials(line)
        {
            return Ok(());
        }
        // The sibling lock stays stable across atomic replacements of the JSON file.
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.file.with_extension("lock"))?;
        lock.lock()?;
        let mut entries = self.read_entries()?;
        let same_kind_and_line = |entry: &HistoryEntry| entry.kind == kind && entry.line == line;
        let previous = entries
            .iter()
            .position(|entry| {
                same_kind_and_line(entry) && entry.package_dir.as_deref() == package_dir
            })
            .or_else(|| {
                entries
                    .iter()
                    .position(|entry| same_kind_and_line(entry) && entry.package_dir.is_none())
            });
        let count = previous.map_or(1, |index| entries.remove(index).count.saturating_add(1));
        let last_run_ms = at
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        entries.insert(
            0,
            HistoryEntry {
                line: line.into(),
                kind,
                package_dir: package_dir.map(Path::to_owned),
                last_run_ms: u64::try_from(last_run_ms).unwrap_or(u64::MAX),
                count,
            },
        );
        entries.truncate(HISTORY_LIMIT);
        let bytes = serde_json::to_vec(&StoredHistory {
            version: VERSION,
            entries,
        })?;
        atomic::write(&self.file, &bytes)
    }

    fn read_entries(&self) -> io::Result<Vec<HistoryEntry>> {
        let bytes = match fs::read(&self.file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut entries = serde_json::from_slice::<StoredHistory>(&bytes)
            .ok()
            .filter(|stored| stored.version == VERSION)
            .map_or_else(Vec::new, |stored| stored.entries);
        entries.truncate(HISTORY_LIMIT);
        Ok(entries)
    }
}

fn contains_assignment(line: &str) -> bool {
    // Check after shell separators too, including assignments with quoted values.
    shell_words(line).any(|word| {
        let Some((name, _)) = word.split_once('=') else {
            return false;
        };
        let mut bytes = name.bytes();
        bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}

fn shell_words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|ch: char| ch.is_whitespace() || ";&|()<>'\"`".contains(ch))
}

fn contains_credentials(line: &str) -> bool {
    let lowercase = line.to_ascii_lowercase();
    lowercase.contains("authorization:")
        || lowercase.contains("bearer ")
        || shell_words(line).any(|word| {
            let flag = word.split_once('=').map_or(word, |(flag, _)| flag);
            matches!(
                flag,
                "--password" | "--passwd" | "--token" | "--secret" | "--api-key"
            ) || word
                .strip_prefix("-p")
                .is_some_and(|value| !value.is_empty())
        })
        || line.match_indices("://").any(|(index, _)| {
            let authority = line[index + 3..]
                .split(|ch: char| ch.is_whitespace() || "/?#'\"`".contains(ch))
                .next()
                .unwrap_or_default();
            authority
                .split_once('@')
                .is_some_and(|(userinfo, _)| userinfo.contains(':'))
        })
}
