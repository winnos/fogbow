use gpui::{prelude::*, *};
use tempest_dap::protocol::StackFrame;

use crate::{
    actions,
    dock_panels::{empty_panel, header_control},
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        debug::DebugAction,
        dock::ToolWindowId,
        focus::FocusRegion,
        virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DebugTab {
    #[default]
    Debugger,
    Console,
}

const CONTROLS: &[(ActionId, &str, &str, &str)] = &[
    (
        ActionId::DebugResume,
        "debug-resume",
        "Resume",
        "icons/play.svg",
    ),
    (
        ActionId::DebugPause,
        "debug-pause",
        "Pause",
        "icons/pause.svg",
    ),
    (
        ActionId::DebugStepOver,
        "debug-step-over",
        "Step Over",
        "icons/redo-dot.svg",
    ),
    (
        ActionId::DebugStepInto,
        "debug-step-into",
        "Step Into",
        "icons/arrow-down-to-dot.svg",
    ),
    (
        ActionId::DebugStepOut,
        "debug-step-out",
        "Step Out",
        "icons/arrow-up-from-dot.svg",
    ),
    (
        ActionId::DebugRestart,
        "debug-restart",
        "Restart",
        "icons/refresh-cw.svg",
    ),
    (
        ActionId::DebugStop,
        "debug-stop",
        "Stop",
        "icons/square.svg",
    ),
];

impl Foundation {
    pub(crate) fn debug_action_context(&self, context: &mut ActionContext) {
        let controller = &self.debug.controller;
        context.debug_live = controller.can(DebugAction::Stop);
        context.debug_stopped = controller.can(DebugAction::Resume);
        context.debug_running = controller.can(DebugAction::Pause);
    }

    pub(crate) fn debug_frames(&self) -> &[StackFrame] {
        self.debug.controller.frames()
    }

    fn invoke_debug_control(&mut self, id: ActionId, action: DebugAction, cx: &mut Context<Self>) {
        if id.spec().enabled(&self.action_context(), true) {
            self.debug_act(action);
            cx.notify();
        }
    }

    pub(crate) fn debug_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let tabs = [
            (DebugTab::Debugger, "debug-tab-debugger", "Debugger"),
            (DebugTab::Console, "debug-tab-console", "Console"),
        ]
        .map(|(tab, id, title)| {
            let selected = self.debug.tab == tab;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex()
                .items_center()
                .px(length(s.metric.dock_tab_padding_x))
                .h_full()
                .text_color(color(if selected {
                    c.text_primary
                } else {
                    c.text_secondary
                }))
                .when(selected, |el| el.bg(color(c.fill_active)))
                .when(!selected, |el| {
                    el.hover(|style| style.bg(color(c.fill_hover)))
                })
                .cursor_pointer()
                .child(title)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.debug.tab = tab;
                    this.focus_region(FocusRegion::Dock, window, cx);
                }))
        });
        div()
            .debug_selector(|| "debug-window".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .h(length(s.metric.debug_toolbar_height))
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .children(tabs),
            )
            .child(match self.debug.tab {
                DebugTab::Debugger => self.debugger_view(a, cx),
                DebugTab::Console => self.debug_console_view(a),
            })
            .into_any_element()
    }

    fn debugger_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let context = self.action_context();
        let controls = CONTROLS.iter().map(|&(action, id, title, icon)| {
            let enabled = action.spec().enabled(&context, true);
            header_control(id, title, icon, enabled, a).when(enabled, |el| {
                el.on_click(move |_, window, cx| {
                    window.dispatch_action(actions::action(action), cx)
                })
            })
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .child(
                div()
                    .id("debug-toolbar")
                    .debug_selector(|| "debug-toolbar".into())
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .h(length(s.metric.debug_toolbar_height))
                    .px(length(s.space.step_2))
                    .gap(length(s.space.step_1))
                    .overflow_x_scroll()
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .children(controls),
            )
            .child(if !self.debug.controller.live() {
                empty_panel(ToolWindowId::Debug, a)
            } else {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(length(s.space.step_0))
                    .children(self.debug_thread_selector(a, cx))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h(length(s.space.step_0))
                            .child(self.debug_frames_view(a, cx))
                            .child(self.debug_variables_view(a, cx)),
                    )
                    .into_any_element()
            })
            .into_any_element()
    }

    fn debug_thread_selector(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Option<AnyElement> {
        let controller = &self.debug.controller;
        let threads = controller.stopped_threads();
        let has_child = controller
            .state
            .sessions
            .iter()
            .any(|session| session.parent.is_some() && !session.ended);
        if threads.is_empty() || (threads.len() == 1 && !has_child) {
            return None;
        }
        let c = &a.theme.color;
        let s = &a.scales;
        Some(
            div()
                .id("debug-threads")
                .debug_selector(|| "debug-threads".into())
                .flex()
                .flex_shrink_0()
                .items_center()
                .h(length(s.metric.debug_toolbar_height))
                .px(length(s.metric.dock_tab_padding_x))
                .gap(length(s.space.step_2))
                .overflow_x_scroll()
                .border_b(length(s.border.hairline))
                .border_color(color(c.border_subtle))
                .child(div().text_color(color(c.text_secondary)).child("Threads"))
                .children(
                    threads
                        .into_iter()
                        .enumerate()
                        .map(|(index, (session_id, thread))| {
                            let thread_id = thread.id;
                            let name = if thread.name.is_empty() {
                                format!("Thread {thread_id}")
                            } else {
                                thread.name
                            };
                            let session = &controller.state.session(session_id).unwrap().name;
                            let label = if session.is_empty() {
                                name
                            } else {
                                format!("{session} / {name}")
                            };
                            let selected =
                                controller.active_thread() == Some((session_id, thread_id));
                            div()
                                .id(("debug-thread", index))
                                .debug_selector(move || format!("debug-thread-{index}"))
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .h_full()
                                .px(length(s.space.step_2))
                                .text_color(color(c.text_primary))
                                .when(selected, |el| el.bg(color(c.fill_selected)))
                                .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
                                .cursor_pointer()
                                .child(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let commands =
                                        this.debug.controller.select_thread(session_id, thread_id);
                                    this.send_debug_commands(commands, cx);
                                    this.focus_region(FocusRegion::Dock, window, cx);
                                }))
                        }),
                )
                .into_any_element(),
        )
    }

    fn debug_frames_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> impl IntoElement {
        let c = &a.theme.color;
        let s = &a.scales;
        div()
            .id("debug-frames")
            .debug_selector(|| "debug-frames".into())
            .flex()
            .flex_col()
            .min_h(length(s.space.step_0))
            .w(length(s.metric.debug_frames_width))
            .overflow_y_scroll()
            .border_r(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .px(length(s.metric.dock_tab_padding_x))
            .py(length(s.space.step_2))
            .gap(length(s.space.step_1))
            .child(div().text_color(color(c.text_secondary)).child("Frames"))
            .children(
                self.debug_frames()
                    .iter()
                    .enumerate()
                    .map(|(index, frame)| {
                        let id = frame.id;
                        let selected = self
                            .debug
                            .controller
                            .selected_frame()
                            .is_some_and(|frame| frame.id == id);
                        let location = frame
                            .source
                            .as_ref()
                            .and_then(|source| {
                                source.name.as_deref().or_else(|| {
                                    std::path::Path::new(source.path.as_deref()?)
                                        .file_name()?
                                        .to_str()
                                })
                            })
                            .map(|name| format!("{name}:{}", frame.line));
                        div()
                            .id(("debug-frame", index))
                            .debug_selector(move || format!("debug-frame-{index}"))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(length(s.space.step_2))
                            .h(length(s.metric.debug_toolbar_height))
                            .flex_shrink_0()
                            .px(length(s.space.step_2))
                            .rounded(length(s.radius.sm))
                            .text_color(color(c.text_primary))
                            .when(selected, |el| el.bg(color(c.fill_selected)))
                            .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
                            .cursor_pointer()
                            .child(div().truncate().child(frame.name.clone()))
                            .children(location.map(|label| {
                                div()
                                    .truncate()
                                    .text_color(color(c.text_secondary))
                                    .child(label)
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let commands = this.debug.controller.select_frame(id);
                                this.send_debug_commands(commands, cx);
                                this.focus_region(FocusRegion::Dock, window, cx);
                            }))
                    }),
            )
    }

    fn debug_variables_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> impl IntoElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let controller = &self.debug.controller;
        div()
            .id("debug-variables")
            .debug_selector(|| "debug-variables".into())
            .track_focus(&self.debug.variables_focus)
            .flex()
            .flex_col()
            .flex_1()
            .min_w(length(s.space.step_0))
            .pt(length(s.space.step_2))
            .child(
                div()
                    .px(length(s.metric.dock_tab_padding_x))
                    .text_color(color(c.text_secondary))
                    .child("Variables"),
            )
            .when(controller.scopes_pending, |el| {
                el.child(
                    div()
                        .px(length(s.metric.dock_tab_padding_x))
                        .text_color(color(c.text_secondary))
                        .child("Loading scopes…"),
                )
            })
            .child(
                uniform_list(
                    "debug-variable-list",
                    controller.variables.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| this.debug_variable_row(index, cx))
                            .collect()
                    }),
                )
                .flex_1()
                .min_h(length(s.space.step_0))
                .w_full()
                .track_scroll(&self.debug.variables_scroll),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                if this.debug_variables_key(&event.keystroke.key, cx) {
                    cx.stop_propagation();
                }
            }))
    }

    fn debug_variable_row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let tree = &self.debug.controller.variables;
        let row = &tree.rows()[index];
        let variable = tree.get(&row.key).unwrap();
        let selected = tree.selected() == Some(&row.key);
        let key = row.key.clone();
        let toggle_key = key.clone();
        let icon = if row.loading && row.expanded {
            "icons/loader-circle.svg"
        } else if row.expanded {
            "icons/chevron-down.svg"
        } else {
            "icons/chevron-right.svg"
        };
        div()
            .id(("debug-variable", index))
            .debug_selector(move || format!("debug-variable-{index}"))
            .flex()
            .items_center()
            .h(length(s.metric.tree_row_height))
            .pl(length(
                s.metric.dock_tab_padding_x + row.depth as f32 * s.metric.debug_tree_indent,
            ))
            .pr(length(s.metric.dock_tab_padding_x))
            .gap(length(s.space.step_2))
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
            .child(
                div()
                    .id(("debug-variable-toggle", index))
                    .debug_selector(move || format!("debug-variable-toggle-{index}"))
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
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus_debug_variable(toggle_key.clone(), window, cx);
                                this.toggle_debug_variable(&toggle_key, cx);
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
            .children((!variable.value.is_empty()).then(|| {
                div()
                    .truncate()
                    .font_family(a.code_family())
                    .text_color(color(c.debug_variable_value))
                    .child(variable.value.clone())
            }))
            .children(variable.type_name.clone().map(|name| {
                div()
                    .truncate()
                    .text_color(color(c.debug_variable_type))
                    .child(name)
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_debug_variable(key.clone(), window, cx);
            }))
    }

    fn focus_debug_variable(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        self.debug.controller.variables.select(Some(key));
        self.focus_region(FocusRegion::Dock, window, cx);
        window.focus(&self.debug.variables_focus, cx);
    }

    fn toggle_debug_variable(&mut self, key: &Key, cx: &mut Context<Self>) {
        let commands = self.debug.controller.toggle_variable(key);
        self.send_debug_commands(commands, cx);
        cx.notify();
    }

    fn debug_variables_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let tree = &mut self.debug.controller.variables;
        match key {
            "up" => tree.move_selection(-1),
            "down" => tree.move_selection(1),
            "left" | "right" | "enter" | "space" => {
                let Some(row) = tree
                    .rows()
                    .iter()
                    .find(|row| Some(&row.key) == tree.selected())
                else {
                    return false;
                };
                let mut selected = row.key.clone();
                match key {
                    "left" if !row.expanded => {
                        selected.pop();
                        if !selected.is_empty() {
                            tree.select(Some(selected));
                        }
                    }
                    "right" if row.expanded => {
                        if let Some(child) = tree.rows().iter().find(|row| {
                            row.key.len() == selected.len() + 1 && row.key.starts_with(&selected)
                        }) {
                            tree.select(Some(child.key.clone()));
                        }
                    }
                    _ => self.toggle_debug_variable(&selected, cx),
                }
            }
            _ => return false,
        }
        let tree = &self.debug.controller.variables;
        if let Some(index) = tree
            .rows()
            .iter()
            .position(|row| Some(&row.key) == tree.selected())
        {
            self.debug
                .variables_scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
        true
    }

    fn debug_console_view(&self, a: &ThemeAdapter) -> AnyElement {
        let output: String = self
            .debug
            .controller
            .console()
            .map(|entry| entry.text.as_str())
            .collect();
        if output.is_empty() && !self.debug.controller.live() {
            return empty_panel(ToolWindowId::Debug, a);
        }
        div()
            .id("debug-console")
            .debug_selector(|| "debug-console".into())
            .flex_1()
            .min_h(length(a.scales.space.step_0))
            .overflow_y_scroll()
            .bg(color(a.theme.color.surface_editor))
            .text_color(color(a.theme.color.text_primary))
            .px(length(a.scales.metric.dock_tab_padding_x))
            .py(length(a.scales.space.step_2))
            .font_family(a.code_family())
            .child(output)
            .into_any_element()
    }
}

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    debugging: bool,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    // Keep contextual keystrokes consumed while the session is live, even
    // when the current phase cannot accept a step or resume request.
    macro_rules! control {
        ($el:expr, $id:ident, $action:ident, $enabled:expr) => {
            $el.when($enabled, |el| {
                el.on_action(cx.listener(|this, _: &actions::$id, _, cx| {
                    this.invoke_debug_control(ActionId::$id, DebugAction::$action, cx);
                }))
            })
        };
    }
    let el = el.when(ActionId::Debug.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::Debug, window, cx| {
            this.toggle_tool_window(ToolWindowId::Debug, window, cx);
        }))
    });
    let el = control!(el, DebugResume, Resume, debugging);
    let el = control!(
        el,
        DebugPause,
        Pause,
        ActionId::DebugPause.spec().enabled(context, true)
    );
    let el = control!(el, DebugStepOver, StepOver, debugging);
    let el = control!(el, DebugStepInto, StepInto, debugging);
    let el = control!(el, DebugStepOut, StepOut, debugging);
    let el = control!(
        el,
        DebugRestart,
        Restart,
        ActionId::DebugRestart.spec().enabled(context, true)
    );
    control!(
        el,
        DebugStop,
        Stop,
        ActionId::DebugStop.spec().enabled(context, true)
    )
}
