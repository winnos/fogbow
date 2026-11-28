use std::{cell::Cell, rc::Rc};

use gpui::{prelude::*, *};
use tempest_dap::EvaluateContext;
use tempest_text::{Buffer, SelectionSet};

use crate::{
    anchored::AnchoredLayer,
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    state::{
        anchored::Side,
        debug::{DebugCommand, EvaluatePurpose},
        evaluate::{Evaluation, History, ValueResult},
        focus::FocusRegion,
        line_input::LineInput,
        measurement::Target,
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};

#[derive(Default)]
pub(crate) struct EvaluatePanel {
    pub(crate) launch: Option<u64>,
    pub(crate) input: LineInput,
    pub(crate) result: Option<ValueResult>,
    history: History,
    focused: bool,
    scroll: Cell<f32>,
    bounds: Cell<Option<Bounds<Pixels>>>,
}

impl EvaluatePanel {
    fn set_text(&mut self, text: &str) {
        self.input = LineInput {
            buffer: Buffer::new(text),
            selections: SelectionSet::caret(text.len()),
            ..Default::default()
        };
        self.scroll.set(0.);
    }
}

impl Foundation {
    pub(crate) fn evaluate_focused(&self) -> bool {
        self.debug.evaluate_panel.launch.is_some()
            && self.debug.evaluate_panel.focused
            && self.focus.owns(FocusRegion::Query)
            && self.line_input.is_none()
            && self.popup.is_none()
            && self.dialog.is_none()
            && self.run_dialog.is_none()
            && self.clone_dialog.is_none()
            && self.menu.is_none()
            && !self.project_prompt_open
    }

    pub(crate) fn open_evaluate_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_command(cx);
        self.commit_composition();
        self.debug.evaluate_panel.launch = Some(self.debug.controller.launch_id());
        self.focus_evaluate_panel(window, cx);
    }

    fn focus_evaluate_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_region(FocusRegion::Query, window, cx);
        self.debug.evaluate_panel.focused = true;
        self.input.line_bounds = self.debug.evaluate_panel.bounds.get();
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn blur_evaluate_panel(&mut self) {
        if self.evaluate_focused() {
            self.commit_composition();
            self.input.line_bounds = None;
        }
        let panel = &mut self.debug.evaluate_panel;
        panel.focused = false;
        panel.input.composition = None;
    }

    pub(crate) fn close_evaluate_panel(&mut self, cx: &mut Context<Self>) {
        let focused = self.evaluate_focused();
        let panel = &mut self.debug.evaluate_panel;
        panel.launch = None;
        panel.focused = false;
        panel.result = None;
        panel.history.reset_navigation();
        panel.set_text("");
        panel.bounds.set(None);
        if focused {
            self.focus.set(FocusRegion::Editor);
            self.input.line_bounds = None;
            self.reset_caret(cx);
        }
        cx.notify();
    }

    pub(crate) fn sync_evaluate_panel(&mut self, cx: &mut Context<Self>) {
        let controller = &self.debug.controller;
        let panel = &mut self.debug.evaluate_panel;
        if let Some(launch) = panel.launch {
            if !controller.live() || launch != controller.launch_id() {
                self.close_evaluate_panel(cx);
            } else if panel
                .result
                .as_ref()
                .is_some_and(|value| !value.evaluation.is_current(controller))
            {
                panel.result = None;
            }
        }
    }

    pub(crate) fn evaluate_panel_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let marked = self.debug.evaluate_panel.input.composition().is_some();
        match event.keystroke.key.as_str() {
            "enter" if marked => self.commit_composition(),
            "escape" if marked => self.clear_composition(),
            "escape" => self.close_evaluate_panel(cx),
            "enter" => self.submit_evaluate(cx),
            key @ ("up" | "down") if !marked && !event.keystroke.modifiers.platform => {
                let panel = &mut self.debug.evaluate_panel;
                let expression = if key == "up" {
                    panel.history.older(panel.input.text())
                } else {
                    panel.history.newer()
                };
                if let Some(expression) = expression.map(str::to_owned) {
                    panel.set_text(&expression);
                }
            }
            _ if event.keystroke.modifiers.platform => return false,
            _ => return self.line_input_key(event, cx),
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    pub(crate) fn submit_evaluate(&mut self, cx: &mut Context<Self>) {
        let expression = self.debug.evaluate_panel.input.text().trim().to_owned();
        if expression.is_empty() {
            return;
        }
        let purpose = EvaluatePurpose::Panel(self.debug.next_evaluation());
        if let Some(result) =
            self.evaluate_value(expression.clone(), purpose, EvaluateContext::Repl, cx)
        {
            let panel = &mut self.debug.evaluate_panel;
            panel.history.push(expression);
            panel.result = Some(result);
            cx.notify();
        }
    }

    pub(crate) fn render_evaluate_panel(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnchoredLayer> {
        let panel = &self.debug.evaluate_panel;
        panel.launch?;
        let area = self.hover_editor_area()?;
        let s = &a.scales;
        let c = &a.theme.color;
        let margin = s.space.step_2;
        let width = s
            .metric
            .evaluate_panel_width
            .min((area.width - 2. * margin).max(0.));
        let can_evaluate = self.debug.controller.evaluation_frame().is_some();
        let child = div()
            .id("evaluate-panel")
            .debug_selector(|| "evaluate-panel".into())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .w(length(width))
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .p(length(s.space.step_3))
            .bg(color(c.surface_raised))
            .rounded(length(s.radius.md))
            .border(length(a.theme.shadow.popover.ring.width))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .shadow(shadow(a.theme.shadow.popover))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(weight(&s.typography.ui_sm_strong))
                            .child("Evaluate Expression"),
                    )
                    .child(
                        div()
                            .id("evaluate-close")
                            .debug_selector(|| "evaluate-close".into())
                            .cursor_pointer()
                            .child(
                                svg()
                                    .path("icons/x.svg")
                                    .size(length(s.metric.icon_sm))
                                    .text_color(color(c.text_secondary)),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.close_evaluate_panel(cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_2))
                    .child(self.evaluate_field(a, cx))
                    .child(
                        div()
                            .id("evaluate-submit")
                            .px(length(s.space.step_2))
                            .py(length(s.space.step_1))
                            .rounded(length(s.radius.md))
                            .when(can_evaluate, |el| {
                                el.cursor_pointer()
                                    .hover(|el| el.bg(color(c.fill_hover)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if this.debug.evaluate_panel.input.composition().is_some()
                                            && this.evaluate_focused()
                                        {
                                            this.commit_composition();
                                            this.reset_caret(cx);
                                            window.notify_text_input_changed(&this.focus_handle);
                                        } else {
                                            this.submit_evaluate(cx);
                                        }
                                    }))
                            })
                            .when(!can_evaluate, |el| el.text_color(color(c.text_muted)))
                            .child("Evaluate"),
                    ),
            )
            .children(
                panel
                    .result
                    .as_ref()
                    .map(|result| self.render_value_result(result, a, cx)),
            )
            .children((!can_evaluate).then(|| {
                div()
                    .text_color(color(c.text_secondary))
                    .child("Pause in a stack frame to evaluate.")
            }));
        Some(AnchoredLayer {
            anchor: Rect {
                x: area.x + (area.width - width) / 2.,
                y: area.y,
                ..Default::default()
            },
            area,
            prefer: Side::Below,
            gap: s.metric.anchored_gap,
            margin,
            bounds: Rc::default(),
            child: child.into_any_element(),
        })
    }

    fn evaluate_field(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let owner = cx.entity();
        div()
            .id("evaluate-field")
            .debug_selector(|| "evaluate-field".into())
            .flex_1()
            .min_w(length(s.space.step_0))
            .h(length(s.metric.tree_row_height))
            .border(length(s.border.hairline))
            .border_color(color(if self.evaluate_focused() {
                c.focus_ring
            } else {
                c.border_subtle
            }))
            .bg(color(c.surface_editor))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let painted = owner.update(cx, |view, cx| {
                            let panel = &view.debug.evaluate_panel;
                            let bounds = paint_query(
                                view,
                                QueryPaint {
                                    input: &panel.input,
                                    placeholder: "Expression",
                                    scroll: &panel.scroll,
                                    target: Target::LineInput {
                                        session: panel.launch.unwrap_or_default(),
                                        revision: panel.input.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            panel.bounds.set(Some(bounds));
                            if view.evaluate_focused() {
                                view.input.line_bounds = Some(bounds);
                                Some((view.focus_handle.clone(), bounds))
                            } else {
                                None
                            }
                        });
                        if let Some((focus, bounds)) = painted {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, owner.clone()),
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if !this.evaluate_focused() {
                        this.commit_composition();
                        this.focus_evaluate_panel(window, cx);
                    }
                    this.commit_composition();
                    if let Some(index) = this.character_index_for_point(event.position, window, cx)
                        && let Some(input) = this.text_target_mut()
                    {
                        let byte = input.buffer.utf16_offset_to_byte(index);
                        input.select_pointer(byte, event.modifiers.shift, event.click_count);
                    }
                    this.reset_caret(cx);
                    window.notify_text_input_changed(&this.focus_handle);
                    cx.stop_propagation();
                }),
            )
    }

    pub(crate) fn render_value_result(
        &self,
        result: &ValueResult,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let evaluation = result.evaluation;
        div()
            .id("evaluate-result")
            .debug_selector(|| "evaluate-result".into())
            .max_h(length(
                s.metric.evaluate_result_max_rows * s.metric.tree_row_height,
            ))
            .overflow_y_scroll()
            .children(result.pending.then(|| {
                div()
                    .text_color(color(c.text_secondary))
                    .child("Evaluating…")
            }))
            .children(result.error.as_ref().map(|message| {
                div()
                    .debug_selector(|| "evaluate-error".into())
                    .text_color(color(c.text_primary))
                    .child(format!("Error: {message}"))
            }))
            .children(result.tree.rows().iter().enumerate().map(|(index, row)| {
                let variable = result.tree.get(&row.key).unwrap();
                let key = row.key.clone();
                let icon = if row.loading && row.expanded {
                    "icons/loader-circle.svg"
                } else if row.expanded {
                    "icons/chevron-down.svg"
                } else {
                    "icons/chevron-right.svg"
                };
                div()
                    .id(("evaluate-value", index))
                    .debug_selector(move || format!("evaluate-value-{index}"))
                    .flex()
                    .items_center()
                    .h(length(s.metric.tree_row_height))
                    .pl(length(row.depth as f32 * s.metric.debug_tree_indent))
                    .gap(length(s.space.step_2))
                    .child(
                        div()
                            .id(("evaluate-toggle", index))
                            .debug_selector(move || format!("evaluate-toggle-{index}"))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .w(length(s.metric.tree_chevron_box))
                            .h_full()
                            .when(row.expandable, |el| {
                                el.cursor_pointer()
                                    .child(
                                        svg()
                                            .path(icon)
                                            .size(length(s.metric.icon_sm))
                                            .text_color(color(c.text_secondary)),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_evaluated_value(evaluation, &key, cx);
                                        cx.stop_propagation();
                                    }))
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(color(c.debug_variable_name))
                            .child(variable.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(a.code_family())
                            .text_color(color(c.debug_variable_value))
                            .child(variable.value.clone()),
                    )
                    .children(variable.type_name.clone().map(|name| {
                        div()
                            .truncate()
                            .text_color(color(c.debug_variable_type))
                            .child(name)
                    }))
            }))
    }

    pub(crate) fn evaluate_value(
        &mut self,
        expression: String,
        purpose: EvaluatePurpose,
        context: EvaluateContext,
        cx: &mut Context<Self>,
    ) -> Option<ValueResult> {
        let (ticket, frame) = self.debug.controller.evaluation_frame()?;
        self.send_debug_commands(
            vec![DebugCommand::Evaluate {
                ticket,
                frame,
                purpose,
                expression: expression.clone(),
                context,
            }],
            cx,
        );
        Some(ValueResult::new(
            Evaluation {
                ticket,
                frame,
                purpose,
            },
            expression,
        ))
    }

    pub(crate) fn value_result_mut(&mut self, evaluation: Evaluation) -> Option<&mut ValueResult> {
        if !evaluation.is_current(&self.debug.controller) {
            return None;
        }
        match evaluation.purpose {
            EvaluatePurpose::Panel(_) => self.debug.evaluate_panel.result.as_mut(),
            EvaluatePurpose::Quick(_) | EvaluatePurpose::Hover(_) => self.value_hover_mut(),
            EvaluatePurpose::Console(_) => None,
            _ => None,
        }
        .filter(|value| value.evaluation == evaluation)
    }

    fn toggle_evaluated_value(
        &mut self,
        evaluation: Evaluation,
        key: &crate::state::virtual_tree::Key,
        cx: &mut Context<Self>,
    ) {
        if let Some(value) = self.value_result_mut(evaluation) {
            let command = value.toggle(key);
            self.send_debug_commands(command.into_iter().collect(), cx);
            cx.notify();
        }
    }
}
