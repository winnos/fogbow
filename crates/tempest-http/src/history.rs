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
const HISTORY_ENTRY_CAPACITY: usize = 16 * 1024 * 1024;
const HISTORY_LIST_CAPACITY: usize = 1024 * 1024;
const TRUNCATED_HEADER: (&str, &str) = ("[truncated]", "");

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
        let entry = entry(&id, request, response, outcome, clipped, &redactor)?;
        let encoded = serde_json::to_vec(&entry)?;
        if encoded.len() > HISTORY_ENTRY_CAPACITY {
            return Err(io::Error::other("history entry exceeds the metadata limit"));
        }
        self.publish(id, &body, &encoded)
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
) -> io::Result<HistoryEntry> {
    let as_text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
    let (request_headers, request_headers_clipped) = bounded_headers(
        request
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
            }),
    )?;
    let method = request.method.as_str();
    // HTTP method names are ASCII tokens. The two body-sized text fields can
    // each expand up to sixfold in JSON and the three lists have their own limits.
    let method_preview = &method[..method.len().min(1024)];
    let request = HistoryRequest {
        method: method_preview.to_owned(),
        url: as_text(redactor.request(
            request,
            SensitiveField::Url,
            request.url.as_str().as_bytes(),
            HISTORY_BODY_CAPACITY,
        )),
        headers: request_headers,
        body: as_text(redactor.request(
            request,
            SensitiveField::Body,
            &request.body,
            HISTORY_BODY_CAPACITY,
        )),
    };
    let head = &response.head;
    let (headers, response_headers_clipped) =
        bounded_headers(head.headers.iter().map(|(name, value)| {
            let value = if credential(name) {
                REDACTED.to_owned()
            } else {
                as_text(redactor.bytes(value.as_bytes(), HISTORY_BODY_CAPACITY))
            };
            (name.to_string(), value)
        }))?;
    let (tests, tests_clipped) = bounded_items(
        outcome.tests.iter().map(|test| HistoryTest {
            name: redactor.text(&test.name),
            passed: test.passed,
            message: test
                .message
                .as_deref()
                .map(|message| redactor.text(message)),
        }),
        HISTORY_LIST_CAPACITY,
    )?;
    Ok(HistoryEntry {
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
        tests,
        truncated: response.truncated
            || response.bytes > HISTORY_BODY_CAPACITY as u64
            || clipped
            || request_headers_clipped
            || response_headers_clipped
            || tests_clipped
            || method_preview.len() < method.len(),
    })
}

fn bounded_headers(
    headers: impl Iterator<Item = (String, String)>,
) -> io::Result<(Vec<(String, String)>, bool)> {
    let reserved = serde_json::to_vec(&TRUNCATED_HEADER)?.len() + 1;
    let (mut headers, clipped) = bounded_items(headers, HISTORY_LIST_CAPACITY - reserved)?;
    if clipped {
        headers.push((TRUNCATED_HEADER.0.to_owned(), TRUNCATED_HEADER.1.to_owned()));
    }
    Ok((headers, clipped))
}

fn bounded_items<T: Serialize>(
    items: impl Iterator<Item = T>,
    mut budget: usize,
) -> io::Result<(Vec<T>, bool)> {
    let mut kept = Vec::new();
    for item in items {
        // Include space for the separator between entries.
        let cost = serde_json::to_vec(&item)?.len() + 1;
        if cost > budget {
            return Ok((kept, true));
        }
        budget -= cost;
        kept.push(item);
    }
    Ok((kept, false))
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use hyper::{HeaderMap, Method, StatusCode, Version, header::HeaderValue};

    use super::*;
    use crate::{Head, Timings};

    #[test]
    fn history_caps_serialized_headers_and_marks_truncation() {
        let tmp = tempfile::tempdir().unwrap();
        let store = History::open(tmp.path(), tmp.path()).unwrap();
        let value = HeaderValue::from_str(&"x".repeat(1024)).unwrap();
        let request = ResolvedRequest {
            method: Method::GET,
            url: "http://127.0.0.1/".parse().unwrap(),
            version: None,
            headers: vec![("x-detailed".parse().unwrap(), value.clone()); 18_000],
            body: Bytes::new(),
            options: Default::default(),
            tls: Default::default(),
            sensitive: Vec::new(),
        };
        let mut headers = HeaderMap::new();
        for _ in 0..2000 {
            headers.append("x-response", value.clone());
        }
        let response = CollectedResponse {
            head: Head {
                status: StatusCode::OK,
                version: Version::HTTP_11,
                headers,
                insecure: false,
            },
            timings: Timings {
                first_head: Duration::ZERO,
                total: Duration::ZERO,
            },
            body: Bytes::new(),
            bytes: 0,
            truncated: false,
        };
        store
            .record(
                &request,
                &response,
                &HandlerOutcome::default(),
                SecretValues::default(),
            )
            .unwrap();
        let entries = store.entries().unwrap();
        let entry = &entries[0];
        let len = fs::metadata(store.entry_file(&entry.id)).unwrap().len();
        assert!(len <= 16 * 1024 * 1024, "encoded metadata was {len} bytes");
        assert!(entry.truncated);
        for headers in [&entry.request.headers, &entry.response.headers] {
            assert!(headers.len() > 1);
            assert_eq!(headers.last().unwrap().0, "[truncated]");
        }
    }
}
