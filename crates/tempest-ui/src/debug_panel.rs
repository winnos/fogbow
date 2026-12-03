use std::cell::Cell;

use gpui::{prelude::*, *};
use tempest_dap::protocol::StackFrame;
use tempest_text::{Buffer, SelectionSet};

use crate::{
    actions,
    dock_panels::{empty_panel, header_control},
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    state::{
        actions::{ActionContext, ActionId},
        debug::{DebugAction, watch_id},
        dock::ToolWindowId,
        line_input::LineInput,
        measurement::Target,
        tooltip::Content,
        virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DebugTab {
    #[default]
    Debugger,
    Console,
    Breakpoints,
}

pub(crate) struct WatchEditor {
    pub(crate) input: LineInput,
    id: Option<u64>,
    focused: bool,
    scroll: Cell<f32>,
    bounds: Cell<Option<Bounds<Pixels>>>,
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
    (
        ActionId::DebugDetach,
        "debug-detach",
        "Detach — the process keeps running",
        "icons/unplug.svg",
    ),
];

impl Foundation {
    pub(crate) fn debug_action_context(&self, context: &mut ActionContext) {
        let controller = &self.debug.controller;
        context.debug_live = controller.can(DebugAction::Stop);
        context.debug_stopped = controller.can(DebugAction::Resume);
        context.debug_running = controller.can(DebugAction::Pause);
        context.debug_attached = controller.attached();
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
            (
                DebugTab::Breakpoints,
                "debug-tab-breakpoints",
                "Breakpoints",
            ),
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
                    if tab == DebugTab::Breakpoints {
                        this.show_breakpoints(window, cx);
                    } else {
                        this.debug.tab = tab;
                        this.focus_tool_window(ToolWindowId::Debug, window, cx);
                    }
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
            .when_some(self.debug.before_launch_status(), |view, status| {
                view.child(
                    div()
                        .debug_selector(|| "debug-before-launch-status".into())
                        .px(length(s.metric.dock_tab_padding_x))
                        .py(length(s.space.step_1))
                        .text_color(color(c.text_secondary))
                        .child(status),
                )
            })
            .child(match self.debug.tab {
                DebugTab::Debugger => self.debugger_view(a, cx),
                DebugTab::Console => self.debug_console_view(a, cx),
                DebugTab::Breakpoints => self.breakpoints_view(a, cx),
            })
            .into_any_element()
    }

    fn debugger_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let context = self.action_context();
        let controls = CONTROLS
            .iter()
            .filter(|&&(action, ..)| match action {
                ActionId::DebugStop => !context.debug_attached,
                ActionId::DebugDetach => context.debug_attached,
                _ => true,
            })
            .map(|&(action, id, title, icon)| {
                let enabled = action.spec().enabled(&context, true)
                    && (action != ActionId::DebugRestart
                        || self.debug.controller.can(DebugAction::Restart));
                let detach = action == ActionId::DebugDetach;
                let label = if detach { "Detach" } else { title };
                header_control(id, label, icon, enabled, a)
                    .when(detach, |el| {
                        self.tooltips.anchor(id, Content::Text(title.into()), el, a)
                    })
                    .when(enabled, |el| {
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
            .child(
                if !self.debug.controller.live()
                    && self.debug.controller.variables.is_empty()
                    && self.debug.watch_editor.is_none()
                {
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(empty_panel(ToolWindowId::Debug, a))
                        .child(self.add_watch_row(a, cx))
                        .into_any_element()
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
                },
            )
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
                                    this.focus_tool_window(ToolWindowId::Debug, window, cx);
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
                                this.focus_tool_window(ToolWindowId::Debug, window, cx);
                            }))
                    }),
            )
    }

    fn debug_variables_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> impl IntoElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let controller = &self.debug.controller;
        let rows = controller.variables.len();
        let add_at = controller
            .variables
            .rows()
            .iter()
            .take_while(|row| watch_id(&row.key).is_some())
            .count();
        let measuring = crate::measurement::record(|m| m.debug_vars.is_some()).unwrap_or(false);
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
                    rows + 1,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                if index == add_at {
                                    this.add_watch_row(cx.global::<ThemeAdapter>(), cx)
                                } else {
                                    this.debug_variable_row(index - usize::from(index > add_at), cx)
                                }
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .min_h(length(s.space.step_0))
                .w_full()
                .track_scroll(&self.debug.variables_scroll),
            )
            .when(measuring, |el| {
                let scroll = self.debug.variables_scroll.clone();
                el.relative().child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, _, _| {
                            let y = f32::from(scroll.0.borrow().base_handle.offset().y);
                            let at = crate::measurement::now();
                            crate::measurement::record(|m| {
                                if let Some(readings) = &mut m.debug_vars {
                                    readings.painted(y, rows, at);
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.watch_editor_focused() {
                    if this.watch_editor_key(event, window, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                if event.keystroke.modifiers.modified() {
                    return;
                }
                if this.debug_variables_key(&event.keystroke.key, window, cx) {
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
        let watch = (row.depth == 0).then(|| watch_id(&row.key)).flatten();
        if let Some(id) = watch
            && self
                .debug
                .watch_editor
                .as_ref()
                .is_some_and(|editor| editor.id == Some(id))
        {
            return self.watch_editor_row(a, cx);
        }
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
                    .when(row.expandable && variable.reference > 0, |el| {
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
            .children(watch.map(|id| {
                let error = self
                    .debug
                    .controller
                    .watch(id)
                    .and_then(|watch| match &watch.result {
                        Some(Err(message)) => Some(message),
                        _ => None,
                    });
                div()
                    .flex()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .items_center()
                    .justify_between()
                    .gap(length(s.space.step_2))
                    .child(
                        div()
                            .truncate()
                            .text_color(color(c.text_secondary))
                            .children(error.map(|message| format!("Error: {message}"))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .gap(length(s.space.step_2))
                            .children(
                                [
                                    ("Edit", "debug-watch-edit"),
                                    ("Remove", "debug-watch-remove"),
                                ]
                                .map(|(title, selector)| {
                                    div()
                                        .id((selector, id))
                                        .debug_selector(move || format!("{selector}-{id}"))
                                        .cursor_pointer()
                                        .text_color(color(c.text_secondary))
                                        .child(title)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if title == "Edit" {
                                                this.open_watch_editor(Some(id), window, cx);
                                            } else {
                                                this.remove_watch(id, window, cx);
                                            }
                                            cx.stop_propagation();
                                        }))
                                }),
                            ),
                    )
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_debug_variable(key.clone(), window, cx);
            }))
    }

    fn focus_debug_variable(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        self.debug.controller.variables.select(Some(key));
        self.focus_tool_window(ToolWindowId::Debug, window, cx);
        window.focus(&self.debug.variables_focus, cx);
    }

    fn toggle_debug_variable(&mut self, key: &Key, cx: &mut Context<Self>) {
        let commands = self.debug.controller.toggle_variable(key);
        self.send_debug_commands(commands, cx);
        cx.notify();
    }

    fn debug_variables_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let watch = self
            .debug
            .controller
            .variables
            .selected()
            .filter(|path| path.len() == 1)
            .and_then(watch_id);
        match (key, watch) {
            ("enter", Some(id)) => {
                self.open_watch_editor(Some(id), window, cx);
                return true;
            }
            ("delete" | "backspace", Some(id)) => {
                self.remove_watch(id, window, cx);
                return true;
            }
            _ => {}
        }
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
            self.debug.variables_scroll.scroll_to_item(
                self.debug_variable_list_index(index),
                ScrollStrategy::Nearest,
            );
        }
        cx.notify();
        true
    }

    pub(crate) fn debug_variable_list_index(&self, index: usize) -> usize {
        let row = &self.debug.controller.variables.rows()[index];
        index + usize::from(watch_id(&row.key).is_none())
    }

    pub(crate) fn watch_editor_focused(&self) -> bool {
        self.tool_window_focused(ToolWindowId::Debug)
            && self.debug.tab == DebugTab::Debugger
            && self.run_dialog.is_none()
            && self.clone_dialog.is_none()
            && !self.project_prompt_open
            && self
                .debug
                .watch_editor
                .as_ref()
                .is_some_and(|editor| editor.focused)
    }

    pub(crate) fn blur_watch_editor(&mut self) {
        if self.watch_editor_focused() {
            self.commit_composition();
        }
        if let Some(editor) = &mut self.debug.watch_editor
            && editor.focused
        {
            editor.focused = false;
            editor.input.composition = None;
            self.input.line_bounds = None;
        }
    }

    pub(crate) fn open_watch_editor(
        &mut self,
        id: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let expression = id
            .and_then(|id| self.debug.controller.watch(id))
            .map_or("", |watch| watch.expression.as_str());
        let input = LineInput {
            buffer: Buffer::new(expression),
            selections: SelectionSet::caret(expression.len()),
            ..Default::default()
        };
        self.commit_composition();
        self.debug.watch_editor = Some(WatchEditor {
            id,
            input,
            focused: false,
            scroll: Cell::default(),
            bounds: Cell::default(),
        });
        self.focus_watch_editor(window, cx);
    }

    fn focus_watch_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_tool_window(ToolWindowId::Debug, window, cx);
        let editor = self.debug.watch_editor.as_mut().unwrap();
        editor.focused = true;
        self.input.line_bounds = editor.bounds.get();
        window.focus(&self.debug.variables_focus, cx);
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.debug.variables_focus);
    }

    fn remove_watch(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.debug.controller.remove_watch(id);
        self.focus_tool_window(ToolWindowId::Debug, window, cx);
        if self
            .debug
            .watch_editor
            .as_ref()
            .is_some_and(|editor| editor.id == Some(id))
        {
            self.debug.watch_editor = None;
        }
        window.focus(&self.debug.variables_focus, cx);
    }

    fn watch_editor_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let marked = self
            .text_target()
            .is_some_and(|input| input.composition().is_some());
        match event.keystroke.key.as_str() {
            "enter" if marked => self.commit_composition(),
            "escape" if marked => self.clear_composition(),
            "escape" => {
                self.debug.watch_editor = None;
                self.input.line_bounds = None;
            }
            "enter" => {
                let editor = self.debug.watch_editor.as_ref().unwrap();
                let expression = editor.input.text().trim().to_owned();
                if !expression.is_empty() {
                    let editor = self.debug.watch_editor.take().unwrap();
                    let controller = &mut self.debug.controller;
                    let (id, commands) = match editor.id {
                        Some(id) => (id, controller.edit_watch(id, expression)),
                        None => controller.add_watch(expression),
                    };
                    if let Some(key) = controller.watch(id).map(|watch| watch.key()) {
                        self.focus_debug_variable(key, window, cx);
                    }
                    self.input.line_bounds = None;
                    self.send_debug_commands(commands, cx);
                }
            }
            _ if event.keystroke.modifiers.platform => return false,
            _ => return self.line_input_key(event, cx),
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.debug.variables_focus);
        true
    }

    fn add_watch_row(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        if self
            .debug
            .watch_editor
            .as_ref()
            .is_some_and(|editor| editor.id.is_none())
        {
            return self.watch_editor_row(a, cx);
        }
        let c = &a.theme.color;
        let s = &a.scales;
        div()
            .id("debug-watch-add")
            .debug_selector(|| "debug-watch-add".into())
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(length(s.metric.tree_row_height))
            .px(length(s.metric.dock_tab_padding_x))
            .gap(length(s.space.step_2))
            .text_color(color(c.text_secondary))
            .hover(|el| el.bg(color(c.fill_hover)))
            .cursor_pointer()
            .child(
                svg()
                    .path("icons/plus.svg")
                    .size(length(s.metric.icon_sm))
                    .text_color(color(c.text_secondary)),
            )
            .child("Add watch")
            .on_click(cx.listener(|this, _, window, cx| this.open_watch_editor(None, window, cx)))
    }

    fn watch_editor_row(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let c = &a.theme.color;
        let s = &a.scales;
        let owner = cx.entity();
        div()
            .id("debug-watch-editor")
            .debug_selector(|| "debug-watch-editor".into())
            .h(length(s.metric.tree_row_height))
            .border_b(length(s.border.hairline))
            .border_color(color(if self.watch_editor_focused() {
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
                            let editor = view.debug.watch_editor.as_ref()?;
                            let focused = view.watch_editor_focused();
                            let bounds = paint_query(
                                view,
                                QueryPaint {
                                    input: &editor.input,
                                    placeholder: "Watch expression",
                                    scroll: &editor.scroll,
                                    target: Target::LineInput {
                                        session: editor.id.unwrap_or_default(),
                                        revision: editor.input.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            editor.bounds.set(Some(bounds));
                            if focused {
                                view.input.line_bounds = Some(bounds);
                            }
                            focused.then(|| (view.debug.variables_focus.clone(), bounds))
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
                    if !this.watch_editor_focused() {
                        this.focus_watch_editor(window, cx);
                    }
                    this.commit_composition();
                    if let Some(index) = this.character_index_for_point(event.position, window, cx)
                        && let Some(input) = this.text_target_mut()
                    {
                        let byte = input.buffer.utf16_offset_to_byte(index);
                        input.select_pointer(byte, event.modifiers.shift, event.click_count);
                    }
                    this.reset_caret(cx);
                    window.notify_text_input_changed(&this.debug.variables_focus);
                    cx.stop_propagation();
                }),
            )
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
    let el = control!(
        el,
        DebugStop,
        Stop,
        ActionId::DebugStop.spec().enabled(context, true)
    );
    let el = control!(
        el,
        DebugDetach,
        Detach,
        ActionId::DebugDetach.spec().enabled(context, true)
    );
    el.when(ActionId::DebugAttach.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::DebugAttach, window, cx| {
            this.open_attach_picker(window, cx);
        }))
    })
}

#[cfg(test)]
mod tests {
    use crate::debug_tests::node_fixture;

    #[gpui::test]
    fn removing_the_watch_being_edited_closes_its_editor(cx: &mut gpui::TestAppContext) {
        let fixture = node_fixture(cx, true);
        let owner = fixture.view(cx);
        fixture
            .window
            .update(cx, |_, window, cx| {
                owner.update(cx, |view, cx| {
                    let (id, _) = view.debug.controller.add_watch("value".into());
                    view.open_watch_editor(Some(id), window, cx);
                    assert!(view.debug.watch_editor.is_some());

                    view.remove_watch(id, window, cx);
                    assert!(view.debug.controller.watch(id).is_none());
                    assert!(view.debug.watch_editor.is_none());
                    assert!(view.input.line_bounds.is_none());
                });
            })
            .unwrap();
    }
}
