use gpui::{Context, Div, Stateful, div, prelude::*, svg};
use tempest_lsp::web::ServerKind;

use crate::{
    foundation::Foundation,
    state::{
        background_tasks::{Server, Task, tasks},
        status_items::count_label,
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length, tabular_figures},
    web_status::server_name,
};

pub(crate) const BACKGROUND_TASKS: &str = "status-item-background-tasks";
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
            .text_color(tint)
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
}
