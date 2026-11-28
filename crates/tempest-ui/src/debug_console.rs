use gpui::{prelude::*, *};
use tempest_dap::OutputCategory;

use crate::{
    dock_panels::empty_panel,
    foundation::Foundation,
    state::{debug_console::RowView, dock::ToolWindowId, virtual_tree::Key},
    theme_adapter::{ThemeAdapter, color, length},
};

impl Foundation {
    pub(crate) fn debug_console_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let console = self.debug.controller.console();
        if console.is_empty() && !self.debug.controller.live() {
            return empty_panel(ToolWindowId::Debug, a);
        }

        let content = if console.is_empty() {
            div()
                .debug_selector(|| "debug-console-empty".into())
                .flex()
                .items_center()
                .h(length(s.metric.tree_row_height))
                .px(length(s.metric.dock_tab_padding_x))
                .text_color(color(c.text_muted))
                .child("Program output and evaluation results appear here")
                .into_any_element()
        } else {
            let scroll = &self.debug.console_scroll;
            // The handle still describes the previous layout, before this update's rows arrive.
            self.debug
                .console_pinned
                .set(scroll.is_scrolled_to_end().unwrap_or(true));
            if self.debug.console_pinned.get() {
                scroll.scroll_to_bottom();
            }
            uniform_list(
                "debug-console-rows",
                console.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|index| this.debug_console_row(index, cx))
                        .collect()
                }),
            )
            .with_width_from_item(console.widest())
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .track_scroll(scroll)
            .flex_1()
            .min_h(length(s.space.step_0))
            .w_full()
            .into_any_element()
        };

        div()
            .id("debug-console")
            .debug_selector(|| "debug-console".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .min_w(length(s.space.step_0))
            .overflow_hidden()
            .bg(color(c.surface_editor))
            .py(length(s.space.step_2))
            .child(content)
            .into_any_element()
    }

    fn debug_console_row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        #[cfg(test)]
        self.debug
            .console_rows_built
            .set(self.debug.console_rows_built.get() + 1);

        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let row = div()
            .id(("debug-console-row", index))
            .debug_selector(move || format!("debug-console-row-{index}"))
            .flex()
            .items_center()
            .w_full()
            .h(length(s.metric.tree_row_height))
            .px(length(s.metric.dock_tab_padding_x))
            .font_family(a.code_family())
            .text_size(length(s.typography.code_md.size))
            .line_height(length(s.typography.code_md.line))
            .whitespace_nowrap();

        match self
            .debug
            .controller
            .console_row(index)
            .expect("visible console row")
        {
            RowView::Text { category, text } => {
                let stderr = *category == OutputCategory::Stderr;
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(if stderr {
                            c.debug_console_stderr
                        } else {
                            c.text_primary
                        }))
                        .when(stderr, |el| {
                            el.debug_selector(move || format!("debug-console-stderr-{index}"))
                        })
                        .child(text.into_owned()),
                )
            }
            RowView::Input {
                text,
                first,
                pending,
            } => {
                let prompt = if first { "› " } else { "  " };
                let suffix = if pending { " …" } else { "" };
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.debug_console_input))
                        .child(format!("{prompt}{text}{suffix}")),
                )
            }
            RowView::Pending => row.child(
                div()
                    .debug_selector(|| "debug-console-pending".into())
                    .text_color(color(c.text_muted))
                    .child("…"),
            ),
            RowView::Error(error) => row.child(
                div()
                    .flex_shrink_0()
                    .text_color(color(c.debug_console_error))
                    .child(error.to_owned()),
            ),
            RowView::Value {
                seq,
                key,
                depth,
                name,
                value,
                type_name,
                expandable,
                expanded,
                loading,
            } => {
                let selection = (seq, key.clone());
                let selected = self.debug.console_selected.as_ref() == Some(&selection);
                let toggle = key.clone();
                row.pl(length(
                    s.metric.dock_tab_padding_x + depth as f32 * s.metric.debug_tree_indent,
                ))
                .gap(length(s.space.step_2))
                .when(selected, |el| el.bg(color(c.fill_selected)))
                .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_console_value(selection.clone(), window, cx);
                }))
                .child(
                    div()
                        .id(("debug-console-toggle", index))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .w(length(s.metric.tree_chevron_box))
                        .h_full()
                        .when(expandable, |el| {
                            el.debug_selector(move || format!("debug-console-toggle-{index}"))
                                .cursor_pointer()
                                .child(
                                    svg()
                                        .path(if expanded {
                                            "icons/chevron-down.svg"
                                        } else {
                                            "icons/chevron-right.svg"
                                        })
                                        .size(length(s.metric.icon_sm))
                                        .text_color(color(c.text_secondary)),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_console_value((seq, toggle.clone()), window, cx);
                                    let commands =
                                        this.debug.controller.console_toggle(seq, &toggle);
                                    this.send_debug_commands(commands, cx);
                                    cx.stop_propagation();
                                }))
                        }),
                )
                .children(name.map(|name| {
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.debug_variable_name))
                        .child(name.to_owned())
                }))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.debug_variable_value))
                        .child(value.to_owned()),
                )
                .children(type_name.map(|name| {
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.debug_variable_type))
                        .child(name.to_owned())
                }))
                .when(loading, |el| {
                    el.child(div().text_color(color(c.debug_variable_type)).child("…"))
                })
            }
        }
    }

    fn select_console_value(
        &mut self,
        selection: (u64, Key),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.debug.console_selected = Some(selection);
        self.focus_tool_window(ToolWindowId::Debug, window, cx);
        cx.notify();
    }
}
