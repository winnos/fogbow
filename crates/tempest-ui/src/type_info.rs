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
        markdown,
        requests::Ticket,
        type_info::{Card, Content, first_code_block},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};
use gpui::{Context, Div, IntoElement, KeyDownEvent, Stateful, Task, Window, div, prelude::*};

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
                        first_code_block(&model).map_or(Content::Empty, Content::Type)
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
        let content = match &card.content {
            Content::Type(block) => {
                self.signature_markdown_block(block, a, cx, &mut 0, c.text_primary, "type-info")
            }
            Content::Empty => div()
                .debug_selector(|| "type-info-empty".into())
                .text_color(color(c.text_secondary))
                .child("No type information")
                .into_any_element(),
        };
        let panel = div()
            .id("type-info")
            .debug_selector(|| "type-info".into())
            .occlude()
            .max_w(length(max_width))
            .max_h(length(max_height))
            .overflow_y_scroll()
            .bg(color(c.surface_raised))
            .rounded(length(s.radius.md))
            .border(length(a.theme.shadow.popover.ring.width))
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
