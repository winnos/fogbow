//! Non-modal signature help; commits only note a character for the frame decision.
use crate::state::markdown::{Block, Inline};
use crate::state::tooltip::Content;
use crate::{
    foundation::Foundation,
    state::{
        requests::{Anchor, Current},
        signature::{Request, Showing},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use std::{cell::Cell, rc::Rc, sync::Arc};
use tempest_lsp::signature::Trigger;

impl Foundation {
    pub(crate) fn accept_signature(
        &mut self,
        ticket: crate::state::requests::Ticket,
        mut model: Option<Showing>,
    ) -> bool {
        if self.composition().is_some()
            || !self
                .signature_current()
                .is_some_and(|current| self.signature.slot.accepts(&ticket, &current))
        {
            return false;
        }
        if let Some(showing) = &mut model {
            showing.label = crate::state::signature::label_layout(&showing.help);
        }
        self.signature.showing = model;
        true
    }
    pub(crate) fn signature_current(&self) -> Option<Current> {
        let doc = self.documents.active()?;
        Some(Current {
            session: self.lsp_epoch,
            generation: self.lsp_status.connection.as_ref().map(|c| c.generation),
            document: Some(doc.id),
            version: doc.version,
            anchor: Anchor::Selections(doc.selections.clone()),
        })
    }
    pub(crate) fn close_signature(&mut self) {
        self.signature_cancel = None;
        self.signature_request = None;
        self.signature.close();
    }
    pub fn signature_help(&mut self, cx: &mut Context<Self>) -> bool {
        if !crate::state::actions::ActionId::SignatureHelp
            .spec()
            .enabled(&self.action_context(), true)
        {
            return false;
        }
        self.flush_pending_command(cx);
        self.sync_language_server(cx);
        let Some(current) = self.signature_current() else {
            return false;
        };
        let byte = self.documents.active().unwrap().selections.selections[0].head;
        self.signature.queue(&current, byte, Trigger::Invoked, true);
        self.tooltips.hide_on_input();
        self.start_signature(cx);
        cx.notify();
        true
    }
    pub(crate) fn sync_signature(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.signature_current() else {
            self.close_signature();
            return;
        };
        let doc = self.documents.active().unwrap();
        let connection = self.lsp_status.connection.as_ref();
        let valid_owner = self.signature.seen.as_ref().is_none_or(|seen| {
            seen.session == current.session
                && seen.generation == current.generation
                && seen.document == current.document
        });
        if !valid_owner
            || (!self.editor_focused() || !self.focus_handle.is_focused(window))
            || self.popup.is_some()
            || self.menu.is_some()
            || self.dialog.is_some()
            || doc.selections.selections.len() != 1
            || (!self.settings.parameter_hints && !self.signature.manual)
            || (self.diagnostic_hover.caret_anchored() && self.diagnostic_hover.shown())
            || connection.is_none()
            || !doc.mode.language_features_enabled()
        {
            self.close_signature();
            self.signature.seen = Some(current);
            return;
        }
        if self.composition().is_some() || doc.syntax.pending_command.is_some() {
            return;
        }
        let Some(options) = connection.and_then(|c| c.capabilities.signature_help.as_ref()) else {
            self.close_signature();
            return;
        };
        if !self.lsp_attached.contains_key(&doc.id) {
            return;
        }
        self.signature.decide(
            current,
            &options.trigger,
            &options.retrigger,
            self.settings.parameter_hints,
            doc.selections.selections[0].head,
        );
        if self.signature.queued.is_some() {
            if let Some(cancel) = self.signature_cancel.take() {
                let _ = cancel.send(());
            }
        }
        self.start_signature(cx);
    }
    fn start_signature(&mut self, cx: &mut Context<Self>) {
        if self.signature_request.is_some() || self.signature.queued.is_none() {
            return;
        }
        self.sync_language_server(cx);
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(key) = self.lsp_attached.get(&doc.id).cloned() else {
            return;
        };
        let Some(session) = &self.lsp_session else {
            return;
        };
        let Request {
            ticket,
            byte,
            trigger,
            active,
            invoked,
        } = self.signature.queued.take().unwrap();
        let (reply, incoming) = tokio::sync::oneshot::channel();
        session.send(crate::state::lsp::Command::Request {
            key: Some(key),
            version: ticket.version,
            generation: ticket.generation,
            query: crate::state::lsp::Query::Signature {
                byte,
                trigger,
                active,
            },
            reply,
        });
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        self.signature_cancel = Some(cancel);
        self.signature_request = Some(cx.spawn(async move |this, cx| {
            let outcome = futures::future::select(incoming, cancelled).await;
            let answer = match outcome {
                futures::future::Either::Left((
                    Ok(Ok(crate::state::lsp::Answer::Signature(help))),
                    _,
                )) => Some(help),
                futures::future::Either::Left(_) => {
                    if invoked {
                        eprintln!("tempest-lsp-failed: signature request did not complete");
                    }
                    None
                }
                futures::future::Either::Right(_) => None,
            };
            let received = crate::measurement::now();
            let model = if let Some(Some(help)) = answer {
                Some(Some(
                    cx.background_executor()
                        .spawn(async move {
                            let signature = &help.signatures[help.active_signature];
                            let parameter = signature
                                .active_parameter
                                .or(help.active_parameter)
                                .and_then(|i| signature.parameters.get(i))
                                .and_then(|p| p.documentation.as_ref());
                            let [mut parameter, mut documentation] =
                                crate::state::markdown::parse_together([
                                    parameter.cloned().into_iter().collect(),
                                    signature.documentation.clone().into_iter().collect(),
                                ])
                                .await;
                            crate::state::markdown::color_code_blocks(&mut parameter);
                            crate::state::markdown::color_code_blocks(&mut documentation);
                            (Arc::new(help), parameter, documentation)
                        })
                        .await,
                ))
            } else {
                answer.map(|_| None)
            };
            let _ = this.update(cx, |this, cx| {
                this.signature_request = None;
                this.signature_cancel = None;
                match model {
                    Some(Some((help, parameter, documentation))) => {
                        let showing = Showing {
                            ticket: ticket.clone(),
                            help,
                            parameter,
                            documentation,
                            label: Default::default(),
                        };
                        if this.accept_signature(ticket.clone(), Some(showing)) {
                            crate::measurement::record(|m| {
                                m.language_answer(
                                    crate::state::measurement::LanguageFeature::Signature,
                                    ticket,
                                    received,
                                )
                            });
                        }
                    }
                    Some(None) => {
                        this.accept_signature(ticket, None);
                    }
                    None => {}
                }
                cx.notify();
            });
        }));
    }
    pub(crate) fn render_signature(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let showing = self.signature.showing.as_ref()?;
        let doc = self.documents.active()?;
        let (buffer, selection) = self.visible_snapshot()?;
        let (_, area) = self.input.bounds.filter(|(id, _)| *id == doc.id)?;
        let byte = selection.selections[0].head;
        let offset = buffer.byte_to_utf16_offset(byte);
        let bounds = self.input_range_bounds(offset..offset, area, window, cx)?;
        let anchor = crate::state::tooltip::Rect {
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
        };
        let signature = &showing.help.signatures[showing.help.active_signature];
        let layout = &showing.label;
        let range = &layout.active;
        let s = &a.scales;
        let area = self.hover_editor_area()?;
        let room = [
            crate::state::anchored::Side::Above,
            crate::state::anchored::Side::Below,
        ]
        .map(|side| {
            crate::state::anchored::room(anchor, area, side, s.metric.anchored_gap, s.space.step_2)
        })
        .into_iter()
        .fold(0., f32::max);
        let mut label = div().flex().flex_wrap().flex_1().min_w(length(0.));
        // Keeping parameter boundaries as individual elements gives wrapping a semantic edge.
        for pair in layout.edges.windows(2) {
            let text = &signature.label[pair[0]..pair[1]];
            let active = !range.is_empty() && pair[0] >= range.start && pair[1] <= range.end;
            let mut font = a.font(true, &s.typography.code_sm, false);
            if active {
                font.weight = FontWeight::SEMIBOLD;
            }
            let run = TextRun {
                len: text.len(),
                font,
                color: color(if active {
                    a.theme.color.text_primary
                } else {
                    a.theme.color.text_secondary
                }),
                ..Default::default()
            };
            #[cfg(test)]
            LABEL_RUNS.with(|runs| runs.borrow_mut().push(run.clone()));
            label = label.child(div().child(StyledText::new(text.to_owned()).with_runs(vec![run])));
        }
        let mut header = div()
            .flex()
            .items_start()
            .gap(length(s.space.step_2))
            .child(label);
        if let Some(counter) = crate::state::signature::counter(&showing.help) {
            header = header.child(
                div()
                    .debug_selector(|| "signature-counter".into())
                    .flex_shrink_0()
                    .text_size(length(s.typography.ui_xs.size))
                    .text_color(color(a.theme.color.text_muted))
                    .font_features(crate::theme_adapter::tabular_figures())
                    .child(counter),
            );
        }
        let mut panel = div()
            .id("signature-help")
            .debug_selector(|| "signature-help".into())
            .w(length(s.metric.signature_max_width))
            .max_w_full()
            .max_h(length(s.metric.hovercard_max_height.min(room)))
            .overflow_y_scroll()
            .track_scroll(&self.signature_scroll)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .bg(color(a.theme.color.surface_raised))
            .text_color(color(a.theme.color.text_primary))
            .border(length(a.theme.shadow.popover.ring.width))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .rounded(length(s.radius.md))
            .shadow(crate::theme_adapter::shadow(a.theme.shadow.popover))
            .px(length(s.space.step_3))
            .py(length(s.space.step_2))
            .text_size(length(s.typography.code_sm.size))
            .line_height(length(s.typography.code_sm.line))
            .child(header);
        let mut index = 0;
        if !showing.parameter.blocks.is_empty() && !range.is_empty() {
            let mut font = a.font(true, &s.typography.code_sm, false);
            font.weight = FontWeight::SEMIBOLD;
            panel = panel.child(div().child(
                StyledText::new(signature.label[range.clone()].to_owned()).with_runs(vec![
                    TextRun {
                        len: range.len(),
                        font,
                        color: color(a.theme.color.text_primary),
                        ..Default::default()
                    },
                ]),
            ));
        }
        let mut parameter = div().debug_selector(|| "signature-parameter-docs".into());
        for block in &showing.parameter.blocks {
            parameter = parameter.child(self.signature_markdown_block(
                block,
                a,
                cx,
                &mut index,
                a.theme.color.text_primary,
            ));
        }
        panel = panel.child(parameter);
        if !showing.parameter.blocks.is_empty() && !showing.documentation.blocks.is_empty() {
            panel = panel.child(crate::hover::separator(a));
        }
        let mut documentation = div().debug_selector(|| "signature-docs".into());
        for block in &showing.documentation.blocks {
            documentation = documentation.child(self.signature_markdown_block(
                block,
                a,
                cx,
                &mut index,
                a.theme.color.text_secondary,
            ));
        }
        panel = panel.child(documentation);
        if showing.parameter.truncated || showing.documentation.truncated {
            panel = panel.child(div().text_color(color(a.theme.color.text_muted)).child("…"));
        }
        let panel = div().relative().max_w_full().child(panel).child(
            Scrollbar::vertical(&self.signature_scroll)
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
                                .width(length(s.metric.scrollbar_width - s.metric.scrollbar_inset))
                                .inset(length(s.metric.scrollbar_inset))
                                .radius(length(s.radius.full))
                                .bg(color(a.theme.color.scrollbar_thumb))
                        })
                }),
        );
        Some(
            crate::anchored::AnchoredLayer {
                anchor,
                area,
                prefer: crate::state::anchored::Side::Above,
                gap: s.metric.anchored_gap,
                margin: s.space.step_2,
                bounds: Rc::new(Cell::new(Default::default())),
                child: panel.into_any_element(),
            }
            .into_any_element(),
        )
    }
}

#[cfg(test)]
thread_local! { pub(crate) static LABEL_RUNS: std::cell::RefCell<Vec<TextRun>> = const { std::cell::RefCell::new(Vec::new()) }; }

impl Foundation {
    fn signature_markdown_block(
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
            Block::Paragraph(inlines) => {
                self.signature_markdown_inlines(inlines, a, cx, index, false, false, ink)
            }
            Block::Heading(level, inlines) => div()
                .mt(length(if *index == 0 {
                    s.space.step_0
                } else {
                    s.space.step_2
                }))
                .mb(length(s.space.step_1))
                .child(self.signature_markdown_inlines(
                    inlines,
                    a,
                    cx,
                    index,
                    true,
                    false,
                    if *level <= 2 {
                        c.text_primary
                    } else {
                        c.text_secondary
                    },
                ))
                .into_any_element(),
            Block::Code { text, spans, .. } => {
                let id = *index;
                *index += 1;
                let mut code = div()
                    .id(("signature-code", id))
                    .debug_selector(move || format!("signature-code-{id}"))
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
                        item = item.child(self.signature_markdown_block(block, a, cx, index, ink));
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
                    quote = quote.child(self.signature_markdown_block(
                        block,
                        a,
                        cx,
                        index,
                        c.text_secondary,
                    ));
                }
                quote.into_any_element()
            }
            Block::Rule => crate::hover::separator(a).into_any_element(),
        }
    }

    fn signature_markdown_inlines(
        &self,
        inlines: &[Inline],
        a: &ThemeAdapter,
        cx: &Context<Self>,
        index: &mut usize,
        strong: bool,
        italic: bool,
        ink: crate::state::theme::Color,
    ) -> AnyElement {
        let mut row = div().flex().flex_wrap().items_baseline().min_w(length(0.));
        for inline in inlines {
            let id = *index;
            *index += 1;
            match inline {
                Inline::Strong(children) => {
                    row = row.child(
                        self.signature_markdown_inlines(children, a, cx, index, true, italic, ink),
                    )
                }
                Inline::Emphasis(children) => {
                    row = row.child(
                        self.signature_markdown_inlines(children, a, cx, index, strong, true, ink),
                    )
                }
                Inline::Link { text, url } => {
                    let target = format!("signature-link-{id}");
                    let url_click = url.clone();
                    let label = self.signature_markdown_inlines(
                        text,
                        a,
                        cx,
                        index,
                        strong,
                        italic,
                        a.theme.color.hover_link,
                    );
                    let link = div()
                        .id(target.clone())
                        .debug_selector({
                            let target = target.clone();
                            move || target.clone()
                        })
                        .cursor_pointer()
                        .border_b(length(a.scales.border.hairline))
                        .border_color(color(a.theme.color.hover_link))
                        .on_click(move |_, _, cx| crate::hover::open_link(&url_click, cx))
                        .on_hover(cx.listener({
                            let target = target.clone();
                            move |this, hovered, _, cx| {
                                this.hover_tooltip(if *hovered { Some(&target) } else { None }, cx);
                            }
                        }))
                        .child(label);
                    row = row.child(self.tooltips.anchor(
                        &target,
                        Content::Text(url.clone()),
                        link,
                        a,
                    ));
                }
                Inline::Break => {
                    row = row.child(div().w_full().h(length(a.scales.typography.ui_sm.line)))
                }
                Inline::Text(text) | Inline::Code(text) => {
                    let code = matches!(inline, Inline::Code(_));
                    let style = if code {
                        &a.scales.typography.code_sm
                    } else if strong {
                        &a.scales.typography.ui_sm_strong
                    } else {
                        &a.scales.typography.ui_sm
                    };
                    let run = TextRun {
                        len: text.len(),
                        font: a.font(code, style, italic),
                        color: color(ink),
                        ..Default::default()
                    };

                    for word in crate::state::markdown::flow_words(text) {
                        let run = TextRun {
                            len: word.len(),
                            ..run.clone()
                        };
                        row = row.child(
                            div()
                                .min_w(length(0.))
                                .max_w_full()
                                .text_size(length(style.size))
                                .line_height(length(style.line))
                                .child(StyledText::new(word).with_runs(vec![run])),
                        );
                    }
                }
            }
        }
        row.into_any_element()
    }
}

impl Foundation {
    pub fn arrange_signature_scene(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.name() == "backends.ts")
        else {
            return false;
        };
        let Some(byte) = doc
            .buffer
            .as_ref()
            .and_then(|buffer| buffer.to_string().rfind("loadSession(backend, id"))
        else {
            return false;
        };
        self.select_at(byte + "loadSession(backend, id".len(), false, false, cx);
        self.signature_help(cx)
    }

    pub fn arrange_signature_scene_ready(&self) -> bool {
        self.signature.showing.as_ref().is_some_and(|showing| {
            self.signature_current()
                .is_some_and(|current| self.signature.slot.accepts(&showing.ticket, &current))
                && !showing.label.active.is_empty()
                && showing.help.signatures.len() > 1
        })
    }
}
