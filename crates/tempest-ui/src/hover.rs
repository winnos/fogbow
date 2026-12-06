//! One documentation request consumer and the paintable markdown section.
use crate::{
    foundation::Foundation,
    state::{
        analysis::Passive,
        debug::{EvaluatePurpose, member_chain},
        evaluate::ValueResult,
        hover::{Documentation, WordKey},
        json::JSON_GENERATION,
        lsp::{Answer, Command, HoverAnswer, Query},
        markdown::{self, Block, Paragraph},
        requests::{Current, Ticket},
        theme::TypeStyle,
        tooltip::{Content, Rect},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{future::Future, path::Path, sync::Arc, time::Duration};

#[cfg(test)]
thread_local! {
    pub(crate) static OPENED_LINKS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    pub(crate) static SHAPED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static DOCUMENT_RUNS: std::cell::RefCell<Vec<TextRun>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The last paragraph's text element and the runs it was given.
    pub(crate) static PARAGRAPH_RUNS: std::cell::RefCell<Option<(TextLayout, Vec<TextRun>)>> = const { std::cell::RefCell::new(None) };
    pub(crate) static ANSWER_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static FAILED_REQUESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn hover_answer(
    outcome: Result<
        Result<Answer, tempest_lsp::rpc::Error>,
        tokio::sync::oneshot::error::RecvError,
    >,
    invoked: bool,
) -> Option<crate::state::lsp::HoverAnswer> {
    #[cfg(test)]
    ANSWER_CALLS.with(|count| count.set(count.get() + 1));
    match outcome {
        Ok(Ok(Answer::Hover(answer))) => answer,
        _ => {
            #[cfg(test)]
            FAILED_REQUESTS.with(|count| count.set(count.get() + 1));
            if invoked {
                eprintln!("tempest-lsp-failed: hover request did not complete");
            }
            None
        }
    }
}

pub(crate) fn open_link(url: &str, cx: &mut App) {
    if !url.split_once(':').is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    }) {
        return;
    }
    #[cfg(test)]
    {
        OPENED_LINKS.with(|links| links.borrow_mut().push(url.into()));
        let _ = cx;
    }
    #[cfg(not(test))]
    cx.open_url(url);
}

pub(crate) struct ValueHover {
    pub(crate) key: WordKey,
    pub(crate) result: ValueResult,
}

impl ValueHover {
    fn quick(&self) -> bool {
        matches!(self.result.evaluation.purpose, EvaluatePurpose::Quick(_))
    }

    fn shows_value(&self) -> bool {
        self.quick() || !self.result.tree.is_empty()
    }
}

impl Foundation {
    pub(crate) fn show_quick_value(
        &mut self,
        key: WordKey,
        result: ValueResult,
        cx: &mut Context<Self>,
    ) {
        self.hover_request = None;
        self.hover_documentation.clear();
        self.hover_scroll.set_offset(point(length(0.), length(0.)));
        self.diagnostic_hover.show_at_caret(
            None,
            Some(key.clone()),
            self.input.epoch.elapsed().as_millis() as u64,
        );
        self.debug.value_hover = Some(ValueHover { key, result });
        self.tooltips.hide_on_input();
        cx.notify();
    }

    fn value_hover_key_current(&self, card: &ValueHover) -> bool {
        self.diagnostic_hover.shown()
            && self.diagnostic_hover.word() == Some(&card.key)
            && (card.quick() || self.settings.hover_enabled)
            && self.composition().is_none()
            && self.hover_current(&card.key).is_some()
    }

    pub(crate) fn visible_value_hover(&self) -> Option<&ValueResult> {
        let card = self.debug.value_hover.as_ref()?;
        (card.shows_value()
            && self.value_hover_key_current(card)
            && card.result.evaluation.is_current(&self.debug.controller))
        .then_some(&card.result)
    }

    pub(crate) fn value_hover_mut(&mut self) -> Option<&mut ValueResult> {
        let card = self.debug.value_hover.as_ref()?;
        if !self.value_hover_key_current(card) {
            return None;
        }
        self.debug.value_hover.as_mut().map(|card| &mut card.result)
    }

    pub(crate) fn sync_value_hover(&mut self) {
        if let Some(card) = &self.debug.value_hover {
            if !self.value_hover_key_current(card) {
                self.debug.value_hover = None;
            } else if !card.result.evaluation.is_current(&self.debug.controller) {
                if card.shows_value() {
                    self.diagnostic_hover.hide();
                }
                self.debug.value_hover = None;
            }
        }
    }

    pub(crate) fn hide_caret_hover_for_completion(&mut self) {
        if self.diagnostic_hover.caret_anchored() {
            self.diagnostic_hover.hide();
            self.stop_hover_documentation();
        }
    }

    pub(crate) fn show_problem_hover(
        &mut self,
        diagnostic: crate::state::diagnostics::Diagnostic,
        cx: &mut Context<Self>,
    ) {
        let doc = self.documents.active().unwrap();
        let byte = doc.selections.selections[0].head;
        let word = WordKey {
            document: doc.id,
            version: doc.version,
            range: byte..byte,
            selections: doc.selections.clone(),
        };
        let target = crate::state::diagnostics::Target {
            document: doc.id,
            version: doc.version,
            diagnostic,
            related: Vec::new(),
            bounds: Rect::default(),
        };
        self.hover_request = None;
        self.hover_documentation.clear();
        self.hover_documentation.requested = Some(word.clone());
        self.diagnostic_hover.show_at_caret(
            Some(target),
            Some(word),
            self.input.epoch.elapsed().as_millis() as u64,
        );
        cx.notify();
    }

    pub fn show_hover(&mut self, cx: &mut Context<Self>) -> bool {
        if !crate::state::actions::ActionId::ShowHover
            .spec()
            .enabled(&self.action_context(), true)
        {
            return false;
        }
        self.flush_pending_command(cx);
        if self.defer_starting_rust_action(cx, |this, cx| {
            this.show_hover(cx);
        }) {
            return true;
        }
        let doc = self.documents.active().unwrap();
        let byte = doc.selections.selections[0].head;
        let word = WordKey {
            document: doc.id,
            version: doc.version,
            range: byte..byte,
            selections: doc.selections.clone(),
        };
        let mut diagnostics = doc
            .diagnostics
            .entries
            .iter()
            .filter(|d| d.range.contains(&byte) || (d.range.is_empty() && d.range.start == byte))
            .cloned()
            .collect::<Vec<_>>();
        diagnostics.sort_by_key(|d| d.severity);
        let target = if diagnostics.is_empty() {
            None
        } else {
            Some(crate::state::diagnostics::Target {
                document: doc.id,
                version: doc.version,
                diagnostic: diagnostics.remove(0),
                related: diagnostics,
                bounds: Rect::default(),
            })
        };
        self.hover_request = None;
        self.hover_documentation.clear();
        self.diagnostic_hover.show_at_caret(
            target,
            Some(word.clone()),
            self.input.epoch.elapsed().as_millis() as u64,
        );
        self.tooltips.hide_on_input();
        self.request_hover(word, true, cx);
        cx.notify();
        true
    }

    pub(crate) fn hover_editor_area(&self) -> Option<Rect> {
        let doc = self.documents.active()?;
        let (_, area) = self.input.bounds.filter(|(id, _)| *id == doc.id)?;
        Some(Rect {
            x: area.origin.x.into(),
            y: area.origin.y.into(),
            width: area.size.width.into(),
            height: area.size.height.into(),
        })
    }
    pub(crate) fn hover_word_at(
        &self,
        position: Point<Pixels>,
        window: &Window,
        cx: &App,
    ) -> Option<WordKey> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let (_, area) = self.input.bounds.filter(|(id, _)| *id == doc.id)?;
        if !area.contains(&position) {
            return None;
        }
        let (index, on_placeholder) = self.editor_hit_at(position, window, cx)?;
        if on_placeholder {
            return None;
        }
        let byte = buffer.utf16_offset_to_byte(index);
        let range = tempest_text::word_range_at_offset(buffer, byte).ok()?;
        let first = buffer
            .slice(range.clone())
            .ok()?
            .to_string()
            .chars()
            .next()?;
        if !(first.is_alphanumeric() || first == '_') {
            return None;
        }
        let glyphs = self.input_range_bounds(
            buffer.byte_to_utf16_offset(range.start)..buffer.byte_to_utf16_offset(range.end),
            area,
            window,
            cx,
        )?;
        if !glyphs.contains(&position) {
            return None;
        }
        Some(WordKey {
            document: doc.id,
            version: doc.version,
            range,
            selections: doc.selections.clone(),
        })
    }

    fn allows_pointer_documentation(&self) -> bool {
        self.documents
            .active()
            .is_some_and(|doc| self.analysis_allows(Passive::PointerHover, doc))
    }

    pub(crate) fn hover_at(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some()
            || self.menu.is_some()
            || self.popup.is_some()
            || self.input.drag.is_some()
        {
            self.diagnostic_hover.hide();
            return;
        }
        let x = position.x.into();
        let y = position.y.into();
        let target = self.diagnostic_target_at(x, y);
        let word = (self.allows_pointer_documentation()
            || self.debug.controller.evaluation_frame().is_some())
        .then(|| self.hover_word_at(position, window, cx))
        .flatten();
        let over_card =
            self.diagnostic_hover.shown() && self.diagnostic_card_bounds.get().contains(x, y);
        let now = self.input.epoch.elapsed().as_millis() as u64;
        if self.diagnostic_hover.point_at(target, word, over_card, now) {
            self.schedule_hover_tick(cx);
        }
    }

    pub(crate) fn schedule_hover_tick(&mut self, cx: &mut Context<Self>) {
        let delay = cx
            .global::<ThemeAdapter>()
            .scales
            .motion
            .hover_card_delay_ms as u64;
        let hide = cx.global::<ThemeAdapter>().scales.motion.hover_ms as u64;
        self.diagnostic_hover
            .tick(self.input.epoch.elapsed().as_millis() as u64, delay, hide);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(hide))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.diagnostic_hover.tick(
                    this.input.epoch.elapsed().as_millis() as u64,
                    delay,
                    hide,
                );
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(delay.saturating_sub(hide)))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.diagnostic_hover.tick(
                    this.input.epoch.elapsed().as_millis() as u64,
                    delay,
                    hide,
                );
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn hover_current(&self, key: &WordKey) -> Option<Current> {
        let doc = self.documents.active()?;
        if doc.id != key.document || doc.version != key.version || doc.selections != key.selections
        {
            return None;
        }
        if self.npm_document_path(doc).is_some() {
            return Some(key.current(self.lsp_epoch, Some(JSON_GENERATION)));
        }
        if self.json_dialect_for(key.document).is_some() {
            self.json_schema_for(key.document)?;
            return Some(key.current(self.lsp_epoch, Some(JSON_GENERATION)));
        }
        if let Some((server, generation)) = self
            .inline_angular_target(doc.id, key.range.start)
            .and_then(|target| target.origin)
        {
            return Some(key.current(server.0, Some(generation)));
        }
        if crate::vue_bridge::is_vue(doc)
            && crate::vue_bridge::script_position(doc, key.range.start)?
        {
            let (server, generation) = self.vue_guest_target(doc.id)?.origin?;
            return Some(key.current(server.0, Some(generation)));
        }
        if crate::state::web_lsp::primary(&doc.path).is_some()
            || (self.lsp_status.connection.is_none()
                && self.tailwind_document_server(doc.id).is_some())
        {
            let (server, generation) = self.web_feature_identity(doc.id)?;
            return Some(key.current(server, Some(generation)));
        }
        Some(key.current(
            self.lsp_epoch,
            self.lsp_status.connection.as_ref().map(|c| c.generation),
        ))
    }

    pub(crate) fn accept_hover_model(
        &mut self,
        key: WordKey,
        ticket: Ticket,
        model: markdown::Document,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.hover_ticket_current(&key, &ticket) {
            return false;
        }
        self.hover_documentation.documentation = Some(Documentation {
            key,
            ticket,
            model: Arc::new(model),
        });
        self.hover_scroll.set_offset(point(length(0.), length(0.)));
        cx.notify();
        true
    }
    fn hover_ticket_current(&self, key: &WordKey, ticket: &Ticket) -> bool {
        self.hover_current(key).is_some_and(|current| {
            self.hover_documentation
                .accepts(ticket, key, &current, self.diagnostic_hover.word())
        })
    }

    pub(crate) fn sync_hover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = window.is_window_active();
        if self.hover_window_active && !active {
            self.diagnostic_hover.hide();
        }
        self.hover_window_active = active;
        let source = self
            .diagnostic_hover
            .word()
            .map(|word| (word.document, word.range.start))
            .or_else(|| {
                self.diagnostic_hover
                    .target()
                    .map(|target| (target.document, target.diagnostic.range.start))
            });
        if source.is_some_and(|(document, byte)| self.hover_source_hidden(document, byte)) {
            self.diagnostic_hover.hide();
        }
        if self.diagnostic_hover.caret_anchored() {
            let visible = self
                .hover_word_bounds(window, cx)
                .zip(self.hover_editor_area())
                .is_some_and(|(anchor, area)| {
                    crate::state::anchored::place(
                        anchor,
                        [0., 0.],
                        area,
                        crate::state::anchored::Side::Below,
                        cx.global::<ThemeAdapter>().scales.metric.anchored_gap,
                        cx.global::<ThemeAdapter>().scales.space.step_2,
                    )
                    .is_some()
                });
            if !visible
                && !self
                    .documents
                    .active()
                    .is_some_and(|doc| doc.viewport.borrow().reveal_caret)
            {
                self.diagnostic_hover.hide();
            }
        }
        self.sync_value_hover();
        if self
            .debug
            .value_hover
            .as_ref()
            .is_some_and(ValueHover::quick)
        {
            return;
        }
        let word = self.diagnostic_hover.word().cloned();
        if self.hover_documentation.requested != word {
            self.hover_request = None;
            self.hover_documentation.clear();
        }
        let pointer_documentation = self.allows_pointer_documentation();
        if (!self.settings.hover_enabled || !pointer_documentation)
            && !self.diagnostic_hover.caret_anchored()
        {
            self.hover_request = None;
            self.hover_documentation.clear();
        }
        let Some(key) = word else {
            return;
        };
        if let Some(documentation) = &self.hover_documentation.documentation {
            let valid = self
                .hover_current(&documentation.key)
                .is_some_and(|current| {
                    self.hover_documentation.accepts(
                        &documentation.ticket,
                        &documentation.key,
                        &current,
                        self.diagnostic_hover.word(),
                    )
                });
            if !valid {
                self.hover_request = None;
                self.hover_documentation.clear();
            }
        }
        if !self.diagnostic_hover.shown()
            || (!self.settings.hover_enabled && !self.diagnostic_hover.caret_anchored())
            || self.composition().is_some()
            || self
                .documents
                .active()
                .is_some_and(|doc| doc.syntax.pending_command.is_some())
        {
            return;
        }
        if !self.diagnostic_hover.caret_anchored()
            && (self.sync_paused_value(&key, cx) || !pointer_documentation)
        {
            return;
        }
        if self.json_dialect_for(key.document).is_some() {
            if self.hover_documentation.requested.as_ref() != Some(&key) {
                self.request_hover(key, false, cx);
            }
            return;
        }
        if self
            .documents
            .get(key.document)
            .is_some_and(|doc| crate::state::web_lsp::primary(&doc.path).is_some())
            || self.web_hover_available(key.document)
        {
            if self.hover_documentation.requested.as_ref() != Some(&key)
                && self.web_hover_available(key.document)
            {
                self.request_hover(key, false, cx);
            }
            return;
        }
        if self.hover_documentation.requested.as_ref() == Some(&key)
            || !self.lsp_attached.contains_key(&key.document)
            || !self
                .lsp_status
                .connection
                .as_ref()
                .is_some_and(|c| c.capabilities.hover)
        {
            return;
        }
        self.request_hover(key, false, cx);
    }

    fn sync_paused_value(&mut self, key: &WordKey, cx: &mut Context<Self>) -> bool {
        if let Some(card) = &self.debug.value_hover {
            // A failed Evaluate is remembered for this pointer target while documentation loads.
            return card.result.pending || card.shows_value();
        }
        let Some(expression) = self.paused_hover_expression(key) else {
            return false;
        };
        let purpose = EvaluatePurpose::Hover(self.debug.next_evaluation());
        let Some(result) =
            self.evaluate_value(expression, purpose, tempest_dap::EvaluateContext::Hover, cx)
        else {
            return false;
        };
        self.hover_request = None;
        self.hover_documentation.clear();
        self.hover_scroll.set_offset(point(length(0.), length(0.)));
        self.debug.value_hover = Some(ValueHover {
            key: key.clone(),
            result,
        });
        true
    }

    fn paused_hover_expression(&self, key: &WordKey) -> Option<String> {
        self.hover_current(key)?;
        let controller = &self.debug.controller;
        let (_, selected) = controller.evaluation_frame()?;
        let frame = controller
            .frames()
            .iter()
            .find(|frame| frame.id == selected.id)?;
        let source = Path::new(frame.source.as_ref()?.path.as_deref()?);
        let doc = self.documents.active()?;
        let matches_source = doc.matches_file_path(source)
            || (controller.frames().first() == Some(frame) && self.paused_row(doc).is_some());
        if !matches_source {
            return None;
        }
        let buffer = doc.buffer.as_ref()?;
        let start = buffer.line_to_byte(buffer.byte_to_line(key.range.start));
        let line = buffer.slice(start..key.range.end).ok()?.to_string();
        let word = key.range.start - start..key.range.end - start;
        let identifier = line.get(word.clone())?;
        if !identifier
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphabetic() || ch == '_')
        {
            return None;
        }
        Some(line[member_chain(&line, word)].to_owned())
    }

    pub(crate) fn request_hover(&mut self, key: WordKey, invoked: bool, cx: &mut Context<Self>) {
        self.sync_language_server(cx);
        if invoked {
            self.sync_web_document_for_action(key.document, cx);
        }
        let Some(current) = self.hover_current(&key) else {
            return;
        };
        if self.request_npm_hover(&key, &current, cx) {
            return;
        }
        if self.json_dialect_for(key.document).is_some() {
            if let Some(query) = self.json_schema_query(key.document) {
                let byte = key.range.start;
                let job = cx
                    .background_executor()
                    .spawn(async move { query.hover(byte) });
                let ticket = self.hover_documentation.slot.begin(&current);
                self.await_hover_answer(key, ticket, job, cx);
            }
            return;
        }
        if let Some(target) = self.inline_angular_target(key.document, key.range.start) {
            if target.supports_hover() {
                let incoming = target.send(
                    key.version,
                    Query::Hover {
                        byte: key.range.start,
                    },
                );
                let ticket = self.hover_documentation.slot.begin(&current);
                self.await_hover_answer(
                    key,
                    ticket,
                    async move { hover_answer(incoming.await, invoked) },
                    cx,
                );
            }
            return;
        }
        if let Some(doc) = self.documents.get(key.document)
            && crate::vue_bridge::is_vue(doc)
            && crate::vue_bridge::script_position(doc, key.range.start) != Some(false)
        {
            if let Some(target) = self
                .vue_guest_target(key.document)
                .filter(|target| target.supports_hover())
            {
                let incoming = target.send(
                    key.version,
                    Query::Hover {
                        byte: key.range.start,
                    },
                );
                let ticket = self.hover_documentation.slot.begin(&current);
                self.await_hover_answer(
                    key,
                    ticket,
                    async move { hover_answer(incoming.await, invoked) },
                    cx,
                );
            }
            return;
        }
        let routes = self.hover_routes(&key);
        if let Some(target) = self
            .external_angular_target(key.document)
            .filter(|target| target.supports_hover())
        {
            let incoming = target.send(
                key.version,
                Query::Hover {
                    byte: key.range.start,
                },
            );
            let executor = cx.background_executor().clone();
            let ticket = self.hover_documentation.slot.begin(&current);
            self.await_hover_answer(
                key,
                ticket,
                async move {
                    let base =
                        crate::web_hover::merge_hover(routes, invoked, executor.clone()).await;
                    let angular =
                        crate::angular::receive_secondary(incoming, base.is_some(), &executor)
                            .await
                            .and_then(|answer| hover_answer(Ok(Ok(answer)), invoked));
                    crate::web_hover::merge_answers(base, angular)
                },
                cx,
            );
            return;
        }
        if routes.iter().any(Option::is_some) {
            let ticket = self.hover_documentation.slot.begin(&current);
            self.await_hover_answer(
                key,
                ticket,
                crate::web_hover::merge_hover(routes, invoked, cx.background_executor().clone()),
                cx,
            );
        }
    }

    pub(crate) fn await_hover_answer(
        &mut self,
        key: WordKey,
        ticket: Ticket,
        answer: impl Future<Output = Option<HoverAnswer>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.hover_documentation.requested = Some(key.clone());
        let markdown = markdown::Caller::current();
        self.hover_request = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            if !this
                .update(cx, |this, _| this.hover_ticket_current(&key, &ticket))
                .unwrap_or(false)
            {
                return;
            }
            let model = match answer {
                Some(answer) => Some(
                    cx.background_executor()
                        .spawn(async move {
                            let mut model = markdown.hover(answer.contents).await;
                            markdown::color_code_blocks(&mut model);
                            model
                        })
                        .await,
                ),
                None => None,
            };
            let _ = this.update(cx, |this, cx| {
                if !this.hover_ticket_current(&key, &ticket) {
                    return;
                }
                this.hover_request = None;
                if let Some(model) = model {
                    this.accept_hover_model(key, ticket, model, cx);
                }
            });
        }));
    }

    pub(crate) fn stop_hover_documentation(&mut self) {
        self.hover_request = None;
        self.hover_documentation.clear();
        self.diagnostic_hover.remove_word();
    }

    fn hover_source_hidden(
        &self,
        document: crate::state::documents::DocumentId,
        byte: usize,
    ) -> bool {
        self.documents
            .active()
            .filter(|doc| doc.id == document)
            .is_some_and(|doc| {
                let Some(buffer) = &doc.buffer else {
                    return false;
                };
                let Some(map) = self.visible_display_map(None) else {
                    return false;
                };
                map.is_hidden(buffer.byte_to_line(byte))
            })
    }

    pub(crate) fn hover_word_bounds(&self, window: &Window, cx: &App) -> Option<Rect> {
        let key = self.diagnostic_hover.word()?;
        if self.hover_source_hidden(key.document, key.range.start) {
            return None;
        }
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let (_, area) = self.input.bounds.filter(|(id, _)| *id == key.document)?;
        let bounds = self.input_range_bounds(
            buffer.byte_to_utf16_offset(key.range.start)
                ..buffer.byte_to_utf16_offset(key.range.end),
            area,
            window,
            cx,
        )?;
        Some(Rect {
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
        })
    }

    pub(crate) fn documentation_section(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let documentation = self.hover_documentation.documentation.as_ref()?;
        if !self.diagnostic_hover.shown()
            || self.diagnostic_hover.word() != Some(&documentation.key)
        {
            return None;
        }
        let mut index = 0;
        let mut section = div()
            .id("hover-documentation")
            .debug_selector(|| "hover-documentation".into())
            .flex()
            .flex_col()
            .gap(length(a.scales.space.step_1_5))
            .min_w(length(0.));
        for block in &documentation.model.blocks {
            section = section.child(self.markdown_block(
                block,
                a,
                cx,
                &mut index,
                a.theme.color.text_primary,
            ));
        }
        if documentation.model.truncated {
            section = section.child(
                div()
                    .debug_selector(|| "hover-ellipsis".into())
                    .text_color(color(a.theme.color.text_muted))
                    .child("…"),
            );
        }
        Some(section.into_any_element())
    }

    fn markdown_block(
        &self,
        block: &Block,
        a: &ThemeAdapter,
        cx: &Context<Self>,
        index: &mut usize,
        ink: crate::state::theme::Color,
    ) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        match block {
            Block::Paragraph(inlines) => self.paragraph_text(
                Paragraph::new(inlines, false, index),
                &s.typography.ui_md,
                &s.typography.ui_md_strong,
                ink,
                "hover-link",
                a,
            ),
            Block::Heading(level, inlines) => div()
                .mt(length(if *index == 0 {
                    s.space.step_0
                } else {
                    s.space.step_2
                }))
                .mb(length(s.space.step_1))
                .child(self.paragraph_text(
                    Paragraph::new(inlines, true, index),
                    &s.typography.ui_md,
                    &s.typography.ui_md_strong,
                    if *level <= 2 {
                        c.text_primary
                    } else {
                        c.text_secondary
                    },
                    "hover-link",
                    a,
                ))
                .into_any_element(),
            Block::Code { text, spans, .. } => {
                let id = *index;
                *index += 1;
                let mut code = div()
                    .id(("hover-code", id))
                    .debug_selector(move || format!("hover-code-{id}"))
                    .bg(color(c.hover_code_background))
                    .rounded(length(s.radius.sm))
                    .py(length(s.space.step_1_5))
                    .px(length(s.space.step_2))
                    .min_w(length(0.))
                    .max_w_full()
                    .text_size(length(s.typography.code_sm.size))
                    .line_height(length(s.typography.code_sm.line));
                for (line, offset) in text.split('\n').scan(0, |at, line| {
                    let offset = *at;
                    *at += line.len() + 1;
                    Some((line, offset))
                }) {
                    let mut runs = Vec::new();
                    let font = a.font(true, &s.typography.code_sm, false);
                    let mut push = |len, ink| {
                        if len > 0 {
                            runs.push(TextRun {
                                len,
                                font: font.clone(),
                                color: color(ink),
                                ..Default::default()
                            });
                        }
                    };
                    let end = offset + line.len();
                    let mut at = offset;
                    let first = spans.partition_point(|(range, _)| range.end <= offset);
                    for (range, token) in &spans[first..] {
                        if range.start >= end {
                            break;
                        }
                        let start = range.start.max(at);
                        let stop = range.end.min(end);
                        push(start - at, c.text_primary);
                        push(stop - start, a.theme.syntax.color_for(token.capture()));
                        at = stop;
                    }
                    push(end - at, c.text_primary);
                    shaped_runs(&runs);
                    code = code.child(
                        div()
                            .min_h(length(s.typography.code_sm.line))
                            .min_w(length(0.))
                            .max_w_full()
                            .child(StyledText::new(line.to_owned()).with_runs(runs)),
                    );
                }
                code.into_any_element()
            }
            Block::List { ordered, items } => {
                let mut list = div().flex().flex_col().gap(length(s.space.step_0_5));
                for (i, blocks) in items.iter().enumerate() {
                    let mut item = div().flex().flex_col().min_w(length(0.)).flex_1();
                    for block in blocks {
                        item = item.child(self.markdown_block(block, a, cx, index, ink));
                    }
                    list = list.child(
                        div()
                            .flex()
                            .child(
                                div()
                                    .w(length(s.space.step_4))
                                    .text_color(color(c.text_muted))
                                    .child(if *ordered {
                                        format!("{}.", i + 1)
                                    } else {
                                        "•".into()
                                    }),
                            )
                            .child(item),
                    );
                }
                list.into_any_element()
            }
            Block::Quote(blocks) => {
                let mut quote = div()
                    .border_l(length(s.border.indicator))
                    .border_color(color(c.border_strong))
                    .pl(length(s.space.step_2))
                    .text_color(color(c.text_secondary))
                    .flex()
                    .flex_col();
                for block in blocks {
                    quote = quote.child(self.markdown_block(block, a, cx, index, c.text_secondary));
                }
                quote.into_any_element()
            }
            Block::Rule => separator(a).into_any_element(),
        }
    }

    /// One paragraph as one text element, so the platform text layout wraps every run.
    /// Inline code keeps the code font at the paragraph's size and line height.
    pub(crate) fn paragraph_text(
        &self,
        paragraph: Paragraph,
        regular: &TypeStyle,
        strong: &TypeStyle,
        ink: crate::state::theme::Color,
        link_prefix: &str,
        a: &ThemeAdapter,
    ) -> AnyElement {
        let Paragraph { text, spans, links } = paragraph;
        let link_ink = color(a.theme.color.hover_link);
        let runs: Vec<TextRun> = spans
            .iter()
            .map(|span| TextRun {
                len: span.len,
                font: if span.code {
                    // Code inside bold keeps the bold weight.
                    let style = if span.strong {
                        strong
                    } else {
                        &a.scales.typography.code_sm
                    };
                    a.font(true, style, span.italic)
                } else {
                    a.font(
                        false,
                        if span.strong { strong } else { regular },
                        span.italic,
                    )
                },
                color: if span.link.is_some() {
                    link_ink
                } else {
                    color(ink)
                },
                underline: span.link.map(|_| UnderlineStyle {
                    thickness: length(a.scales.border.hairline),
                    color: Some(link_ink),
                    wavy: false,
                }),
                ..Default::default()
            })
            .collect();
        shaped_runs(&runs);
        #[cfg(test)]
        let recorded = runs.clone();
        let styled = StyledText::new(text).with_runs(runs);
        let layout = styled.layout().clone();
        #[cfg(test)]
        PARAGRAPH_RUNS.with(|last| *last.borrow_mut() = Some((layout.clone(), recorded)));
        let element = div()
            .relative()
            .min_w(length(0.))
            .text_size(length(regular.size))
            .line_height(length(regular.line));
        let Some((first, _, _)) = links.first() else {
            return element.child(styled).into_any_element();
        };
        let id = SharedString::from(format!("{link_prefix}-text-{first}"));
        let ranges = links.iter().map(|(_, range, _)| range.clone()).collect();
        let anchors = links
            .iter()
            .map(|(id, range, url)| {
                (
                    format!("{link_prefix}-{id}"),
                    range.clone(),
                    Content::Text(url.clone()),
                )
            })
            .collect();
        let urls: Vec<String> = links.into_iter().map(|(_, _, url)| url).collect();
        // The text records a press for any button. Only let left presses reach it,
        // and check the release before its same-link click handler runs.
        let left = std::rc::Rc::new(std::cell::Cell::new(false));
        element
            .capture_any_mouse_down(|event, _, cx| {
                if event.button != MouseButton::Left {
                    cx.stop_propagation();
                }
            })
            .capture_any_mouse_up({
                let left = left.clone();
                move |event, _, _| left.set(event.button == MouseButton::Left)
            })
            .child(
                InteractiveText::new(id, styled).on_click(ranges, move |link, _, cx| {
                    if left.get() {
                        open_link(&urls[link], cx)
                    }
                }),
            )
            .child(self.tooltips.anchor_text(layout, anchors, a))
            .into_any_element()
    }
}

pub(crate) fn separator(a: &ThemeAdapter) -> Div {
    div()
        .my(length(a.scales.space.step_2))
        .w_full()
        .h(length(a.scales.border.hairline))
        .bg(color(a.theme.color.border_default))
}
fn shaped_runs(runs: &[TextRun]) {
    #[cfg(test)]
    {
        SHAPED_BYTES
            .with(|count| count.set(count.get() + runs.iter().map(|run| run.len).sum::<usize>()));
        DOCUMENT_RUNS.with(|recorded| recorded.borrow_mut().extend_from_slice(runs));
    }
    #[cfg(not(test))]
    let _ = runs;
}

impl Foundation {
    /// Measurement-only input uses the same word decision and markdown adoption path.
    pub fn arrange_language_hover(
        &mut self,
        probe: crate::measurement::HoverProbe,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> crate::measurement::HoverArrangement {
        use crate::measurement::{HoverArrangement, HoverProbe};
        if let HoverProbe::Pointer(index) = probe {
            let point = (|| {
                let doc = self.documents.active()?;
                let (buffer, _, preview) = self.editor_snapshot()?;
                let display_map = self.visible_display_map(preview.as_ref())?;
                let visible = doc.viewport.borrow().visible.clone();
                let (_, area) = self.input.bounds?;
                let mut remaining = index;
                for row in display_map.runs(visible).flatten() {
                    let start = buffer.line_to_byte(row);
                    let text = buffer.line(row)?.to_string();
                    for (byte, c) in text.char_indices().filter(|(_, c)| !c.is_whitespace()) {
                        let range = buffer.byte_to_utf16_offset(start + byte)
                            ..buffer.byte_to_utf16_offset(start + byte + c.len_utf8());
                        if let Some(rect) = self.input_range_bounds(range, area, window, cx)
                            && area.contains(&rect.center())
                        {
                            if remaining == 0 {
                                return Some(rect.center());
                            }
                            remaining -= 1;
                        }
                    }
                }
                None
            })();
            return point.map_or(HoverArrangement::Unavailable, HoverArrangement::Pointer);
        }
        self.sync_language_server(cx);
        let Some(doc) = self.documents.active() else {
            return HoverArrangement::Unavailable;
        };
        let web = crate::state::web_lsp::primary(&doc.path).is_some();
        let available = if web {
            self.web_hover_available(doc.id)
        } else {
            self.lsp_attached.contains_key(&doc.id)
                && self
                    .lsp_status
                    .connection
                    .as_ref()
                    .is_some_and(|c| c.capabilities.hover)
        };
        if !available {
            return HoverArrangement::Unavailable;
        }
        let key = WordKey {
            document: doc.id,
            version: doc.version,
            range: doc.selections.selections[0].head..doc.selections.selections[0].head,
            selections: doc.selections.clone(),
        };
        let Some(current) = self.hover_current(&key) else {
            return HoverArrangement::Unavailable;
        };
        let generation = current.generation.unwrap_or_default();
        self.hover_request = None;
        self.hover_documentation.clear();
        self.diagnostic_hover.show_at_caret(
            None,
            Some(key.clone()),
            self.input.epoch.elapsed().as_millis() as u64,
        );
        let ticket = self.hover_documentation.slot.begin(&current);
        self.hover_documentation.requested = Some(key.clone());
        let large = matches!(probe, HoverProbe::Large);
        let incoming = if large {
            None
        } else if web {
            self.request_web_hover(&key)
        } else {
            let Some(session) = &self.lsp_session else {
                return HoverArrangement::Unavailable;
            };
            let (reply, incoming) = tokio::sync::oneshot::channel();
            session.send(Command::Request {
                key: self.lsp_attached.get(&key.document).cloned(),
                version: key.version,
                generation,
                query: Query::Hover {
                    byte: key.range.start,
                },
                reply,
            });
            Some(incoming)
        };
        let markdown = markdown::Caller::current();
        self.hover_request = Some(cx.spawn(async move |this, cx| {
            let answer = if let Some(incoming) = incoming {
                hover_answer(incoming.await, false)
            } else {
                let mut text = "Hover documentation. ".repeat(5000);
                text.truncate(100_000);
                Some(crate::state::lsp::HoverAnswer {
                    contents: vec![tempest_lsp::hover::Markup {
                        kind: tempest_lsp::hover::MarkupKind::Markdown,
                        text,
                    }],
                    range: None,
                })
            };
            let received = crate::measurement::now();
            if let Some(answer) = answer {
                let model = cx
                    .background_executor()
                    .spawn(async move {
                        let mut model = markdown.hover(answer.contents).await;
                        markdown::color_code_blocks(&mut model);
                        model
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.accept_hover_model(key, ticket.clone(), model, cx) {
                        crate::measurement::record(|m| {
                            m.language_answer(
                                if large {
                                    crate::state::measurement::LanguageFeature::HoverLarge
                                } else {
                                    crate::state::measurement::LanguageFeature::Hover
                                },
                                ticket,
                                received,
                            )
                        });
                    }
                });
            }
        }));
        cx.notify();
        HoverArrangement::Ready
    }
}

impl Foundation {
    /// Drive the real pointer request on a documented fixture symbol.
    pub fn arrange_hover_scene(
        &mut self,
        deprecated: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.name() == "backends.ts")
        else {
            return false;
        };
        let Some(buffer) = doc.buffer.as_ref() else {
            return false;
        };
        let source = buffer.to_string();
        let byte = if deprecated {
            let Some(byte) = source.rfind("loadSession(") else {
                return false;
            };
            byte
        } else {
            let Some(byte) = source.find("interface SessionBackend") else {
                return false;
            };
            byte + "interface ".len()
        };
        if deprecated
            && !doc
                .diagnostics
                .entries
                .iter()
                .any(|d| d.deprecated && d.range.contains(&byte))
        {
            return false;
        }
        let offset = buffer.byte_to_utf16_offset(byte);
        if doc.selections.selections[0].head != byte {
            self.select_at(byte, false, false, cx);
            return false;
        }
        let Some((_, area)) = self.input.bounds else {
            return false;
        };
        let Some(bounds) = self.input_range_bounds(
            offset
                ..offset
                    + if deprecated {
                        "loadSession".len()
                    } else {
                        "SessionBackend".len()
                    },
            area,
            window,
            cx,
        ) else {
            return false;
        };
        if !area.contains(&bounds.center()) {
            return false;
        }
        self.hover_at(bounds.center(), window, cx);
        true
    }

    pub fn arrange_hover_scene_ready(&self, deprecated: bool) -> bool {
        self.hover_documentation
            .documentation
            .as_ref()
            .is_some_and(|documentation| {
                !documentation.model.blocks.is_empty()
                    && self.hover_ticket_current(&documentation.key, &documentation.ticket)
                    && self.diagnostic_hover.shown()
                    && (!deprecated
                        || self
                            .diagnostic_hover
                            .target()
                            .is_some_and(|target| target.diagnostic.deprecated))
            })
    }
}
