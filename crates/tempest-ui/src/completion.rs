//! Completion work is observed here once per frame, using committed document text.
use crate::state::{markdown, tooltip::Rect};
use crate::theme_adapter::{ThemeAdapter, color, length};
use crate::{
    foundation::Foundation,
    state::{
        analysis::Passive,
        completion::{
            self, Armed, ItemIdentity, List, MainEdit, RankedView, ResolveFailure, ResolveState,
            ResolvedAnswer,
        },
        json::{JSON_GENERATION, SchemaQuery},
        lsp::{Additional, Answer, Query},
        requests::{Current, Ticket},
    },
};
use gpui::{prelude::*, *};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use std::{cell::Cell, rc::Rc};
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
    pub(crate) scroll: UniformListScrollHandle,
    documentation_scroll: ScrollHandle,
    documentation_key: Option<ItemIdentity>,
    pub(crate) documentation: Option<markdown::Document>,
    documentation_ready: Option<(ItemIdentity, markdown::Document)>,
    documentation_task: Option<Task<()>>,
    pub(crate) bounds: Rc<Cell<Rect>>,
    pub(crate) documentation_bounds: Rc<Cell<Rect>>,
    accept_timer: Option<Task<()>>,
    pub(crate) accepted: u64,
    pub(crate) unresolved_accepts: u64,
    dismiss_empty: bool,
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
        self.documentation_key = None;
        self.documentation = None;
        self.documentation_ready = None;
        self.documentation_task = None;
        self.bounds.set(Rect::default());
        self.documentation_bounds.set(Rect::default());
        self.dismiss_empty = false;
    }
}

impl Foundation {
    pub fn arrange_completion_scene(
        &mut self,
        scene: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use tempest_text::{Selection, SelectionSet};
        if !window.is_window_active() {
            cx.activate(true);
            window.activate_window();
            return false;
        }
        self.unmark_text(window, cx);
        self.close_completion();
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let Some(buffer) = doc.buffer.as_ref() else {
            return false;
        };
        let end = buffer.byte_to_utf16_offset(buffer.len_bytes());
        let mut source = match scene {
            "completion-doc"
            | "completion-doc-narrow"
            | "completion-flip"
            | "completion-with-signature"
            | "completion-deprecated" => {
                include_str!("../../../fixtures/ts-sample/src/session/backends.ts")
            }
            "snippet-session" => {
                include_str!("../../../fixtures/ts-sample/src/completion/format.ts")
            }
            "completion-tsx" => include_str!("../../../fixtures/ts-sample/src/completion/view.tsx"),
            _ => include_str!("../../../fixtures/ts-sample/src/completion/uses-format.ts"),
        }
        .to_owned();
        let mut heads = Vec::new();
        match scene {
            "completion-doc" | "completion-doc-narrow" => {
                if scene == "completion-doc-narrow" {
                    source.push_str("\ntype SessionBackendForPersistedSessionsWithAutomaticExpirationAndDirectoryBasedStorage = SessionBackend;\n");
                    source.push_str(&format!("let preview: {}", " ".repeat(26)));
                } else {
                    source.push_str("\nlet preview: Session");
                }
                heads.push(source.len());
            }
            "completion-flip" | "completion-with-signature" => {
                let Some(at) = source.rfind("loadSession(backend, id") else {
                    return false;
                };
                heads.push(at + "loadSession(backend, ".len());
            }
            "completion-deprecated" => {
                source = source.replacen(
                    "export function loadSession(\n",
                    "/** @deprecated Use backend.load instead. */\nexport function loadSession(\n",
                    1,
                );
                source.push_str("\nloadS");
                heads.push(source.len());
            }
            "completion-auto-import" => {
                source = source.replacen("import { format } from \"./format.js\";\n\n", "", 1);
                source = source.replacen("format(value, options)", "for", 1);
                let Some(at) = source.find("= for") else {
                    return false;
                };
                heads.push(at + "= for".len());
            }
            "completion-tsx" => {
                source = source.replacen("title=\"Tempest\"", "tit", 1);
                let Some(at) = source.find("<Card tit") else {
                    return false;
                };
                heads.push(at + "<Card tit".len());
            }
            "snippet-session" => {
                source.push_str(
                    "\nconst value = \"Tempest\";\nconst options = { uppercase: true };\n",
                );
                for _ in 0..2 {
                    source.push_str("\nfor");
                    heads.push(source.len());
                }
            }
            "completion-long" => {
                source.push_str("\nconst sessionOperations = {\n");
                for name in [
                    "loadPersistedSessionAndRefreshItsExpirationWhenThePreviouslyCachedEntryHasExpired",
                    "clearCache",
                    "close",
                    "deleteExpired",
                    "evict",
                    "flush",
                    "get",
                    "has",
                    "invalidate",
                    "refresh",
                    "restore",
                    "save",
                ] {
                    source.push_str(&format!("  {name}: () => value,\n"));
                }
                source.push_str("};\nsessionOperations.");
                heads.push(source.len());
            }
            "completion-empty" => {
                source.push_str("\n// No suggestions here");
                heads.push(source.len());
            }
            _ => {
                for _ in 0..if scene == "completion-multi-caret" {
                    3
                } else {
                    1
                } {
                    source.push_str("\nvalue.");
                    if scene == "completion-member" {
                        source.push('a');
                    }
                    heads.push(source.len());
                }
            }
        }
        source.push_str(&"\n".repeat(50));
        self.focus_editor(window, cx);
        self.replace_text_in_range(Some(0..end), &source, window, cx);
        let head = heads[0];
        let id = self.documents.active.unwrap();
        let doc = self.documents.get_mut(id).unwrap();
        doc.selections = SelectionSet {
            selections: heads.into_iter().map(Selection::caret).collect(),
        };
        doc.selections.normalize();
        let row = doc.buffer.as_ref().unwrap().byte_to_line(head);
        let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        {
            let mut viewport = doc.viewport.borrow_mut();
            viewport.x = 0.;
            viewport.y = if scene == "completion-flip" {
                ((row + 1) as f32 * line - viewport.height).max(0.)
            } else {
                row.saturating_sub(12) as f32 * line
            };
            viewport.last_head = Some(head);
            viewport.reveal_caret = false;
        }
        self.reset_caret(cx);
        self.notify_selection_changed(cx);
        if matches!(scene, "completion-flip" | "completion-with-signature") {
            self.signature_help(cx);
        }
        self.trigger_completion(cx)
    }

    pub fn arrange_completion_scene_ready(
        &mut self,
        scene: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        if scene == "snippet-session" && doc.snippet.is_some() {
            return self.arrange_snippet_scene_ready();
        }
        let Some(list) = doc.completion.showing.as_ref() else {
            return false;
        };
        let bounds = self.completion_ui.bounds.get();
        if self.composition().is_some() {
            return scene == "completion-telex" && !list.view.is_empty() && bounds.width > 0.;
        }
        if self.completion_ui.rank.is_some()
            || self.completion_ui.rank_key != Some((list.id, list.query_revision))
            || bounds.width == 0.
        {
            return false;
        }
        if scene == "completion-empty" {
            return list.manual && list.payload.is_empty() && list.view.is_empty();
        }
        let label = match scene {
            "completion-doc" | "completion-doc-narrow" => Some("SessionBackend"),
            "completion-auto-import" | "snippet-session" => Some("format"),
            "completion-deprecated" => Some("loadSession"),
            "completion-tsx" => Some("title"),
            "completion-long" => Some(
                "loadPersistedSessionAndRefreshItsExpirationWhenThePreviouslyCachedEntryHasExpired",
            ),
            _ => None,
        };
        if let Some(label) = label {
            let Some(row) = list
                .view
                .iter()
                .position(|row| list.payload[row.item as usize].label == label)
            else {
                return false;
            };
            if row != list.selected {
                self.move_completion_row(row as isize - list.selected as isize, false, cx);
                return false;
            }
        }
        let Some(row) = list.view.get(list.selected) else {
            return false;
        };
        let identity = ItemIdentity {
            list: list.id,
            index: row.item,
        };
        let Some(ResolveState::Resolved(answer)) = list.resolve.get(&row.item) else {
            return false;
        };
        if self
            .completion_ui
            .resolved_view
            .as_ref()
            .is_none_or(|(shown, _)| *shown != identity)
            || self.completion_ui.documentation_task.is_some()
        {
            return false;
        }
        match scene {
            "completion-doc" | "completion-doc-narrow" => {
                let panel = self.completion_ui.documentation_bounds.get();
                if panel.width == 0.
                    || self
                        .completion_ui
                        .documentation
                        .as_ref()
                        .is_none_or(|doc| doc.blocks.is_empty())
                {
                    return false;
                }
                if scene == "completion-doc-narrow"
                    && (panel.y < bounds.y + bounds.height || panel.x != bounds.x)
                {
                    return false;
                }
            }
            "completion-auto-import" => {
                if !matches!(&answer.additional, completion::Additional::Valid(edits) if !edits.is_empty())
                {
                    return false;
                }
            }
            "completion-deprecated" if !list.payload[row.item as usize].deprecated => return false,
            "completion-long"
                if list.view.len()
                    <= cx
                        .global::<ThemeAdapter>()
                        .scales
                        .metric
                        .completion_max_rows as usize =>
            {
                return false;
            }
            "completion-multi-caret" if doc.selections.selections.len() != 3 => return false,
            "completion-tsx"
                if doc.name() != "view.tsx" || list.payload[row.item as usize].kind != 5 =>
            {
                return false;
            }
            "completion-flip" | "completion-with-signature" => {
                let Some((anchor, _)) = self.caret_anchor_rect(list.word_start, window, cx) else {
                    return false;
                };
                if self.signature.showing.is_none()
                    || (scene == "completion-flip" && bounds.y + bounds.height > anchor.y)
                {
                    return false;
                }
            }
            "completion-telex" => {
                self.replace_and_mark_text_in_range(None, "ế", Some(0..1), window, cx);
                return false;
            }
            "snippet-session" => {
                if !answer.text.as_ref().is_some_and(|(_, snippet)| *snippet) {
                    return false;
                }
                self.accept_completion(window, cx);
                return false;
            }
            _ => {}
        }
        true
    }

    pub fn arrange_completion_scene_evidence(&self) -> String {
        let doc = self
            .documents
            .active()
            .expect("arranged completion document");
        let list = doc.completion.showing.as_ref();
        let selected = list.and_then(|list| {
            list.view
                .get(list.selected)
                .map(|row| &list.payload[row.item as usize].label)
        });
        let resolved = list.is_some_and(|list| {
            list.view.get(list.selected).is_some_and(|row| {
                matches!(list.resolve.get(&row.item), Some(ResolveState::Resolved(_)))
            })
        });
        format!(
            "document={} version={} requesting={} items={} rows={} selected={selected:?} query={:?} revision={} resolved={resolved} accepted={} unresolved={} composition={} carets={} snippet={:?} source={:?}",
            doc.name(),
            doc.version,
            doc.completion.requesting.is_some(),
            list.map_or(0, |list| list.payload.len()),
            list.map_or(0, |list| list.view.len()),
            list.map(|list| list.query.as_str()),
            list.map_or(0, |list| list.query_revision),
            self.completion_ui.accepted,
            self.completion_ui.unresolved_accepts,
            self.composition().is_some(),
            doc.selections.selections.len(),
            doc.snippet.as_ref().map(|session| &session.stops),
            doc.buffer.as_ref().unwrap().to_string()
        )
    }

    pub(crate) fn close_completion(&mut self) {
        self.cancel_postfix_completion();
        let pending = self
            .completion_ui
            .resolving
            .as_ref()
            .is_some_and(|request| {
                request
                    .ticket
                    .document
                    .and_then(|id| self.documents.get(id))
                    .is_some_and(|doc| {
                        doc.completion
                            .pending
                            .as_ref()
                            .is_some_and(|p| p.identity == request.identity)
                    })
            });
        if !pending {
            self.cancel_completion_resolve();
        }
        self.completion_ui.cancel();
        let previous = self
            .completion_ui
            .seen
            .as_ref()
            .and_then(|seen| seen.document);
        // A transition can leave state on the previous owner before the next sync.
        for id in previous
            .into_iter()
            .chain(self.documents.active.filter(|id| Some(*id) != previous))
        {
            if let Some(doc) = self.documents.get_mut(id)
                && doc.completion.has_state()
            {
                doc.completion.close();
            }
        }
    }

    pub(crate) fn completion_server_available(&self) -> bool {
        self.server_trust() == Some(true)
            && self
                .lsp_status
                .connection
                .as_ref()
                .is_some_and(|c| c.capabilities.completion.is_some())
    }

    fn completion_passive(&self) -> bool {
        if !self.power_save() && self.alias_completion_available() {
            return true;
        }
        if let Some(doc) = self.documents.active()
            && self.json_dialect_for(doc.id).is_some()
        {
            return self.composition().is_none()
                && doc.syntax.pending_command.is_none()
                && doc.completion.pending.is_none()
                && doc.read_only_reason.is_none()
                && self.json_schema_for(doc.id).is_some();
        }
        if let Some(doc) = self.documents.active()
            && (crate::state::web_lsp::primary(&doc.path).is_some()
                || self.tailwind_document_server(doc.id).is_some()
                || self
                    .inline_angular_target(doc.id, doc.selections.selections[0].head)
                    .is_some())
        {
            return self.web_completion_available(doc);
        }
        self.composition().is_none()
            && self.lsp_session.is_some()
            && self.completion_server_available()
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
        if self.defer_starting_rust_action(cx, |this, cx| {
            this.trigger_completion(cx);
        }) {
            return true;
        }
        self.sync_language_server(cx);
        if !self.completion_passive() && !self.alias_completion_available() {
            return false;
        }
        self.close_completion();
        self.start_completion(Trigger::Invoked, true, cx);
        cx.notify();
        true
    }

    pub(crate) fn sync_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.postfix_scene_list_visible() {
            return;
        }
        self.sync_snippet();
        if std::mem::take(&mut self.completion_ui.dismiss_empty)
            && let Some(id) = self.documents.active
            && self.documents.get(id).is_some_and(|doc| {
                doc.completion
                    .showing
                    .as_ref()
                    .is_some_and(|list| list.payload.is_empty())
            })
        {
            let note = self.documents.get_mut(id).unwrap().completion.note.take();
            self.close_completion();
            self.documents.get_mut(id).unwrap().completion.note = note;
        }
        let current = self.completion_current();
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
        let Some(mut current) = current else { return };
        self.receive_completion_resolve(&current);
        if self.documents.active().is_some_and(|doc| {
            doc.completion.pending.as_ref().is_some_and(|pending| {
                matches!(
                    pending.resolve,
                    ResolveState::Resolved(_) | ResolveState::Failed(_)
                )
            })
        }) {
            if self.drain_pending_accept(cx) {
                let doc = self.documents.active().unwrap();
                current.version = doc.version;
                current.anchor = crate::state::requests::Anchor::Selections(doc.selections.clone());
            }
        }
        let id = current.document.unwrap();
        let json = self.json_dialect_for(id).is_some();
        let doc = self.documents.active().unwrap();
        let web = crate::state::web_lsp::primary(&doc.path).is_some()
            || self.tailwind_document_server(doc.id).is_some();
        if json {
            if self.json_schema_for(id).is_none() {
                self.close_completion();
                return;
            }
            let doc = self.documents.get_mut(id).unwrap();
            if doc.completion.requesting.as_ref().is_some_and(|request| {
                !doc.completion
                    .slots
                    .completion
                    .accepts(&request.ticket, &current)
            }) {
                doc.completion.requesting = None;
                self.completion_ui.request = None;
                self.completion_ui.answer = None;
            }
        }
        if self
            .completion_ui
            .answer
            .as_ref()
            .is_some_and(|(_, list)| list.is_some())
        {
            self.hide_caret_hover_for_completion();
        }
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
            || (!json && current.generation.is_none())
        {
            self.close_completion();
            return;
        }
        let id = doc.id;
        let caret = doc.selections.selections[0].head;
        let composing = self.composition().is_some();
        let completion_auto =
            self.settings.completion_auto && self.analysis_allows(Passive::AutoCompletion, doc);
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
        if !completion_auto {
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
                crate::measurement::record(|m| {
                    m.completion_ranked.insert(list.id, list.query_revision);
                });
                // The submitted frame must include the newly ranked view.
                cx.notify();
            } else {
                self.completion_ui.rank_key = None;
            }
        }
        self.sync_postfix_completion(
            self.completion_ui
                .rank_key
                .filter(|_| self.completion_ui.rank.is_none()),
        );
        if composing {
            let doc = self.documents.get_mut(id).unwrap();
            doc.completion.clear_note();
            if doc
                .completion
                .showing
                .as_ref()
                .is_some_and(|list| list.payload.is_empty() && !list.postfix_pending)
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
        let doc = self.documents.get(id).unwrap();
        let trigger = note.as_ref().and_then(|note| {
            if json {
                let follows_colon = || {
                    note.caret.checked_sub(2).is_some_and(|start| {
                        doc.buffer
                            .as_ref()
                            .unwrap()
                            .slice(start..note.caret)
                            .is_ok_and(|text| text.to_string() == ": ")
                    })
                };
                return (matches!(note.last, '"' | ':') || (note.last == ' ' && follows_colon()))
                    .then_some(note.last);
            }
            (self.completion_has_trigger(id, note.last)
                || matches!(note.last, '/' | '@' | '#' | '~')
                    && !self.power_save()
                    && self.alias_completion_available())
            .then_some(note.last)
        });
        if let Some(ch) = trigger {
            if !json
                && self.tailwind_document_server(id).is_some()
                && self
                    .tailwind_context(doc, caret.saturating_sub(ch.len_utf8()))
                    .is_none()
            {
                self.documents.get_mut(id).unwrap().completion.note = note;
                return;
            }
            self.close_completion();
            if completion_auto {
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
                && !list.postfix_pending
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
            if completion::query_with(buffer, request.word_start, caret, web).is_none()
                || (caret == request.word_start && request.origin_caret > request.word_start)
            {
                self.close_completion();
                return;
            }
            // Typed-ahead notes belong to this request, not to a second automatic one.
            return;
        } else if let Some(note) = note {
            if completion_auto && completion::completion_grapheme(&note.last.to_string(), web) {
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
        self.sync_completion_resolve(&current, json, window, cx);
        self.sync_completion_documentation(cx);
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
        json: bool,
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
        let postfix = list
            .postfix_start
            .is_some_and(|start| identity.index as usize >= start);
        let can_resolve =
            !json && self.completion_can_resolve(current.document.unwrap(), list, identity.index);
        let inline = json || (list.origin_at(identity.index).is_some() && !can_resolve);
        let documentation = if inline && changed {
            list.payload[identity.index as usize].documentation.clone()
        } else {
            None
        };
        if changed {
            self.cancel_completion_resolve();
            self.completion_ui.selected = Some(identity);
            self.completion_ui.resolved_view = None;
            let owner = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = owner.update(cx, |_, cx| cx.notify());
            });
        }
        if inline {
            if let Some(documentation) = documentation {
                self.completion_ui.resolved_view = Some((
                    identity,
                    Arc::new(ResolvedAnswer {
                        version: current.version,
                        identity,
                        text: None,
                        detail: None,
                        documentation: Some(documentation),
                        edit_text: None,
                        edit_range: None,
                        additional: Additional::Valid(Vec::new()),
                    }),
                ));
            }
            return;
        }
        if postfix {
            return;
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
        if !can_resolve {
            *state = ResolveState::Failed(ResolveFailure::Unsupported);
            return;
        }
        if changed || !self.completion_passive() {
            return;
        }
        self.send_completion_resolve(identity, current, cx);
    }

    fn send_completion_resolve(
        &mut self,
        identity: ItemIdentity,
        current: &Current,
        cx: &mut Context<Self>,
    ) {
        self.sync_language_server(cx);
        let id = current.document.unwrap();
        self.sync_web_document_for_action(id, cx);
        let doc = self.documents.get_mut(id).unwrap();
        let list = doc.completion.showing.as_mut().unwrap();
        let origin = list.origin_at(identity.index);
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
        let incoming = self
            .completion_target(id, origin)
            .map(|target| target.send(ticket.version, Query::Resolve { raw, identity }));
        crate::measurement::record(|m| {
            m.completion_resolve_requested(
                (identity.list, identity.index),
                crate::measurement::now(),
            );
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
            let result = match if let Some(incoming) = incoming {
                incoming.await
            } else {
                Ok(Err(Error::Closed))
            } {
                Ok(Ok(Answer::Resolved(answer))) => Ok(answer),
                Ok(Err(Error::Unsupported)) => Err(ResolveFailure::Unsupported),
                Err(_) | Ok(Err(Error::Closed)) => Err(ResolveFailure::Closed),
                Ok(Err(Error::Protocol(message))) if message == "Language request timed out" => {
                    Err(ResolveFailure::Timeout)
                }
                _ => Err(ResolveFailure::Error),
            };
            if result.is_ok() {
                crate::measurement::record(|m| {
                    m.completion_resolved(
                        (identity.list, identity.index),
                        crate::measurement::now(),
                    );
                });
            }
            let _ = this.update(cx, |this, cx| {
                this.completion_ui.resolved = Some((request, result));
                cx.notify();
            });
        }));
    }

    fn start_completion(&mut self, trigger: Trigger, manual: bool, cx: &mut Context<Self>) {
        if self.composition().is_some() {
            return;
        }
        self.sync_language_server(cx);
        if manual && let Some(id) = self.documents.active {
            self.sync_web_document_for_action(id, cx);
        }
        let Some(current) = self.completion_current() else {
            return;
        };
        let doc = self.documents.active().unwrap();
        let caret = doc.selections.selections[0].head;
        use tempest_syntax::structure::TailwindContext;
        let tailwind_context = self
            .tailwind_context(doc, caret.saturating_sub(1))
            .unwrap_or(TailwindContext::Other);
        let tailwind_anchor = tailwind_context != TailwindContext::Other;
        let web = crate::state::web_lsp::primary(&doc.path).is_some() || tailwind_anchor;
        let Some(start) = (if matches!(trigger, Trigger::Character(_)) {
            Some(caret)
        } else {
            completion::word_start_with(doc.buffer.as_ref().unwrap(), caret, web)
        }) else {
            return;
        };
        if self.json_dialect_for(doc.id).is_some() {
            if let Some(query) = self.json_schema_query(doc.id) {
                self.start_json_completion(&current, start, caret, manual, query, cx);
            }
            return;
        }
        let id = doc.id;
        let [primary, tailwind] = self.completion_routes(id, trigger, tailwind_context);
        let angular = self.angular_completion(id, trigger);
        let aliases = self.capture_alias_completion(doc, manual);
        if primary.is_none() && tailwind.is_none() && angular.is_none() && aliases.is_none() {
            return;
        }
        let query = || Query::Completion {
            byte: caret,
            trigger,
        };
        let primary_origin = primary.as_ref().and_then(|target| target.origin);
        let tailwind_origin = tailwind.as_ref().and_then(|target| target.origin);
        let primary = primary.map(|target| target.send(current.version, query()));
        let tailwind = tailwind.map(|target| target.send(current.version, query()));
        let angular = angular
            .and_then(|target| Some((target.send(current.version, query()), target.origin?)));
        if aliases.is_some() {
            // A local import request can start before the next frame observes its generation.
            self.completion_ui.seen = Some(current.clone());
        }
        if angular.is_some() || self.inline_angular_target(id, caret).is_some() {
            self.completion_ui.seen = Some(current.clone());
        }
        // A Vue caret can switch servers before the next frame has seen the new block.
        if crate::vue_bridge::is_vue(doc) {
            self.completion_ui.seen = Some(current.clone());
        }
        let doc = self.documents.get_mut(id).unwrap();
        let request = doc.completion.begin(&current, start, caret, manual);
        let postfix = crate::postfix::Input::capture(doc, &request);
        let list_id = doc.completion.next_list_id();
        doc.completion.clear_note();
        self.completion_ui.timer = None;
        self.completion_ui.due = None;
        self.completion_ui.answer = None;
        crate::measurement::record(|m| m.completion_request(list_id, crate::measurement::now()));
        self.completion_ui.request = Some(cx.spawn(async move |this, cx| {
            let aliases =
                aliases.map(|input| cx.background_executor().spawn(async move { input.rows() }));
            let (primary, tailwind) = crate::web_lsp::receive_with_tailwind(
                [primary, tailwind],
                cx.background_executor(),
                |reply| match reply {
                    Ok(Ok(Answer::Completion(answer))) => Some(answer),
                    _ => None,
                },
                |answer| !answer.items.is_empty(),
            )
            .await;
            let leading = if let Some((incoming, origin)) = angular {
                let bounded = [&primary, &tailwind]
                    .into_iter()
                    .flatten()
                    .any(|reply| !reply.items.is_empty());
                match crate::angular::receive_secondary(incoming, bounded, cx.background_executor())
                    .await
                {
                    Some(Answer::Completion(answer)) => Some((answer, origin)),
                    _ => None,
                }
            } else {
                None
            };
            let mut answer = if primary.is_some() || tailwind.is_some() || leading.is_some() {
                crate::measurement::record(|m| {
                    m.completion_reply(list_id, crate::measurement::now())
                });
                let request = request.clone();
                cx.background_executor()
                    .spawn(async move {
                        let list = List::with_tailwind(
                            list_id,
                            &request,
                            primary,
                            primary_origin,
                            tailwind.zip(tailwind_origin),
                            tailwind_anchor,
                        );
                        List::adopt_leading_group(list, list_id, &request, leading)
                    })
                    .await
            } else {
                None
            };
            if let Some(aliases) = aliases {
                let (range, labels) = aliases.await;
                let request = request.clone();
                answer = cx
                    .background_executor()
                    .spawn(async move {
                        let rows = crate::aliases::completion_rows(
                            labels,
                            range,
                            request.ticket.version,
                            answer.as_ref(),
                        );
                        List::with_alias_rows(answer, list_id, &request, rows)
                    })
                    .await;
            }
            let _ = this.update(cx, |this, cx| {
                this.stage_postfix(postfix, request.clone(), &mut answer, cx);
                this.completion_ui.answer = Some((request.ticket, answer));
                cx.notify();
            });
        }));
    }

    fn completion_current(&self) -> Option<Current> {
        let Some(mut current) = self.signature_current() else {
            // Seeded completion can still render when there is no signature session.
            if !self.web_lsp.seeded_features {
                return None;
            }
            let doc = self.documents.active()?;
            let (session, generation) = self.web_feature_identity(doc.id)?;
            return Some(Current {
                session,
                generation: Some(generation),
                document: Some(doc.id),
                version: doc.version,
                anchor: crate::state::requests::Anchor::Selections(doc.selections.clone()),
            });
        };
        let id = current.document?;
        if let Some(doc) = self.documents.get(id)
            && let Some((server, generation)) = self
                .inline_angular_target(id, doc.selections.selections[0].head)
                .and_then(|target| target.origin)
        {
            current.session = server.0;
            current.generation = Some(generation);
            return Some(current);
        }
        if self.json_dialect_for(id).is_some() {
            current.generation = Some(JSON_GENERATION);
        } else if self
            .documents
            .get(id)
            .is_some_and(|doc| crate::state::web_lsp::primary(&doc.path).is_some())
            || (current.generation.is_none() && self.tailwind_document_server(id).is_some())
        {
            let identity = self.web_feature_identity(id);
            current.generation = identity.map(|(_, generation)| generation);
            if let Some((server, _)) = identity {
                current.session = server;
            }
        }
        if current.generation.is_none()
            && (self.alias_completion_available()
                || self.server_trust() == Some(true)
                    && self
                        .documents
                        .get(id)
                        .is_some_and(|doc| doc.syntax.tree(doc.version).is_none())
                    && self.completion_ui.seen.as_ref().is_some_and(|previous| {
                        previous.document == current.document
                            && previous.generation == Some(crate::aliases::COMPLETION_GENERATION)
                    }))
        {
            current.generation = Some(crate::aliases::COMPLETION_GENERATION);
        }
        Some(current)
    }

    fn start_json_completion(
        &mut self,
        current: &Current,
        start: usize,
        caret: usize,
        manual: bool,
        query: SchemaQuery,
        cx: &mut Context<Self>,
    ) {
        let doc = self.documents.get_mut(current.document.unwrap()).unwrap();
        let request = doc.completion.begin(current, start, caret, manual);
        let list_id = doc.completion.next_list_id();
        doc.completion.clear_note();
        self.completion_ui.timer = None;
        self.completion_ui.due = None;
        self.completion_ui.answer = None;
        let ticket = request.ticket.clone();
        let job = cx.background_executor().spawn(async move {
            let answer = query.complete(caret, request.ticket.version);
            List::prepare(list_id, &request, answer)
        });
        self.completion_ui.request = Some(cx.spawn(async move |this, cx| {
            let list = job.await;
            let _ = this.update(cx, |this, cx| {
                this.completion_ui.answer = Some((ticket, Some(list)));
                cx.notify();
            });
        }));
    }

    pub(crate) fn json_completion_ready(&self, label: &str, documentation: bool) -> bool {
        let Some(list) = self
            .documents
            .active()
            .and_then(|doc| doc.completion.showing.as_ref())
        else {
            return false;
        };
        let ui = &self.completion_ui;
        ui.request.is_none()
            && ui.rank.is_none()
            && ui.rank_key == Some((list.id, list.query_revision))
            && ui.documentation_task.is_none()
            && ui.bounds.get().width > 0.
            && list
                .view
                .iter()
                .any(|row| list.payload[row.item as usize].label == label)
            && (!documentation || ui.documentation_bounds.get().width > 0.)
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

pub(crate) fn kind_glyph(kind: u32) -> (&'static str, &'static str) {
    match kind {
        2 | 4 => ("symbol-method", "function"),
        3 => ("symbol-function", "function"),
        5 | 10 | 23 => ("symbol-property", "property"),
        7 => ("symbol-class", "type"),
        8 => ("symbol-interface", "type"),
        13 => ("symbol-enum", "type"),
        22 | 25 => ("symbol-type", "type"),
        9 => ("symbol-module", "keyword"),
        11 | 12 | 16 | 20 | 21 => ("symbol-constant", "constant"),
        14 | 24 => ("symbol-keyword", "keyword"),
        15 => ("symbol-snippet", "string"),
        1 => ("symbol-text", "text.secondary"),
        17 => ("file", "file.default"),
        19 => ("folder", "folder"),
        _ => ("symbol-variable", "variable"),
    }
}

impl Foundation {
    pub(crate) fn accept_completion(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.accept_completion_with_statement(false, window, cx)
    }

    fn accept_completion_with_statement(
        &mut self,
        complete_statement: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::state::completion_accept::AcceptItem;
        if self.active_refactor_document_busy() {
            return false;
        }
        self.flush_pending_command(cx);
        if self.composition().is_some() {
            return false;
        }
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let Some(list) = doc.completion.showing.as_ref() else {
            return false;
        };
        let Some(row) = list.view.get(list.selected) else {
            return false;
        };
        let Some(item) = AcceptItem::from_list(list, row.item) else {
            return false;
        };
        if list
            .postfix_start
            .is_some_and(|start| row.item as usize >= start)
        {
            return self.accept_postfix(&item, window, cx);
        }
        let document = doc.id;
        let identity = item.identity;
        let can_resolve = self.json_dialect_for(document).is_none()
            && self.completion_can_resolve(document, list, row.item);
        let mut resolve = list
            .resolve
            .get(&row.item)
            .cloned()
            .unwrap_or(ResolveState::NotRequested);
        let resolve_pending = |state: &ResolveState| {
            matches!(
                state,
                ResolveState::NotRequested | ResolveState::InFlight { .. }
            )
        };
        // Displacement invalidates further resolve work. An answer already
        // received can still use the edit log when the accept is drained.
        if list.displaced && resolve_pending(&resolve) {
            resolve = ResolveState::Failed(ResolveFailure::Displaced);
        }
        if can_resolve && matches!(resolve, ResolveState::NotRequested) {
            self.cancel_completion_resolve();
            let Some(current) = self.completion_current() else {
                return false;
            };
            self.send_completion_resolve(identity, &current, cx);
            resolve = self
                .documents
                .active()
                .unwrap()
                .completion
                .showing
                .as_ref()
                .unwrap()
                .resolve
                .get(&identity.index)
                .cloned()
                .unwrap();
        }
        let waiting = can_resolve && resolve_pending(&resolve);
        crate::measurement::record(|m| {
            m.completion_accept_started =
                matches!(resolve, ResolveState::Resolved(_)).then(crate::measurement::now);
        });
        let wait = Duration::from_millis(
            cx.global::<ThemeAdapter>()
                .scales
                .motion
                .completion_accept_wait_ms as u64,
        );
        let epoch = *self
            .completion_ui
            .epoch
            .get_or_insert_with(|| cx.background_executor().now());
        let deadline = cx.background_executor().now().duration_since(epoch) + wait;
        let Some(id) = self
            .documents
            .get_mut(document)
            .unwrap()
            .hold_pending_accept(item, resolve, deadline, self.settings.auto_closing_brackets)
        else {
            return false;
        };
        if complete_statement {
            self.complete_after_accept = Some(CompleteAfterAccept { document, id });
        }
        self.close_completion();
        if waiting {
            self.completion_ui.accept_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    if this.documents.active().is_some_and(|doc| {
                        doc.id == document
                            && doc
                                .completion
                                .pending
                                .as_ref()
                                .is_some_and(|pending| pending.id == id)
                    }) {
                        this.drain_pending_accept(cx);
                    }
                });
            }));
        } else {
            self.drain_pending_accept(cx);
        }
        cx.notify();
        true
    }

    #[track_caller]
    pub(crate) fn drain_pending_accept(&mut self, cx: &mut Context<Self>) -> bool {
        let complete = self.complete_after_accept.take();
        let now = self.input_now();
        let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        else {
            return false;
        };
        if doc.completion.pending.is_none() {
            return false;
        }
        let complete_statement = complete.is_some_and(|complete| {
            complete.document == doc.id
                && doc
                    .completion
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.id == complete.id)
        });
        let tree = if complete_statement {
            doc.syntax.tree(doc.version).cloned()
        } else {
            None
        };
        let accepted = doc.drain_pending_accept(now);
        self.completion_ui.accept_timer = None;
        self.cancel_completion_resolve();
        let Some(accepted) = accepted else {
            return false;
        };
        #[cfg(test)]
        {
            let carrier = std::panic::Location::caller().file();
            DRAIN_CARRIERS.with(|carriers| carriers.borrow_mut().push(carrier));
        }
        self.completion_ui.accepted += 1;
        self.completion_ui.unresolved_accepts += u64::from(accepted.unresolved);
        crate::measurement::record(|m| {
            if let Some(start) = m.completion_accept_started.take() {
                let doc = self.documents.active().unwrap();
                m.completion_accepted(
                    crate::state::measurement::Target::Document(
                        doc.id,
                        doc.version,
                        self.input.composition_generation,
                    ),
                    start,
                );
            }
        });
        if complete_statement {
            self.complete_statement_after_accept(tree, &accepted.records, accepted.undo_group, cx);
        }
        let doc = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .unwrap();
        doc.history.break_group();
        doc.viewport.borrow_mut().reveal_caret = true;
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        self.input.goal = None;
        self.input.drag = None;
        self.reset_caret(cx);
        self.record_edit(self.input_started());
        self.notify_selection_changed(cx);
        cx.notify();
        true
    }
}

pub(crate) struct CompleteAfterAccept {
    document: crate::state::documents::DocumentId,
    id: u64,
}

#[cfg(test)]
thread_local! { pub(crate) static DRAIN_CARRIERS: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) }; }

impl Foundation {
    fn completion_rows(&self) -> usize {
        self.documents
            .active()
            .and_then(|doc| doc.completion.showing.as_ref())
            .map_or(0, |list| list.view.len())
    }
    fn note_empty_completion_key(&mut self, cx: &mut Context<Self>) {
        if self.documents.active().is_some_and(|doc| {
            doc.completion
                .showing
                .as_ref()
                .is_some_and(|list| list.manual && list.payload.is_empty())
        }) {
            self.completion_ui.dismiss_empty = true;
            cx.notify();
        }
    }
    fn move_completion_row(&mut self, delta: isize, wrap: bool, cx: &mut Context<Self>) {
        self.flush_pending_command(cx);
        if let Some(list) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .and_then(|doc| doc.completion.showing.as_mut())
            && !list.view.is_empty()
        {
            let next = list.selected as isize + delta;
            list.selected = if wrap {
                next.rem_euclid(list.view.len() as isize)
            } else {
                next.clamp(0, list.view.len() as isize - 1)
            } as usize;
            self.completion_ui
                .scroll
                .scroll_to_item(list.selected, ScrollStrategy::Nearest);
            cx.notify();
        }
    }
    pub(crate) fn completion_action(
        &mut self,
        id: crate::state::actions::ActionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::state::actions::ActionId;
        if !self.editor_focused() || self.composition().is_some() {
            return false;
        }
        self.note_empty_completion_key(cx);
        if self.completion_rows() > 0 {
            match id {
                ActionId::InsertNewline | ActionId::Indent => {
                    self.accept_completion(window, cx);
                    true
                }
                ActionId::MoveUp => {
                    self.move_completion_row(-1, true, cx);
                    true
                }
                ActionId::MoveDown => {
                    self.move_completion_row(1, true, cx);
                    true
                }
                ActionId::CollapseSelections => {
                    self.flush_pending_command(cx);
                    self.close_completion();
                    cx.notify();
                    true
                }
                ActionId::CompleteStatement => {
                    self.accept_completion_with_statement(true, window, cx);
                    true
                }
                _ => false,
            }
        } else {
            self.snippet_action(id, cx)
        }
    }
    pub(crate) fn completion_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.editor_focused() {
            return false;
        }
        if self.composition().is_some() {
            return self.postfix_composition_key(event, window, cx);
        }
        self.note_empty_completion_key(cx);
        if self.completion_rows() == 0 || event.keystroke.modifiers != Modifiers::default() {
            return false;
        }
        let page = cx
            .global::<ThemeAdapter>()
            .scales
            .metric
            .completion_max_rows as isize;
        match event.keystroke.key.as_str() {
            "pageup" => self.move_completion_row(-page, false, cx),
            "pagedown" => self.move_completion_row(page, false, cx),
            "escape" => {
                self.flush_pending_command(cx);
                self.close_completion();
                cx.notify();
            }
            _ => return false,
        }
        true
    }
}
impl Foundation {
    fn sync_completion_documentation(&mut self, cx: &mut Context<Self>) {
        let key = self
            .completion_ui
            .resolved_view
            .as_ref()
            .map(|(key, _)| *key);
        if key != self.completion_ui.documentation_key {
            self.completion_ui.documentation_key = key;
            self.completion_ui.documentation = None;
            self.completion_ui.documentation_ready = None;
            self.completion_ui.documentation_task = None;
            self.completion_ui
                .documentation_scroll
                .set_offset(point(length(0.), length(0.)));
            if let Some((key, answer)) = self.completion_ui.resolved_view.clone() {
                let markup = answer.documentation.clone().into_iter().collect();
                let markdown = markdown::Caller::current();
                self.completion_ui.documentation_task = Some(cx.spawn(async move |this, cx| {
                    let document = markdown.completion(markup).await;
                    let _ = this.update(cx, |this, cx| {
                        this.completion_ui.documentation_ready = Some((key, document));
                        cx.notify();
                    });
                }));
            }
        }
        if let Some((key, document)) = self.completion_ui.documentation_ready.take()
            && Some(key) == self.completion_ui.documentation_key
        {
            self.completion_ui.documentation = Some(document);
            self.completion_ui.documentation_task = None;
        }
    }

    pub(crate) fn render_caret_overlays(
        &self,
        signature: Option<crate::anchored::AnchoredLayer>,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let Some(list) = self
            .documents
            .active()
            .and_then(|doc| doc.completion.showing.as_ref())
        else {
            return signature.map(IntoElement::into_any_element);
        };
        if list.view.is_empty() && (!list.manual || !list.payload.is_empty()) {
            return signature.map(IntoElement::into_any_element);
        }
        let (mut anchor, area) = self.caret_anchor_rect(list.word_start, window, cx)?;
        let s = &a.scales;
        let c = &a.theme.color;
        let ring = a.theme.shadow.popover.ring.width;
        let hang = s.metric.menu_inset + s.metric.completion_kind_icon + s.space.step_1_5 + ring;
        anchor.x -= hang;
        let count = list.view.len();
        let rows = count.max(1).min(s.metric.completion_max_rows as usize);
        let measure = |text: &str| {
            window
                .text_system()
                .shape_line(
                    text.into(),
                    length(s.typography.code_sm.size),
                    &[TextRun {
                        len: text.len(),
                        font: a.font(true, &s.typography.code_sm, false),
                        color: color(c.text_primary),
                        ..Default::default()
                    }],
                    None,
                )
                .width
                .as_f32()
        };
        let detail_cap = s.metric.completion_width_max / 2.;
        let detail_cap_chars = detail_cap / measure("0");
        let width = list
            .widest(detail_cap_chars)
            .map_or(s.metric.completion_width_min, |widest| {
                let measure = |text: &str| measure(text).ceil();
                let item = &list.payload[widest as usize];
                let detail_width = item
                    .detail
                    .as_deref()
                    .or(item.label_description.as_deref())
                    .filter(|text| !text.is_empty())
                    .map_or(0., measure);
                let width = measure(&item.label)
                    + item.label_detail.as_deref().map_or(0., measure)
                    + s.metric.completion_detail_gap
                    + detail_width.min(detail_cap);
                hang + width + s.metric.menu_inset + s.metric.scrollbar_width + ring
            })
            .clamp(s.metric.completion_width_min, s.metric.completion_width_max);
        let list_body = div()
            .relative()
            .h(length(rows as f32 * s.metric.completion_row_height))
            .when(count > 0, |el| {
                el.child(
                    uniform_list(
                        "completion-list",
                        count,
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            let a = cx.global::<ThemeAdapter>();
                            range.map(|row| this.completion_row(row, a, cx)).collect()
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.completion_ui.scroll),
                )
            })
            .when(count == 0, |el| {
                el.child(
                    div()
                        .debug_selector(|| "completion-empty".into())
                        .h(length(s.metric.completion_row_height))
                        .pl(length(s.metric.completion_kind_icon + s.space.step_1_5))
                        .text_size(length(s.typography.ui_md.size))
                        .font_family(a.ui_family())
                        .text_color(color(c.text_muted))
                        .child("No suggestions"),
                )
            })
            .when(count > rows, |el| {
                el.child(
                    Scrollbar::vertical(&self.completion_ui.scroll)
                        .mode(ScrollbarMode::Always)
                        .styles(|style| {
                            style
                                .track(|style| {
                                    style
                                        .width(length(s.metric.scrollbar_width))
                                        .bg(crate::theme_adapter::no_fill())
                                        .border_color(crate::theme_adapter::no_fill())
                                })
                                .thumb(|style| {
                                    style
                                        .width(length(
                                            s.metric.scrollbar_width - s.metric.scrollbar_inset,
                                        ))
                                        .inset(length(s.metric.scrollbar_inset))
                                        .radius(length(s.radius.full))
                                        .bg(color(c.scrollbar_thumb))
                                })
                        }),
                )
            });
        let panel = div()
            .id("completion-popup")
            .debug_selector(|| "completion-popup".into())
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .w(length(width))
            .max_w_full()
            .max_h_full()
            .overflow_hidden()
            .bg(color(c.surface_raised))
            .border(length(ring))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .rounded(length(s.radius.md))
            .shadow(crate::theme_adapter::shadow(a.theme.shadow.popover))
            .px(length(s.metric.menu_inset))
            .py(length(s.metric.menu_inset))
            .font_family(a.code_family())
            .text_size(length(s.typography.code_sm.size))
            .line_height(length(s.metric.completion_row_height))
            .child(list_body)
            .children(self.tailwind_completion_scroll_paint(count));
        let documentation = self.render_completion_documentation(a, cx);
        Some(
            crate::anchored::CaretOverlays {
                signature,
                completion: Some(crate::anchored::AnchoredLayer {
                    anchor,
                    area,
                    prefer: crate::state::anchored::Side::Below,
                    gap: s.metric.anchored_gap,
                    margin: s.space.step_2,
                    bounds: self.completion_ui.bounds.clone(),
                    child: panel.into_any_element(),
                }),
                documentation,
                documentation_bounds: self.completion_ui.documentation_bounds.clone(),
                panel_gap: s.space.step_1,
            }
            .into_any_element(),
        )
    }
    fn completion_row(&self, row: usize, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let list = self
            .documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .unwrap();
        let entry = &list.view[row];
        let item = &list.payload[entry.item as usize];
        let selected = row == list.selected;
        let s = &a.scales;
        let c = &a.theme.color;
        let (glyph, ink) = kind_glyph(item.kind);
        let ink = match ink {
            "text.secondary" => c.text_secondary,
            "file.default" => c.file_default,
            "folder" => c.folder,
            syntax => a.theme.syntax.color_for(syntax),
        };
        let detail_ink = if selected {
            c.text_secondary
        } else {
            c.text_muted
        };
        let matched = if item.filter_text == item.label {
            entry.matched.as_slice()
        } else {
            &[]
        };
        use unicode_segmentation::UnicodeSegmentation;
        let runs: Vec<TextRun> = item
            .label
            .grapheme_indices(true)
            .map(|(start, text)| {
                let matched = matched
                    .iter()
                    .any(|r| r.start <= start && start + text.len() <= r.end);
                let ink = color(if matched {
                    c.picker_match
                } else {
                    c.text_primary
                });
                let mut font = a.font(true, &s.typography.code_sm, false);
                if matched {
                    font.weight = FontWeight::SEMIBOLD;
                }
                TextRun {
                    len: text.len(),
                    font,
                    color: ink,
                    strikethrough: item.deprecated.then_some(StrikethroughStyle {
                        thickness: length(s.metric.squiggle_thickness),
                        color: Some(ink),
                    }),
                    ..Default::default()
                }
            })
            .collect();
        #[cfg(test)]
        ROW_RUNS.with(|recorded| recorded.borrow_mut().push((row, runs.clone(), detail_ink)));
        let label = StyledText::new(item.label.clone()).with_runs(runs);
        #[cfg(test)]
        ROW_LAYOUTS.with(|layouts| layouts.borrow_mut().push((row, label.layout().clone())));
        div()
            .id((
                SharedString::from(format!("completion-row-{}", list.id)),
                row,
            ))
            .debug_selector(move || format!("completion-row-{row}"))
            .flex()
            .items_center()
            .h(length(s.metric.completion_row_height))
            .w_full()
            .pr(length(s.metric.scrollbar_width))
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    if this.composition().is_some() {
                        this.commit_composition();
                        window.notify_text_input_changed(&this.focus_handle);
                        this.close_completion();
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if let Some(list) = this
                        .documents
                        .active
                        .and_then(|id| this.documents.get_mut(id))
                        .and_then(|d| d.completion.showing.as_mut())
                    {
                        list.selected = row;
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.accept_completion(window, cx);
            }))
            .child(
                if let Some(swatch) = crate::web_completion::completion_swatch(item) {
                    div()
                        .debug_selector(move || format!("completion-swatch-{row}"))
                        .size(length(s.metric.completion_kind_icon))
                        .flex_shrink_0()
                        .border(length(s.border.hairline))
                        .border_color(color(c.border_subtle))
                        .bg(color(crate::state::theme::Color(swatch.to_bytes())))
                        .into_any_element()
                } else {
                    svg()
                        .path(format!("icons/{glyph}.svg"))
                        .size(length(s.metric.completion_kind_icon))
                        .flex_shrink_0()
                        .text_color(color(ink))
                        .into_any_element()
                },
            )
            .child(
                div()
                    .flex_1()
                    .min_w(length(0.))
                    .flex()
                    .items_center()
                    .ml(length(s.space.step_1_5))
                    .overflow_hidden()
                    .child(
                        div()
                            .debug_selector(move || format!("completion-label-{row}"))
                            .min_w(length(0.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(color(detail_ink))
                            .child(item.label_detail.clone().unwrap_or_default()),
                    ),
            )
            .child(
                div()
                    .debug_selector(move || format!("completion-detail-{row}"))
                    .flex_shrink_0()
                    .max_w(length(s.metric.completion_width_max / 2.))
                    .min_w(length(0.))
                    .ml(length(s.metric.completion_detail_gap))
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_color(color(detail_ink))
                    .child(
                        item.detail
                            .as_ref()
                            .or(item.label_description.as_ref())
                            .cloned()
                            .unwrap_or_default(),
                    ),
            )
            .into_any_element()
    }
    fn render_completion_documentation(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let (identity, answer) = self.completion_ui.resolved_view.as_ref()?;
        let list = self.documents.active()?.completion.showing.as_ref()?;
        if identity.list != list.id || list.view.get(list.selected)?.item != identity.index {
            return None;
        }
        let detail = answer.detail.as_deref().filter(|s| !s.is_empty());
        let documentation = self
            .completion_ui
            .documentation
            .as_ref()
            .filter(|d| !d.blocks.is_empty());
        if detail.is_none() && documentation.is_none() {
            return None;
        }
        let s = &a.scales;
        let mut panel = div()
            .id("completion-documentation")
            .debug_selector(|| "completion-documentation".into())
            .w(length(s.metric.completion_doc_width))
            .max_w_full()
            .max_h(length(s.metric.hovercard_max_height))
            .overflow_y_scroll()
            .track_scroll(&self.completion_ui.documentation_scroll)
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .bg(color(a.theme.color.surface_raised))
            .border(length(a.theme.shadow.popover.ring.width))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .rounded(length(s.radius.md))
            .shadow(crate::theme_adapter::shadow(a.theme.shadow.popover))
            .px(length(s.space.step_3))
            .py(length(s.space.step_2));
        if let Some(detail) = detail {
            panel = panel.child(
                div()
                    .debug_selector(|| "completion-resolved-detail".into())
                    .font_family(a.code_family())
                    .text_size(length(s.typography.code_sm.size))
                    .line_height(length(s.typography.code_sm.line))
                    .text_color(color(a.theme.color.text_primary))
                    .child(detail.to_owned()),
            );
        }
        if detail.is_some() && documentation.is_some() {
            panel = panel.child(crate::hover::separator(a));
        }
        if let Some(documentation) = documentation {
            let mut index = 0;
            for block in &documentation.blocks {
                panel = panel.child(self.signature_markdown_block(
                    block,
                    a,
                    cx,
                    &mut index,
                    a.theme.color.text_primary,
                    "completion",
                ));
            }
        }
        Some(panel.into_any_element())
    }
}
#[cfg(test)]
thread_local! { pub(crate) static ROW_RUNS: std::cell::RefCell<Vec<(usize,Vec<TextRun>,crate::state::theme::Color)>> = const { std::cell::RefCell::new(Vec::new()) }; }

#[cfg(test)]
thread_local! { pub(crate) static ROW_LAYOUTS: std::cell::RefCell<Vec<(usize,TextLayout)>> = const { std::cell::RefCell::new(Vec::new()) }; }

impl Foundation {
    pub(crate) fn completion_requests_settled(&self) -> bool {
        self.completion_ui.request.is_none()
            && self.completion_ui.resolve.is_none()
            && self.completion_ui.resolved.is_none()
    }

    pub(crate) fn seed_web_completion(
        &mut self,
        answer: crate::state::lsp::CompletionAnswer,
        start: usize,
        cx: &mut Context<Self>,
    ) {
        let current = self.completion_current().unwrap();
        let doc = self.documents.get_mut(current.document.unwrap()).unwrap();
        let caret = doc.selections.selections[0].head;
        let request = doc.completion.begin(&current, start, caret, true);
        let list_id = doc.completion.next_list_id();
        self.completion_ui.answer = Some((
            request.ticket.clone(),
            Some(List::prepare(list_id, &request, answer)),
        ));
        cx.notify();
    }

    pub(crate) fn seed_tailwind_completion(
        &mut self,
        secondary: crate::state::lsp::CompletionAnswer,
        primary: Option<crate::state::lsp::CompletionAnswer>,
        start: usize,
        cx: &mut Context<Self>,
    ) {
        let current = self.completion_current().unwrap();
        let doc = self.documents.get_mut(current.document.unwrap()).unwrap();
        let caret = doc.selections.selections[0].head;
        let request = doc.completion.begin(&current, start, caret, true);
        let list = List::with_tailwind(
            doc.completion.next_list_id(),
            &request,
            primary,
            None,
            Some((
                secondary,
                (
                    tempest_lsp::lifecycle::ServerId(2),
                    current.generation.unwrap(),
                ),
            )),
            true,
        );
        self.completion_ui.answer = Some((request.ticket, list));
        cx.notify();
    }
}
