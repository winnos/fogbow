use crate::{
    actions,
    anchored::AnchoredLayer,
    foundation::Foundation,
    hover::hover_answer,
    state::{
        actions::{ActionContext, ActionId},
        anchored::{Side, room},
        hover::WordKey,
        lsp::{Command, Query},
        markdown::{self, Block},
        requests::Ticket,
        type_info::{Card, Content, first_code_block, without_alias_import},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};
use gpui::{
    AnyElement, Context, Div, IntoElement, KeyDownEvent, Stateful, StyledText, Task, TextRun,
    Window, div, prelude::*,
};

pub(crate) struct Pending {
    pub(crate) key: WordKey,
    pub(crate) ticket: Ticket,
    _task: Task<()>,
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(ActionId::TypeInfo.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::TypeInfo, _, cx| {
            this.show_type_info(cx);
        }))
    })
}

impl Foundation {
    pub(crate) fn show_type_info(&mut self, cx: &mut Context<Self>) -> bool {
        if !ActionId::TypeInfo
            .spec()
            .enabled(&self.action_context(), true)
        {
            return false;
        }
        self.flush_pending_command(cx);
        self.sync_language_server(cx);
        let doc = self.documents.active().unwrap();
        let range = doc.selections.selections[0].range();
        let anchor = range.start;
        let probe = match doc.syntax.tree(doc.version) {
            Some(tree) => tempest_syntax::probe::type_probe(tree, range.clone()),
            None => Some(anchor),
        };
        let key = WordKey {
            document: doc.id,
            version: doc.version,
            range,
            selections: doc.selections.clone(),
        };

        self.clear_type_info();
        self.diagnostic_hover.hide();
        self.stop_hover_documentation();
        self.close_signature();
        self.tooltips.hide_on_input();
        cx.notify();

        let Some(byte) = probe else {
            self.type_info.card = Some(Card {
                key,
                anchor,
                content: Content::Empty,
            });
            return true;
        };
        let (Some(current), Some(session), Some(document_key)) = (
            self.hover_current(&key),
            &self.lsp_session,
            self.lsp_attached.get(&key.document),
        ) else {
            return false;
        };
        let ticket = self.type_info.slot.begin(&current);
        let (reply, incoming) = tokio::sync::oneshot::channel();
        session.send(Command::Request {
            key: Some(document_key.clone()),
            version: key.version,
            generation: ticket.generation,
            query: Query::Hover { byte },
            reply,
        });

        let (request_key, request_ticket) = (key.clone(), ticket.clone());
        let markdown = markdown::Caller::current();
        let task = cx.spawn(async move |this, cx| {
            let content = if let Some(answer) = hover_answer(incoming.await, true) {
                cx.background_executor()
                    .spawn(async move {
                        let mut model = markdown.hover(answer.contents).await;
                        markdown::color_code_blocks(&mut model);
                        first_code_block(&model)
                            .map(without_alias_import)
                            .map_or(Content::Empty, Content::Type)
                    })
                    .await
            } else {
                Content::Empty
            };
            let _ = this.update(cx, |this, cx| {
                this.accept_type_info(
                    Card {
                        key,
                        anchor,
                        content,
                    },
                    &ticket,
                    cx,
                );
            });
        });
        self.type_info_request = Some(Pending {
            key: request_key,
            ticket: request_ticket,
            _task: task,
        });
        true
    }

    pub(crate) fn accept_type_info(
        &mut self,
        card: Card,
        ticket: &Ticket,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.type_info_accepts(&card.key, ticket) {
            return false;
        }
        self.type_info_request = None;
        self.type_info.card = Some(card);
        cx.notify();
        true
    }

    fn type_info_accepts(&self, key: &WordKey, ticket: &Ticket) -> bool {
        self.hover_current(key)
            .is_some_and(|current| self.type_info.slot.accepts(ticket, &current))
    }

    fn clear_type_info(&mut self) {
        self.type_info_request = None;
        self.type_info.slot.cancel();
        self.type_info.card = None;
    }

    pub(crate) fn sync_type_info(&mut self, cx: &mut Context<Self>) {
        if self.type_info.card.as_ref().is_some_and(|card| {
            self.hover_current(&card.key).is_none() || !self.language_server_ready()
        }) || self
            .type_info_request
            .as_ref()
            .is_some_and(|pending| !self.type_info_accepts(&pending.key, &pending.ticket))
        {
            self.clear_type_info();
            cx.notify();
        }
    }

    pub(crate) fn type_info_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if event.keystroke.key != "escape"
            || !self.editor_focused()
            || self.composition().is_some()
            || (self.type_info.card.is_none() && self.type_info_request.is_none())
        {
            return false;
        }
        // A pending request has nothing on screen, so Escape still reaches the editor.
        let shown = self.type_info.card.is_some();
        self.clear_type_info();
        cx.notify();
        shown
    }

    pub(crate) fn render_type_info(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnchoredLayer> {
        let card = self.type_info.card.as_ref()?;
        let (anchor, area) = self.caret_anchor_rect(card.anchor, window, cx)?;
        let s = &a.scales;
        let c = &a.theme.color;
        let gap = s.metric.anchored_gap;
        let margin = s.space.step_2;
        let max_width = s
            .metric
            .hovercard_max_width
            .min((area.width - margin * 2.).max(0.));
        let max_height = s.metric.hovercard_max_height.min(
            room(anchor, area, Side::Above, gap, margin).max(room(
                anchor,
                area,
                Side::Below,
                gap,
                margin,
            )),
        );
        let border = a.theme.shadow.popover.ring.width;
        let (content, content_width) = match &card.content {
            Content::Type(Block::Code { text, spans, .. }) => type_lines(text, spans, a, window),
            _ => {
                let font = a.font(false, &s.typography.ui_md, false);
                let label = "No type information";
                let width = text_width(label, &font, s.typography.ui_md.size, a, window);
                (
                    div()
                        .debug_selector(|| "type-info-empty".into())
                        .text_color(color(c.text_secondary))
                        .child(label)
                        .into_any_element(),
                    width,
                )
            }
        };
        let width = max_width.min(content_width.ceil() + (s.space.step_3 + border) * 2.);
        let panel = div()
            .id("type-info")
            .debug_selector(|| "type-info".into())
            .occlude()
            .w(length(width))
            .max_h(length(max_height))
            .overflow_y_scroll()
            .bg(color(c.surface_raised))
            .rounded(length(s.radius.md))
            .border(length(border))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .shadow(shadow(a.theme.shadow.popover))
            .py(length(s.space.step_2))
            .px(length(s.space.step_3))
            .font_family(a.ui_family())
            .text_size(length(s.typography.ui_md.size))
            .line_height(length(s.typography.ui_md.line))
            .text_color(color(c.text_primary))
            .child(content);
        Some(AnchoredLayer {
            anchor,
            area,
            prefer: Side::Below,
            gap,
            margin,
            bounds: Default::default(),
            child: panel.into_any_element(),
        })
    }
}

/// The type's lines, syntax coloured and set straight into the card, with the
/// width of the widest one.
fn type_lines(
    text: &str,
    spans: &[(std::ops::Range<usize>, tempest_syntax::Token)],
    a: &ThemeAdapter,
    window: &Window,
) -> (AnyElement, f32) {
    let s = &a.scales;
    let c = &a.theme.color;
    let code = &s.typography.code_sm;
    let font = a.font(true, code, false);
    let mut lines = div()
        .debug_selector(|| "type-info-code-0".into())
        .flex()
        .flex_col()
        .min_w(length(0.))
        .text_size(length(code.size))
        .line_height(length(code.line));
    let mut widest: f32 = 0.;
    let mut offset = 0;
    for line in text.trim_end_matches('\n').split('\n') {
        let end = offset + line.len();
        let mut runs = Vec::new();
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
        if !line.is_empty() {
            widest = widest.max(f32::from(
                window
                    .text_system()
                    .shape_line(line.to_owned().into(), length(code.size), &runs, None)
                    .width,
            ));
        }
        lines = lines.child(
            div()
                .min_h(length(code.line))
                .min_w(length(0.))
                .child(StyledText::new(line.to_owned()).with_runs(runs)),
        );
        offset = end + 1;
    }
    (lines.into_any_element(), widest)
}

fn text_width(text: &str, font: &gpui::Font, size: f32, a: &ThemeAdapter, window: &Window) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color: color(a.theme.color.text_primary),
        ..Default::default()
    };
    f32::from(
        window
            .text_system()
            .shape_line(text.to_owned().into(), length(size), &[run], None)
            .width,
    )
}
