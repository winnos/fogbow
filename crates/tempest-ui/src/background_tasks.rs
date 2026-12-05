use std::path::Path;

use gpui::{AnyElement, Context, Div, MouseButton, Pixels, Stateful, Window, div, prelude::*, svg};
use tempest_lsp::web::ServerKind;

use crate::{
    foundation::Foundation,
    state::{
        background_tasks::{Server, Task, tasks},
        dock::ToolWindowId,
        label::single_line,
        runs::RunId,
        status_items::count_label,
        tooltip::Content,
    },
    status_popover::{Kind, Panel},
    theme_adapter::{ThemeAdapter, color, length, tabular_figures},
    web_status::server_name,
};

pub(crate) const BACKGROUND_TASKS: &str = "status-item-background-tasks";
const EMPTY: &str = "No background tasks";
const WEB_SERVERS: [ServerKind; 6] = [
    ServerKind::Css,
    ServerKind::Html,
    ServerKind::Tailwind,
    ServerKind::Vue,
    ServerKind::Angular,
    ServerKind::Svelte,
];

impl Foundation {
    pub(crate) fn background_tasks<'a>(
        &'a self,
        cx: &'a Context<Self>,
    ) -> impl Iterator<Item = Task<'a>> {
        let typescript = Server {
            name: "TypeScript",
            state: self.lsp_status.state.as_ref(),
            progress: self.lsp_status.progress(),
        };
        let web = WEB_SERVERS.into_iter().map(move |kind| Server {
            name: server_name(kind),
            state: self.web_server_state(kind),
            progress: self.web_server_progress(kind),
        });
        tasks(
            self.index_walk_roots(cx),
            std::iter::once(typescript).chain(web),
            self.file_watchers.running_jobs(),
        )
    }

    pub(crate) fn background_tasks_item(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let count = self.background_tasks(cx).count();
        let tint = color(if count > 0 {
            a.theme.color.text_primary
        } else {
            a.theme.color.text_secondary
        });
        let element = div()
            .id(BACKGROUND_TASKS)
            .debug_selector(|| BACKGROUND_TASKS.into())
            .flex()
            .items_center()
            .justify_center()
            .gap(length(a.scales.space.step_1))
            .flex_shrink_0()
            .w(length(a.scales.metric.status_item_count_slot_width))
            .h_full()
            .cursor_pointer()
            .text_color(tint)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_background_tasks_popover(cx)))
            .child(
                svg()
                    .path("icons/activity.svg")
                    .size(length(a.scales.metric.icon_sm))
                    .text_color(tint),
            )
            .when(count > 0, |element| {
                element.child(
                    div()
                        .debug_selector(|| "status-item-background-tasks-count".into())
                        .font_features(tabular_figures())
                        .child(count_label(count)),
                )
            });
        self.tooltips.anchor(
            BACKGROUND_TASKS,
            Content::Text(format!("Background Tasks — {count} running")),
            element,
            a,
        )
    }

    pub(crate) fn toggle_background_tasks_popover(&mut self, cx: &mut Context<Self>) {
        if let Some(anchor) = self.tooltips.bounds_for(BACKGROUND_TASKS) {
            self.toggle_status_popover(Kind::BackgroundTasks, anchor, cx);
        }
    }

    pub(crate) fn render_background_tasks_popover(
        &self,
        panel: &Panel,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        panel.render(
            a,
            window,
            self.background_tasks(cx).count(),
            EMPTY,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let a = cx.global::<ThemeAdapter>();
                this.background_tasks(cx)
                    .enumerate()
                    .skip(range.start)
                    .take(range.len())
                    .map(|(index, task)| {
                        let (icon, path, console) = match task {
                            Task::Index(root) => ("icons/folder-tree.svg", Some(root), None),
                            Task::Starting(_) => ("icons/server.svg", None, None),
                            Task::Progress(..) => ("icons/activity.svg", None, None),
                            Task::Watcher { console, file, .. } => {
                                ("icons/square-terminal.svg", file, Some(console))
                            }
                        };
                        #[cfg(test)]
                        this.status_items
                            .task_rows_built
                            .set(this.status_items.task_rows_built.get() + 1);
                        TaskRow {
                            icon,
                            title: task.title(),
                            path: path.and_then(|path| this.background_task_path(path)),
                            console,
                        }
                        .render(index, a, cx)
                    })
                    .collect()
            }),
            cx.listener(|this, _, _, cx| {
                this.close_status_popover(cx);
                cx.stop_propagation();
            }),
        )
    }

    fn background_task_path(&self, path: &Path) -> Option<String> {
        let path = if path.is_relative() {
            path
        } else {
            let root = self.canonical_file_operation_root.as_deref()?;
            path.strip_prefix(root)
                .ok()
                .or_else(|| path.strip_prefix(self.project_root.as_deref()?).ok())?
        };
        (!path.as_os_str().is_empty()).then(|| single_line(&path.to_string_lossy()))
    }
}

struct TaskRow {
    icon: &'static str,
    title: String,
    path: Option<String>,
    console: Option<RunId>,
}

impl TaskRow {
    fn render(&self, index: usize, a: &ThemeAdapter, cx: &Context<Foundation>) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        div()
            .id(("background-task-row", index))
            .debug_selector(move || format!("background-task-row-{index}"))
            .flex()
            .items_center()
            .h(length(s.metric.menu_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .gap(length(s.space.step_2))
            .rounded(length(s.radius.sm))
            .text_size(length(s.typography.ui_sm.size))
            .text_color(color(c.text_primary))
            .hover(|style| style.bg(color(c.fill_hover)))
            .when_some(self.console, |row, console| {
                row.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.runs.model.get(console).is_some() {
                            this.close_status_popover(cx);
                            this.runs.model.activate(console);
                            this.show_tool_window(ToolWindowId::Run, window, cx);
                        }
                    }))
            })
            .child(
                svg()
                    .path(self.icon)
                    .size(length(s.metric.icon_sm))
                    .flex_shrink_0()
                    .text_color(color(c.text_secondary)),
            )
            .child(
                div()
                    .debug_selector({
                        let title = self.title.clone();
                        move || format!("background-task-title:{title}")
                    })
                    .flex_1()
                    .min_w(Pixels::ZERO)
                    .text_ellipsis()
                    .child(self.title.clone()),
            )
            .when_some(self.path.clone(), |row, path| {
                row.child(
                    div()
                        .debug_selector({
                            let path = path.clone();
                            move || format!("background-task-path:{path}")
                        })
                        .flex_1()
                        .min_w(Pixels::ZERO)
                        .text_ellipsis()
                        .text_color(color(c.text_muted))
                        .child(path),
                )
            })
    }
}
