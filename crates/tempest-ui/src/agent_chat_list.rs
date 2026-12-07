//! A variable-height transcript whose model can advance without a painted list.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{prelude::*, *};
use tempest_agent::{event::AgentEvent, preset::AgentId};

use crate::{
    agent_chat_cards::Preview,
    foundation::Foundation,
    markdown_view,
    state::{
        agent_chat::{
            segments,
            transcript::{Change, Content, Footer, Session},
        },
        markdown::Document,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) struct Conversation {
    pub(crate) session: Session,
    pub(crate) rows: ListState,
    documents: BTreeMap<usize, Document>,
    pending: BTreeSet<usize>,
    parse: Option<Task<()>>,
    pub(crate) expanded: BTreeSet<usize>,
    pub(crate) previews: BTreeMap<usize, Preview>,
}

impl Conversation {
    pub(crate) fn new(agent: AgentId) -> Self {
        Self::from_session(Session::new(agent))
    }

    pub(crate) fn from_session(session: Session) -> Self {
        let rows = ListState::new(session.items().len(), ListAlignment::Bottom, Pixels::ZERO);
        rows.set_follow_mode(FollowMode::Tail);
        let mut conversation = Self {
            session,
            rows,
            documents: BTreeMap::new(),
            pending: BTreeSet::new(),
            parse: None,
            expanded: BTreeSet::new(),
            previews: BTreeMap::new(),
        };
        for row in 0..conversation.session.items().len() {
            conversation.queue_parse(row);
        }
        conversation
    }

    pub(crate) fn begin_turn(&mut self, text: String, chips: Vec<String>) -> bool {
        let Some(change) = self.session.begin_turn(text, chips) else {
            return false;
        };
        self.sync_list(change);
        true
    }

    pub(crate) fn apply(&mut self, events: impl IntoIterator<Item = AgentEvent>) {
        let mut text = String::new();
        for event in events {
            match event {
                AgentEvent::TextDelta(delta) => text.push_str(&delta),
                other => {
                    self.flush_text(&mut text);
                    let change = self.session.apply(other);
                    self.sync_list(change);
                }
            }
        }
        self.flush_text(&mut text);
    }

    fn flush_text(&mut self, text: &mut String) {
        if !text.is_empty() {
            let change = self
                .session
                .apply(AgentEvent::TextDelta(std::mem::take(text)));
            self.sync_list(change);
        }
    }

    pub(crate) fn sync_list(&mut self, change: Change) {
        let dropped = self.session.dropped();
        if change.dropped > 0 {
            self.rows.splice(0..change.dropped, 0);
            self.expanded.retain(|&row| row >= dropped);
            self.previews.retain(|&row, _| row >= dropped);
            while self
                .documents
                .first_key_value()
                .is_some_and(|(&row, _)| row < dropped)
            {
                self.documents.pop_first();
            }
            while self.pending.first().is_some_and(|&row| row < dropped) {
                self.pending.pop_first();
            }
        }
        if !change.appended.is_empty() {
            self.rows.splice(
                change.appended.start..change.appended.start,
                change.appended.len(),
            );
        }
        for index in change.updated {
            self.queue_parse(index);
            if !self.documents.contains_key(&(dropped + index)) {
                self.rows.remeasure_items(index..index + 1);
            }
        }
        for index in change.appended {
            self.queue_parse(index);
        }
    }

    fn queue_parse(&mut self, index: usize) {
        let row = self.session.dropped() + index;
        if matches!(
            self.session.items()[index].content,
            Content::Markdown { plain: false, .. }
        ) {
            self.pending.insert(row);
        } else {
            self.pending.remove(&row);
            self.documents.remove(&row);
        }
    }

    fn next_parse(&mut self) -> Option<(usize, String)> {
        if self.parse.is_some() {
            return None;
        }
        let row = self.pending.pop_first()?;
        let index = row - self.session.dropped();
        match &self.session.items()[index].content {
            Content::Markdown { text, .. } => Some((row, text.clone())),
            _ => unreachable!("only Markdown rows enter the parse queue"),
        }
    }

    fn adopt(&mut self, row: usize, document: Document) -> bool {
        let Some(index) = row.checked_sub(self.session.dropped()) else {
            return false;
        };
        if !matches!(
            self.session.items().get(index).map(|item| &item.content),
            Some(Content::Markdown { plain: false, .. })
        ) {
            return false;
        }
        // A newer delta keeps this row queued. Showing a completed parse while
        // it waits lets the tail keep streaming even when parsing spans frames.
        self.documents.insert(row, document);
        self.rows.remeasure_items(index..index + 1);
        true
    }

    pub(crate) fn settled(&self) -> bool {
        self.parse.is_none() && self.pending.is_empty()
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static ROW_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Foundation {
    pub(crate) fn start_next_agent_parse(&mut self, window: &Window, cx: &mut Context<Self>) {
        let conversation = &mut self.agent_chat.active.conversation;
        let Some((row, text)) = conversation.next_parse() else {
            return;
        };
        let owner = self.agent_chat.active.parse_owner;
        let id = self.agent_chat.active.id.clone();
        let parse = cx
            .background_executor()
            .spawn(async move { segments::parse_tail_for(owner, text).await });
        conversation.parse = Some(cx.spawn_in(window, async move |view, cx| {
            let document = parse.await;
            let _ = cx.update(|window, app| {
                let _ = view.update(app, |view, cx| {
                    let Some(chat) = view.agent_chat.chat_mut(&id) else {
                        return;
                    };
                    let conversation = &mut chat.conversation;
                    conversation.parse = None;
                    if let Some(document) = document
                        && conversation.adopt(row, document)
                    {
                        view.request_agent_chat_frame(window, cx);
                    }
                    view.start_next_agent_parse(window, cx);
                });
            });
        }));
    }

    pub(crate) fn agent_chat_list(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let conversation = &self.agent_chat.active.conversation;
        let rows = conversation.rows.clone();
        let perf_paint = crate::measurement::agent_chat_perf_active().then(|| {
            use crate::state::markdown::{Block, INPUT_LIMIT};
            let coloured_tail = conversation.session.open_tail().is_some_and(|tail| {
                let row = conversation.session.dropped() + tail;
                conversation.documents.get(&row).is_some_and(|document| {
                    document.blocks.iter().any(|block| {
                        matches!(block, Block::Code { text, spans, .. }
                            if text.len() >= INPUT_LIMIT - 1_500 && !spans.is_empty())
                    })
                })
            });
            let rows = rows.clone();
            canvas(
                |_, _, _| (),
                move |_, _, _, _| {
                    crate::measurement::agent_chat_perf_painted(
                        rows.item_count(),
                        rows.is_following_tail(),
                        coloured_tail,
                    );
                },
            )
            .absolute()
            .size_full()
        });
        div()
            .debug_selector(|| "agent-chat-list".into())
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(a.scales.space.step_0))
            .child(
                list(
                    rows,
                    cx.processor(|view, row, _, cx| {
                        view.agent_chat_row(row, cx.global::<ThemeAdapter>(), cx)
                    }),
                )
                .flex_1()
                .w_full()
                .min_h(length(a.scales.space.step_0)),
            )
            .children(perf_paint)
            .into_any_element()
    }

    fn agent_chat_row(&self, index: usize, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        #[cfg(test)]
        ROW_BUILDS.set(ROW_BUILDS.get() + 1);
        let conversation = &self.agent_chat.active.conversation;
        let row = conversation.session.dropped() + index;
        let item = &conversation.session.items()[index];
        let row_view = div()
            .id(("agent-chat-row", row))
            .debug_selector(move || format!("agent-chat-row-{row}"))
            .flex()
            .flex_col()
            .w_full()
            .gap(length(a.scales.space.step_1_5))
            .px(length(a.scales.space.step_3))
            .py(length(a.scales.space.step_2))
            .text_color(color(a.theme.color.text_primary));
        match &item.content {
            Content::User { text, chips } => row_view
                .bg(color(a.theme.color.surface_chrome))
                .child(text.clone())
                .when(!chips.is_empty(), |view| {
                    view.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(length(a.scales.space.step_1))
                            .children(chips.iter().cloned().enumerate().map(|(index, label)| {
                                crate::agent_chat_composer::attachment_chip(label, a)
                                    .debug_selector(move || {
                                        format!("agent-chat-chip-{row}-{index}")
                                    })
                            })),
                    )
                }),
            Content::Markdown { text, .. } => {
                if let Some(document) = conversation.documents.get(&row) {
                    let link_prefix = format!("agent-chat-link-{row}");
                    row_view.children(markdown_view::document(
                        document,
                        &self.tooltips,
                        a,
                        markdown_view::Style {
                            link_prefix: &link_prefix,
                            code_prefix: "agent-chat-code",
                            ellipsis_selector: "agent-chat-ellipsis",
                            code_control: Some(&|id, text| {
                                let code = SharedString::from(text.to_owned());
                                crate::agent_chat::copy_button("agent-chat-copy-code", a)
                                    .debug_selector(move || {
                                        format!("agent-chat-copy-code-{row}-{id}")
                                    })
                                    .on_click(move |_, _, cx| {
                                        crate::clipboard_history::write(
                                            ClipboardItem::new_string(code.to_string()),
                                            cx,
                                        );
                                    })
                            }),
                        },
                    ))
                } else {
                    row_view.child(text.clone())
                }
            }
            Content::Card { .. } => row_view.child(self.agent_chat_card(item, row, a, cx)),
            Content::Footer { kind } => {
                use tempest_agent::{claude::wire::SIGN_IN_HINT, preset::AgentId};
                let label = match kind {
                    Footer::Stopped => "Stopped",
                    Footer::StoppedRestarted => "Stopped (agent restarted)",
                    Footer::Error => "The agent reported an error.",
                    Footer::Exited => "Agent exited.",
                    Footer::ResumeFailed => "Could not resume the session.",
                    Footer::WriteWarning => "Edit saved. The directory could not be synced.",
                    Footer::AuthRequired => {
                        "Sign in with the agent's own CLI, then start a new session."
                    }
                };
                let detail = item.detail.as_deref();
                let show_hint = conversation.session.agent == AgentId::Claude
                    && matches!(kind, Footer::Error | Footer::Exited | Footer::ResumeFailed)
                    && detail.is_none_or(|detail| !detail.contains(SIGN_IN_HINT));
                row_view
                    .text_color(color(a.theme.color.text_muted))
                    .child(
                        div()
                            .debug_selector(move || format!("agent-chat-footer-{row}"))
                            .child(label),
                    )
                    .children(detail.map(str::to_owned))
                    .when(show_hint, |view| view.child(SIGN_IN_HINT))
            }
        }
        .into_any_element()
    }
}
