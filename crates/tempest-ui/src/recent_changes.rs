//! Recent project events on the shared, composition-aware picker input.
use std::{ops::Range, sync::Arc, time::SystemTime};

use gpui::{prelude::*, *};

use crate::{
    actions,
    foundation::Foundation,
    owned_popup::Owned,
    state::{
        actions::{ActionContext, ActionId},
        fuzzy::{Match, RankedMatch},
        popup::{Effect, Item, Popup},
        recent_changes::{self, Row},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Load {
    Pending,
    Ready { rows: Arc<[Row]>, filtering: bool },
    Failed,
}

impl Foundation {
    pub(crate) fn open_recent_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !ActionId::RecentChanges
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        let Some(store) = self.history_recorder().map(|recorder| recorder.history()) else {
            return;
        };
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.open_owned_popup(
            Owned::RecentChanges(Load::Pending),
            Popup::new(Vec::new(), max),
            window,
            cx,
        );
        let generation = self.popup_generation;
        let read = cx.background_executor().spawn(async move {
            store.events().map(|events| {
                let rows = recent_changes::rows(&events);
                let state = picker(&rows, max);
                (rows.into(), state)
            })
        });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if this.popup_generation == generation
                    && matches!(this.owned_popup(), Some(Owned::RecentChanges(_)))
                {
                    this.finish_recent_changes(result, cx);
                }
            });
        })
        .detach();
    }

    #[cfg(test)]
    pub(crate) fn publish_recent_changes(
        &mut self,
        result: Result<Vec<Row>, tempest_history::HistoryError>,
        cx: &mut Context<Self>,
    ) {
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.finish_recent_changes(
            result.map(|rows| {
                let state = picker(&rows, max);
                (rows.into(), state)
            }),
            cx,
        );
    }

    fn finish_recent_changes(
        &mut self,
        result: Result<(Arc<[Row]>, Popup), tempest_history::HistoryError>,
        cx: &mut Context<Self>,
    ) {
        let load = match result {
            Ok((rows, state)) => {
                self.popup.as_mut().unwrap().state = state;
                Load::Ready {
                    rows,
                    filtering: false,
                }
            }
            Err(error) => {
                log::warn!("Could not read recent changes: {error}");
                Load::Failed
            }
        };
        self.diff.owned_popup = Some((self.popup_generation, Owned::RecentChanges(load)));
        self.sync_recent_changes(cx);
        cx.notify();
    }

    pub(crate) fn recent_changes_rows(&self) -> Option<&[Row]> {
        let Owned::RecentChanges(Load::Ready { rows, .. }) = self.owned_popup()? else {
            return None;
        };
        Some(rows)
    }

    pub(crate) fn sync_recent_changes(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.line_input.as_ref().map(|input| input.text()) else {
            return;
        };
        let state = &self.popup.as_ref().unwrap().state;
        if state.query() == query {
            return;
        }
        let generation = self.popup_generation;
        let Some((owner, Owned::RecentChanges(Load::Ready { rows, filtering }))) =
            self.diff.owned_popup.as_mut()
        else {
            return;
        };
        if *owner != generation || *filtering {
            return;
        }
        *filtering = true;
        let rows = rows.clone();
        let mut state = state.clone();
        let work = cx.background_executor().spawn(async move {
            state.set_ranked(&query, matches(&rows, &query));
            state
        });
        cx.spawn(async move |this, cx| {
            let state = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.popup_generation != generation || this.popup.is_none() {
                    return;
                }
                let Some((owner, Owned::RecentChanges(Load::Ready { filtering, .. }))) =
                    this.diff.owned_popup.as_mut()
                else {
                    return;
                };
                if *owner != generation {
                    return;
                }
                *filtering = false;
                if this.line_input.as_ref().unwrap().text() == state.query() {
                    let popup = this.popup.as_mut().unwrap();
                    popup.state = state;
                    if !popup.state.filtered.is_empty() {
                        popup.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                }
                this.sync_recent_changes(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn recent_changes_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (bindings, _) = cx.key_bindings().borrow().bindings_for_input(
            std::slice::from_ref(&event.keystroke),
            &window.context_stack(),
        );
        if bindings
            .first()
            .is_some_and(|binding| actions::RecentChanges.partial_eq(binding.action()))
        {
            if self.input_composition().is_none() {
                self.dismiss_recent_changes(window, cx);
                return true;
            }
            return false;
        }
        let key = event.keystroke.key.as_str();
        if !matches!(
            key,
            "up" | "down" | "pageup" | "pagedown" | "enter" | "escape" | "tab"
        ) {
            return false;
        }
        self.sync_recent_changes(cx);
        if key != "escape" && !self.recent_changes_query_is_current() {
            return true;
        }
        let popup = self.popup.as_mut().unwrap();
        match popup.state.key(key) {
            Effect::Move => {
                let row = popup.state.selected.unwrap();
                popup.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
            }
            Effect::Accept(index) => self.choose_recent_change(index, window, cx),
            Effect::Close => self.dismiss_recent_changes(window, cx),
            Effect::None => {}
        }
        cx.notify();
        true
    }

    fn choose_recent_change(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.recent_changes_query_is_current() {
            return;
        }
        let Some(row) = self.recent_changes_rows().and_then(|rows| rows.get(index)) else {
            return;
        };
        let (scope, select) = row.target.clone();
        self.dismiss_recent_changes(window, cx);
        self.open_local_history_tab(scope, Some(select), cx);
    }

    fn recent_changes_query_is_current(&self) -> bool {
        self.popup.as_ref().unwrap().state.query() == self.line_input.as_ref().unwrap().text()
    }

    fn dismiss_recent_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.diff.owned_popup = None;
        self.close_popup(window, cx);
    }

    pub(crate) fn render_recent_changes(
        &self,
        load: &Load,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let popup = self.popup.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        let ring = a.theme.shadow.popover.ring;
        let size = window.viewport_size();
        let width = length(s.metric.picker_width).min(size.width);
        let count = if self.recent_changes_query_is_current() {
            popup.state.filtered.len()
        } else {
            0
        };
        let visible = count.max(1).min(s.metric.picker_max_rows as usize);
        let empty = match load {
            Load::Pending => "Loading recent changes…",
            Load::Failed => "Could not read recent changes",
            Load::Ready { rows, .. } if rows.is_empty() => "No recent changes",
            Load::Ready {
                filtering: true, ..
            } => "Filtering recent changes…",
            Load::Ready { .. } => "No matching changes",
        };
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let panel = div()
            .id("recent-changes-panel")
            .debug_selector(|| "recent-changes-panel".into())
            .absolute()
            .left((size.width - width) / 2.)
            .top(length(
                (f32::from(size.height) * s.metric.picker_top_fraction).round(),
            ))
            .w(width)
            .rounded(length(s.radius.md))
            .bg(color(c.surface_raised))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(ring.width))
            .border_color(color(ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .h(length(s.metric.picker_input_height))
                    .overflow_hidden()
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_default))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.query_pointer(
                                event.position,
                                event.modifiers.shift,
                                event.click_count,
                                window,
                                cx,
                            );
                            this.popup.as_mut().unwrap().query_dragging = true;
                        }),
                    )
                    .child(self.owned_popup_query("Filter recent changes", false, cx)),
            )
            .child(
                div().p(length(s.metric.menu_inset - ring.width)).child(
                    div()
                        .h(length(visible as f32 * s.metric.picker_row_height))
                        .map(|el| {
                            if count == 0 {
                                el.debug_selector(move || empty.into())
                                    .px(length(s.metric.menu_row_padding_x))
                                    .flex()
                                    .items_center()
                                    .text_color(color(c.text_muted))
                                    .child(empty)
                            } else {
                                el.child(
                                    uniform_list(
                                        "recent-changes-list",
                                        count,
                                        cx.processor(move |this, range: Range<usize>, _, cx| {
                                            let Some(rows) = this.recent_changes_rows() else {
                                                return Vec::new();
                                            };
                                            let popup = this.popup.as_ref().unwrap();
                                            range
                                                .filter_map(|row| {
                                                    let index =
                                                        popup.state.filtered.get(row)?.index;
                                                    Some(change_row(
                                                        &rows[index],
                                                        index,
                                                        row,
                                                        popup.state.selected == Some(row),
                                                        now,
                                                        cx,
                                                    ))
                                                })
                                                .collect()
                                        }),
                                    )
                                    .debug_selector(|| "recent-changes-list".into())
                                    .size_full()
                                    .track_scroll(&popup.scroll),
                                )
                            }
                        }),
                ),
            );
        div()
            .absolute()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss_recent_changes(window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss_recent_changes(window, cx);
                }),
            )
            .child(panel)
            .into_any_element()
    }
}

fn matches(rows: &[Row], query: &str) -> Vec<RankedMatch> {
    recent_changes::matching(rows, query)
        .map(|index| RankedMatch {
            index,
            matched: Match {
                score: 0,
                positions: Vec::new(),
            },
        })
        .collect()
}

fn picker(rows: &[Row], max: usize) -> Popup {
    Popup::new(
        rows.iter()
            .map(|row| Item {
                text: row.title.clone(),
                enabled: true,
            })
            .collect(),
        max,
    )
}

#[cfg(test)]
thread_local! {
    pub(crate) static SHAPED_ROWS: std::cell::RefCell<std::collections::BTreeSet<usize>> =
        const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
}

fn change_row(
    row: &Row,
    index: usize,
    display: usize,
    selected: bool,
    now: u64,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    #[cfg(test)]
    SHAPED_ROWS.with(|rows| rows.borrow_mut().insert(display));
    let a = cx.global::<ThemeAdapter>();
    let s = &a.scales;
    let c = &a.theme.color;
    div()
        .id(("recent-changes-row", display))
        .debug_selector(move || format!("recent-changes-row-{display}"))
        .w_full()
        .h(length(s.metric.picker_row_height))
        .px(length(s.metric.menu_row_padding_x))
        .gap(length(s.metric.menu_shortcut_gap))
        .rounded(length(s.radius.sm))
        .flex()
        .items_center()
        .text_size(length(s.typography.ui_sm.size))
        .text_color(color(c.text_primary))
        .when(selected, |el| el.bg(color(c.fill_selected)))
        .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
        .child(
            div()
                .debug_selector({
                    let title = row.title.clone();
                    move || title.clone()
                })
                .flex_1()
                .min_w(length(s.space.step_0))
                .text_ellipsis()
                .child(row.title.clone()),
        )
        .children(row.detail.as_ref().map(|detail| {
            div()
                .debug_selector({
                    let detail = detail.clone();
                    move || detail.clone()
                })
                .flex_1()
                .min_w(length(s.space.step_0))
                .text_ellipsis()
                .text_color(color(c.text_secondary))
                .child(detail.clone())
        }))
        .child(
            div()
                .flex_shrink_0()
                .text_color(color(c.text_muted))
                .child(recent_changes::relative_time(row.at_ms, now)),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.choose_recent_change(index, window, cx);
        }))
}

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::RecentChanges.spec().enabled(context, true),
        |el| {
            el.on_action(cx.listener(|this, _: &actions::RecentChanges, window, cx| {
                this.open_recent_changes(window, cx);
            }))
        },
    )
}
