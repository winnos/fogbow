//! Completion work is observed here once per frame, using committed document text.
use crate::{
    foundation::Foundation,
    state::{
        completion::{
            self, Armed, ItemIdentity, List, MainEdit, RankedView, ResolveFailure, ResolveState,
            ResolvedAnswer,
        },
        lsp::{Answer, Command, Query},
        requests::{Current, Ticket},
    },
};
use gpui::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tempest_lsp::completion::Trigger;

#[derive(Default)]
pub(crate) struct Controller {
    seen: Option<Current>,
    delay: Option<u32>,
    epoch: Option<Instant>,
    timer_id: u64,
    timer: Option<Task<()>>,
    due: Option<u64>,
    request: Option<Task<()>>,
    answer: Option<(Ticket, Option<List>)>,
    rank: Option<Task<()>>,
    rank_cancel: Option<Arc<AtomicBool>>,
    rank_key: Option<(u64, u64)>,
    rank_done: bool,
    ranked: Option<(Ticket, RankedView)>,
    selected: Option<ItemIdentity>,
    resolve: Option<Task<()>>,
    resolving: Option<ResolveRequest>,
    resolved: Option<(ResolveRequest, Result<ResolvedAnswer, ResolveFailure>)>,
    pub(crate) resolved_view: Option<(ItemIdentity, Arc<ResolvedAnswer>)>,
}
struct ResolveRequest {
    ticket: Ticket,
    identity: ItemIdentity,
    main: Option<std::ops::Range<usize>>,
}
impl Controller {
    fn cancel_rank(&mut self) {
        if let Some(cancel) = &self.rank_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }
    fn cancel(&mut self) {
        self.timer = None;
        self.due = None;
        self.request = None;
        self.answer = None;
        self.cancel_rank();
        self.rank_key = None;
        self.ranked = None;
        self.selected = None;
        self.resolved_view = None;
    }
}

impl Foundation {
    pub(crate) fn close_completion(&mut self) {
        let pending = self
            .completion_ui
            .resolving
            .as_ref()
            .is_some_and(|request| {
                self.documents.tabs.iter().any(|doc| {
                    Some(doc.id) == request.ticket.document
                        && doc
                            .completion
                            .pending
                            .as_ref()
                            .is_some_and(|p| p.identity == request.identity)
                })
            });
        if !pending {
            self.cancel_completion_resolve();
        }
        self.completion_ui.cancel();
        for doc in &mut self.documents.tabs {
            doc.completion.close();
        }
    }

    fn completion_passive(&self) -> bool {
        self.composition().is_none()
            && self.server_trust() == Some(true)
            && self.lsp_session.is_some()
            && self
                .lsp_status
                .connection
                .as_ref()
                .is_some_and(|c| c.capabilities.completion.is_some())
            && self.documents.active().is_some_and(|doc| {
                doc.syntax.pending_command.is_none()
                    && doc.completion.pending.is_none()
                    && doc.read_only_reason.is_none()
                    && doc.mode.language_features_enabled()
                    && doc.server_snapshot().is_some()
                    && self.lsp_attached.contains_key(&doc.id)
            })
    }

    // The action registration and key routing share this entry point.
    pub fn trigger_completion(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.editor_focused() || self.composition().is_some() || self.popup.is_some() {
            return false;
        }
        self.flush_pending_command(cx);
        self.sync_language_server(cx);
        if !self.completion_passive() {
            return false;
        }
        self.close_completion();
        self.start_completion(Trigger::Invoked, true, cx);
        cx.notify();
        true
    }

    pub(crate) fn sync_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.signature_current();
        let owner_changed = self.completion_ui.seen.as_ref().is_some_and(|seen| {
            current.as_ref().is_none_or(|now| {
                seen.session != now.session
                    || seen.generation != now.generation
                    || seen.document != now.document
            })
        });
        if owner_changed {
            self.close_completion();
        }
        let previous = self.completion_ui.seen.take();
        self.completion_ui.seen = current.clone();
        let Some(current) = current else { return };
        self.receive_completion_resolve(&current);
        let doc = self.documents.active().unwrap();
        if !self.editor_focused()
            || !self.focus_handle.is_focused(window)
            || !window.is_window_active()
            || self.popup.is_some()
            || self.menu.is_some()
            || self.dialog.is_some()
            || (self.diagnostic_hover.caret_anchored() && self.diagnostic_hover.shown())
            || !doc.mode.language_features_enabled()
            || doc.buffer.is_none()
            || doc.read_only_reason.is_some()
            || self.lsp_status.connection.is_none()
        {
            self.close_completion();
            return;
        }
        let id = doc.id;
        let caret = doc.selections.selections[0].head;
        let composing = self.composition().is_some();
        let delay = self.settings.completion_delay;
        let changed_delay = self
            .completion_ui
            .delay
            .replace(delay)
            .is_some_and(|old| old != delay);
        let doc = self.documents.get_mut(id).unwrap();
        if changed_delay && doc.completion.armed.is_some() {
            doc.completion.clear_note();
        }
        if !self.settings.completion_auto {
            doc.completion.clear_note();
            if doc.completion.showing.as_ref().is_some_and(|l| !l.manual)
                || doc
                    .completion
                    .requesting
                    .as_ref()
                    .is_some_and(|r| !r.manual)
            {
                self.close_completion();
                return;
            }
        }
        if let Some((ticket, answer)) = self.completion_ui.answer.take() {
            let doc = self.documents.get_mut(id).unwrap();
            if doc
                .completion
                .slots
                .completion
                .accepts_origin(&ticket, &current)
            {
                self.completion_ui.request = None;
                if let Some(list) = answer {
                    if !doc.completion.adopt(
                        list,
                        &current,
                        doc.buffer.as_ref().unwrap(),
                        caret,
                        composing,
                    ) {
                        doc.completion.requesting = None;
                    }
                } else {
                    doc.completion.requesting = None;
                }
                self.completion_ui.rank_key = None;
            }
        }
        if self.completion_ui.rank_done {
            self.completion_ui.rank = None;
            self.completion_ui.rank_cancel = None;
            self.completion_ui.rank_done = false;
            if let Some((ticket, ranked)) = self.completion_ui.ranked.take()
                && !composing
                && ticket.session == current.session
                && Some(ticket.generation) == current.generation
                && ticket.document == current.document
                && let Some(list) = self
                    .documents
                    .get_mut(id)
                    .unwrap()
                    .completion
                    .showing
                    .as_mut()
                && list.apply_ranked(ranked)
            {
                // The submitted frame must include the newly ranked view.
                cx.notify();
            } else {
                self.completion_ui.rank_key = None;
            }
        }
        if composing {
            let doc = self.documents.get_mut(id).unwrap();
            doc.completion.clear_note();
            if doc
                .completion
                .showing
                .as_ref()
                .is_some_and(|list| list.payload.is_empty())
            {
                self.close_completion();
            }
            self.completion_ui.timer = None;
            self.completion_ui.due = None;
            self.completion_ui.cancel_rank();
            return;
        }
        let doc = self.documents.get_mut(id).unwrap();
        let note = doc.completion.note.take().filter(|note| {
            note.document == id && note.version == doc.version && note.caret == caret
        });
        let trigger = note.as_ref().and_then(|note| {
            self.lsp_status
                .connection
                .as_ref()
                .and_then(|c| c.capabilities.completion.as_ref())
                .filter(|options| options.trigger.contains(&note.last))
                .map(|_| note.last)
        });
        if let Some(ch) = trigger {
            self.close_completion();
            if self.settings.completion_auto {
                if self.completion_passive() {
                    self.start_completion(Trigger::Character(ch), false, cx);
                } else {
                    self.documents.get_mut(id).unwrap().completion.note = note;
                }
            }
            return;
        }
        let doc = self.documents.get_mut(id).unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let mut rerequest = None;
        if let Some(list) = doc.completion.showing.as_mut() {
            let old_query = list.query.clone();
            let empty_changed = list.payload.is_empty()
                && previous
                    .as_ref()
                    .is_some_and(|p| p.version != current.version || p.anchor != current.anchor);
            if empty_changed
                || !list.set_query(buffer, caret)
                || (!old_query.is_empty() && list.query.is_empty())
            {
                self.close_completion();
                return;
            }
            if (list.displaced || (list.incomplete && list.request_version != doc.version))
                && doc
                    .completion
                    .requesting
                    .as_ref()
                    .is_none_or(|r| r.ticket.version != doc.version || r.origin_caret != caret)
            {
                rerequest = Some(list.manual);
            }
        } else if let Some(request) = &doc.completion.requesting {
            if completion::query(buffer, request.word_start, caret).is_none()
                || (caret == request.word_start && request.origin_caret > request.word_start)
            {
                self.close_completion();
                return;
            }
            // Typed-ahead notes belong to this request, not to a second automatic one.
            return;
        } else if let Some(note) = note {
            if self.settings.completion_auto
                && completion::identifier_grapheme(&note.last.to_string())
            {
                self.completion_ui.timer_id = self.completion_ui.timer_id.wrapping_add(1);
                let timer = self.completion_ui.timer_id;
                let epoch = *self
                    .completion_ui
                    .epoch
                    .get_or_insert_with(|| cx.background_executor().now());
                let now = cx.background_executor().now().duration_since(epoch);
                doc.completion.armed = Some(Armed {
                    note,
                    deadline: now + Duration::from_millis(delay.into()),
                    timer,
                });
                self.completion_ui.due = None;
                self.completion_ui.timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(delay.into()))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.completion_ui.due = Some(timer);
                        cx.notify();
                    });
                }));
            } else {
                doc.completion.armed = None;
            }
        }
        let doc = self.documents.active().unwrap();
        let armed = doc.completion.armed.as_ref();
        let stale_arm = armed.is_some_and(|a| {
            a.note.document != id || a.note.version != doc.version || a.note.caret != caret
        });
        if stale_arm {
            self.documents.get_mut(id).unwrap().completion.armed = None;
        }
        if self.documents.active().unwrap().completion.armed.is_none() {
            self.completion_ui.timer = None;
            self.completion_ui.due = None;
        }
        if self.completion_passive() {
            if let Some(manual) = rerequest {
                self.start_completion(Trigger::Incomplete, manual, cx);
            } else if self
                .documents
                .active()
                .unwrap()
                .completion
                .armed
                .as_ref()
                .is_some_and(|a| self.completion_ui.due == Some(a.timer))
            {
                self.start_completion(Trigger::Invoked, false, cx);
            }
        }
        self.rank_completion(cx);
        self.sync_completion_resolve(&current, window, cx);
    }

    fn cancel_completion_resolve(&mut self) {
        if let Some(request) = self.completion_ui.resolving.take()
            && let Some(doc) = request
                .ticket
                .document
                .and_then(|id| self.documents.get_mut(id))
            && let Some(list) = doc
                .completion
                .showing
                .as_mut()
                .filter(|list| list.id == request.identity.list)
            && let Some(state) = list.resolve.get_mut(&request.identity.index)
        {
            state.finish(request.ticket.epoch, Err(ResolveFailure::Closed));
        }
        self.completion_ui.resolve = None;
        self.completion_ui.resolved = None;
    }

    fn receive_completion_resolve(&mut self, current: &Current) {
        let Some((request, mut result)) = self.completion_ui.resolved.take() else {
            return;
        };
        if self.completion_ui.resolving.as_ref().is_some_and(|r| {
            r.ticket.epoch == request.ticket.epoch && r.identity == request.identity
        }) {
            self.completion_ui.resolve = None;
            self.completion_ui.resolving = None;
        }
        let Some(doc) = current.document.and_then(|id| self.documents.get_mut(id)) else {
            return;
        };
        let pending = doc
            .completion
            .pending
            .as_ref()
            .is_some_and(|p| p.identity == request.identity);
        if request.ticket.session != current.session
            || Some(request.ticket.generation) != current.generation
            || request.ticket.document != current.document
            || (!pending
                && !doc
                    .completion
                    .slots
                    .resolve
                    .accepts_origin(&request.ticket, current))
        {
            return;
        }
        if result.as_ref().is_ok_and(|answer| {
            answer.identity != request.identity
                || answer.version != request.ticket.version
                || !doc.completion.log.can_map(answer.version)
                || doc.completion.log.version != current.version
        }) {
            result = Err(ResolveFailure::Error);
        }
        if let Ok(answer) = &result
            && let (Some(expected), Some(actual)) = (&request.main, &answer.edit_range)
            && expected != actual
        {
            eprintln!(
                "tempest-lsp-failed: resolved completion range differs; keeping the list range"
            );
        }
        if pending {
            match result {
                Ok(answer) => {
                    doc.feed_pending_resolve(answer);
                }
                Err(reason) => {
                    doc.completion
                        .pending
                        .as_mut()
                        .unwrap()
                        .resolve
                        .finish(request.ticket.epoch, Err(reason));
                }
            }
        } else if let Some(list) = doc
            .completion
            .showing
            .as_mut()
            .filter(|list| list.id == request.identity.list)
            && let Some(state) = list.resolve.get_mut(&request.identity.index)
        {
            state.finish(request.ticket.epoch, result);
        }
    }

    fn sync_completion_resolve(
        &mut self,
        current: &Current,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(list) = self
            .documents
            .active()
            .and_then(|doc| doc.completion.showing.as_ref())
        else {
            return;
        };
        let Some(row) = list.view.get(list.selected) else {
            return;
        };
        let identity = ItemIdentity {
            list: list.id,
            index: row.item,
        };
        let changed = self.completion_ui.selected != Some(identity);
        if changed {
            self.cancel_completion_resolve();
            self.completion_ui.selected = Some(identity);
            self.completion_ui.resolved_view = None;
            let owner = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = owner.update(cx, |_, cx| cx.notify());
            });
        }
        let doc = self.documents.get_mut(current.document.unwrap()).unwrap();
        let list = doc.completion.showing.as_mut().unwrap();
        let state = list
            .resolve
            .entry(identity.index)
            .or_insert(ResolveState::NotRequested);
        if let ResolveState::Resolved(answer) = state {
            if self
                .completion_ui
                .resolved_view
                .as_ref()
                .is_none_or(|(shown, _)| *shown != identity)
            {
                self.completion_ui.resolved_view = Some((identity, Arc::new(answer.clone())));
            }
            return;
        }
        if !matches!(state, ResolveState::NotRequested) {
            return;
        }
        if list.displaced {
            *state = ResolveState::Failed(ResolveFailure::Displaced);
            return;
        }
        if !self
            .lsp_status
            .connection
            .as_ref()
            .and_then(|c| c.capabilities.completion.as_ref())
            .is_some_and(|c| c.resolve)
        {
            *state = ResolveState::Failed(ResolveFailure::Unsupported);
            return;
        }
        if changed || !self.completion_passive() {
            return;
        }
        self.sync_language_server(cx);
        let doc = self.documents.get_mut(current.document.unwrap()).unwrap();
        let list = doc.completion.showing.as_mut().unwrap();
        let raw = list.payload[identity.index as usize].raw.clone();
        let main = match &list.ranges[identity.index as usize].main {
            MainEdit::Range(range) => doc.completion.log.map(range.clone(), list.request_version),
            MainEdit::Default { .. } => None,
        };
        let ticket = doc.completion.slots.resolve.begin(current);
        list.resolve
            .get_mut(&identity.index)
            .unwrap()
            .start(ticket.epoch, ticket.version);
        let (reply, incoming) = tokio::sync::oneshot::channel();
        self.lsp_session.as_ref().unwrap().send(Command::Request {
            key: self.lsp_attached.get(&doc.id).cloned(),
            version: ticket.version,
            generation: ticket.generation,
            query: Query::Resolve { raw, identity },
            reply,
        });
        let request = ResolveRequest {
            ticket: ticket.clone(),
            identity,
            main: main.clone(),
        };
        self.completion_ui.resolving = Some(ResolveRequest {
            ticket,
            identity,
            main,
        });
        self.completion_ui.resolve = Some(cx.spawn(async move |this, cx| {
            use tempest_lsp::rpc::Error;
            let result = match incoming.await {
                Ok(Ok(Answer::Resolved(answer))) => Ok(answer),
                Ok(Err(Error::Unsupported)) => Err(ResolveFailure::Unsupported),
                Err(_) | Ok(Err(Error::Closed)) => Err(ResolveFailure::Closed),
                Ok(Err(Error::Protocol(message))) if message == "Language request timed out" => {
                    Err(ResolveFailure::Timeout)
                }
                _ => Err(ResolveFailure::Error),
            };
            let _ = this.update(cx, |this, cx| {
                this.completion_ui.resolved = Some((request, result));
                cx.notify();
            });
        }));
    }

    fn start_completion(&mut self, trigger: Trigger, manual: bool, cx: &mut Context<Self>) {
        self.sync_language_server(cx);
        let Some(current) = self.signature_current() else {
            return;
        };
        let doc = self.documents.active().unwrap();
        let caret = doc.selections.selections[0].head;
        let Some(start) = (if matches!(trigger, Trigger::Character(_)) {
            Some(caret)
        } else {
            completion::word_start(doc.buffer.as_ref().unwrap(), caret)
        }) else {
            return;
        };
        let Some(key) = self.lsp_attached.get(&doc.id).cloned() else {
            return;
        };
        let doc = self.documents.get_mut(current.document.unwrap()).unwrap();
        let request = doc.completion.begin(&current, start, caret, manual);
        let list_id = doc.completion.next_list_id();
        doc.completion.clear_note();
        self.completion_ui.timer = None;
        self.completion_ui.due = None;
        self.completion_ui.answer = None;
        let (reply, incoming) = tokio::sync::oneshot::channel();
        self.lsp_session.as_ref().unwrap().send(Command::Request {
            key: Some(key),
            version: request.ticket.version,
            generation: request.ticket.generation,
            query: Query::Completion {
                byte: caret,
                trigger,
            },
            reply,
        });
        self.completion_ui.request = Some(cx.spawn(async move |this, cx| {
            let answer = match incoming.await {
                Ok(Ok(Answer::Completion(answer))) => Some(
                    cx.background_executor()
                        .spawn({
                            let request = request.clone();
                            async move { List::prepare(list_id, &request, answer) }
                        })
                        .await,
                ),
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                this.completion_ui.answer = Some((request.ticket, answer));
                cx.notify();
            });
        }));
    }

    fn rank_completion(&mut self, cx: &mut Context<Self>) {
        let Some(list) = self
            .documents
            .active()
            .and_then(|doc| doc.completion.showing.as_ref())
        else {
            return;
        };
        let key = (list.id, list.query_revision);
        if self.completion_ui.rank_key == Some(key) {
            return;
        }
        self.completion_ui.cancel_rank();
        // A cancelled job settles before its single, latest replacement starts.
        if self.completion_ui.rank.is_some() {
            return;
        }
        let job = list.ranking();
        let ticket = list.ticket.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.completion_ui.rank_cancel = Some(cancel.clone());
        self.completion_ui.rank_key = Some(key);
        self.completion_ui.rank = Some(cx.spawn(async move |this, cx| {
            let ranked = cx
                .background_executor()
                .spawn(async move { job.run(|| cancel.load(Ordering::Relaxed)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.completion_ui.ranked = ranked.map(|ranked| (ticket, ranked));
                this.completion_ui.rank_done = true;
                cx.notify();
            });
        }));
    }
}
