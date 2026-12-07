//! Compact tool rows. Live command details and edit previews stay in memory.

use std::{borrow::Cow, sync::Arc};

use gpui::{prelude::*, *};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use tempest_agent::event::{Decision, ToolKind, ToolStatus, ToolSubject};

use crate::{
    dialog::action_button,
    diff_view::{RowStyle, diff_scrollbar},
    foundation::Foundation,
    state::{
        agent_chat::transcript::{CardStatus, Content, Item, RequestStatus},
        git_view::{DiffMode, DiffRows},
        label::single_line,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) const DIRTY_EDIT: &str = "Save or revert the file first";

pub(crate) enum Preview {
    Loading { _task: Task<()> },
    Ready(Vec<ReadyDiff>),
}

pub(crate) struct ReadyDiff {
    result: Result<Arc<DiffRows>, String>,
    scroll: ScrollHandle,
}

impl Preview {
    pub(crate) fn result(&self, index: usize) -> Option<&Result<Arc<DiffRows>, String>> {
        self.diff(index).map(|diff| &diff.result)
    }

    fn diff(&self, index: usize) -> Option<&ReadyDiff> {
        match self {
            Self::Loading { .. } => None,
            Self::Ready(diffs) => diffs.get(index),
        }
    }
}

pub(crate) fn heading(item: &Item) -> Cow<'_, str> {
    let Content::Card { title, .. } = &item.content else {
        return "".into();
    };
    if let Some(edit) = &item.edit {
        return edit.path.to_string_lossy();
    }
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
    label: impl IntoElement,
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

fn edit_button(
    action: &'static str,
    label: impl IntoElement,
    row: usize,
    enabled: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let primary = action == "accept";
    let colors = &a.theme.color;
    action_button((action, row), primary && enabled, a)
        .flex_shrink_0()
        .when(enabled, |button| {
            button
                .debug_selector(move || format!("agent-chat-{action}-{row}"))
                .cursor_pointer()
                .hover(|style| {
                    style.bg(color(if primary {
                        colors.accent_hover
                    } else {
                        colors.fill_hover
                    }))
                })
        })
        .when(!enabled, |button| {
            button.text_color(color(colors.text_disabled))
        })
        .child(label)
}

fn inline_preview(preview: &Preview, row: usize, index: usize, a: &ThemeAdapter, cx: &App) -> Div {
    let body = div().debug_selector(move || {
        if index == 0 {
            format!("agent-chat-card-diff-{row}")
        } else {
            format!("agent-chat-card-diff-{row}-{index}")
        }
    });
    let Some(diff) = preview.diff(index) else {
        return body.child("Preparing diff…");
    };
    let data = match &diff.result {
        Err(reason) => return body.child(reason.clone()),
        Ok(data) => data,
    };
    let layout = data.layout(DiffMode::Unified);
    let Some(&first) = layout.changes.first() else {
        return body.child("No text changes");
    };
    const INLINE_LINES: usize = 48;
    let start = first.saturating_sub(3);
    let end = (start + INLINE_LINES).min(layout.rows.len());
    let style = RowStyle::new(data.line_count(), a, cx);
    let lines = div()
        .w_full()
        .min_w(style.preview_width(data.columns).ceil())
        .children((start..end).map(|index| {
            let line = layout.rows[index];
            let text = match (line.right, line.left) {
                (Some(right), _) => data.right.line(right),
                (None, Some(left)) => data.left.line(left),
                _ => "",
            };
            style.preview_row(index, line, text, None)
        }));
    let viewport = div()
        .relative()
        .child(
            div()
                .id(("agent-chat-inline-diff", index))
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&diff.scroll)
                .pb(length(a.scales.metric.scrollbar_width))
                .child(lines),
        )
        .child(diff_scrollbar(
            Scrollbar::horizontal(&diff.scroll).mode(ScrollbarMode::Always),
            a,
        ));
    body.min_w(Pixels::ZERO)
        .font_family(a.code_family())
        .text_size(length(a.scales.typography.code_md.size))
        .line_height(length(a.scales.typography.code_md.line))
        .child(viewport)
        .when(
            layout.changes.last().is_some_and(|&last| last >= end)
                || layout
                    .rows
                    .get(end)
                    .is_some_and(|row| row.kind != crate::state::diff_view::RowKind::Context),
            |el| el.child("More changes in this file"),
        )
}

pub(crate) fn request_outcome(outcome: RequestStatus, edit: bool) -> &'static str {
    match outcome {
        RequestStatus::Pending => "Pending",
        RequestStatus::Accepted if edit => "Accepted",
        RequestStatus::Accepted => "Allowed",
        RequestStatus::Rejected => "Rejected",
        RequestStatus::Cancelled => "Cancelled",
    }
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
        let is_edit = *kind == ToolKind::Edit || item.edit.is_some();
        let request = matches!(status, CardStatus::Request(_));
        let expanded = request || active.conversation.expanded.contains(&row);
        let expandable =
            !request && (*status == CardStatus::Applied || item.detail.is_some() || diff.is_some());
        let (state, icon, tint) = badge(*status, a);
        let name = single_line(&heading(item));
        let chat_id = active.id.clone();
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
            header = header.child(
                div()
                    .flex_shrink_0()
                    .text_color(tint)
                    .child(request_outcome(*outcome, is_edit)),
            );
        }
        if expandable {
            let chat_id = chat_id.clone();
            header = header
                .cursor_pointer()
                .hover(|style| style.bg(color(a.theme.color.fill_hover)))
                .on_click(cx.listener(move |view, _, _, cx| {
                    if view.agent_chat.active.id == chat_id {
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
        let preview = active.conversation.previews.get(&row);
        let grouped = !item.additional_edits.is_empty();
        let open_chat = chat_id.clone();
        div()
            .flex()
            .flex_col()
            .rounded(length(a.scales.radius.sm))
            .bg(color(a.theme.color.surface_chrome))
            .child(header)
            .when(*status == CardStatus::Applied, |card| {
                card.child(div().px(length(a.scales.space.step_2)).child(title.clone()))
            })
            .when(expanded, |card| {
                let detail = item
                    .detail
                    .as_deref()
                    .filter(|text| !is_edit || *text != heading(item));
                card.child(
                    div()
                        .id(("agent-chat-card-detail", row))
                        .debug_selector(move || format!("agent-chat-card-detail-{row}"))
                        .flex()
                        .flex_col()
                        .gap(length(a.scales.space.step_1))
                        .max_h(length(a.scales.metric.dock_height_default))
                        .overflow_y_scroll()
                        .when(is_edit, |body| body.restrict_scroll_to_axis())
                        .px(length(a.scales.space.step_2))
                        .py(length(a.scales.space.step_1))
                        .children(detail.map(str::to_owned))
                        .when(
                            is_edit
                                && *status == CardStatus::Request(RequestStatus::Pending)
                                && item.edit.is_none(),
                            |body| {
                                body.child(
                                    div()
                                        .debug_selector(move || format!("agent-chat-no-diff-{row}"))
                                        .child("No diff to review"),
                                )
                            },
                        )
                        .when_some(preview, |body, preview| {
                            if !grouped {
                                return body.child(inline_preview(preview, row, 0, a, cx));
                            }
                            body.children(item.edits().enumerate().map(|(index, edit)| {
                                let chat_id = chat_id.clone();
                                div()
                                    .id(("agent-chat-edit", index))
                                    .child(
                                        div()
                                            .debug_selector(move || {
                                                format!("agent-chat-edit-path-{row}-{index}")
                                            })
                                            .child(edit.path.display().to_string()),
                                    )
                                    .child(inline_preview(preview, row, index, a, cx))
                                    .when(matches!(preview.result(index), Some(Ok(_))), |file| {
                                        file.child(
                                            div().flex().child(
                                                edit_button("open-diff", "Open Diff", row, true, a)
                                                    .debug_selector(move || {
                                                        format!(
                                                            "agent-chat-open-diff-{row}-{index}"
                                                        )
                                                    })
                                                    .on_click(cx.listener(
                                                        move |view, _, window, cx| {
                                                            view.open_agent_proposal(
                                                                &chat_id, row, index, window, cx,
                                                            );
                                                        },
                                                    )),
                                            ),
                                        )
                                    })
                            }))
                        })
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
                !active.stopping && *status == CardStatus::Request(RequestStatus::Pending),
                |card| {
                    card.child(self.agent_chat_request_controls(chat_id, row, item, None, a, cx))
                },
            )
            .when(
                expanded && !grouped && matches!(preview.and_then(|p| p.result(0)), Some(Ok(_))),
                |card| {
                    card.child(div().flex().px(length(a.scales.space.step_2)).child(
                        edit_button("open-diff", "Open Diff", row, true, a).on_click(cx.listener(
                            move |view, _, window, cx| {
                                view.open_agent_proposal(&open_chat, row, 0, window, cx);
                            },
                        )),
                    ))
                },
            )
    }

    pub(crate) fn agent_chat_request_controls(
        &self,
        chat_id: String,
        row: usize,
        item: &Item,
        diff_index: Option<usize>,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let is_edit = item.edit.is_some()
            || matches!(
                item.content,
                Content::Card {
                    kind: ToolKind::Edit,
                    ..
                }
            );
        let dirty = item
            .edits()
            .any(|edit| self.agent_chat_edit_dirty(&edit.path));
        let ready = self.agent_chat.chat(&chat_id).is_some_and(|chat| {
            matches!(
                chat.conversation.previews.get(&row),
                Some(Preview::Ready(diffs)) if !diffs.is_empty() && diffs.iter().all(|diff| diff.result.is_ok())
            )
        });
        let in_diff = diff_index.is_some();
        let edit_count = item.edits().count();
        let batch_diff = diff_index.filter(|_| edit_count > 1);
        let allow = !is_edit || (!dirty && ((in_diff && edit_count <= 1) || ready));
        let reject_chat = chat_id.clone();
        let (action, label, message): (_, SharedString, _) = if in_diff {
            let label = batch_diff.map_or_else(
                || "Accept".into(),
                |_| format!("Accept All ({edit_count} Files)").into(),
            );
            ("diff-accept", label, "User rejected this edit.")
        } else if is_edit {
            ("accept", "Accept".into(), "User rejected this edit.")
        } else {
            ("allow", "Allow".into(), "User rejected this request.")
        };
        let reject = if in_diff { "diff-reject" } else { "reject" };
        let notice = if in_diff { "diff-dirty" } else { "dirty" };
        let inline_edit = is_edit && !in_diff;
        let buttons = div()
            .flex()
            .when(inline_edit, |el| el.flex_wrap())
            .items_center()
            .gap(length(a.scales.space.step_1))
            .when(dirty && inline_edit, |el| {
                el.child(edit_button(action, label.clone(), row, false, a))
            })
            .when(dirty && !inline_edit, |el| {
                el.child(
                    div()
                        .px(length(a.scales.space.step_2))
                        .py(length(a.scales.space.step_1))
                        .text_color(color(a.theme.color.text_disabled))
                        .child(label.clone()),
                )
            })
            .when(allow, |el| {
                let label_selector = label.clone();
                let label = div()
                    .debug_selector(move || format!("agent-chat-{action}-label:{label_selector}"))
                    .child(label);
                let button = if inline_edit {
                    edit_button(action, label, row, true, a)
                } else {
                    decision_button(action, label, row, a)
                };
                el.child(button.on_click(cx.listener(move |view, _, _, cx| {
                    view.decide_agent_chat_request(&chat_id, row, Decision::Allow, cx);
                })))
            })
            .child(
                (if inline_edit {
                    edit_button(reject, "Reject", row, true, a)
                } else {
                    decision_button(reject, "Reject", row, a)
                })
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.decide_agent_chat_request(
                        &reject_chat,
                        row,
                        Decision::Deny {
                            message: message.into(),
                        },
                        cx,
                    );
                })),
            );
        div()
            .flex()
            .flex_shrink_0()
            .flex_col()
            .gap(length(a.scales.space.step_1))
            .px(length(a.scales.space.step_2))
            .py(length(a.scales.space.step_1))
            .child(buttons)
            .when_some(batch_diff, |el, shown| {
                el.child(
                    div()
                        .text_color(color(a.theme.color.text_secondary))
                        .child("Other files in this request")
                        .children(
                            item.edits()
                                .enumerate()
                                .filter(|(index, _)| *index != shown)
                                .map(|(_, edit)| {
                                    let path = edit.path.display().to_string();
                                    let selector = path.clone();
                                    div()
                                        .debug_selector(move || {
                                            format!("agent-chat-diff-other-file:{selector}")
                                        })
                                        .child(path)
                                }),
                        ),
                )
            })
            .when(dirty, |el| {
                el.child(
                    div()
                        .debug_selector(move || format!("agent-chat-{notice}-{row}"))
                        .child(DIRTY_EDIT),
                )
            })
    }

    fn toggle_agent_chat_card(&mut self, row: usize, cx: &mut Context<Self>) {
        let chat = &mut self.agent_chat.active;
        let conversation = &mut chat.conversation;
        let Some(index) = row.checked_sub(conversation.session.dropped()) else {
            return;
        };
        if conversation.session.items().get(index).is_none() {
            return;
        }
        let id = chat.id.clone();
        if conversation.expanded.remove(&row) {
            conversation.previews.remove(&row);
        } else {
            conversation.expanded.insert(row);
        }
        conversation.rows.remeasure_items(index..index + 1);
        if conversation.expanded.contains(&row) {
            self.prepare_agent_chat_preview(&id, row, cx);
        }
        cx.notify();
    }

    pub(crate) fn prepare_agent_chat_preview(
        &mut self,
        id: &str,
        row: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.agent_chat.chat_mut(id) else {
            return;
        };
        let conversation = &mut chat.conversation;
        if conversation.previews.contains_key(&row) {
            return;
        }
        let Some(item) = row
            .checked_sub(conversation.session.dropped())
            .and_then(|index| conversation.session.items().get(index))
        else {
            return;
        };
        if !matches!(
            item.content,
            Content::Card {
                status: CardStatus::Applied | CardStatus::Request(_),
                ..
            }
        ) || item.edit.is_none()
        {
            return;
        }
        let edits: Vec<_> = item.edits().cloned().collect();
        let preview = cx.background_spawn(async move {
            edits
                .into_iter()
                .map(|edit| {
                    DiffRows::build(
                        edit.old_text.as_deref().unwrap_or_default().as_bytes(),
                        edit.new_text.as_bytes(),
                    )
                })
                .collect::<Vec<_>>()
        });
        let id = id.to_owned();
        let task = cx.spawn(async move |view, cx| {
            let result = preview.await;
            let _ = view.update(cx, |view, cx| {
                let Some(chat) = view.agent_chat.chat_mut(&id) else {
                    return;
                };
                let conversation = &mut chat.conversation;
                if let Some(slot) = conversation.previews.get_mut(&row) {
                    *slot = Preview::Ready(
                        result
                            .into_iter()
                            .map(|result| ReadyDiff {
                                result,
                                scroll: ScrollHandle::new(),
                            })
                            .collect(),
                    );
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
