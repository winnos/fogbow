//! The workbench's numbered, searchable Git action picker.
use gpui::{prelude::*, *};

use crate::{
    actions::effective_keymap,
    foundation::Foundation,
    owned_popup::Owned,
    popup::highlight,
    state::{
        focus::FocusRegion,
        popup::{Effect, Popup},
        vcs_operations::{Item, digit, items},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, tabular_figures},
};

impl Foundation {
    pub(crate) fn open_vcs_operations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tree_focused = self.focus.owns(FocusRegion::Tree);
        let mut context = self.action_context();
        self.focused_git_history_action_context(&mut context, cx);
        let annotations_on = self.documents.active().is_some_and(|doc| doc.annotate.on);
        let mut items = items(&context, annotations_on);
        let keymap = effective_keymap(cx);
        for item in &mut items {
            item.shortcut = keymap
                .effective_shortcut(item.action)
                .map(|binding| binding.text());
        }
        let state = Popup::new(items.iter().map(Item::popup_item).collect(), items.len());
        self.open_owned_popup(
            Owned::VcsOperations {
                tree_focused,
                items,
            },
            state,
            window,
            cx,
        );
    }

    pub(crate) fn sync_vcs_operations(&mut self) {
        let (Some(popup), Some(input)) = (&mut self.popup, &self.line_input) else {
            return;
        };
        let query = input.text();
        if popup.state.query() != query {
            popup.state.filter(&query);
            if let Some(row) = popup.state.selected {
                popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
            }
        }
    }

    pub(crate) fn vcs_operations_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = keystroke.key.as_str();
        self.sync_vcs_operations();
        let popup = self.popup.as_mut().unwrap();
        if !keystroke.modifiers.modified()
            && let Some(index) = digit(
                key,
                popup.state.query().is_empty(),
                self.line_input
                    .as_ref()
                    .is_some_and(|input| input.composition().is_some()),
            )
        {
            self.accept_vcs_operation(index, window, cx);
            return true;
        }
        match popup.state.key(key) {
            Effect::Accept(index) => self.accept_vcs_operation(index, window, cx),
            Effect::Close => self.close_vcs_operations(window, cx),
            Effect::Move => {
                popup
                    .scroll
                    .scroll_to_item(popup.state.selected.unwrap(), ScrollStrategy::Nearest);
                cx.notify();
            }
            Effect::None => {
                return matches!(key, "up" | "down" | "pageup" | "pagedown" | "enter" | "tab");
            }
        }
        true
    }

    fn accept_vcs_operation(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Owned::VcsOperations { items, .. }) = self.owned_popup() else {
            return;
        };
        let item = &items[index];
        if item.enabled && self.input_composition().is_none() {
            let action = item.action;
            self.close_vcs_operations(window, cx);
            self.popup_action = Some(action);
        }
    }

    fn close_vcs_operations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tree_focused = matches!(
            self.owned_popup(),
            Some(Owned::VcsOperations {
                tree_focused: true,
                ..
            })
        );
        self.close_popup(window, cx);
        if tree_focused {
            self.focus_region(FocusRegion::Tree, window, cx);
        }
    }

    pub(crate) fn render_vcs_operations(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let popup = self.popup.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        let size = window.viewport_size();
        let width = length(s.metric.picker_width).min(size.width);
        let top = length((f32::from(size.height) * s.metric.picker_top_fraction).round());
        let ring = a.theme.shadow.popover.ring;
        let count = popup.state.filtered.len();
        let panel = div()
            .id("vcs-operations")
            .debug_selector(|| "vcs-operations".into())
            .absolute()
            .left((size.width - width) / 2.)
            .top(top)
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
                    .child(self.owned_popup_query("VCS Operations", false, cx)),
            )
            .child(if count == 0 {
                div()
                    .px(length(s.metric.menu_row_padding_x))
                    .py(length(s.space.step_1))
                    .text_color(color(c.text_muted))
                    .child("No matching operations")
                    .into_any_element()
            } else {
                let row_height = length(s.metric.picker_row_height);
                let available =
                    size.height - top - length(s.metric.picker_input_height + 2. * ring.width);
                uniform_list(
                    "vcs-operations-rows",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range.map(|row| this.vcs_operation_row(row, cx)).collect()
                    }),
                )
                .track_scroll(&popup.scroll)
                .h((row_height * count as f32).min(available.max(row_height)))
                .into_any_element()
            });
        div()
            .absolute()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_vcs_operations(window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_vcs_operations(window, cx);
                }),
            )
            .child(panel)
            .into_any_element()
    }

    fn vcs_operation_row(&self, row: usize, cx: &Context<Self>) -> Stateful<Div> {
        let Some(Owned::VcsOperations { items, .. }) = self.owned_popup() else {
            unreachable!("only the VCS Operations list renders these rows");
        };
        let state = &self.popup.as_ref().unwrap().state;
        let matched = &state.filtered[row];
        let index = matched.index;
        let item = &items[index];
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        div()
            .id(("vcs-operation", index))
            .debug_selector(|| format!("vcs-operation-{}", item.number))
            .h(length(s.metric.picker_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .flex()
            .items_center()
            .gap(length(s.metric.menu_shortcut_gap))
            .text_color(color(if item.enabled {
                c.text_primary
            } else {
                c.text_disabled
            }))
            .when(state.selected == Some(row), |el| {
                el.bg(color(c.fill_selected))
            })
            .when(item.enabled, |el| {
                el.cursor_pointer()
                    .hover(|el| el.bg(color(c.fill_hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.accept_vcs_operation(index, window, cx)
                    }))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .font_features(tabular_figures())
                    .child(item.number.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .text_ellipsis()
                    .child(highlight(
                        &item.label,
                        &matched.matched.positions,
                        item.enabled,
                        a,
                    )),
            )
            .children(item.shortcut.clone().map(|shortcut| {
                div()
                    .flex_shrink_0()
                    .font_features(tabular_figures())
                    .child(shortcut)
            }))
    }
}
