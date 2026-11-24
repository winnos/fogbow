use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tempest_project::atomic;

use crate::{
    CollectedResponse, HandlerOutcome, ResolvedRequest, SensitiveField,
    env::path_key,
    redact::{REDACTED, Redactor, SecretValues, credential},
};

pub const HISTORY_ENTRIES: usize = 50;
pub const HISTORY_BODY_CAPACITY: usize = 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HistoryEntry {
    pub id: String,
    pub timestamp: u64,
    pub request: HistoryRequest,
    pub response: HistoryResponse,
    pub first_head: Duration,
    pub total: Duration,
    pub bytes: u64,
    pub tests: Vec<HistoryTest>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HistoryRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HistoryResponse {
    pub status: u16,
    pub version: String,
    pub headers: Vec<(String, String)>,
    pub insecure: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HistoryTest {
    pub name: String,
    pub passed: bool,
    pub message: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Index {
    version: u8,
    ids: Vec<String>,
}

impl Default for Index {
    fn default() -> Self {
        Self {
            version: 1,
            ids: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub struct History {
    directory: PathBuf,
}

impl History {
    /// Resolve the project's per-user history path without creating files.
    pub fn open(app_support: &Path, project_root: &Path) -> io::Result<Self> {
        let directory = app_support
            .join("http-history")
            .join(path_key(&project_root.canonicalize()?));
        Ok(Self { directory })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// List entries newest first.
    pub fn entries(&self) -> io::Result<Vec<HistoryEntry>> {
        let Some(_lock) = self.read_lock()? else {
            return Ok(Vec::new());
        };
        self.index()?
            .ids
            .iter()
            .map(|id| {
                let bytes = fs::read(self.entry_file(id))?;
                serde_json::from_slice(&bytes).map_err(io::Error::other)
            })
            .collect()
    }

    pub fn body(&self, id: &str) -> io::Result<Option<Vec<u8>>> {
        let Some(_lock) = self.read_lock()? else {
            return Ok(None);
        };
        if !self.index()?.ids.iter().any(|key| key == id) {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        File::open(self.directory.join("bodies").join(id))?
            .take(HISTORY_BODY_CAPACITY as u64)
            .read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    pub(crate) fn record(
        &self,
        request: &ResolvedRequest,
        response: &CollectedResponse,
        outcome: &HandlerOutcome,
        mut secrets: SecretValues,
    ) -> io::Result<()> {
        if request.options.no_log {
            return Ok(());
        }
        for (name, value) in request
            .headers
            .iter()
            .map(|(name, value)| (name, value))
            .chain(&response.head.headers)
        {
            secrets.credentials(name, value.as_bytes());
        }
        let mut random = [0; 16];
        rustls::crypto::ring::default_provider()
            .secure_random
            .fill(&mut random)
            .map_err(|_| io::Error::other("cannot generate a history entry ID"))?;
        let id = format!("{:032x}", u128::from_be_bytes(random));
        let redactor = secrets.finish();
        let mut body = redactor.bytes(&response.body, HISTORY_BODY_CAPACITY + 1);
        let clipped = body.len() > HISTORY_BODY_CAPACITY;
        body.truncate(HISTORY_BODY_CAPACITY);
        let entry = entry(&id, request, response, outcome, clipped, &redactor);
        self.publish(id, &body, &serde_json::to_vec(&entry)?)
    }

    fn publish(&self, id: String, body: &[u8], entry: &[u8]) -> io::Result<()> {
        let parent = self.directory.parent().expect("history parent");
        for path in [
            parent.to_owned(),
            self.directory.clone(),
            self.directory.join("entries"),
            self.directory.join("bodies"),
        ] {
            private_directory(&path)?;
        }
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.directory.join("history.lock"))?;
        lock.lock()?;
        let mut index = self.index()?;
        index.ids.insert(0, id.clone());
        index.ids.truncate(HISTORY_ENTRIES);
        atomic::write(&self.directory.join("bodies").join(&id), body)?;
        atomic::write(&self.entry_file(&id), entry)?;
        atomic::write(
            &self.directory.join("index.json"),
            &serde_json::to_vec(&index)?,
        )?;
        let kept: HashSet<_> = index.ids.iter().map(String::as_str).collect();
        for (folder, suffix) in [("entries", ".json"), ("bodies", "")] {
            for file in fs::read_dir(self.directory.join(folder))? {
                let file = file?;
                if file
                    .file_name()
                    .to_str()
                    .and_then(|name| name.strip_suffix(suffix))
                    .is_some_and(|id| valid_id(id) && !kept.contains(id))
                {
                    fs::remove_file(file.path())?;
                }
            }
        }
        Ok(())
    }

    fn read_lock(&self) -> io::Result<Option<File>> {
        match File::open(self.directory.join("history.lock")) {
            Ok(lock) => {
                lock.lock_shared()?;
                Ok(Some(lock))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn index(&self) -> io::Result<Index> {
        match fs::read(self.directory.join("index.json")) {
            Ok(bytes) => Ok(serde_json::from_slice::<Index>(&bytes)
                .ok()
                .filter(|index| {
                    index.version == 1
                        && index.ids.len() <= HISTORY_ENTRIES
                        && index.ids.iter().all(|id| valid_id(id))
                })
                .unwrap_or_default()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Index::default()),
            Err(error) => Err(error),
        }
    }

    fn entry_file(&self, id: &str) -> PathBuf {
        self.directory.join("entries").join(format!("{id}.json"))
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn private_directory(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn entry(
    id: &str,
    request: &ResolvedRequest,
    response: &CollectedResponse,
    outcome: &HandlerOutcome,
    clipped: bool,
    redactor: &Redactor,
) -> HistoryEntry {
    let as_text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
    let request = HistoryRequest {
        method: request.method.to_string(),
        url: as_text(redactor.request(
            request,
            SensitiveField::Url,
            request.url.as_str().as_bytes(),
            HISTORY_BODY_CAPACITY,
        )),
        headers: request
            .headers
            .iter()
            .enumerate()
            .map(|(index, (name, value))| {
                let value = if credential(name) {
                    REDACTED.to_owned()
                } else {
                    as_text(redactor.request(
                        request,
                        SensitiveField::Header(index),
                        value.as_bytes(),
                        HISTORY_BODY_CAPACITY,
                    ))
                };
                (name.to_string(), value)
            })
            .collect(),
        body: as_text(redactor.request(
            request,
            SensitiveField::Body,
            &request.body,
            HISTORY_BODY_CAPACITY,
        )),
    };
    let head = &response.head;
    let headers = head
        .headers
        .iter()
        .map(|(name, value)| {
            let value = if credential(name) {
                REDACTED.to_owned()
            } else {
                as_text(redactor.bytes(value.as_bytes(), HISTORY_BODY_CAPACITY))
            };
            (name.to_string(), value)
        })
        .collect();
    HistoryEntry {
        id: id.to_owned(),
        timestamp: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        request,
        response: HistoryResponse {
            status: head.status.as_u16(),
            version: format!("{:?}", head.version),
            headers,
            insecure: head.insecure,
        },
        first_head: response.timings.first_head,
        total: response.timings.total,
        bytes: response.bytes,
        tests: outcome
            .tests
            .iter()
            .map(|test| HistoryTest {
                name: redactor.text(&test.name),
                passed: test.passed,
                message: test
                    .message
                    .as_deref()
                    .map(|message| redactor.text(message)),
            })
            .collect(),
        truncated: response.truncated || response.bytes > HISTORY_BODY_CAPACITY as u64 || clipped,
    }
}
