//! A caret-anchored view of a single references answer.
use crate::{
    actions,
    anchored::AnchoredLayer,
    find_usages::{ClassifiedUsages, UNSUPPORTED, symbol_at},
    find_window::{OccurrencePosition, result_label},
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        anchored::{Side, room},
        find_usages::{
            PopupRow, PopupSession, PopupStatus, Scope, USAGE_PAGE, UsageQuery, popup_rows,
        },
        popup::{Effect, Item, Popup},
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tempest_syntax::UsageKind;

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(ActionId::ShowUsages.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::ShowUsages, window, cx| {
            this.open_usages_popup(window, cx);
        }))
    })
}

pub(crate) struct Session {
    pub model: PopupSession,
    pub rows: Vec<PopupRow>,
    pub bounds: Rc<Cell<Rect>>,
    cancelled: Arc<AtomicBool>,
    task: Option<Task<()>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Foundation {
    pub(crate) fn open_usages_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let context = self.action_context();
        if !ActionId::ShowUsages.spec().enabled(&context, true) || self.menu.is_some() {
            return;
        }
        self.commit_composition();
        self.flush_pending_command(cx);
        self.break_edit_run();
        let Some(doc) = self.documents.active() else {
            return;
        };
        let byte = doc.selections.selections[0].head;
        let Some((origin, symbol)) = doc
            .key()
            .zip(doc.buffer.as_ref().and_then(|b| symbol_at(b, byte)))
        else {
            return;
        };
        let query = UsageQuery {
            symbol,
            origin: origin.clone(),
            byte,
            scope: Scope::Project,
        };
        self.begin_usages_popup(query, window, cx);
        if !context.server_starting {
            self.start_usages_popup(cx);
        }
    }

    pub(crate) fn begin_usages_popup(
        &mut self,
        query: UsageQuery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_completion();
        self.close_signature();
        self.stop_hover_documentation();
        self.begin_popup(false, window, cx);
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.popup = Some(crate::popup::Session {
            state: Popup::list_only(Vec::new(), max),
            actions: Vec::new(),
            files: None,
            tabs: None,
            symbols: None,
            typescript: None,
            branches: None,
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: Some(Session {
                model: PopupSession {
                    query,
                    status: PopupStatus::Analysing,
                    files: Arc::from([]),
                    shown: USAGE_PAGE,
                    capped: false,
                },
                rows: Vec::new(),
                bounds: Rc::default(),
                cancelled: Arc::default(),
                task: None,
            }),
        });
        cx.notify();
    }

    fn start_usages_popup(&mut self, cx: &mut Context<Self>) {
        let session = self.popup.as_mut().unwrap().usages.as_mut().unwrap();
        session.model.status = PopupStatus::Loading;
        let query = session.model.query.clone();
        let cancelled = session.cancelled.clone();
        let (request, task) = match self.request_usages(&query, cancelled, cx) {
            Ok(request) => request,
            Err(error) => {
                self.finish_usages_popup(Err(error), cx);
                return;
            }
        };
        let generation = self.popup_generation;
        let task = cx.spawn(async move |this, cx| {
            let answer = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.popup_generation != generation {
                    return;
                }
                let server = this.lsp_status.connection.as_ref().map(|c| c.generation);
                let answer = if request.is_current(&this.documents, server, this.lsp_epoch) {
                    answer
                } else {
                    Err("The file or language server changed. Press ⌘⌥F7 again.".into())
                };
                this.finish_usages_popup(answer, cx);
            });
        });
        self.popup.as_mut().unwrap().usages.as_mut().unwrap().task = Some(task);
    }

    pub(crate) fn finish_usages_popup(
        &mut self,
        answer: Result<ClassifiedUsages, String>,
        cx: &mut Context<Self>,
    ) {
        let popup = self.popup.as_mut().unwrap();
        let session = popup.usages.as_mut().unwrap();
        match answer {
            Ok(answer) => {
                session.model.files = answer.files.into();
                session.model.capped = answer.capped;
                update_rows(popup, None);
            }
            Err(error) => {
                session.model.status = if error == UNSUPPORTED {
                    PopupStatus::Unsupported
                } else {
                    PopupStatus::Failed(error)
                };
            }
        }
        cx.notify();
    }

    pub(crate) fn usages_popup_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if modifiers.platform || modifiers.alt || modifiers.control || modifiers.shift {
            return true;
        }
        let popup = self.popup.as_mut().unwrap();
        match popup.state.key(key) {
            Effect::Move => {
                if let Some(row) = popup.state.selected {
                    popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
                }
                cx.notify();
            }
            Effect::Accept(row) => self.accept_usages_popup_row(row, window, cx),
            Effect::Close => self.close_popup(window, cx),
            Effect::None => {}
        }
        true
    }

    fn accept_usages_popup_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let popup = self.popup.as_mut().unwrap();
        let session = popup.usages.as_mut().unwrap();
        match session.rows[row] {
            PopupRow::More(_) => {
                session.model.shown += USAGE_PAGE;
                update_rows(popup, Some(row));
                cx.notify();
            }
            PopupRow::Usage { file, occurrence } => {
                let file = &session.model.files[file];
                let usage = &file.usages[occurrence];
                let path = file.path.to_path_buf();
                let range = usage.range.clone();
                let position = usage.unresolved_usage.map_or(
                    OccurrencePosition::Bytes(usage.line, usage.column),
                    |(encoding, position)| OccurrencePosition::Protocol(encoding, position),
                );
                let matched = usage.matched.clone();
                self.close_popup(window, cx);
                self.open_occurrence(path, range, position, matched, window, cx);
            }
        }
    }

    pub(crate) fn usages_popup_row(
        &self,
        session: &Session,
        row: usize,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let selected = self.popup.as_ref().unwrap().state.selected == Some(row);
        let el = div()
            .id(("usages-popup-row", row))
            .debug_selector(move || format!("usages-popup-row-{row}"))
            .h(length(s.metric.picker_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .flex()
            .items_center()
            .gap(length(s.space.step_2))
            .rounded(length(s.radius.sm))
            .cursor_pointer()
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.accept_usages_popup_row(row, window, cx);
            }));
        match session.rows[row] {
            PopupRow::More(remaining) => el.child(format!("Show {remaining} more")),
            PopupRow::Usage { file, occurrence } => {
                let file = &session.model.files[file];
                let usage = &file.usages[occurrence];
                let badge = match usage.kind {
                    Some(UsageKind::Read) => Some(("R", c.usage_read)),
                    Some(UsageKind::Write) => Some(("W", c.usage_write)),
                    Some(UsageKind::Import) => Some(("I", c.usage_import)),
                    None => None,
                };
                el.child(
                    div()
                        .size(length(s.metric.icon_sm))
                        .flex_shrink_0()
                        .when_some(badge, |el, (letter, ink)| {
                            el.text_color(color(ink)).child(letter)
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(length(s.space.step_0))
                        .truncate()
                        .child(result_label(
                            &usage.preview,
                            Some(usage.preview_match.clone()),
                            false,
                            a,
                        )),
                )
                .child(
                    div()
                        .max_w(length(s.metric.find_window_tab_max_width))
                        .truncate()
                        .text_color(color(c.text_secondary))
                        .child(format!("{}:{}", file.label, usage.line + 1)),
                )
            }
        }
        .into_any_element()
    }

    pub(crate) fn render_usages_popup(
        &self,
        popup: &crate::popup::Session,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let session = popup.usages.as_ref()?;
        let (anchor, area) = self.caret_anchor_rect(session.model.query.byte, window, cx)?;
        let s = &a.scales;
        let c = &a.theme.color;
        let gap = s.metric.anchored_gap;
        let margin = s.space.step_2;
        let ring = a.theme.shadow.popover.ring.width;
        let available = room(anchor, area, Side::Above, gap, margin).max(room(
            anchor,
            area,
            Side::Below,
            gap,
            margin,
        ));
        let row_height = s.metric.picker_row_height;
        let header_height = s.metric.picker_input_height;
        let footer_height = if session.model.capped { row_height } else { 0. };
        let max_rows = ((available - header_height - footer_height - 2. * ring) / row_height)
            .floor()
            .clamp(1., s.metric.picker_max_rows);
        let count = session.rows.len();
        let panel = div()
            .id("usages-popup")
            .debug_selector(|| "usages-popup".into())
            .w(length(
                s.metric.usages_popup_width.min(area.width - margin * 2.),
            ))
            .rounded(length(s.radius.md))
            .bg(color(c.surface_overlay))
            .text_color(color(c.text_primary))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(ring))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(length(header_height))
                    .px(length(s.metric.menu_row_padding_x))
                    .flex()
                    .items_center()
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_default))
                    .child(session.model.query.symbol.clone()),
            )
            .child(
                div()
                    .h(length((count.max(1) as f32).min(max_rows) * row_height))
                    .overflow_hidden()
                    .when_some(session.model.status.message(), |el, message| {
                        el.flex()
                            .items_center()
                            .px(length(s.metric.menu_row_padding_x))
                            .text_color(color(c.text_muted))
                            .child(message.to_owned())
                    })
                    .when(count > 0, |el| {
                        el.child(
                            uniform_list(
                                "usages-list",
                                count,
                                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                    let a = cx.global::<ThemeAdapter>();
                                    range.map(|row| this.popup_row(row, a, cx)).collect()
                                }),
                            )
                            .size_full()
                            .track_scroll(&popup.scroll),
                        )
                    }),
            )
            .when(session.model.capped, |el| {
                el.child(
                    div()
                        .h(length(footer_height))
                        .px(length(s.metric.menu_row_padding_x))
                        .flex()
                        .items_center()
                        .text_color(color(c.text_muted))
                        .child("Result limit reached"),
                )
            });
        Some(
            AnchoredLayer {
                anchor,
                area,
                prefer: Side::Below,
                gap,
                margin,
                bounds: session.bounds.clone(),
                child: panel.into_any_element(),
            }
            .into_any_element(),
        )
    }
}

pub(crate) fn update_rows(popup: &mut crate::popup::Session, selected: Option<usize>) {
    let session = popup.usages.as_mut().unwrap();
    session.rows = popup_rows(&session.model);
    session.model.status = if session.rows.is_empty() {
        PopupStatus::Empty
    } else {
        PopupStatus::Ready
    };
    popup.state.set_items(
        session
            .rows
            .iter()
            .map(|_| Item {
                text: String::new(),
                enabled: true,
            })
            .collect(),
    );
    if let Some(row) = selected {
        popup.state.select(row);
    }
    if let Some(row) = popup.state.selected {
        popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
    }
}
