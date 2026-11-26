use gpui::{prelude::*, *};
use tempest_dap::protocol::StackFrame;

use crate::{
    actions,
    dock_panels::{empty_panel, header_control},
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        debug::{DebugAction, Phase},
        dock::ToolWindowId,
        focus::FocusRegion,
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
        let controller = &self.debug.controller;
        let Some(session) = controller
            .selected_session()
            .filter(|_| controller.phase == Phase::Stopped)
        else {
            return &[];
        };
        session
            .stopped
            .as_ref()
            .and_then(|stop| {
                stop.thread_id
                    .or_else(|| session.threads.first().map(|thread| thread.id))
            })
            .and_then(|thread| session.frames.get(&thread))
            .map_or(&[], Vec::as_slice)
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
                DebugTab::Debugger => self.debugger_view(a),
                DebugTab::Console => self.debug_console_view(a),
            })
            .into_any_element()
    }

    fn debugger_view(&self, a: &ThemeAdapter) -> AnyElement {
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
        let frames = self.debug_frames();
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
                    .id("debug-frames")
                    .debug_selector(|| "debug-frames".into())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(length(s.space.step_0))
                    .w(length(s.metric.debug_frames_width))
                    .max_w_full()
                    .overflow_y_scroll()
                    .border_r(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .px(length(s.metric.dock_tab_padding_x))
                    .py(length(s.space.step_2))
                    .gap(length(s.space.step_1))
                    .child(div().text_color(color(c.text_secondary)).child("Frames"))
                    .children(frames.iter().enumerate().map(|(index, frame)| {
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
                            .debug_selector(move || format!("debug-frame-{index}"))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(length(s.space.step_2))
                            .h(length(s.metric.debug_toolbar_height))
                            .flex_shrink_0()
                            .text_color(color(c.text_primary))
                            .child(div().truncate().child(frame.name.clone()))
                            .children(location.map(|label| {
                                div()
                                    .truncate()
                                    .text_color(color(c.text_secondary))
                                    .child(label)
                            }))
                    }))
                    .into_any_element()
            })
            .into_any_element()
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
