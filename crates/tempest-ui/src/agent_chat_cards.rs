//! Compact tool rows. Live command details and edit previews stay in memory.

use std::{borrow::Cow, fmt::Write as _};

use gpui::{prelude::*, *};
use tempest_agent::event::{Decision, ToolKind, ToolStatus, ToolSubject};
use tempest_diff::{LineKind, diff_lines};

use crate::{
    foundation::Foundation,
    state::{
        agent_chat::transcript::{CardStatus, Content, Item, RequestStatus},
        label::single_line,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) enum Preview {
    Loading { _task: Task<()> },
    Ready(SharedString),
}

pub(crate) fn heading(item: &Item) -> Cow<'_, str> {
    let Content::Card { title, .. } = &item.content else {
        return "".into();
    };
    match &item.subject {
        Some(ToolSubject::Path(path)) => path.to_string_lossy(),
        Some(ToolSubject::Command(command)) => Cow::Borrowed(command),
        None => Cow::Borrowed(title),
    }
}

fn badge(status: CardStatus, a: &ThemeAdapter) -> (&'static str, &'static str, Hsla) {
    let c = &a.theme.color;
    match status {
        CardStatus::Tool(ToolStatus::Pending | ToolStatus::InProgress)
        | CardStatus::Request(RequestStatus::Pending) => {
            ("pending", "icons/circle.svg", color(c.status_busy))
        }
        CardStatus::Tool(ToolStatus::Failed) => {
            ("failed", "icons/circle-x.svg", color(c.diag_error))
        }
        CardStatus::Request(RequestStatus::Accepted) => {
            ("allowed", "icons/circle-check.svg", color(c.status_ready))
        }
        CardStatus::Request(RequestStatus::Rejected) => {
            ("rejected", "icons/circle-x.svg", color(c.diag_error))
        }
        CardStatus::Request(RequestStatus::Cancelled) => {
            ("cancelled", "icons/x.svg", color(c.text_muted))
        }
        _ => ("done", "icons/circle-check.svg", color(c.status_ready)),
    }
}

pub(crate) fn decision_button(
    action: &'static str,
    label: &'static str,
    row: usize,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    div()
        .id((action, row))
        .debug_selector(move || format!("agent-chat-{action}-{row}"))
        .px(length(a.scales.space.step_2))
        .py(length(a.scales.space.step_1))
        .rounded(length(a.scales.radius.sm))
        .bg(color(a.theme.color.surface_chrome))
        .hover(|style| style.bg(color(a.theme.color.fill_hover)))
        .cursor_pointer()
        .child(label)
}

impl Foundation {
    pub(crate) fn agent_chat_card(
        &self,
        item: &Item,
        row: usize,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let Content::Card {
            kind,
            status,
            diff,
            title,
        } = &item.content
        else {
            unreachable!("only tool cards enter the card painter");
        };
        let label = match kind {
            ToolKind::Read => "Read",
            ToolKind::Edit => "Edit",
            ToolKind::Run => "Run",
            ToolKind::Other => "Tool",
        };
        let active = &self.agent_chat.active;
        let tool_request = *kind != ToolKind::Edit && matches!(status, CardStatus::Request(_));
        let expanded = tool_request || active.conversation.expanded.contains(&row);
        let expandable = !tool_request
            && (*status == CardStatus::Applied || item.detail.is_some() || diff.is_some());
        let (state, icon, tint) = badge(*status, a);
        let name = single_line(&heading(item));
        let chat_id = active.id.clone();
        let header_chat = chat_id.clone();
        let mut header = div()
            .id(("agent-chat-card", row))
            .debug_selector(move || format!("agent-chat-card-{row}"))
            .flex()
            .items_center()
            .gap(length(a.scales.space.step_2))
            .px(length(a.scales.space.step_2))
            .py(length(a.scales.space.step_1))
            .child(
                div()
                    .debug_selector(move || format!("agent-chat-card-{state}-{row}"))
                    .child(
                        svg()
                            .path(icon)
                            .size(length(a.scales.metric.icon_sm))
                            .text_color(tint),
                    ),
            )
            .when(name != label, |header| {
                header.child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(a.theme.color.text_muted))
                        .child(label),
                )
            })
            .child(div().min_w(Pixels::ZERO).flex_1().truncate().child(name));
        if let CardStatus::Request(outcome) = status {
            let text = match outcome {
                RequestStatus::Pending => "Pending",
                RequestStatus::Accepted => "Allowed",
                RequestStatus::Rejected => "Rejected",
                RequestStatus::Cancelled => "Cancelled",
            };
            header = header.child(div().flex_shrink_0().text_color(tint).child(text));
        }
        if expandable {
            header = header
                .cursor_pointer()
                .hover(|style| style.bg(color(a.theme.color.fill_hover)))
                .on_click(cx.listener(move |view, _, _, cx| {
                    if view.agent_chat.active.id == header_chat {
                        view.toggle_agent_chat_card(row, cx);
                    }
                }))
                .child(
                    svg()
                        .path(if expanded {
                            "icons/chevron-down.svg"
                        } else {
                            "icons/chevron-right.svg"
                        })
                        .size(length(a.scales.metric.icon_sm))
                        .text_color(color(a.theme.color.text_muted)),
                );
        }
        div()
            .flex()
            .flex_col()
            .rounded(length(a.scales.radius.sm))
            .bg(color(a.theme.color.surface_chrome))
            .child(header)
            .when(expanded, |card| {
                let preview = match active.conversation.previews.get(&row) {
                    Some(Preview::Loading { .. }) => Some(SharedString::from("Preparing diff…")),
                    Some(Preview::Ready(text)) => Some(text.clone()),
                    None => None,
                };
                let detail = item.detail.as_deref().map(str::to_owned);
                card.child(
                    div()
                        .id(("agent-chat-card-detail", row))
                        .debug_selector(move || format!("agent-chat-card-detail-{row}"))
                        .flex()
                        .flex_col()
                        .gap(length(a.scales.space.step_1))
                        .max_h(length(a.scales.metric.dock_height_default))
                        .overflow_y_scroll()
                        .px(length(a.scales.space.step_2))
                        .py(length(a.scales.space.step_1))
                        .when(*status == CardStatus::Applied, |details| {
                            details.child(title.clone())
                        })
                        .children(detail)
                        .children(preview.map(|text| {
                            div()
                                .debug_selector(move || format!("agent-chat-card-diff-{row}"))
                                .font(a.font(true, &a.scales.typography.code_sm, false))
                                .child(text)
                        }))
                        .children(diff.as_ref().map(|summary| {
                            format!(
                                "{} (+{} −{})",
                                summary.path.display(),
                                summary.added,
                                summary.removed
                            )
                        })),
                )
            })
            .when(
                tool_request
                    && !active.stopping
                    && *status == CardStatus::Request(RequestStatus::Pending),
                |card| {
                    let reject_chat = chat_id.clone();
                    card.child(
                        div()
                            .flex()
                            .gap(length(a.scales.space.step_1))
                            .px(length(a.scales.space.step_2))
                            .py(length(a.scales.space.step_1))
                            .child(
                                decision_button("allow", "Allow", row, a).on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.decide_agent_chat_request(
                                            &chat_id,
                                            row,
                                            Decision::Allow,
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .child(decision_button("reject", "Reject", row, a).on_click(
                                cx.listener(move |view, _, _, cx| {
                                    view.decide_agent_chat_request(
                                        &reject_chat,
                                        row,
                                        Decision::Deny {
                                            message: "User rejected this request.".into(),
                                        },
                                        cx,
                                    );
                                }),
                            )),
                    )
                },
            )
    }

    fn toggle_agent_chat_card(&mut self, row: usize, cx: &mut Context<Self>) {
        let chat = &mut self.agent_chat.active;
        let conversation = &mut chat.conversation;
        let Some(index) = row.checked_sub(conversation.session.dropped()) else {
            return;
        };
        let Some(item) = conversation.session.items().get(index) else {
            return;
        };
        if conversation.expanded.remove(&row) {
            conversation.previews.remove(&row);
        } else {
            conversation.expanded.insert(row);
            if let Content::Card {
                status: CardStatus::Applied,
                ..
            } = item.content
                && let Some(edit) = item.edit.clone()
            {
                let id = chat.id.clone();
                let preview = cx.background_spawn(async move {
                    let mut text = format!("{}\n", edit.path.display());
                    for hunk in diff_lines(
                        edit.old_text.as_deref().unwrap_or_default().as_bytes(),
                        edit.new_text.as_bytes(),
                    ) {
                        let _ = writeln!(
                            text,
                            "@@ -{},{} +{},{} @@",
                            hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines
                        );
                        for line in hunk.lines {
                            let prefix = match line.kind {
                                LineKind::Context => ' ',
                                LineKind::Added => '+',
                                LineKind::Removed => '-',
                            };
                            text.push(prefix);
                            text.push_str(&String::from_utf8_lossy(&line.content));
                            if line.no_newline {
                                text.push('\n');
                            }
                        }
                    }
                    SharedString::from(text)
                });
                let task = cx.spawn(async move |view, cx| {
                    let text = preview.await;
                    let _ = view.update(cx, |view, cx| {
                        let Some(chat) = view.agent_chat.chat_mut(&id) else {
                            return;
                        };
                        let conversation = &mut chat.conversation;
                        if let Some(slot) = conversation.previews.get_mut(&row) {
                            *slot = Preview::Ready(text);
                            let index = row - conversation.session.dropped();
                            conversation.rows.remeasure_items(index..index + 1);
                            cx.notify();
                        }
                    });
                });
                conversation
                    .previews
                    .insert(row, Preview::Loading { _task: task });
            }
        }
        conversation.rows.remeasure_items(index..index + 1);
        cx.notify();
    }
}
