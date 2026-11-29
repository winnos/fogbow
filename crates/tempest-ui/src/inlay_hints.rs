use crate::{
    foundation::Foundation,
    lsp::server_language,
    state::{
        documents::{Document, DocumentId},
        inlay_hints::{Snapshot, preferences, request_windows},
        lsp::{Answer, Command, Query},
        requests::{Anchor, Current, Slot},
    },
};
use gpui::{Context, Task};
use std::{collections::HashMap, ops::Range};
use tempest_lsp::{inlay_hints::Preferences, lifecycle::State};
use tempest_text::AppliedTransaction;

#[derive(Default)]
pub(crate) struct Host {
    connection: Option<(u64, u64)>,
    documents: HashMap<DocumentId, Pending>,
    disabled_for_driver: bool,
}

#[derive(Default)]
struct Pending {
    slot: Slot,
    window: Option<Window>,
    // Keep the individual runs so opening a fold exposes uncovered rows.
    requested: Option<(u64, Vec<Range<usize>>)>,
    request: Option<Task<()>>,
}

#[derive(Clone, Eq, PartialEq)]
struct Window {
    visible: Range<usize>,
    ranges: Vec<Range<usize>>,
}

impl Foundation {
    pub(crate) fn inlay_snapshot(
        &self,
        doc: &Document,
        preview: Option<&AppliedTransaction>,
    ) -> Snapshot {
        let snapshot = doc.inlay_hints.snapshot();
        match preview {
            Some(record) => snapshot.shifted(record),
            None => snapshot,
        }
    }

    /// Keep existing scene and performance workloads independent of live hints.
    pub fn disable_inlay_hints_for_driver(&mut self) {
        self.inlay.disabled_for_driver = true;
    }

    pub fn inlay_hints_settled(&self) -> bool {
        self.inlay
            .documents
            .values()
            .all(|pending| pending.request.is_none())
    }

    pub(crate) fn sync_inlay_hints(&mut self, _: &mut Context<Self>) {
        let wanted = preferences(&self.settings, !self.inlay.disabled_for_driver);
        let connection = self.inlay_connection();
        if self.inlay.connection != connection {
            self.inlay.connection = connection;
            self.inlay.documents.clear();
        }
        if wanted.is_none()
            || self.lsp_shutdown_started
            || matches!(
                self.lsp_status.state,
                Some(State::Stopped(_) | State::NotFound(_))
            )
        {
            self.inlay.documents.clear();
            for doc in &mut self.documents.tabs {
                doc.inlay_hints.clear();
            }
        }
        self.inlay
            .documents
            .retain(|id, _| self.lsp_attached.contains_key(id));
    }

    pub(crate) fn inlay_viewport(
        &mut self,
        document: DocumentId,
        rows: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) {
        if self.composition().is_some()
            || self.documents.active != Some(document)
            || self.inlay_current(document).is_none()
        {
            return;
        }
        let Some((first, last)) = rows else { return };
        let doc = self.documents.get(document).unwrap();
        let Some(buffer) = &doc.buffer else { return };
        let folds = doc.folds.map();
        let visible = folds.to_display(first)..folds.to_display(last) + 1;
        let pending = self.inlay.documents.entry(document).or_default();
        if pending.requested.as_ref().is_some_and(|(version, ranges)| {
            *version == doc.version
                && folds.runs(visible.clone()).all(|run| {
                    let start = buffer.line_to_byte(run.start);
                    let end = buffer.line_to_byte(run.end);
                    ranges
                        .iter()
                        .any(|range| range.start <= start && end <= range.end)
                })
        }) {
            return;
        }
        let ranges = request_windows(buffer, folds, visible.clone());
        pending.window = Some(Window { visible, ranges });
        self.start_inlay_request(document, cx);
    }

    fn inlay_connection(&self) -> Option<(u64, u64)> {
        let connection = self.lsp_status.connection.as_ref()?;
        connection
            .capabilities
            .inlay_hint
            .then_some((self.lsp_epoch, connection.generation))
    }

    fn inlay_current(&self, document: DocumentId) -> Option<Current> {
        let (session, generation) = self.inlay_connection()?;
        let doc = self.documents.get(document)?;
        if self.lsp_shutdown_started
            || preferences(&self.settings, !self.inlay.disabled_for_driver)?
                == Preferences::default()
            || server_language(doc).is_none()
            || self.lsp_attached.get(&document) != Some(doc.key()?)
        {
            return None;
        }
        Some(Current {
            session,
            generation: Some(generation),
            document: Some(document),
            version: doc.version,
            anchor: Anchor::None,
        })
    }

    fn start_inlay_request(&mut self, document: DocumentId, cx: &mut Context<Self>) {
        let current = self
            .inlay_current(document)
            .filter(|_| self.documents.active == Some(document) && self.composition().is_none());
        let Some(pending) = self.inlay.documents.get_mut(&document) else {
            return;
        };
        let Some(current) = current else {
            return;
        };
        let Some(key) = self.lsp_attached.get(&document).cloned() else {
            return;
        };
        let Some(window) = pending.window.clone() else {
            return;
        };
        let folds = self.documents.get(document).unwrap().folds.map().clone();
        let ticket = pending.slot.begin(&current);
        pending.requested = Some((current.version, window.ranges.clone()));
        // Replacing the task closes its reply receiver and cancels the old RPC.
        pending.request = Some(cx.spawn(async move |this, cx| {
            let mut hints = Vec::new();
            let mut complete = true;
            for range in &window.ranges {
                let reply = this
                    .update(cx, |this, _| {
                        let current = this.inlay_current(document)?;
                        let pending = this.inlay.documents.get(&document)?;
                        if !pending.slot.accepts(&ticket, &current)
                            || this.composition().is_some()
                            || this.lsp_attached.get(&document) != Some(&key)
                        {
                            return None;
                        }
                        let session = this.lsp_session.as_ref()?;
                        let (reply, incoming) = tokio::sync::oneshot::channel();
                        session.send(Command::Request {
                            key: Some(key.clone()),
                            version: ticket.version,
                            generation: ticket.generation,
                            query: Query::InlayHints {
                                range: range.clone(),
                            },
                            reply,
                        });
                        Some(incoming)
                    })
                    .ok()
                    .flatten();
                let Some(reply) = reply else {
                    complete = false;
                    break;
                };
                match reply.await {
                    Ok(Ok(Answer::InlayHints(run))) => hints.extend(run),
                    _ => {
                        complete = false;
                        break;
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                let current = this.inlay_current(document);
                let composing = this.composition().is_some();
                let Some(pending) = this.inlay.documents.get_mut(&document) else {
                    return;
                };
                let Some(current) =
                    current.filter(|current| pending.slot.accepts_origin(&ticket, current))
                else {
                    return;
                };
                pending.request = None;
                if composing {
                    pending.requested = None;
                }
                if !complete
                    || composing
                    || !pending.slot.accepts(&ticket, &current)
                    || this.lsp_attached.get(&document) != Some(&key)
                {
                    return;
                }
                let Some((first, last)) = window.ranges.first().zip(window.ranges.last()) else {
                    return;
                };
                let Some(doc) = this.documents.get_mut(document) else {
                    return;
                };
                let Some(buffer) = &doc.buffer else { return };
                doc.inlay_hints.replace_visible(
                    buffer,
                    &folds,
                    window.visible,
                    first.start..last.end,
                    hints,
                );
                cx.notify();
            });
        }));
    }
}
