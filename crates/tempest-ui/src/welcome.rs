use crate::{
    actions,
    foundation::Foundation,
    project_switch::{OpenRecentProject, recent_projects},
    state::{
        actions::ActionId,
        label::single_line,
        welcome::{Row, State},
    },
    theme_adapter::{ThemeAdapter, color, length, weight},
};
use gpui::{prelude::*, *};
use std::path::PathBuf;

pub(crate) struct Welcome {
    pub state: State,
    pub home: Option<PathBuf>,
    scroll: UniformListScrollHandle,
}

impl Welcome {
    pub fn new() -> Self {
        Self {
            state: State::default(),
            home: std::env::home_dir().map(|home| home.canonicalize().unwrap_or(home)),
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn rows(&self, cx: &App) -> Vec<Row> {
        self.state.rows(recent_projects(cx), self.home.as_deref())
    }
}

impl Foundation {
    pub(crate) fn is_projectless_workbench(&self) -> bool {
        self.welcome.is_some() && self.project_root.is_none()
    }

    pub(crate) fn welcome_visible(&self) -> bool {
        self.is_projectless_workbench() && self.documents.tabs.is_empty()
    }

    pub(crate) fn welcome_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.welcome_visible()
            || self.popup.is_some()
            || event.keystroke.modifiers != Modifiers::default()
        {
            return false;
        }
        let welcome = self.welcome.as_mut().unwrap();
        match event.keystroke.key.as_str() {
            "up" | "down" => {
                let count = recent_projects(cx).len();
                if count != 0 {
                    let selected = welcome
                        .state
                        .move_selection(count, event.keystroke.key == "down");
                    welcome.scroll.scroll_to_item(selected, ScrollStrategy::Top);
                }
                cx.notify();
            }
            "enter" => {
                let paths = recent_projects(cx);
                if let Some(path) =
                    paths.get(welcome.state.selected.min(paths.len().saturating_sub(1)))
                {
                    self.request_project_switch(path.clone(), window, cx);
                }
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn render_welcome(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let welcome = self.welcome.as_ref().unwrap();
        let rows = welcome.rows(cx);
        let count = rows.len();
        let selected = welcome.state.selected.min(count.saturating_sub(1));
        let s = &a.scales;
        let c = &a.theme.color;
        let context = self.action_context();
        let links = [
            (
                "welcome-open-folder",
                ActionId::OpenFolder,
                "Open Folder",
                self.can_switch_project(ActionId::OpenFolder.spec(), cx),
            ),
            (
                "welcome-clone",
                ActionId::CloneRepository,
                "Clone Repository",
                true,
            ),
            ("welcome-settings", ActionId::Settings, "Settings", true),
            (
                "welcome-keymap",
                ActionId::KeyboardShortcuts,
                "Keymap",
                true,
            ),
        ];
        div()
            .debug_selector(|| "welcome".into())
            .flex()
            .flex_1()
            .min_h(length(s.space.step_0))
            .justify_center()
            .bg(color(c.surface_editor))
            .px(length(s.space.step_4))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(length(s.metric.welcome_width))
                    .py(length(s.space.step_8))
                    .gap(length(s.space.step_3))
                    .child(
                        div()
                            .text_size(length(s.typography.ui_lg.size))
                            .line_height(length(s.typography.ui_lg.line))
                            .font_weight(weight(&s.typography.ui_md_strong))
                            .child("Recent projects"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(length(s.space.step_2))
                            .children(links.map(|(id, action, label, handler)| {
                                welcome_link(
                                    id,
                                    action,
                                    label,
                                    action.spec().enabled(&context, handler),
                                    a,
                                )
                            })),
                    )
                    .when(count == 0, |el| {
                        el.child(
                            div()
                                .debug_selector(|| "welcome-empty".into())
                                .text_color(color(c.text_muted))
                                .child(welcome.state.empty_message()),
                        )
                    })
                    .when(count > 0, |el| {
                        el.child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h(length(s.space.step_0))
                                .child(
                                    uniform_list(
                                        "welcome-projects",
                                        count,
                                        cx.processor(
                                            move |_, range: std::ops::Range<usize>, _, cx| {
                                                let a = cx.global::<ThemeAdapter>();
                                                range
                                                    .map(|i| {
                                                        recent_row(i, &rows[i], i == selected, a)
                                                    })
                                                    .collect()
                                            },
                                        ),
                                    )
                                    .debug_selector(|| "welcome-projects".into())
                                    .size_full()
                                    .track_scroll(&welcome.scroll),
                                ),
                        )
                    }),
            )
    }
}

fn welcome_link(
    id: &'static str,
    action: ActionId,
    label: &'static str,
    enabled: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let s = &a.scales;
    let c = &a.theme.color;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .h(length(s.metric.toolbar_widget_height))
        .px(length(s.space.step_2))
        .rounded(length(s.radius.sm))
        .flex()
        .items_center()
        .bg(color(c.surface_raised))
        .text_color(color(if enabled {
            c.text_primary
        } else {
            c.text_disabled
        }))
        .when(enabled, |el| {
            el.hover(|style| style.bg(color(c.fill_hover)))
                .active(|style| style.bg(color(c.fill_active)))
                .on_click(move |_, window, cx| window.dispatch_action(actions::action(action), cx))
        })
        .child(label)
}

fn recent_row(index: usize, row: &Row, selected: bool, a: &ThemeAdapter) -> Stateful<Div> {
    let s = &a.scales;
    let c = &a.theme.color;
    let path = row.path.clone();
    div()
        .id(("welcome-row", index))
        .debug_selector(move || format!("welcome-row-{index}"))
        .w_full()
        .h(length(s.metric.tree_row_height))
        .px(length(s.space.step_1_5))
        .rounded(length(s.radius.sm))
        .flex()
        .items_center()
        .gap(length(s.space.step_1_5))
        .when(selected, |el| el.bg(color(c.fill_selected)))
        .when(!selected, |el| {
            el.hover(|style| style.bg(color(c.fill_hover)))
        })
        .on_click(move |_, window, cx| {
            window.dispatch_action(Box::new(OpenRecentProject { path: path.clone() }), cx)
        })
        .child(
            svg()
                .path("icons/folder.svg")
                .size(length(s.metric.icon_sm))
                .flex_shrink_0()
                .text_color(color(c.folder)),
        )
        .child(
            div()
                .min_w(length(s.space.step_0))
                .truncate()
                .child(single_line(&row.name)),
        )
        .children(row.parent.as_ref().map(|parent| {
            div()
                .min_w(length(s.space.step_0))
                .truncate()
                .text_color(color(c.text_muted))
                .child(single_line(parent))
        }))
}
