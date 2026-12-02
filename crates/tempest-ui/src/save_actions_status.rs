use gpui::{AnyElement, Context, Div, Stateful, div, prelude::*, svg};

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dialog::Dialog,
        save_actions::{Outcome, State, Step, StepReport, StopReason},
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::CancelActionsOnSave.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::CancelActionsOnSave, _, cx| {
                    if ActionId::CancelActionsOnSave
                        .spec()
                        .enabled(&this.action_context(), true)
                        && let Some(id) = this.documents.active
                    {
                        this.cancel_save_actions(id, cx);
                    }
                }),
            )
        },
    )
}

impl Foundation {
    pub(crate) fn save_actions_action_context(&self, context: &mut ActionContext) {
        context.save_actions_running = self.documents.active().is_some_and(|doc| {
            self.saving_with_actions(doc.id)
                && doc.completion.showing.is_none()
                && doc.snippet.is_none()
        }) && !self.diagnostic_hover_visible()
            && self.signature.showing.is_none()
            && self.hunk_popup.is_none()
            && self.menu.is_none()
            && self.line_input.is_none()
            && !context.symbol_rename_active;
    }
}

#[derive(Clone, Copy)]
enum Warning {
    Failed,
    Skipped,
    Stopped(StopReason),
}

impl Warning {
    fn from_reports(reports: &[StepReport]) -> Option<Self> {
        if let Some(reason) = reports
            .iter()
            .rev()
            .find_map(|report| match report.outcome {
                Outcome::Stopped(reason) => Some(reason),
                _ => None,
            })
        {
            Some(Self::Stopped(reason))
        } else if reports
            .iter()
            .any(|report| matches!(report.outcome, Outcome::Failed(_)))
        {
            Some(Self::Failed)
        } else if reports
            .iter()
            .any(|report| matches!(report.outcome, Outcome::Skipped(_)))
        {
            Some(Self::Skipped)
        } else {
            None
        }
    }

    fn label(self) -> gpui::SharedString {
        match self {
            Self::Failed => "An action on save failed".into(),
            Self::Skipped => "An action on save was skipped".into(),
            Self::Stopped(StopReason::Cancelled) => "Actions on save stopped".into(),
            Self::Stopped(StopReason::FileChanged) => {
                "Actions on save stopped: the file changed".into()
            }
            Self::Stopped(StopReason::Interrupted(reason)) => {
                format!("Actions on save stopped: {reason}").into()
            }
        }
    }
}

impl Foundation {
    pub(crate) fn save_actions_status(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let id = self.documents.active?;
        match self.save_actions.get(&id)? {
            State::Running { step, run } => {
                let (position, total) = run.step_progress(*step);
                let label = format!("Save: {} ({position}/{total})", step_label(*step));
                let spacing = a.scales.space.step_1;
                let icon_size = a.scales.metric.icon_sm;
                let cancel_width = icon_size + 2. * spacing;
                let cancel = div()
                    .id("save-actions-cancel")
                    .debug_selector(|| "save-actions-cancel".into())
                    .px(length(spacing))
                    .rounded(length(a.scales.radius.sm))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .hover(|style| style.bg(color(a.theme.color.fill_hover)))
                    .child(
                        svg()
                            .path("icons/x.svg")
                            .size(length(icon_size))
                            .text_color(color(a.theme.color.text_secondary)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.documents.active == Some(id) {
                            this.cancel_save_actions(id, cx);
                        }
                    }));
                Some(
                    div()
                        .debug_selector(|| "save-actions-running".into())
                        .min_w(length(cancel_width + spacing))
                        .flex()
                        .items_center()
                        .gap(length(spacing))
                        .child(
                            div()
                                .debug_selector(|| label.clone())
                                .min_w(length(a.scales.space.step_0))
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .overflow_hidden()
                                .child(label),
                        )
                        .child(self.tooltips.anchor(
                            "save-actions-cancel",
                            Content::Text(ActionId::CancelActionsOnSave.spec().title.into()),
                            cancel,
                            a,
                        ))
                        .into_any_element(),
                )
            }
            State::Done { reports } => {
                let label = Warning::from_reports(reports)?.label();
                let warning = div()
                    .id("save-actions-warning")
                    .debug_selector(|| "save-actions-warning".into())
                    .min_w(length(a.scales.space.step_0))
                    .px(length(a.scales.space.step_1))
                    .rounded(length(a.scales.radius.sm))
                    .text_ellipsis()
                    .text_color(color(a.theme.color.diag_warning))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(a.theme.color.fill_hover)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.documents.active == Some(id) {
                            this.open_save_actions_report(cx);
                        }
                    }));
                Some(
                    self.tooltips
                        .anchor(
                            "save-actions-warning",
                            Content::Text("Show actions on save reports".into()),
                            warning,
                            a,
                        )
                        .into_any_element(),
                )
            }
        }
    }

    pub(crate) fn open_save_actions_report(&mut self, cx: &mut Context<Self>) {
        if self.action_context().dialog_open {
            return;
        }
        let Some(State::Done { reports }) = self
            .documents
            .active
            .and_then(|id| self.save_actions.get(&id))
        else {
            return;
        };
        if Warning::from_reports(reports).is_none() {
            return;
        }
        let body = reports
            .iter()
            .map(|report| {
                let outcome = match &report.outcome {
                    Outcome::Applied => "Applied".into(),
                    Outcome::Unchanged => "Unchanged".into(),
                    Outcome::Skipped(reason) => format!("Skipped: {reason}"),
                    Outcome::Failed(reason) => format!("Failed: {reason}"),
                    Outcome::Stopped(StopReason::Cancelled) => "Stopped: cancelled".into(),
                    Outcome::Stopped(StopReason::FileChanged) => "Stopped: the file changed".into(),
                    Outcome::Stopped(StopReason::Interrupted(reason)) => {
                        format!("Stopped: {reason}")
                    }
                };
                format!(
                    "{} — {} ({} ms)",
                    step_label(report.step),
                    outcome,
                    report.duration.as_millis()
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.replace_dialog(Some(Dialog::notice(REPORT_TITLE.into(), body)));
        cx.notify();
    }
}

fn step_label(step: Step) -> &'static str {
    match step {
        Step::OptimizeImports => "Optimize Imports",
        Step::EslintFix => "ESLint Fix",
        Step::StylelintFix => "Stylelint Fix",
        Step::Reformat => "Reformat",
        Step::Cleanup => "EditorConfig Cleanup",
    }
}

pub(crate) const REPORT_TITLE: &str = "Actions on Save";
