//! Commands and controls over the active document's diagnostics.
use crate::{
    foundation::Foundation,
    state::{actions::ActionId, diagnostics::Severity, problems, tooltip::Content},
    theme_adapter::{ThemeAdapter, color, length, rotation},
};
use gpui::{prelude::*, *};

impl Foundation {
    pub(crate) fn problem_counts(&self) -> problems::Counts {
        self.documents
            .active()
            .map_or_else(Default::default, |doc| {
                self.problems.borrow_mut().counts(doc.id, &doc.diagnostics)
            })
    }

    pub(crate) fn problem_widget(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let counts = self.problem_counts();
        if counts.errors == 0 && counts.warnings == 0 {
            return None;
        }
        let s = &a.scales;
        let c = &a.theme.color;
        let mut widget = div()
            .id("problems-widget")
            .debug_selector(|| "problems-widget".into())
            .absolute()
            .top(length(s.space.step_2))
            .right(length(s.metric.scrollbar_width + s.space.step_2))
            .h(length(s.metric.problems_widget_height))
            .px(length(s.space.step_1_5))
            .gap(length(s.space.step_1))
            .flex()
            .items_center()
            .bg(color(c.surface_raised))
            .border(length(s.border.hairline))
            .border_color(color(c.border_default))
            .rounded(length(s.radius.sm))
            .text_size(length(s.typography.ui_sm.size))
            .line_height(length(s.typography.ui_sm.line))
            .text_color(color(c.text_secondary))
            .font_features(crate::theme_adapter::tabular_figures())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (id, severity, count) in [
            ("problems-error-count", Severity::Error, counts.errors),
            ("problems-warning-count", Severity::Warning, counts.warnings),
        ] {
            widget = widget.child(
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1))
                    .h_full()
                    .rounded(length(s.radius.sm))
                    .hover(|style| {
                        style
                            .bg(color(c.fill_hover))
                            .text_color(color(c.text_primary))
                    })
                    .active(|style| style.bg(color(c.fill_active)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.next_problem(cx);
                    }))
                    .child(
                        svg()
                            .path(severity.icon())
                            .size(length(s.metric.icon_sm))
                            .text_color(color(severity.color(c))),
                    )
                    .child(count.to_string()),
            );
        }
        for (id, action, turns) in [
            ("problems-previous", ActionId::PreviousProblem, 0.5),
            ("problems-next", ActionId::NextProblem, 0.),
        ] {
            let button = div()
                .id(id)
                .debug_selector(move || id.into())
                .group(id)
                .size(length(s.metric.problems_widget_button))
                .flex()
                .items_center()
                .justify_center()
                .rounded(length(s.radius.sm))
                .text_color(color(c.text_secondary))
                .hover(|style| {
                    style
                        .bg(color(c.fill_hover))
                        .text_color(color(c.text_primary))
                })
                .active(|style| style.bg(color(c.fill_active)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if action == ActionId::PreviousProblem {
                        this.previous_problem(cx);
                    } else {
                        this.next_problem(cx);
                    }
                }))
                .child(
                    svg()
                        .path("icons/chevron-down.svg")
                        .size(length(s.metric.icon_sm))
                        .text_color(color(c.text_secondary))
                        .group_hover(id, |style| style.text_color(color(c.text_primary)))
                        .with_transformation(rotation(turns)),
                );
            widget = widget.child(self.tooltips.anchor(id, Content::Action(action), button, a));
        }
        Some(widget)
    }

    pub fn next_problem(&mut self, cx: &mut Context<Self>) -> bool {
        self.step_problem(false, cx)
    }
    pub fn previous_problem(&mut self, cx: &mut Context<Self>) -> bool {
        self.step_problem(true, cx)
    }
    fn step_problem(&mut self, previous: bool, cx: &mut Context<Self>) -> bool {
        let action = if previous {
            ActionId::PreviousProblem
        } else {
            ActionId::NextProblem
        };
        if !action.spec().enabled(&self.action_context(), true) || self.menu.is_some() {
            return false;
        }
        self.commit_composition();
        if self.line_input.is_some() {
            self.close_line_input(cx);
        }
        self.flush_pending_command(cx);
        let doc = self.documents.active().unwrap();
        let Some(buffer) = doc.buffer.as_ref() else {
            return false;
        };
        let Some(diagnostic) = problems::step(
            &doc.diagnostics.entries,
            doc.selections.selections[0].head,
            previous,
            |byte| crate::state::input::landing(buffer, byte),
        )
        .cloned() else {
            return false;
        };
        let document = doc.id;
        self.break_edit_run();
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        self.close_signature();
        self.place_navigation(document, diagnostic.range.start, cx);
        self.show_problem_hover(diagnostic, cx);
        let owner = cx.entity().downgrade();
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let _ = cx.update_window(handle, |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| this.focus_editor(window, cx));
                });
            }
        });
        self.notify_selection_changed(cx);
        true
    }
}

impl Foundation {
    pub fn arrange_problems_scene(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let byte = doc.selections.selections[0].head;
        self.select_at(byte, false, false, cx);
        self.arrange_problems_scene_ready(false)
    }

    pub fn arrange_problems_scene_ready(&self, deprecated: bool) -> bool {
        self.documents.active().is_some_and(|doc| {
            doc.diagnostics.revision > 0
                && !doc.diagnostics.entries.is_empty()
                && if deprecated {
                    doc.diagnostics
                        .entries
                        .iter()
                        .any(|diagnostic| diagnostic.deprecated)
                } else {
                    let counts = self.problem_counts();
                    counts.errors + counts.warnings > 0
                }
        })
    }
}
