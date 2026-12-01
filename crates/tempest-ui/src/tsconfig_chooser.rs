//! Choose a project-relative TypeScript configuration on the shared picker input.
use std::{ops::Range, path::PathBuf};

use gpui::{prelude::*, *};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    popup::highlight,
    state::{
        fuzzy::rank,
        popup::{Effect, Item, Popup},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

impl Foundation {
    pub(crate) fn open_tsconfig_chooser(
        &mut self,
        configs: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = configs
            .iter()
            .map(|path| Item {
                text: path.display().to_string(),
                enabled: true,
            })
            .collect();
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.open_owned_popup(Owned::Tsconfig(configs), Popup::new(items, max), window, cx);
    }

    pub(crate) fn sync_tsconfig_chooser(&mut self) {
        let Some(query) = self.line_input.as_ref().map(|input| input.text()) else {
            return;
        };
        let popup = self.popup.as_mut().unwrap();
        if popup.state.query() == query {
            return;
        }
        let mut matched = rank(
            &query,
            popup.state.items.iter().map(|item| item.text.as_str()),
        );
        // Filtering narrows the list while preserving its distance ordering.
        matched.sort_unstable_by_key(|row| row.index);
        popup.state.set_ranked(&query, matched);
        if !popup.state.filtered.is_empty() {
            popup.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    pub(crate) fn tsconfig_chooser_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            key,
            "up" | "down" | "pageup" | "pagedown" | "enter" | "escape" | "tab"
        ) {
            return false;
        }
        self.sync_tsconfig_chooser();
        let popup = self.popup.as_mut().unwrap();
        match popup.state.key(key) {
            Effect::Move => {
                popup
                    .scroll
                    .scroll_to_item(popup.state.selected.unwrap(), ScrollStrategy::Nearest);
            }
            Effect::Accept(index) => self.choose_tsconfig(index, window, cx),
            Effect::Close => self.dismiss_tsconfig_chooser(window, cx),
            Effect::None => {}
        }
        cx.notify();
        true
    }

    fn choose_tsconfig(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Owned::Tsconfig(configs)) = self.owned_popup()
            && let Some(config) = configs.get(index).cloned()
        {
            self.dismiss_tsconfig_chooser(window, cx);
            self.compile_typescript(Some(config), window, cx);
        }
    }

    fn dismiss_tsconfig_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.diff.owned_popup = None;
        self.close_popup(window, cx);
    }

    pub(crate) fn render_tsconfig_chooser(
        &self,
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
        let count = popup.state.filtered.len();
        let visible = count.max(1).min(s.metric.picker_max_rows as usize);
        let list = div()
            .h(length(visible as f32 * s.metric.picker_row_height))
            .map(|el| {
                if count == 0 {
                    el.debug_selector(|| "No matching tsconfig".into())
                        .px(length(s.metric.menu_row_padding_x))
                        .flex()
                        .items_center()
                        .text_color(color(c.text_muted))
                        .child("No matching tsconfig")
                } else {
                    el.child(
                        uniform_list(
                            "tsconfig-list",
                            count,
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                range.map(|row| this.tsconfig_row(row, cx)).collect()
                            }),
                        )
                        .debug_selector(|| "tsconfig-list".into())
                        .size_full()
                        .track_scroll(&popup.scroll),
                    )
                }
            });
        let panel = div()
            .id("tsconfig-chooser")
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
                    .child(self.owned_popup_query("Filter tsconfig files", false, cx)),
            )
            .child(
                div()
                    .p(length(s.metric.menu_inset - ring.width))
                    .child(list),
            );
        div()
            .absolute()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss_tsconfig_chooser(window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss_tsconfig_chooser(window, cx);
                }),
            )
            .child(panel)
            .into_any_element()
    }

    fn tsconfig_row(&self, row: usize, cx: &Context<Self>) -> Stateful<Div> {
        #[cfg(test)]
        SHAPED_ROWS.with(|rows| rows.borrow_mut().insert(row));
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let state = &self.popup.as_ref().unwrap().state;
        let matched = &state.filtered[row];
        let index = matched.index;
        let selected = state.selected == Some(row);
        div()
            .id(("tsconfig-row", row))
            .debug_selector(move || format!("tsconfig-row-{row}"))
            .w_full()
            .h(length(s.metric.picker_row_height))
            .px(length(s.metric.menu_row_padding_x))
            .rounded(length(s.radius.sm))
            .flex()
            .items_center()
            .text_size(length(s.typography.ui_sm.size))
            .text_color(color(c.text_primary))
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
            .child(
                div()
                    .min_w(length(s.space.step_0))
                    .text_ellipsis()
                    .child(highlight(
                        &state.items[index].text,
                        &matched.matched.positions,
                        true,
                        a,
                    )),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.choose_tsconfig(index, window, cx);
            }))
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static SHAPED_ROWS: std::cell::RefCell<std::collections::BTreeSet<usize>> =
        const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
}
