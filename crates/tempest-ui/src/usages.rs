//! Delayed highlight requests; answers replace only document-owned marks.
use crate::{
    foundation::Foundation,
    state::{analysis::Passive, requests::Ticket},
};
use gpui::*;
use std::time::Duration;

impl Foundation {
    pub(crate) fn stop_usages(&mut self) {
        self.usage_request = None;
        self.usage_timer = None;
        self.usage.cancel();
        for doc in &mut self.documents.tabs {
            doc.usages.clear();
        }
    }
    pub(crate) fn accept_usages(
        &mut self,
        ticket: &Ticket,
        ranges: Vec<(std::ops::Range<usize>, tempest_lsp::highlight::Kind)>,
    ) -> bool {
        if !self
            .signature_current()
            .is_some_and(|current| self.usage.slot.accepts(ticket, &current))
        {
            return false;
        }
        if self.composition().is_some() {
            self.usage.seen = None;
            return false;
        }
        let doc = self.documents.get_mut(ticket.document.unwrap()).unwrap();
        doc.usages.replace(ranges);
        doc.usages.version = ticket.version;
        doc.usages.answered = ticket.version;
        true
    }
    pub(crate) fn sync_usages(&mut self, cx: &mut Context<Self>) {
        let current = self.signature_current();
        if self.usage.seen.as_ref().is_some_and(|seen| {
            current.as_ref().is_none_or(|c| {
                seen.document != c.document
                    || seen.session != c.session
                    || seen.generation != c.generation
            })
        }) {
            if let Some(id) = self.usage.seen.as_ref().and_then(|s| s.document)
                && let Some(doc) = self.documents.get_mut(id)
            {
                doc.usages.clear();
            }
            self.usage.cancel();
            self.usage_request = None;
            self.usage_timer = None;
        }
        let Some(current) = current else {
            return;
        };
        let doc = self.documents.active().unwrap();
        let enabled = self.settings.usage_highlight
            && self.analysis_allows(Passive::UsageHighlight, doc)
            && doc.selections.selections.len() == 1
            && self.occurrence_session().is_none()
            && doc.mode.language_features_enabled()
            && self
                .lsp_status
                .connection
                .as_ref()
                .is_some_and(|c| c.capabilities.document_highlight);
        if !enabled {
            self.documents
                .get_mut(current.document.unwrap())
                .unwrap()
                .usages
                .clear();
            self.usage.cancel();
            self.usage_request = None;
            self.usage_timer = None;
            return;
        }
        let byte = doc.selections.selections[0].head;
        let now = self.executor_now(cx);
        if self.usage.changed(&current) {
            self.usage.slot.cancel();
            self.usage_request = None;
            self.usage_timer = None;
            let doc = self.documents.get_mut(current.document.unwrap()).unwrap();
            if doc.usages.version != doc.version {
                doc.usages.clear();
            }
            let request = doc.usages.answered != doc.version || !doc.usages.contains(byte);
            if doc.usages.answered == doc.version && request {
                doc.usages.clear();
            }
            self.usage.seen = Some(current.clone());
            self.usage.due = request.then(|| {
                now + Duration::from_millis(
                    cx.global::<crate::theme_adapter::ThemeAdapter>()
                        .scales
                        .motion
                        .usage_delay_ms as u64,
                )
            });
        }
        let Some(due) = self.usage.due else {
            return;
        };
        if now < due {
            if self.usage_timer.is_none() {
                self.usage_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(due - now).await;
                    let _ = this.update(cx, |this, cx| {
                        this.usage_timer = None;
                        cx.notify();
                    });
                }));
            }
            return;
        }
        let doc = self.documents.active().unwrap();
        // A skipped passive decision remains due; it never flushes syntax or IME.
        if self.composition().is_some()
            || doc.syntax.pending_command.is_some()
            || !self.editor_focused()
            || self.popup.is_some()
            || self.dialog.is_some()
            || self.menu.is_some()
            || !self.lsp_attached.contains_key(&doc.id)
        {
            return;
        }
        let snapshot = doc.buffer.as_ref().unwrap().snapshot();
        self.sync_language_server(cx);
        let Some(session) = &self.lsp_session else {
            return;
        };
        let key = self
            .lsp_attached
            .get(&current.document.unwrap())
            .unwrap()
            .clone();
        let ticket = self.usage.slot.begin(&current);
        let (reply, incoming) = tokio::sync::oneshot::channel();
        let requested = crate::measurement::now();
        session.send(crate::state::lsp::Command::Request {
            key: Some(key),
            version: ticket.version,
            generation: ticket.generation,
            query: crate::state::lsp::Query::Highlights { byte },
            reply,
        });
        self.usage.requests += 1;
        self.usage.due = None;
        self.usage_request = Some(cx.spawn(async move |this, cx| {
            let answer = incoming.await;
            let received = crate::measurement::now();
            let ranges = match answer {
                Ok(Ok(crate::state::lsp::Answer::Highlights(mut ranges))) => Some(
                    cx.background_executor()
                        .spawn(async move {
                            crate::state::usages::round_ranges(&snapshot, &mut ranges);
                            ranges
                        })
                        .await,
                ),
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                // A superseded task is dropped; its ticket is also checked here.
                if let Some(ranges) = ranges {
                    if this.accept_usages(&ticket, ranges) {
                        crate::measurement::record(|m| {
                            m.usage_response_ms.push(received - requested);
                            m.language_answer(
                                crate::state::measurement::LanguageFeature::Usage,
                                ticket,
                                received,
                            );
                        });
                    }
                }
                this.usage_request = None;
                cx.notify();
            });
        }));
    }
}

impl Foundation {
    pub fn arrange_usages_scene(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use gpui::EntityInputHandler;
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.name() == "store.ts")
        else {
            return false;
        };
        let Some(buffer) = doc.buffer.as_ref() else {
            return false;
        };
        let Some(byte) = buffer.to_string().find("${id}.json") else {
            return false;
        };
        let start = buffer.byte_to_utf16_offset(byte + 2);
        self.open_find(window, cx);
        self.replace_text_in_range(None, "#cache", window, cx);
        self.focus_editor(window, cx);
        self.set_selected_text_range(start..start + "id".len(), window, cx);
        true
    }

    pub fn arrange_usages_scene_ready(&self) -> bool {
        self.documents.active().is_some_and(|doc| {
            doc.usages.answered == doc.version
                && doc.usages.version == doc.version
                && !doc.usages.ranges.is_empty()
                && doc.usages.contains(doc.selections.selections[0].head)
                && self.find.as_ref().is_some_and(|bar| {
                    bar.last_applied
                        .as_ref()
                        .is_some_and(|key| key.document == doc.id && key.version == doc.version)
                        && bar.requests.running.is_none()
                        && bar.requests.queued.is_none()
                        && !doc.find.ranges.is_empty()
                })
        })
    }
}
