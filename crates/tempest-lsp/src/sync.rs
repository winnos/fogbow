//! Per-server document snapshots and ordered incremental notifications.
use crate::{
    lifecycle::{Connection, Encoding, ServerId},
    rpc::Error,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path};
use tempest_project::DocumentKey;
use tempest_text::{AppliedTransaction, Buffer, BytePoint, Utf16Point};
use url::Url;

pub fn key_to_uri(key: &DocumentKey) -> Result<String, Error> {
    Url::from_file_path(key.path())
        .map(String::from)
        .map_err(|_| Error::Protocol("file path is not absolute".into()))
}
pub fn path_to_uri(path: impl AsRef<Path>) -> Result<String, Error> {
    let key = DocumentKey::new(path).map_err(|error| Error::Transport(error.to_string()))?;
    key_to_uri(&key)
}
pub fn uri_to_key(uri: &str) -> Result<DocumentKey, Error> {
    let url = Url::parse(uri).map_err(|error| Error::Protocol(error.to_string()))?;
    if url.query().is_some() || url.fragment().is_some() {
        return Err(Error::Protocol(
            "file URI contains a query or fragment".into(),
        ));
    }
    let path = url
        .to_file_path()
        .map_err(|_| Error::Protocol("expected a local file URI".into()))?;
    DocumentKey::new(path).map_err(|error| Error::Transport(error.to_string()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}
impl Encoding {
    pub fn position(self, buffer: &Buffer, byte: usize) -> Position {
        match self {
            Self::Utf8 => {
                let p = buffer.byte_to_utf8_position(byte);
                Position {
                    line: p.row,
                    character: p.column,
                }
            }
            Self::Utf16 => {
                let p = buffer.byte_to_utf16_position(byte);
                Position {
                    line: p.row,
                    character: p.column,
                }
            }
        }
    }
    pub fn byte(self, buffer: &Buffer, position: Position) -> usize {
        match self {
            Self::Utf8 => buffer.utf8_position_to_byte(BytePoint {
                row: position.line,
                column: position.character,
            }),
            Self::Utf16 => buffer.utf16_position_to_byte(Utf16Point {
                row: position.line,
                column: position.character,
            }),
        }
    }
}
pub fn content_changes(
    record: &AppliedTransaction,
    encoding: Encoding,
) -> Result<(Buffer, Vec<Value>), Error> {
    let mut buffer = record.before.snapshot();
    let mut changes = Vec::with_capacity(record.edits.len());
    for edit in &record.edits {
        changes.push(json!({"range":Range {
            start:encoding.position(&buffer,edit.old_range.start),
            end:encoding.position(&buffer,edit.old_range.end)
        },"text":edit.inserted_text}));
        edit.apply_to(&mut buffer)
            .map_err(|error| Error::Protocol(error.to_string()))?;
    }
    Ok((buffer, changes))
}

struct Document {
    uri: String,
    language_id: String,
    buffer: Buffer,
    version: i32,
}
pub struct Documents {
    server: ServerId,
    connection: Option<Connection>,
    documents: HashMap<DocumentKey, Document>,
    next_version: i32,
}
impl Documents {
    pub fn new(server: ServerId) -> Self {
        Self {
            server,
            connection: None,
            documents: HashMap::new(),
            next_version: 0,
        }
    }
    pub fn server_id(&self) -> ServerId {
        self.server
    }
    pub fn connection(&self) -> Option<&Connection> {
        self.connection.as_ref()
    }
    pub fn version(&self, key: &DocumentKey) -> Option<i32> {
        self.documents.get(key).map(|doc| doc.version)
    }
    pub fn buffer(&self, key: &DocumentKey) -> Option<&Buffer> {
        self.documents.get(key).map(|doc| &doc.buffer)
    }
    pub fn disconnected(&mut self) {
        self.connection = None;
    }
    fn next_version(&mut self) -> Result<i32, Error> {
        self.next_version = self
            .next_version
            .checked_add(1)
            .ok_or_else(|| Error::Protocol("document version exhausted".into()))?;
        Ok(self.next_version)
    }
    /// Call on the background session task after each Ready event, before editing.
    /// A new generation re-opens current snapshots, never a queued change log.
    pub async fn ready(&mut self, connection: Connection) -> Result<(), Error> {
        if self
            .connection
            .as_ref()
            .is_some_and(|old| old.generation == connection.generation)
        {
            return Ok(());
        }
        self.connection = Some(connection);
        let keys: Vec<_> = self.documents.keys().cloned().collect();
        for key in keys {
            let version = self.next_version()?;
            let doc = self.documents.get_mut(&key).unwrap();
            doc.version = version;
            if let Err(error) = did_open(self.connection.as_ref().unwrap(), doc).await {
                self.disconnected();
                return Err(error);
            }
        }
        Ok(())
    }
    pub async fn open(
        &mut self,
        key: DocumentKey,
        language_id: impl Into<String>,
        buffer: Buffer,
    ) -> Result<i32, Error> {
        if let Some(doc) = self.documents.get(&key) {
            return Ok(doc.version);
        }
        let version = self.next_version()?;
        let doc = Document {
            uri: key_to_uri(&key)?,
            language_id: language_id.into(),
            buffer,
            version,
        };
        self.documents.insert(key.clone(), doc);
        if let Some(connection) = &self.connection {
            did_open(connection, &self.documents[&key]).await?;
        }
        Ok(version)
    }
    pub async fn change(
        &mut self,
        key: &DocumentKey,
        record: &AppliedTransaction,
    ) -> Result<i32, Error> {
        if !self.documents.contains_key(key) {
            return Err(Error::Protocol("document is not attached".into()));
        }
        let encoding = self
            .connection
            .as_ref()
            .map_or(Encoding::Utf16, |connection| connection.encoding);
        let (buffer, changes) = content_changes(record, encoding)?;
        self.send_change(key, buffer, changes).await
    }

    /// Revalidate an attached document with a full-text change.
    pub async fn resync(&mut self, key: &DocumentKey, buffer: Buffer) -> Result<i32, Error> {
        let changes = vec![json!({"text": buffer.to_string()})];
        self.send_change(key, buffer, changes).await
    }

    async fn send_change(
        &mut self,
        key: &DocumentKey,
        buffer: Buffer,
        changes: Vec<Value>,
    ) -> Result<i32, Error> {
        let version = self.next_version()?;
        let doc = self
            .documents
            .get_mut(key)
            .ok_or_else(|| Error::Protocol("document is not attached".into()))?;
        doc.buffer = buffer;
        doc.version = version;
        if let Some(connection) = &self.connection {
            connection.router.notify("textDocument/didChange", json!({"textDocument":{"uri":doc.uri,"version":version},"contentChanges":changes})).await?;
        }
        Ok(version)
    }
    pub async fn save(&self, key: &DocumentKey) -> Result<(), Error> {
        let doc = self
            .documents
            .get(key)
            .ok_or_else(|| Error::Protocol("document is not attached".into()))?;
        if let Some(connection) = &self.connection {
            connection
                .router
                .notify(
                    "textDocument/didSave",
                    json!({"textDocument":{"uri":doc.uri}}),
                )
                .await?;
        }
        Ok(())
    }
    pub async fn close(&mut self, key: &DocumentKey) -> Result<(), Error> {
        if let Some(doc) = self.documents.remove(key)
            && let Some(connection) = &self.connection
        {
            connection
                .router
                .notify(
                    "textDocument/didClose",
                    json!({"textDocument":{"uri":doc.uri}}),
                )
                .await?;
        }
        Ok(())
    }
}
async fn did_open(connection: &Connection, doc: &Document) -> Result<(), Error> {
    connection.router.notify("textDocument/didOpen", json!({"textDocument":{
        "uri":doc.uri,"languageId":doc.language_id,"version":doc.version,"text":doc.buffer.to_string()
    }})).await
}

#[cfg(test)]
mod tests;
