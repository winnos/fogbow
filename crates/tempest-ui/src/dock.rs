use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::ActionId,
        dock::{DocksLayout, Limits, Side, TOOL_WINDOWS, ToolWindowId},
        focus::FocusRegion,
        stripe::BUTTONS,
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};

struct DockResize;

impl Foundation {
    pub(crate) fn tool_window_available(&self) -> impl Fn(ToolWindowId) -> bool + use<> {
        |_| true
    }

    pub(crate) fn dock_layout(&self) -> DocksLayout {
        self.dock.layout(self.tool_window_available())
    }

    pub(crate) fn restore_dock_layout(&mut self, layout: DocksLayout) {
        self.dock.restore(layout, self.tool_window_available());
    }

    pub(crate) fn tool_window_width(&self, id: ToolWindowId, viewport: Pixels) -> Pixels {
        length(self.dock.drawn_extent(id, f32::from(viewport)))
    }

    pub(crate) fn deactivate_dock_panel(&self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.dock.focused_side(&self.focus).unwrap_or(Side::Bottom);
        self.deactivate_dock_side(side, window, cx);
    }

    fn deactivate_dock_side(&self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self
            .dock
            .active_on(side)
            .filter(|&id| self.dock.showing(id))
        {
            crate::dock_panels::deactivate(self, id, window, cx);
        }
    }

    pub(crate) fn dock_focused(&self) -> bool {
        self.focus.owns(FocusRegion::Dock)
            && self
                .dock
                .focused_side(&self.focus)
                .is_some_and(|side| self.dock.visible_on(side))
            && self.line_input.is_none()
            && self.menu.is_none()
            && self.popup.is_none()
            && self.dialog.is_none()
            && !self.quit_started
    }

    pub(crate) fn tool_window_focused(&self, id: ToolWindowId) -> bool {
        self.dock_focused()
            && self.dock.focused_side(&self.focus) == Some(self.dock.side_of(id))
            && self.dock.showing(id)
    }

    pub(crate) fn toggle_tool_window(
        &mut self,
        id: ToolWindowId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let available = self.tool_window_available();
        if !available(id) {
            return;
        }
        let side = self.dock.side_of(id);
        if !self.dock.showing(id) || self.dock.focused_side(&self.focus).is_some() {
            self.deactivate_dock_panel(window, cx);
        }
        self.dock.toggle(id, &mut self.focus, available);
        self.tooltips.hide_on_input();
        if self.dock.showing(id) {
            self.focus_dock(side, window, cx);
        } else {
            self.focus_editor(window, cx);
        }
    }

    pub(crate) fn show_tool_window(
        &mut self,
        id: ToolWindowId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let available = self.tool_window_available();
        if !available(id) {
            return;
        }
        if !self.dock.showing(id)
            || self.dock.focused_side(&self.focus) != Some(self.dock.side_of(id))
        {
            self.deactivate_dock_panel(window, cx);
        }
        self.dock.show(id, &mut self.focus, available);
        self.focus_dock(self.dock.side_of(id), window, cx);
    }

    pub(crate) fn hide_tool_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let owned_focus = self.dock.focused_side(&self.focus).is_some();
        self.deactivate_dock_panel(window, cx);
        self.dock.hide_focused(&mut self.focus);
        self.tooltips.hide_on_input();
        if owned_focus {
            self.focus_editor(window, cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn focus_tool_window(
        &mut self,
        id: ToolWindowId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_dock(self.dock.side_of(id), window, cx);
    }

    fn focus_dock(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.owns(FocusRegion::Dock) && self.dock.focused_side(&self.focus) != Some(side) {
            self.deactivate_dock_panel(window, cx);
        }
        self.dock.focus_side(side);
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
        self.dock.resize(Side::Bottom, height, body, limits);
    }

    fn drag_dock(&mut self, window: &Window, cx: &mut Context<Self>) {
        let a = cx.global::<ThemeAdapter>();
        let height = f32::from(window.viewport_size().height - window.mouse_position().y)
            - a.scales.metric.statusbar_height
            + a.scales.metric.dock_resize_handle / 2.;
        let previous = self.dock.extent(Side::Bottom);
        self.resize_dock(height, a, window);
        if self.dock.extent(Side::Bottom) != previous {
            cx.notify();
        }
    }

    pub(crate) fn dock_view(
        &mut self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !self.dock.visible_on(Side::Bottom) {
            return None;
        }
        let s = &a.scales;
        let c = &a.theme.color;
        let available = self.tool_window_available();
        let active = self
            .dock
            .active_on(Side::Bottom)
            .filter(|&id| available(id))?;
        let (body, limits) = Self::dock_limits(a, window);
        let height = limits.clamp(self.dock.extent(Side::Bottom), body);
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
        let tabs = TOOL_WINDOWS
            .iter()
            .filter(|spec| available(spec.id))
            .map(|spec| {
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
                        this.show_tool_window(id, window, cx);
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
                            cx.listener(|this, _, window, cx| {
                                this.focus_dock(Side::Bottom, window, cx)
                            }),
                        )
                        .child(panel),
                )
                .into_any_element(),
        )
    }
}
