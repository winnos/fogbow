//! Debounced background checks for static Tailwind class tokens.
use crate::{
    foundation::Foundation,
    state::{
        analysis::Passive,
        css_definitions::Index,
        diagnostics::Diagnostic,
        documents::{Document, DocumentId},
        tailwind_unknown::{self as unknown, Lint, SERVER},
    },
    theme_adapter::ThemeAdapter,
};
use futures::{StreamExt, future::Either, stream};
use gpui::{BackgroundExecutor, Context, Task};
use std::{
    collections::{HashMap, hash_map::Entry},
    ops::Range,
    sync::Arc,
    time::Duration,
};
use tempest_lsp::{
    lifecycle::{Connection, ServerId, State},
    sync::key_to_uri,
    web::{ServerKind, TAILWIND_CLASS_ATTRIBUTES},
};
use tempest_project::DocumentKey;
use tempest_text::Buffer;

const MAX_TOKENS: usize = 500;
const MAX_IN_FLIGHT: usize = 4;
const MAX_CACHED_TOKENS: usize = 4096;

#[derive(Default)]
pub(crate) struct Host {
    checked: HashMap<DocumentId, Checked>,
    pending: Option<(Snapshot, Task<()>)>,
}

#[derive(Clone, PartialEq, Eq)]
struct Snapshot {
    document: DocumentId,
    key: DocumentKey,
    version: u64,
    server: ServerId,
    generation: u64,
}

impl Snapshot {
    fn same_document_and_server(&self, other: &Self) -> bool {
        self.key == other.key && self.server == other.server && self.generation == other.generation
    }
}

struct Checked {
    snapshot: Snapshot,
    index_current: bool,
    project_pending: bool,
    tokens: Arc<HashMap<String, bool>>,
}

struct Work {
    buffer: Buffer,
    visible: Range<usize>,
    index: Option<Arc<Index>>,
    dark_markers: Vec<String>,
    cache: Arc<HashMap<String, bool>>,
}

#[derive(Default)]
struct Outcome {
    project_pending: bool,
    learned: HashMap<String, bool>,
    diagnostics: Vec<Diagnostic>,
}

impl Foundation {
    #[cfg(test)]
    pub(crate) fn tailwind_unknown_settled(&self, id: DocumentId) -> bool {
        self.documents
            .get(id)
            .and_then(|doc| self.tailwind_unknown_snapshot(doc))
            .is_some_and(|(current, _)| {
                self.web_lsp
                    .unknown_classes
                    .checked
                    .get(&id)
                    .is_some_and(|checked| checked.index_current && checked.snapshot == current)
            })
    }

    pub(crate) fn invalidate_tailwind_unknown_classes(&mut self) {
        if self.web_lsp.unknown_classes.checked.is_empty()
            && self.web_lsp.unknown_classes.pending.is_none()
        {
            return;
        }
        self.web_lsp.unknown_classes = Host::default();
        for doc in &mut self.documents.tabs {
            clear(doc);
        }
    }

    pub(crate) fn tailwind_unknown_index_updated(&mut self, cx: &mut Context<Self>) {
        let host = &mut self.web_lsp.unknown_classes;
        host.pending = None;
        for checked in host.checked.values_mut() {
            checked.index_current = false;
        }
        self.sync_tailwind_unknown_classes(cx);
    }

    pub(crate) fn tailwind_unknown_project_published(&mut self, id: DocumentId) {
        let checked = &mut self.web_lsp.unknown_classes.checked;
        if checked.get(&id).is_some_and(|entry| entry.project_pending) {
            checked.remove(&id);
        }
    }

    fn tailwind_unknown_enabled(&self) -> bool {
        !self.lsp_shutdown_started
            && !self.quit_started
            && !self.project_switch_waiting
            && self.pending_project.is_none()
            && !self.web_lsp.seeded_features
            && self.server_trust() == Some(true)
            && self.settings.tailwind_unknown_class == Lint::Hint
            && self.analysis_allows_project(Passive::TailwindUnknownClass)
            && matches!(
                self.web_server_state(ServerKind::Tailwind),
                Some(State::Ready { .. })
            )
    }

    fn tailwind_unknown_snapshot(&self, doc: &Document) -> Option<(Snapshot, &Connection)> {
        if !self.analysis_allows(Passive::TailwindUnknownClass, doc)
            || !tempest_syntax::class_tokens::supports(&doc.path)
        {
            return None;
        }
        let (connection, key, server) = self.synced_tailwind_document(doc)?;
        Some((
            Snapshot {
                document: doc.id,
                key: key.clone(),
                version: doc.version,
                server,
                generation: connection.generation,
            },
            connection,
        ))
    }

    pub(crate) fn sync_tailwind_unknown_classes(&mut self, cx: &mut Context<Self>) {
        if !self.tailwind_unknown_enabled() {
            self.invalidate_tailwind_unknown_classes();
            return;
        }
        if self.web_lsp.tailwind.inputs_updating() {
            return;
        }
        if let Some((pending, _)) = &self.web_lsp.unknown_classes.pending {
            let current = self
                .documents
                .get(pending.document)
                .and_then(|doc| self.tailwind_unknown_snapshot(doc));
            if current.is_some_and(|(snapshot, _)| snapshot == *pending) {
                return;
            }
            self.web_lsp.unknown_classes.pending = None;
        }
        self.web_lsp.unknown_classes.checked.retain(|&id, checked| {
            let Some(doc) = self.documents.get_mut(id) else {
                return false;
            };
            if doc.key() == Some(&checked.snapshot.key)
                && doc.mode.language_features_enabled()
                && doc.valid_utf8
                && crate::analysis::document_allows(Passive::TailwindUnknownClass, doc)
            {
                true
            } else {
                clear(doc);
                false
            }
        });
        let next = self
            .documents
            .active()
            .into_iter()
            .chain(self.documents.tabs.iter())
            .find_map(|doc| {
                let (snapshot, connection) = self.tailwind_unknown_snapshot(doc)?;
                let cached = self.web_lsp.unknown_classes.checked.get(&doc.id);
                if cached.is_some_and(|cached| cached.index_current && cached.snapshot == snapshot)
                {
                    return None;
                }
                let buffer = doc.buffer.as_ref()?.snapshot();
                let viewport = doc.viewport.borrow();
                let top = viewport
                    .top_text
                    .map_or(0, |(byte, _)| byte)
                    .min(buffer.len_bytes());
                let end_line = buffer
                    .byte_to_line(top)
                    .saturating_add(viewport.visible.len());
                let work = Work {
                    visible: top..buffer.line_to_byte(end_line),
                    buffer,
                    index: self.stylesheet_index().and(self.css_definitions.clone()),
                    dark_markers: self.web_lsp.tailwind.dark_markers().cloned().collect(),
                    cache: cached
                        .filter(|entry| entry.snapshot.same_document_and_server(&snapshot))
                        .map(|entry| entry.tokens.clone())
                        .unwrap_or_default(),
                };
                Some((snapshot, connection.clone(), work))
            });
        let Some((snapshot, connection, work)) = next else {
            return;
        };
        let executor = cx.background_executor().clone();
        let delay = cx
            .global::<ThemeAdapter>()
            .scales
            .motion
            .syntax_error_delay_ms;
        let timer = executor.timer(Duration::from_millis(delay as u64));
        let current = snapshot.clone();
        let task = cx.spawn(async move |this, cx| {
            timer.await;
            let key = current.key.clone();
            let worker = executor.clone();
            let outcome = executor
                .spawn(async move {
                    let timeout = worker.timer(Duration::from_secs(8));
                    match futures::future::select(
                        Box::pin(work.check(&key, connection, &worker)),
                        timeout,
                    )
                    .await
                    {
                        Either::Left((outcome, _)) => outcome,
                        Either::Right(_) => Outcome::default(),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.finish_tailwind_unknown(current, outcome, cx)
            });
        });
        self.web_lsp.unknown_classes.pending = Some((snapshot, task));
    }

    fn finish_tailwind_unknown(
        &mut self,
        snapshot: Snapshot,
        outcome: Outcome,
        cx: &mut Context<Self>,
    ) {
        self.web_lsp.unknown_classes.pending = None;
        let id = snapshot.document;
        if self.tailwind_unknown_enabled()
            && !self.web_lsp.tailwind.inputs_updating()
            && self
                .documents
                .get(id)
                .and_then(|doc| self.tailwind_unknown_snapshot(doc))
                .is_some_and(|(current, _)| current == snapshot)
        {
            let mut tokens = self
                .web_lsp
                .unknown_classes
                .checked
                .remove(&id)
                .filter(|entry| entry.snapshot.same_document_and_server(&snapshot))
                .map(|entry| entry.tokens)
                .unwrap_or_default();
            if !outcome.learned.is_empty() {
                let cache = Arc::make_mut(&mut tokens);
                if cache.len() + outcome.learned.len() > MAX_CACHED_TOKENS {
                    cache.clear();
                }
                cache.extend(outcome.learned);
            }
            let doc = self.documents.get_mut(id).unwrap();
            if !doc
                .diagnostics
                .entries
                .iter()
                .filter(|entry| entry.server == SERVER)
                .eq(&outcome.diagnostics)
            {
                doc.diagnostics.receive_local(
                    SERVER,
                    outcome.diagnostics,
                    snapshot.version,
                    doc.version,
                );
                cx.notify();
            }
            self.web_lsp.unknown_classes.checked.insert(
                id,
                Checked {
                    snapshot,
                    index_current: true,
                    project_pending: outcome.project_pending,
                    tokens,
                },
            );
            self.sync_problems_window();
        }
        self.sync_tailwind_unknown_classes(cx);
    }
}

fn clear(doc: &mut Document) {
    for store in [&mut doc.diagnostics, &mut doc.held] {
        if store.entries.iter().any(|entry| entry.server == SERVER) {
            store.remove_server(SERVER);
        }
    }
}

impl Work {
    async fn check(
        self,
        key: &DocumentKey,
        connection: Connection,
        worker: &BackgroundExecutor,
    ) -> Outcome {
        let mut outcome = Outcome::default();
        if !connection.capabilities.hover {
            return outcome;
        }
        let ranges =
            tempest_syntax::class_tokens::scan(key.path(), &self.buffer, TAILWIND_CLASS_ATTRIBUTES);
        if ranges.is_empty() {
            return outcome;
        }
        let Ok(uri) = key_to_uri(key) else {
            return outcome;
        };
        match project_ready(&connection, &uri, worker).await {
            Some(true) => {}
            Some(false) => return outcome,
            None => {
                outcome.project_pending = true;
                return outcome;
            }
        }
        let source = self.buffer.to_string();
        let mut prioritized = ranges.clone();
        prioritized.sort_by_key(|range| {
            (
                &source[range.clone()] != "flex",
                !self.visible.contains(&range.start),
            )
        });
        let mut unique = HashMap::new();
        let mut tokens = Vec::new();
        let exempt = |token: &str| {
            matches!(token.split('/').next(), Some("group" | "peer"))
                || self.dark_markers.iter().any(|marker| marker == token)
        };
        for range in prioritized {
            let token = &source[range.clone()];
            if !exempt(token)
                && let Entry::Vacant(entry) = unique.entry(token)
            {
                entry.insert(range.start);
                tokens.push(token);
                if tokens.len() == MAX_TOKENS {
                    break;
                }
            }
        }
        let hover = |token: &str| {
            let position = connection.encoding.position(&self.buffer, unique[token]);
            connection.router.request(
                "textDocument/hover",
                serde_json::json!({
                    "textDocument": {"uri": uri}, "position": position,
                }),
            )
        };
        // Prefer the standard canary when the document has it. An unmapped
        // document can return null for every hover, including flex.
        if unique.contains_key("flex") && self.cache.get("flex") != Some(&true) {
            if hover("flex").await.ok().and_then(hover_result) != Some(true) {
                return outcome;
            }
            outcome.learned.insert("flex".into(), true);
        }
        let uncached = (0..tokens.len()).filter(|&index| {
            let token = tokens[index];
            token != "flex" && !self.cache.contains_key(token)
        });
        let mut replies = stream::iter(uncached)
            .map(|index| {
                let reply = hover(tokens[index]);
                async move { (index, reply.await.ok().and_then(hover_result)) }
            })
            .buffer_unordered(MAX_IN_FLIGHT);
        while let Some((index, known)) = replies.next().await {
            if let Some(known) = known {
                outcome.learned.insert(tokens[index].to_owned(), known);
            }
        }
        let lookup = |token: &str| {
            outcome
                .learned
                .get(token)
                .or_else(|| self.cache.get(token))
                .copied()
        };
        // Prefixed projects may have no bare flex token. Their own utility
        // hover must still succeed before treating any null result as unknown.
        if tokens.iter().any(|token| lookup(token) == Some(true)) {
            outcome.diagnostics = ranges
                .into_iter()
                .filter_map(|range| {
                    let token = &source[range.clone()];
                    (unique.contains_key(token)
                        && lookup(token) == Some(false)
                        && !unknown::defined(self.index.as_deref(), token))
                    .then(|| unknown::diagnostic(token, range))
                })
                .collect();
        } else {
            // A project reload or unsupported document can return null for
            // every token. Do not let that poison future snapshots.
            outcome.learned.clear();
        }
        outcome
    }
}

async fn project_ready(
    connection: &Connection,
    uri: &str,
    worker: &BackgroundExecutor,
) -> Option<bool> {
    for attempt in 0..5 {
        if attempt != 0 {
            worker.timer(Duration::from_millis(250)).await;
        }
        match connection
            .router
            .request("@/tailwindCSS/getProject", serde_json::json!({"uri": uri}))
            .await
        {
            Ok(serde_json::Value::Null) => continue,
            Ok(project) => {
                return Some(
                    project["version"]
                        .as_str()
                        .and_then(|version| version.split('.').next()?.parse::<u32>().ok())
                        .is_some_and(|major| major >= 3),
                );
            }
            Err(_) => return Some(false),
        }
    }
    None
}

fn hover_result(value: serde_json::Value) -> Option<bool> {
    if value.is_null() {
        Some(false)
    } else {
        value
            .get("contents")
            .filter(|contents| !contents.is_null())
            .map(|_| true)
    }
}
