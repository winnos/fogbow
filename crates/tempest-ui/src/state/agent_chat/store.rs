//! Versioned per-project transcript files. Use from a background executor.

use std::{
    cmp::Reverse,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use tempest_agent::preset::AgentId;
use tempest_project::atomic;

use super::transcript::{Content, ITEM_LIMIT, Session, Status};

const VERSION: u32 = 1;
const SESSION_LIMIT: usize = 50;
const BYTE_LIMIT: usize = 2_000_000;
const TITLE_LIMIT: usize = 512;

#[derive(Deserialize, Serialize)]
#[serde(remote = "AgentId", rename_all = "snake_case")]
enum AgentIdWire {
    Claude,
    Gemini,
    Codex,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Summary {
    pub id: String,
    #[serde(with = "AgentIdWire")]
    pub agent: AgentId,
    pub title: Option<String>,
    pub created_ms: u64,
    pub updated_ms: u64,
}

#[derive(Deserialize, Serialize)]
struct Index {
    version: u32,
    sessions: Vec<Summary>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SavedSession {
    version: u32,
    pub summary: Summary,
    pub agent_session_id: Option<String>,
    pub can_load: bool,
    pub dropped: usize,
    pub items: Vec<Content>,
}

impl SavedSession {
    pub fn into_session(self) -> Session {
        Session::restore(
            self.summary.agent,
            self.agent_session_id,
            self.can_load,
            self.summary.title,
            self.dropped,
            self.items,
        )
    }
}

pub struct Store {
    directory: PathBuf,
}

impl Store {
    pub fn open(app_support: &Path, project_root: &Path) -> io::Result<Self> {
        let root = project_root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a project directory",
            ));
        }
        let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
        let directory = app_support.join("agent-chat/v1").join(format!("{hash:x}"));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&directory)?;
        Ok(Self { directory })
    }

    /// Read just the index, most recently updated first.
    pub fn list(&self) -> io::Result<Vec<Summary>> {
        let lock = self.lock_file()?;
        lock.lock_shared()?;
        self.read_index()
    }

    pub fn load(&self, id: &str) -> io::Result<Option<SavedSession>> {
        let path = self.session_file(id)?;
        let lock = self.lock_file()?;
        lock.lock_shared()?;
        if !self.read_index()?.iter().any(|summary| summary.id == id) {
            return Ok(None);
        }
        Ok(read_json::<SavedSession>(&path)?.filter(|saved| {
            saved.version == VERSION
                && saved.summary.id == id
                && saved.items.len() <= ITEM_LIMIT
                && saved.dropped.checked_add(saved.items.len()).is_some()
        }))
    }

    /// The ID belongs to Tempest's session list. It is independent of the ID
    /// received from the agent and never derived from an agent-provided filename.
    pub fn save(
        &self,
        id: &str,
        session: &Session,
        created_ms: u64,
        updated_ms: u64,
    ) -> io::Result<()> {
        let path = self.session_file(id)?;
        let summary = Summary {
            id: id.into(),
            agent: session.agent,
            title: session.title.as_deref().map(saved_title),
            created_ms,
            updated_ms,
        };
        let bytes = session_bytes(session, summary.clone())?;
        let lock = self.lock_file()?;
        lock.lock()?;
        let mut sessions = self.read_index()?;
        if sessions
            .iter()
            .any(|entry| entry.id == id && entry.updated_ms > updated_ms)
        {
            return Ok(());
        }
        sessions.retain(|entry| entry.id != id);
        sessions.insert(0, summary);
        sessions.sort_by_key(|entry| Reverse(entry.updated_ms));
        let expired = sessions.split_off(sessions.len().min(SESSION_LIMIT));

        if sessions.iter().any(|entry| entry.id == id) {
            atomic::write(&path, &bytes)?;
        }
        let index = Index {
            version: VERSION,
            sessions,
        };
        atomic::write(
            &self.directory.join("index.json"),
            &serde_json::to_vec(&index)?,
        )?;
        for entry in expired {
            match fs::remove_file(self.session_file(&entry.id)?) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn lock_file(&self) -> io::Result<File> {
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.directory.join("index.lock"))
    }

    fn read_index(&self) -> io::Result<Vec<Summary>> {
        let Some(index) = read_json::<Index>(&self.directory.join("index.json"))?
            .filter(|index| index.version == VERSION)
        else {
            return Ok(Vec::new());
        };
        Ok(index
            .sessions
            .into_iter()
            .filter(|entry| valid_id(&entry.id))
            .take(SESSION_LIMIT)
            .collect())
    }

    fn session_file(&self, id: &str) -> io::Result<PathBuf> {
        if !valid_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid transcript ID",
            ));
        }
        Ok(self.directory.join(format!("{id}.json")))
    }
}

fn saved_title(title: &str) -> String {
    let mut end = title.len().min(TITLE_LIMIT);
    while !title.is_char_boundary(end) {
        end -= 1;
    }
    title[..end].into()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id != "index"
        && id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(BYTE_LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() <= BYTE_LIMIT)
        .then(|| serde_json::from_slice(&bytes).ok())
        .flatten())
}

fn session_bytes(session: &Session, summary: Summary) -> io::Result<Vec<u8>> {
    let agent_session_id = session.agent_session_id.clone();
    let mut saved = SavedSession {
        version: VERSION,
        summary,
        can_load: session.can_load
            && session.status != Status::ReadOnly
            && agent_session_id.is_some(),
        agent_session_id,
        dropped: session.dropped() + session.items().len(),
        items: Vec::new(),
    };
    // Start with the largest dropped count so the envelope cannot grow as rows fit.
    let mut remaining = BYTE_LIMIT
        .checked_sub(serde_json::to_vec(&saved)?.len())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Transcript metadata exceeds the size limit",
            )
        })?;
    for item in session.items().iter().rev() {
        let content = item.saved_content();
        let size = serde_json::to_vec(&content)?.len() + usize::from(!saved.items.is_empty());
        let Some(left) = remaining.checked_sub(size) else {
            break;
        };
        saved.items.push(content);
        remaining = left;
    }
    saved.items.reverse();
    saved.dropped -= saved.items.len();
    Ok(serde_json::to_vec(&saved)?)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::{Value, json};
    use tempest_agent::{
        claude::wire::{Decoder, Message},
        event::{AgentEvent, ProposedEdit, ToolKind, TurnEnd},
    };

    use super::*;
    use crate::state::agent_chat::transcript::{CardStatus, EditSummary, Footer, RequestStatus};

    fn setup() -> (tempfile::TempDir, tempfile::TempDir, Store) {
        let support = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(support.path(), root.path()).unwrap();
        (support, root, store)
    }

    fn conversation(can_load: bool) -> Session {
        let mut session = Session::new(AgentId::Gemini);
        session.apply(AgentEvent::SessionReady {
            session_id: "sess-fixture-0001".into(),
            can_load,
        });
        session
            .begin_turn("A question".into(), vec!["src/lib.rs".into()])
            .unwrap();
        session.apply(AgentEvent::TextDelta("**An answer**".into()));
        session.apply(AgentEvent::TurnEnd(TurnEnd::EndTurn));
        session
    }

    #[test]
    fn sessions_round_trip_with_metadata_and_resume_capability() {
        let (support, root, store) = setup();
        store.save("s1", &conversation(true), 4, 5).unwrap();
        let mut pending = conversation(false);
        pending.apply(AgentEvent::PermissionRequest {
            request_id: "request".into(),
            tool: ToolKind::Run,
            title: "Run command".into(),
            detail: None,
            edit: None,
        });
        store.save("s2", &pending, 6, 6).unwrap();
        let reopened = Store::open(support.path(), root.path()).unwrap();
        let entries = reopened.list().unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            ["s2", "s1"]
        );
        let saved = reopened.load("s1").unwrap().unwrap();
        assert_eq!(
            saved.summary,
            Summary {
                id: "s1".into(),
                agent: AgentId::Gemini,
                title: Some("A question".into()),
                created_ms: 4,
                updated_ms: 5
            }
        );
        let session = saved.into_session();
        assert_eq!(
            session.agent_session_id.as_deref(),
            Some("sess-fixture-0001")
        );
        assert_eq!(session.status, Status::Idle);
        assert_eq!(
            session.items()[0].content,
            Content::User {
                text: "A question".into(),
                chips: vec!["src/lib.rs".into()]
            },
        );
        assert_eq!(
            session.items()[1].content,
            Content::Markdown {
                text: "**An answer**".into(),
                plain: false
            }
        );
        let mut read_only = reopened.load("s2").unwrap().unwrap().into_session();
        assert_eq!(read_only.status, Status::ReadOnly);
        assert!(matches!(
            read_only.items()[2].content,
            Content::Card {
                status: CardStatus::Request(RequestStatus::Cancelled),
                ..
            }
        ));
        assert!(read_only.items()[2].request_id.is_none());
        assert!(read_only.begin_turn("Retry".into(), Vec::new()).is_none());
    }

    #[test]
    fn saving_a_51st_session_removes_the_oldest_file() {
        let (_support, _root, store) = setup();
        let session = conversation(true);
        for index in 0..=SESSION_LIMIT {
            store
                .save(&format!("s{index}"), &session, index as u64, index as u64)
                .unwrap();
        }
        let entries = store.list().unwrap();
        assert_eq!(entries.len(), SESSION_LIMIT);
        assert_eq!(entries[0].id, "s50");
        assert_eq!(entries.last().unwrap().id, "s1");
        assert!(!store.directory.join("s0.json").exists());
        assert!(store.load("s0").unwrap().is_none());
    }

    #[test]
    fn saving_over_two_megabytes_keeps_the_newest_items_and_counts_drops() {
        let (_support, _root, store) = setup();
        let mut session = conversation(true);
        for _ in 0..3 {
            session.apply(AgentEvent::TextDelta("é".repeat(500_000)));
            session.apply(AgentEvent::TextBreak);
        }
        session.apply(AgentEvent::TextDelta("newest".into()));
        store.save("large", &session, 1, 1).unwrap();
        assert!(
            fs::metadata(store.directory.join("large.json"))
                .unwrap()
                .len()
                < BYTE_LIMIT as u64
        );
        let saved = store.load("large").unwrap().unwrap();
        assert_eq!(
            saved.items.last(),
            Some(&Content::Markdown {
                text: "newest".into(),
                plain: false
            })
        );
        assert_eq!(saved.items.len() + saved.dropped, session.items().len());
        assert_eq!(saved.dropped, 4);
    }

    #[test]
    fn unknown_version_and_corrupt_files_are_skipped() {
        let (_support, _root, store) = setup();
        store.save("sample", &conversation(true), 1, 1).unwrap();
        let path = store.directory.join("sample.json");
        let mut row: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        row["version"] = json!(2);
        fs::write(&path, serde_json::to_vec(&row).unwrap()).unwrap();
        assert!(store.load("sample").unwrap().is_none());
        fs::write(&path, b"invalid JSON").unwrap();
        assert!(store.load("sample").unwrap().is_none());
        fs::write(store.directory.join("index.json"), b"invalid JSON").unwrap();
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn stores_are_separate_per_project_and_reject_invalid_local_ids() {
        let (support, _root, store) = setup();
        let second_root = tempfile::tempdir().unwrap();
        let other = Store::open(support.path(), second_root.path()).unwrap();
        store.save("same", &conversation(true), 1, 1).unwrap();
        assert!(other.list().unwrap().is_empty());
        assert!(other.load("same").unwrap().is_none());
        for invalid in ["../same", "/outside", "index", "SAME"] {
            assert_eq!(
                store.load(invalid).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_root_opens_the_same_private_directory() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let (support, root, store) = setup();
        let alias = support.path().join("alias");
        symlink(root.path(), &alias).unwrap();
        let alias_store = Store::open(support.path(), &alias).unwrap();
        let hash = Sha256::digest(
            root.path()
                .canonicalize()
                .unwrap()
                .as_os_str()
                .as_encoded_bytes(),
        );
        assert_eq!(
            alias_store.directory,
            support
                .path()
                .join("agent-chat/v1")
                .join(format!("{hash:x}"))
        );
        store.save("sample", &conversation(true), 1, 1).unwrap();
        assert!(alias_store.load("sample").unwrap().is_some());
        assert_eq!(
            fs::metadata(&store.directory).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn the_index_lock_preserves_concurrent_updates() {
        let (_support, _root, store) = setup();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for id in ["a", "b"] {
                let store = &store;
                let start = &start;
                scope.spawn(move || {
                    let session = conversation(true);
                    start.wait();
                    store.save(id, &session, 1, 1).unwrap();
                });
            }
        });
        assert_eq!(store.list().unwrap().len(), 2);
        assert!(store.load("a").unwrap().is_some());
        assert!(store.load("b").unwrap().is_some());
    }

    fn assert_keys(object: &Value, allowed: &[&str]) {
        let keys: BTreeSet<_> = object
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, allowed.iter().copied().collect());
    }

    #[test]
    fn saved_run_cards_never_contain_free_text_titles() {
        const SENTINEL: &str = "SENTINEL-FROM-RUN-TITLE";
        let (_support, _root, store) = setup();
        let mut session = conversation(true);
        session.apply(AgentEvent::ToolCall {
            id: "run".into(),
            kind: ToolKind::Run,
            title: SENTINEL.into(),
            subject: None,
            detail: None,
            edit: None,
        });
        assert!(
            matches!(&session.items()[2].content, Content::Card { title, .. } if title == SENTINEL)
        );
        store.save("sample", &session, 1, 1).unwrap();
        let bytes = fs::read(store.directory.join("sample.json")).unwrap();
        assert!(
            !bytes
                .windows(SENTINEL.len())
                .any(|window| window == SENTINEL.as_bytes())
        );
        let saved: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved["items"][2]["kind"], "run");
        assert_eq!(saved["items"][2]["title"], "Ran a command");
    }

    #[test]
    fn transcript_and_index_bytes_exclude_tool_output_diff_bodies_and_diagnostics() {
        const SENTINEL: &str = "SENTINEL-NOT-PERSISTED";
        let (_support, _root, store) = setup();
        let mut session = conversation(true);
        session.apply(AgentEvent::ToolCall {
            id: "read".into(),
            kind: ToolKind::Read,
            title: "Read".into(),
            subject: None,
            detail: None,
            edit: None,
        });
        Decoder::default().decode(
            &json!({
                "type": "user",
                "message": { "content": [
                    { "type": "tool_result", "tool_use_id": "read", "content": SENTINEL }
                ] }
            }),
            |message| {
                let Message::Event(event) = message else {
                    panic!("expected a tool update")
                };
                session.apply(event);
            },
        );
        session.apply(AgentEvent::PermissionRequest {
            request_id: "edit".into(),
            tool: ToolKind::Edit,
            title: "Edit file".into(),
            detail: Some(SENTINEL.into()),
            edit: Some(ProposedEdit {
                path: "src/lib.rs".into(),
                old_text: Some(format!("old {SENTINEL}\n")),
                new_text: format!("new {SENTINEL}\n"),
            }),
        });
        session.apply(AgentEvent::WriteRequest {
            request_id: "write".into(),
            edit: ProposedEdit {
                path: "new.rs".into(),
                old_text: None,
                new_text: SENTINEL.into(),
            },
        });
        session.apply(AgentEvent::Exited {
            status: None,
            stderr_tail: SENTINEL.as_bytes().to_vec(),
        });
        let items = session.items();
        assert_eq!(items[2].detail.as_deref(), Some(SENTINEL));
        assert_eq!(items[3].detail.as_deref(), Some(SENTINEL));
        assert_eq!(items[4].edit.as_ref().unwrap().new_text, SENTINEL);
        assert_eq!(items[5].detail.as_deref(), Some(SENTINEL));

        store.save("sample", &session, 1, 1).unwrap();
        let transcript = fs::read(store.directory.join("sample.json")).unwrap();
        let index = fs::read(store.directory.join("index.json")).unwrap();
        for bytes in [&transcript, &index] {
            assert!(
                !bytes
                    .windows(SENTINEL.len())
                    .any(|window| window == SENTINEL.as_bytes())
            );
        }
        let document: Value = serde_json::from_slice(&transcript).unwrap();
        assert_keys(
            &document,
            &[
                "version",
                "summary",
                "agent_session_id",
                "can_load",
                "dropped",
                "items",
            ],
        );
        assert_keys(
            &document["summary"],
            &["id", "agent", "title", "created_ms", "updated_ms"],
        );
        let rows = document["items"].as_array().unwrap();
        assert_eq!(rows.len(), 6);
        assert_keys(&rows[0], &["type", "text", "chips"]);
        assert_keys(&rows[1], &["type", "text", "plain"]);
        assert_keys(&rows[2], &["type", "kind", "title", "status"]);
        assert_keys(&rows[3], &["type", "kind", "title", "status", "diff"]);
        assert_keys(&rows[3]["diff"], &["path", "added", "removed"]);
        assert_keys(&rows[4], &["type", "kind", "title", "status", "diff"]);
        assert_keys(&rows[5], &["type", "kind"]);
        let index: Value = serde_json::from_slice(&index).unwrap();
        assert_keys(&index, &["version", "sessions"]);
        assert_eq!(index["sessions"][0], document["summary"]);

        let loaded = store.load("sample").unwrap().unwrap().into_session();
        assert_eq!(
            loaded.items()[3].content,
            Content::Card {
                kind: ToolKind::Edit,
                title: "src/lib.rs".into(),
                status: CardStatus::Request(RequestStatus::Cancelled),
                diff: Some(EditSummary {
                    path: "src/lib.rs".into(),
                    added: 1,
                    removed: 1
                }),
            }
        );
        assert!(loaded.items()[3].edit.is_none());
        assert_eq!(
            loaded.items()[5].content,
            Content::Footer {
                kind: Footer::Exited
            }
        );
    }
}
