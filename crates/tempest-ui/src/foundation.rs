use crate::{
    specimen,
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use gpui_component::{
    list::ListItem,
    tree::{TreeItem, TreeState, tree},
};

pub struct Foundation {
    tree: Entity<TreeState>,
    specimen: bool,
    font_sample_recorded: bool,
}
impl Foundation {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| {
            TreeState::new(cx).items(
                (0..3)
                    .map(|ix| TreeItem::new(format!("row-{ix}"), format!("Probe row {ix}")))
                    .collect::<Vec<_>>(),
            )
        });
        Self {
            tree,
            specimen: false,
            font_sample_recorded: false,
        }
    }
    pub fn show_specimen(&mut self, cx: &mut Context<Self>) {
        self.specimen = true;
        cx.notify();
    }
}
impl Render for Foundation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = cx.global::<ThemeAdapter>();
        if self.specimen {
            if !self.font_sample_recorded {
                specimen::record_font_runs(a, window, cx);
                self.font_sample_recorded = true;
            }
            return specimen::render(a);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(color(a.theme.color.surface_chrome))
            .text_color(color(a.theme.color.text_primary))
            .font_family(a.ui_family())
            .text_size(length(a.scales.typography.ui_md.size))
            .line_height(length(a.scales.typography.ui_md.line))
            .child(
                div()
                    .h(length(a.scales.metric.titlebar_height))
                    .pl(length(a.scales.space.step_8 * 3.))
                    .child("Tempest — native foundation probe"),
            )
            .child(
                div()
                    .h(length(a.scales.metric.tree_row_height * 3.))
                    .child(tree(&self.tree, |ix, entry, _, _, _| {
                        ListItem::new(ix).child(entry.item().label.clone())
                    })),
            )
            .child(specimen::VIETNAMESE_SAMPLE)
    }
}
