//! Git tabs inside the workbench dock.

use crate::{
    foundation::Foundation,
    state::{
        dock::ToolWindowId,
        git::Repo,
        git_window::{GitWindow, Tab},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};

impl Foundation {
    pub(crate) fn git_window_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        if !matches!(self.git.state.repo, Repo::Ready(_)) {
            return crate::dock_panels::empty_panel(ToolWindowId::Git, a);
        }
        let c = &a.theme.color;
        let s = &a.scales;
        let tabs = GitWindow::tabs(false).into_iter().map(|tab| {
            let title = GitWindow::title(tab);
            let selected = self.git_tab_showing(tab);
            div()
                .id(title)
                .debug_selector(move || format!("git-tab-{title}"))
                .relative()
                .flex()
                .items_center()
                .px(length(s.metric.dock_tab_padding_x))
                .text_color(color(if selected {
                    c.text_primary
                } else {
                    c.text_secondary
                }))
                .cursor_pointer()
                .when(selected, |el| {
                    el.bg(color(c.fill_active)).child(
                        div()
                            .absolute()
                            .bottom(length(s.space.step_0))
                            .left(length(s.space.step_0))
                            .w_full()
                            .h(length(s.border.indicator))
                            .bg(color(c.accent_fg)),
                    )
                })
                .when(!selected, |el| {
                    el.hover(|style| style.bg(color(c.fill_hover)))
                })
                .child(title)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_git_tab(tab, window, cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .h(length(s.metric.dock_tabstrip_height))
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .children(tabs),
            )
            .child(if self.git.window.tab == Tab::Log {
                self.git_log_view(a, cx)
            } else {
                let empty = if self.git.window.tab == Tab::Stash {
                    "No stashes"
                } else {
                    "No history"
                };
                div()
                    .debug_selector(move || format!("git-empty-{empty}"))
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_color(color(c.text_muted))
                    .child(empty)
                    .into_any_element()
            })
            .into_any_element()
    }

    pub(crate) fn show_git_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_tab_showing(tab) && self.git_window_focused() {
            return;
        }
        if self.git.window.select(tab, false) {
            self.show_tool_window(ToolWindowId::Git, window, cx);
            self.load_git_log(cx);
        }
    }

    pub(crate) fn git_tab_showing(&self, tab: Tab) -> bool {
        self.dock.showing(ToolWindowId::Git) && self.git.window.tab == tab
    }

    pub(crate) fn git_window_focused(&self) -> bool {
        self.tool_window_focused(ToolWindowId::Git)
    }
}
