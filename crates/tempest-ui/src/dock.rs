use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::ActionId,
        dock::{Limits, TOOL_WINDOWS, ToolWindowId},
        focus::FocusRegion,
        stripe::BUTTONS,
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};

struct DockResize;

impl Foundation {
    pub(crate) fn deactivate_dock_panel(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dock.visible {
            crate::dock_panels::deactivate(self, self.dock.active, window, cx);
        }
    }

    pub(crate) fn dock_focused(&self) -> bool {
        self.dock.visible
            && self.focus.owns(FocusRegion::Dock)
            && self.line_input.is_none()
            && self.menu.is_none()
            && self.popup.is_none()
            && self.dialog.is_none()
            && !self.quit_started
    }

    pub(crate) fn toggle_tool_window(
        &mut self,
        id: ToolWindowId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if id == ToolWindowId::RefactorPreview
            && self.dock.visible
            && self.dock.active == id
            && self.focus.owns(FocusRegion::Dock)
        {
            self.hide_tool_window(window, cx);
            return;
        }
        if id != self.dock.active || self.focus.owns(FocusRegion::Dock) {
            self.deactivate_dock_panel(window, cx);
        }
        self.dock.toggle(id, &mut self.focus);
        self.tooltips.hide_on_input();
        if self.dock.visible {
            self.focus_dock(window, cx);
        } else {
            self.focus_editor(window, cx);
        }
    }

    pub(crate) fn hide_tool_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let owned_focus = self.focus.owns(FocusRegion::Dock);
        self.deactivate_dock_panel(window, cx);
        if self.dock.active == ToolWindowId::RefactorPreview {
            // A switched-away preview still has a tab. Hiding it while active
            // closes it and drops the held reply.
            if self.refactor.preview.is_some() {
                self.refactor.cancel_pending_preview();
            }
            self.dock.active = ToolWindowId::Terminal;
        }
        self.dock.hide(&mut self.focus);
        self.tooltips.hide_on_input();
        if owned_focus {
            self.focus_editor(window, cx);
        } else {
            cx.notify();
        }
    }

    fn focus_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_tree_edit(cx);
        self.focus_region(FocusRegion::Dock, window, cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn dock_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.dock_focused() {
            return false;
        }
        if self.terminal_focused() {
            return self.terminal_key(event, window, cx)
                || actions::dock_blocks_keystroke(&event.keystroke, cx);
        }
        let key = &event.keystroke;
        if crate::dock_panels::console_key(self, key, cx) {
            return true;
        }
        if key.key == "escape" && key.modifiers == Modifiers::default() {
            self.focus_editor(window, cx);
            window.notify_text_input_changed(&self.focus_handle);
            return true;
        }
        // NoAction suppresses toolkit dispatch. Consume the raw event too, since
        // macOS otherwise tries the native menu key equivalent.
        actions::dock_blocks_keystroke(key, cx)
    }

    fn dock_limits(a: &ThemeAdapter, window: &Window) -> (f32, Limits) {
        let metric = &a.scales.metric;
        (
            f32::from(window.viewport_size().height)
                - metric.titlebar_height
                - metric.statusbar_height,
            Limits {
                min: metric.dock_height_min,
                editor_min: metric.dock_editor_min_height,
            },
        )
    }

    pub(crate) fn resize_dock(&mut self, height: f32, a: &ThemeAdapter, window: &Window) {
        let (body, limits) = Self::dock_limits(a, window);
        self.dock.resize(height, body, limits);
    }

    fn drag_dock(&mut self, window: &Window, cx: &mut Context<Self>) {
        let a = cx.global::<ThemeAdapter>();
        let height = f32::from(window.viewport_size().height - window.mouse_position().y)
            - a.scales.metric.statusbar_height
            + a.scales.metric.dock_resize_handle / 2.;
        let previous = self.dock.height;
        self.resize_dock(height, a, window);
        if self.dock.height != previous {
            cx.notify();
        }
    }

    pub(crate) fn dock_view(
        &mut self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !self.dock.visible {
            return None;
        }
        let s = &a.scales;
        let c = &a.theme.color;
        let active = self.dock.active;
        let (body, limits) = Self::dock_limits(a, window);
        let height = limits.clamp(self.dock.height, body);
        let panel = crate::dock_panels::panel(self, active, height, a, cx);
        let weak = cx.weak_entity();
        let handle = div()
            .id("dock-resize-handle")
            .debug_selector(|| "dock-resize-handle".into())
            .h(length(s.metric.dock_resize_handle))
            .flex_shrink_0()
            .border_t(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .cursor_ns_resize()
            .on_drag(DockResize, move |_, _, window, cx| {
                let _ = weak.update(cx, |this, cx| this.drag_dock(window, cx));
                cx.new(|_| EmptyView)
            })
            .on_drag_move(
                cx.listener(|this, _: &DragMoveEvent<DockResize>, window, cx| {
                    this.drag_dock(window, cx);
                }),
            );
        let available = TOOL_WINDOWS.iter().filter(|spec| {
            spec.id != ToolWindowId::RefactorPreview || self.refactor.preview.is_some()
        });
        let tabs = available.map(|spec| {
            let id = spec.id;
            let selected = id == active;
            let tint = color(if selected {
                c.text_primary
            } else {
                c.text_secondary
            });
            div()
                .id(spec.target)
                .debug_selector(move || spec.target.to_string())
                .relative()
                .flex()
                .h_full()
                .items_center()
                .gap(length(s.space.step_1_5))
                .px(length(s.metric.dock_tab_padding_x))
                .text_color(tint)
                .when(selected, |el| {
                    el.bg(color(c.fill_active)).child(
                        div()
                            .absolute()
                            .bottom(length(s.space.step_0))
                            .w_full()
                            .left(length(s.space.step_0))
                            .h(length(s.border.indicator))
                            .bg(color(c.accent_fg)),
                    )
                })
                .when(!selected, |el| {
                    el.hover(|style| style.bg(color(c.fill_hover)))
                })
                .cursor_pointer()
                .children(
                    BUTTONS
                        .iter()
                        .find(|button| button.action == spec.action)
                        .map(|button| {
                            svg()
                                .path(button.icon)
                                .size(length(s.metric.icon_sm))
                                .text_color(tint)
                        }),
                )
                .child(spec.title)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if id != this.dock.active {
                        this.deactivate_dock_panel(window, cx);
                    }
                    this.dock.active = id;
                    this.focus_dock(window, cx);
                    if id == ToolWindowId::Terminal {
                        this.ensure_shell_session(window, cx);
                    }
                }))
        });
        let hide = div()
            .id("dock-hide")
            .group("dock-hide")
            .debug_selector(|| "dock-hide".into())
            .flex()
            .items_center()
            .justify_center()
            .w(length(s.metric.toolbar_button_width))
            .h(length(s.metric.toolbar_button_height))
            .rounded(length(s.radius.sm))
            .hover(|style| style.bg(color(c.fill_hover)))
            .cursor_pointer()
            .child(
                svg()
                    .path("icons/minus.svg")
                    .size(length(s.metric.icon_sm))
                    .text_color(color(c.text_secondary))
                    .group_hover("dock-hide", |style| style.text_color(color(c.text_primary))),
            )
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(actions::HideToolWindow), cx)
            });
        let bar = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .h(length(s.metric.dock_tabstrip_height))
            .pr(length(s.metric.dock_tab_padding_x))
            .child(div().flex().flex_1().h_full().children(tabs))
            .child(self.tooltips.anchor(
                "dock-hide",
                Content::Action(ActionId::HideToolWindow),
                hide,
                a,
            ));
        Some(
            div()
                .id("dock")
                .debug_selector(|| "dock".into())
                .flex()
                .flex_col()
                .flex_shrink_0()
                .h(length(height))
                .overflow_hidden()
                .bg(color(c.surface_chrome))
                .child(handle)
                .child(bar)
                .child(
                    div()
                        .id("dock-panel")
                        .debug_selector(|| "dock-panel".into())
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h(length(s.space.step_0))
                        .overflow_hidden()
                        .border_t(length(s.border.hairline))
                        .border_color(color(c.border_subtle))
                        .bg(color(c.surface_editor))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| this.focus_dock(window, cx)),
                        )
                        .child(panel),
                )
                .into_any_element(),
        )
    }
}
