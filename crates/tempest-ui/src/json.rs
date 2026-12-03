//! Debounced scheduling and publication for the in-process JSON service.
use crate::{
    analysis::document_allows,
    foundation::Foundation,
    state::{
        analysis::Passive,
        diagnostics::{Diagnostic, Severity},
        documents::{Document, DocumentId},
        json::{
            Configuration, DIAGNOSTIC_LIMIT, JSON_SERVER, Request, SCHEMA_SIZE_LIMIT, SchemaQuery,
            SchemaSnapshot, SchemaStatus, Validation, Worker, dialect,
        },
    },
};
use gpui::{Context, Task};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tempest_syntax::{JsonDialect, json_needs_probe, looks_like_json};

pub(crate) const QUIET: Duration = Duration::from_millis(150);

#[derive(Default)]
pub(crate) struct Host {
    root: Option<PathBuf>,
    worker: Arc<Mutex<Worker>>,
    documents: HashMap<DocumentId, Entry>,
    pub(crate) desired: Arc<Configuration>,
    #[cfg(test)]
    pub test_gate: Option<futures::channel::oneshot::Receiver<()>>,
    #[cfg(test)]
    pub started: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    path: PathBuf,
    version: u64,
    dialect: JsonDialect,
    revision: u64,
    trusted: bool,
    schemas: bool,
}

struct Entry {
    key: Key,
    status: Option<SchemaStatus>,
    schema: Option<SchemaSnapshot>,
    task: Option<Task<()>>,
}

fn eligible_path(doc: &Document) -> Option<&Path> {
    if doc.buffer.is_none()
        || !doc.valid_utf8
        || !doc.mode.language_features_enabled()
        || doc.is_diff()
    {
        return None;
    }
    Some(doc.key()?.path())
}

fn validate_json_syntax(path: &Path, dialect: JsonDialect, text: &str) -> Validation {
    if json_needs_probe(path) && !looks_like_json(text) {
        return Validation {
            diagnostics: Vec::new(),
            status: None,
            schema: None,
        };
    }
    let mode = match dialect {
        JsonDialect::Json => tempest_json::Mode::Json,
        JsonDialect::Jsonc => tempest_json::Mode::Jsonc,
        JsonDialect::Json5 => tempest_json::Mode::Json5,
    };
    let document = tempest_json::parse(text, mode);
    let diagnostics = document
        .diagnostics()
        .iter()
        .take(DIAGNOSTIC_LIMIT)
        .map(|entry| {
            let severity = match entry.severity {
                tempest_json::Severity::Error => Severity::Error,
                tempest_json::Severity::Warning => Severity::Warning,
                tempest_json::Severity::Info => Severity::Info,
            };
            Diagnostic::local(
                JSON_SERVER,
                entry.range.clone(),
                severity,
                "json",
                None,
                entry.message.clone(),
            )
        })
        .collect();
    Validation {
        diagnostics,
        status: Some(SchemaStatus::None),
        schema: None,
    }
}

impl Foundation {
    fn json_root(&self) -> Option<&Path> {
        self.project_root.as_deref().map(|project| {
            self.canonical_file_operation_root
                .as_deref()
                .unwrap_or(project)
        })
    }

    pub(crate) fn sync_json(&mut self, cx: &mut Context<Self>) {
        let start = Instant::now();
        let root = self.json_root();
        if self.json.root.as_deref() != root {
            self.json.root = root.map(Path::to_owned);
            for doc in &mut self.documents.tabs {
                if self.json.documents.contains_key(&doc.id) {
                    doc.diagnostics.remove_server(JSON_SERVER);
                    doc.held.remove_server(JSON_SERVER);
                }
            }
            self.json.documents.clear();
            self.json.worker = Default::default();
        }
        let trusted = self.server_trust() == Some(true);
        if let Some(configuration) = self.json.desired.updated(
            &self.settings.json_schemas,
            self.config_directory.as_deref(),
        ) {
            self.json.desired = Arc::new(configuration);
        }
        let revision = self.json.desired.revision;
        self.json
            .documents
            .retain(|id, _| self.documents.get(*id).is_some());
        let mut measured_edit = None;
        for doc in &mut self.documents.tabs {
            let candidate = eligible_path(doc).and_then(|path| {
                let dialect = dialect(path, self.config_comment_paths.as_ref())?;
                Some((path, dialect))
            });
            let Some((path, dialect)) = candidate else {
                if self.json.documents.remove(&doc.id).is_some() {
                    doc.diagnostics.remove_server(JSON_SERVER);
                    doc.held.remove_server(JSON_SERVER);
                }
                continue;
            };
            let id = doc.id;
            let schemas = document_allows(Passive::JsonSchema, doc);
            let previous = self.json.documents.get(&id);
            let same_schema_context = previous.is_some_and(|entry| {
                entry.key.path == path
                    && entry.key.dialect == dialect
                    && entry.key.revision == revision
                    && entry.key.trusted == trusted
            });
            let unchanged_context =
                same_schema_context && previous.is_some_and(|entry| entry.key.schemas == schemas);
            if unchanged_context && previous.is_some_and(|entry| entry.key.version == doc.version) {
                continue;
            }
            let key = Key {
                path: path.to_owned(),
                version: doc.version,
                dialect,
                revision,
                trusted,
                schemas,
            };
            if !schemas && previous.is_none_or(|entry| entry.key.schemas) {
                for store in [&mut doc.diagnostics, &mut doc.held] {
                    if store.entries.iter().any(|row| row.server == JSON_SERVER) {
                        store.remove_server(JSON_SERVER);
                    }
                }
            }
            let previous = self.json.documents.remove(&id);
            let (status, schema) = previous
                .filter(|_| same_schema_context)
                .map_or((None, None), |entry| (entry.status, entry.schema));
            let scheduled = key.clone();
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(QUIET).await;
                let Ok(Some(job)) = this.update(cx, |this, cx| this.start_json(id, &scheduled, cx))
                else {
                    return;
                };
                let (started, result) = job.await;
                let _ = this.update(cx, |this, cx| {
                    this.apply_json(id, &scheduled, started, result, cx);
                });
            });
            self.json.documents.insert(
                id,
                Entry {
                    key,
                    status: status.filter(|_| unchanged_context),
                    schema,
                    task: Some(task),
                },
            );
            if self.documents.active == Some(id) {
                measured_edit = Some((id, doc.version));
            }
        }
        if let Some((id, version)) = measured_edit {
            crate::measurement::json_validation_sync(id, version, start.elapsed());
        }
        self.sync_npm_hints(cx);
    }

    fn json_key_is_current(&self, id: DocumentId, key: &Key) -> bool {
        self.json.root.as_deref() == self.json_root()
            && self.json.desired.revision == key.revision
            && (self.server_trust() == Some(true)) == key.trusted
            && self
                .json
                .documents
                .get(&id)
                .is_some_and(|entry| &entry.key == key)
            && self.documents.get(id).is_some_and(|doc| {
                eligible_path(doc) == Some(key.path.as_path())
                    && dialect(&key.path, self.config_comment_paths.as_ref()) == Some(key.dialect)
                    && doc.version == key.version
                    && self.analysis_allows(Passive::JsonSchema, doc) == key.schemas
            })
    }

    fn start_json(
        &mut self,
        id: DocumentId,
        key: &Key,
        cx: &Context<Self>,
    ) -> Option<Task<(Instant, Validation)>> {
        if !self.json_key_is_current(id, key) {
            return None;
        }
        let buffer = self.documents.get(id)?.server_snapshot()?;
        let project_root = self.json.root.clone();
        let mut request = Request {
            root: project_root.clone().unwrap_or_else(|| {
                key.path
                    .parent()
                    .expect("canonical document has a parent")
                    .to_owned()
            }),
            path: key.path.clone(),
            dialect: key.dialect,
            trusted: key.trusted && project_root.is_some(),
            configuration: Arc::clone(&self.json.desired),
        };
        let canonical_root_missing =
            project_root.is_some() && self.canonical_file_operation_root.is_none();
        let worker = Arc::clone(&self.json.worker);
        #[cfg(test)]
        let gate = {
            self.json.started += 1;
            self.json.test_gate.take()
        };
        let started = Instant::now();
        let schemas = key.schemas;
        Some(cx.background_executor().spawn(async move {
            #[cfg(test)]
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            let text = buffer.to_string();
            if !schemas {
                return (
                    started,
                    validate_json_syntax(&request.path, request.dialect, &text),
                );
            }
            if canonical_root_missing && let Ok(canonical) = request.root.canonicalize() {
                request.root = canonical;
            }
            (started, request.validate(&worker, &text))
        }))
    }

    fn apply_json(
        &mut self,
        id: DocumentId,
        key: &Key,
        started: Instant,
        result: Validation,
        cx: &mut Context<Self>,
    ) {
        if !self.json_key_is_current(id, key) {
            return;
        }
        let doc = self.documents.get_mut(id).unwrap();
        let ingress = Instant::now();
        let version = doc.version;
        let accepted = doc.diagnostic_store(JSON_SERVER).receive_local(
            JSON_SERVER,
            result.diagnostics,
            key.version,
            version,
        );
        let ingress_elapsed = ingress.elapsed();
        if accepted {
            let entry = self.json.documents.get_mut(&id).unwrap();
            entry.status = result.status;
            // Explicit hover and completion can use a previously resolved snapshot.
            if key.schemas {
                entry.schema = result.schema;
            }
            entry.task = None;
            crate::measurement::json_validation_landed(
                id,
                key.version,
                started.elapsed(),
                ingress_elapsed,
            );
            cx.notify();
        }
    }

    pub(crate) fn revalidate_json_documents(&mut self, cx: &mut Context<Self>) {
        self.json.documents.clear();
        self.sync_json(cx);
    }

    pub(crate) fn json_status_for(&self, id: DocumentId) -> Option<&SchemaStatus> {
        let path = eligible_path(self.documents.get(id)?)?;
        dialect(path, self.config_comment_paths.as_ref())?;
        let status = self
            .json
            .documents
            .get(&id)
            .and_then(|entry| entry.status.as_ref());
        status.or_else(|| (!json_needs_probe(path)).then_some(&SchemaStatus::None))
    }

    pub(crate) fn json_validation_ready(&self, id: DocumentId) -> bool {
        self.json
            .documents
            .get(&id)
            .is_some_and(|entry| entry.task.is_none() && self.json_key_is_current(id, &entry.key))
    }

    /// The selected schema and its references can be read without contacting the resolver.
    pub fn json_schema_for(
        &self,
        id: DocumentId,
    ) -> Option<(tempest_json::SchemaId, Arc<tempest_json::SchemaSet>)> {
        let schema = self.json_schema_snapshot(id)?;
        Some((schema.id, Arc::clone(&schema.set)))
    }

    fn json_schema_snapshot(&self, id: DocumentId) -> Option<&SchemaSnapshot> {
        let doc = self.documents.get(id)?;
        let path = eligible_path(doc)?;
        let entry = self.json.documents.get(&id)?;
        if doc.buffer.as_ref()?.len_bytes() > SCHEMA_SIZE_LIMIT
            || self.json.root.as_deref() != self.json_root()
            || self.json.desired.revision != entry.key.revision
            || (self.server_trust() == Some(true)) != entry.key.trusted
            || path != entry.key.path
            || dialect(path, self.config_comment_paths.as_ref()) != Some(entry.key.dialect)
        {
            return None;
        }
        entry.schema.as_ref()
    }

    pub(crate) fn json_dialect_for(&self, id: DocumentId) -> Option<JsonDialect> {
        let path = eligible_path(self.documents.get(id)?)?;
        dialect(path, self.config_comment_paths.as_ref())
    }

    pub(crate) fn json_schema_query(&self, id: DocumentId) -> Option<SchemaQuery> {
        Some(SchemaQuery {
            schema: self.json_schema_snapshot(id)?.clone(),
            dialect: self.json_dialect_for(id)?,
            text: self.documents.get(id)?.server_snapshot()?,
        })
    }

    #[cfg(test)]
    pub(crate) fn json_resolver_for_test(&self) -> Arc<Mutex<Worker>> {
        Arc::clone(&self.json.worker)
    }
}
