use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dock::{Docks, DocksLayout, Limits, Side, TOOL_WINDOWS, ToolWindowId, ToolWindowSpec},
        dock_layout::LayoutWriter,
        focus::FocusRegion,
        stripe::{self, BUTTONS, Entry},
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{sync::Arc, time::Duration};

const LAYOUT_DEBOUNCE: Duration = Duration::from_millis(200);

pub(crate) struct Persistence {
    writer: Arc<LayoutWriter>,
    had_file: bool,
    generation: u64,
    timer: Option<Task<()>>,
    resizing: bool,
}

struct DockResize;
struct SideResize(Side);

struct StripeDrag {
    id: ToolWindowId,
    source: Side,
}

struct StripeDragPreview(&'static str);

impl Render for StripeDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = cx.global::<ThemeAdapter>();
        div()
            .size(length(a.scales.metric.stripe_button_size))
            .flex()
            .items_center()
            .justify_center()
            .rounded(length(a.scales.radius.sm))
            .bg(color(a.theme.color.fill_active))
            .child(
                svg()
                    .path(self.0)
                    .size(length(a.scales.metric.icon_md))
                    .text_color(color(a.theme.color.text_primary)),
            )
    }
}

impl Foundation {
    pub(crate) fn load_dock_layout(&mut self, cx: &App) {
        self.flush_dock_layout();
        self.dock_persistence = None;
        let (Some(directory), Some(root)) = (
            self.config_directory.as_deref(),
            self.canonical_file_operation_root.as_deref(),
        ) else {
            return;
        };
        let metric = &cx.global::<ThemeAdapter>().scales.metric;
        let defaults = Docks::new(metric.tree_width_default, metric.dock_height_default)
            .layout(self.tool_window_available());
        let (writer, layout) = LayoutWriter::load(directory, root, defaults);
        self.dock_persistence = Some(Persistence {
            writer: Arc::new(writer),
            had_file: layout.is_some(),
            generation: 0,
            timer: None,
            resizing: false,
        });
        if let Some(layout) = layout {
            let mode = layout.view_mode;
            let full_screen = layout.view_full_screen;
            self.restore_dock_layout(layout);
            self.restore_view_mode(mode, full_screen);
        } else {
            self.restore_view_mode(Default::default(), false);
        }
    }

    pub(crate) fn has_saved_dock_layout(&self) -> bool {
        self.dock_persistence
            .as_ref()
            .is_some_and(|state| state.had_file)
    }

    pub(crate) fn mark_dock_layout_dirty(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.dock_persistence else {
            return;
        };
        state.generation += 1;
        let generation = state.generation;
        state.timer = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(LAYOUT_DEBOUNCE).await;
            let Ok(Some((writer, layout))) = view.update(cx, |view, _| {
                let state = view.dock_persistence.as_ref()?;
                (state.generation == generation && !state.resizing)
                    .then(|| (state.writer.clone(), view.saved_window_layout()))
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) = writer.write(generation, &layout) {
                        eprintln!("Could not save dock layout: {error}");
                    }
                })
                .detach();
        }));
    }

    pub(crate) fn flush_dock_layout(&mut self) {
        let Some(state) = &mut self.dock_persistence else {
            return;
        };
        state.timer = None;
        if std::mem::take(&mut state.resizing) {
            state.generation += 1;
        }
        if state.generation != 0 {
            let (writer, generation) = (state.writer.clone(), state.generation);
            if let Err(error) = writer.write(generation, &self.saved_window_layout()) {
                eprintln!("Could not save dock layout: {error}");
            }
        }
    }

    pub(crate) fn dock_key_context<'a>(&self, context: &'a str) -> &'a str {
        if self.focus.owns(FocusRegion::Tree) && self.dock.showing(ToolWindowId::Project) {
            "Tempest ProjectTree"
        } else {
            context
        }
    }

    pub(crate) fn dock_action_context(&self, context: &mut ActionContext) {
        if self.is_projectless_workbench() {
            context.dock_visible = false;
            return;
        }
        let focused = self.dock.focused_side(&self.focus);
        let terminal = self.terminal_focused();
        context.side_dock_focused = matches!(focused, Some(Side::Left | Side::Right)) && !terminal;
        context.bottom_dock_focused =
            focused == Some(Side::Bottom) && !terminal && !self.dock.maximized();
        context.can_toggle_tool_windows = self.dock.can_toggle_all();
        context.can_jump_to_tool_window = self
            .dock
            .last_window()
            .is_some_and(self.tool_window_available());
    }

    pub(crate) fn register_dock_actions(
        &self,
        node: Stateful<Div>,
        context: &ActionContext,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let node = node.when(
            ActionId::MaximizeToolWindow.spec().enabled(context, true),
            |el| {
                el.on_action(
                    cx.listener(|this, _: &actions::MaximizeToolWindow, window, cx| {
                        this.toggle_maximized_dock(window, cx);
                    }),
                )
            },
        );
        let enabled = |id: ActionId| id.spec().enabled(context, true);
        node.when(enabled(ActionId::HideAllToolWindows), |el| {
            el.on_action(
                cx.listener(|this, _: &actions::HideAllToolWindows, window, cx| {
                    this.toggle_all_tool_windows(window, cx);
                }),
            )
        })
        .when(enabled(ActionId::JumpToLastToolWindow), |el| {
            el.on_action(
                cx.listener(|this, _: &actions::JumpToLastToolWindow, window, cx| {
                    if let Some(id) = this.dock.last_window() {
                        this.show_tool_window(id, window, cx);
                    }
                }),
            )
        })
        .when(enabled(ActionId::ResizeToolWindowLeft), |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ResizeToolWindowLeft, window, cx| {
                    this.resize_dock_by_key(false, window, cx);
                }),
            )
        })
        .when(enabled(ActionId::ResizeToolWindowRight), |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ResizeToolWindowRight, window, cx| {
                    this.resize_dock_by_key(true, window, cx);
                }),
            )
        })
        .when(enabled(ActionId::ResizeToolWindowUp), |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ResizeToolWindowUp, window, cx| {
                    this.resize_dock_by_key(false, window, cx);
                }),
            )
        })
        .when(enabled(ActionId::ResizeToolWindowDown), |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ResizeToolWindowDown, window, cx| {
                    this.resize_dock_by_key(true, window, cx);
                }),
            )
        })
    }

    fn toggle_all_tool_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.dock.focused_side(&self.focus);
        if focused.is_some() {
            self.deactivate_dock_panel(window, cx);
        }
        self.cancel_tree_edit(cx);
        let available = self.tool_window_available();
        self.dock.toggle_all(&mut self.focus, available);
        self.mark_dock_layout_dirty(cx);
        self.tooltips.hide_on_input();
        if focused.is_some() && !self.dock.any_visible() {
            self.focus_editor(window, cx);
        } else {
            cx.notify();
        }
    }

    fn toggle_maximized_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dock.focused_side(&self.focus) != Some(Side::Bottom) {
            self.deactivate_dock_panel(window, cx);
        }
        self.dock.toggle_maximized();
        self.mark_dock_layout_dirty(cx);
        self.focus_dock(Side::Bottom, window, cx);
    }

    pub(crate) fn restore_editor_from_dock(&mut self, cx: &mut Context<Self>) {
        if self.visible_dock_maximized() {
            self.dock.set_maximized(false);
            self.mark_dock_layout_dirty(cx);
            cx.notify();
        }
    }

    pub(crate) fn tool_window_available(&self) -> impl Fn(ToolWindowId) -> bool + use<> {
        let preview = self.refactor.preview.is_some();
        move |id| id != ToolWindowId::RefactorPreview || preview
    }

    pub(crate) fn dock_layout(&self) -> DocksLayout {
        self.dock.layout(self.tool_window_available())
    }

    fn saved_window_layout(&self) -> DocksLayout {
        let mut layout = self.dock_layout();
        layout.view_mode = self.view_mode.mode();
        layout.view_full_screen = self.native_fullscreen.requested();
        layout
    }

    pub(crate) fn restore_dock_layout(&mut self, layout: DocksLayout) {
        self.dock.restore(layout, self.tool_window_available());
        if self.focus.owns(FocusRegion::Tree) && !self.dock.showing(ToolWindowId::Project) {
            self.focus.set(FocusRegion::Editor);
        }
    }

    pub(crate) fn tool_window_width(
        &self,
        id: ToolWindowId,
        viewport: Pixels,
        a: &ThemeAdapter,
    ) -> Pixels {
        let (body, limits) = self.side_dock_limits(a, viewport);
        length(self.dock.drawn_extent(id, body, limits))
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
        if self.view_mode.suppresses(self.dock.side_of(id)) {
            self.show_tool_window(id, window, cx);
            return;
        }
        if id == ToolWindowId::RefactorPreview
            && self.dock.showing(id)
            && self.dock.focused_side(&self.focus) == Some(self.dock.side_of(id))
        {
            self.close_refactor_preview(window, cx);
            return;
        }
        if self.is_projectless_workbench() {
            return;
        }
        let available = self.tool_window_available();
        if !available(id) {
            return;
        }
        let side = self.dock.side_of(id);
        let focused = self.dock.focused_side(&self.focus);
        let closing_project = id == ToolWindowId::Project && self.dock.showing(id);
        if closing_project {
            self.cancel_tree_edit(cx);
        } else if !self.dock.showing(id) || focused.is_some() {
            self.deactivate_dock_panel(window, cx);
        }
        self.dock.toggle(id, &mut self.focus, available);
        self.mark_dock_layout_dirty(cx);
        self.tooltips.hide_on_input();
        if self.dock.showing(id) {
            self.focus_dock(side, window, cx);
        } else if focused == Some(side) {
            self.focus_editor(window, cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn show_tool_window(
        &mut self,
        id: ToolWindowId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_projectless_workbench() {
            return;
        }
        let available = self.tool_window_available();
        if !available(id) {
            return;
        }
        let side = self.dock.side_of(id);
        if self.view_mode.suppresses(side) && self.dock.showing(id) {
            self.focus_dock(side, window, cx);
            return;
        }
        let changed = !self.dock.showing(id);
        if changed || self.dock.focused_side(&self.focus) != Some(self.dock.side_of(id)) {
            self.deactivate_dock_panel(window, cx);
        }
        if self.dock.show(id, &mut self.focus, available) {
            self.mark_dock_layout_dirty(cx);
        }
        self.focus_dock(self.dock.side_of(id), window, cx);
    }

    pub(crate) fn hide_tool_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.dock.focused_side(&self.focus).unwrap_or(Side::Bottom);
        self.hide_dock_side(side, window, cx);
    }

    pub(crate) fn hide_dock_side(
        &mut self,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dock.active_on(side) == Some(ToolWindowId::RefactorPreview) {
            self.close_refactor_preview(window, cx);
            return;
        }
        let owned_focus = self.dock.focused_side(&self.focus) == Some(side);
        let was_visible = self.dock.visible_on(side);
        self.deactivate_dock_side(side, window, cx);
        if self.dock.active_on(side) == Some(ToolWindowId::Project) {
            self.cancel_tree_edit(cx);
        }
        self.dock.hide(side, &mut self.focus);
        if was_visible {
            self.mark_dock_layout_dirty(cx);
        }
        self.tooltips.hide_on_input();
        if owned_focus {
            self.focus_editor(window, cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn close_refactor_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.dock.side_of(ToolWindowId::RefactorPreview);
        let owned_focus = self.dock.focused_side(&self.focus) == Some(side);
        if self.refactor.preview.is_some() {
            self.refactor.cancel_pending_preview();
        }
        let available = self.tool_window_available();
        self.dock.close_preview(&mut self.focus, available);
        self.mark_dock_layout_dirty(cx);
        self.tooltips.hide_on_input();
        if !owned_focus {
            cx.notify();
        } else if self.dock.maximized() {
            self.focus_dock(Side::Bottom, window, cx);
        } else {
            self.focus_editor(window, cx);
        }
    }

    pub(crate) fn move_tool_window(
        &mut self,
        id: ToolWindowId,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let available = self.tool_window_available();
        if self.dock.side_of(id) == side || !available(id) {
            return;
        }
        let focused = self.dock.focused_side(&self.focus);
        self.deactivate_dock_side(side, window, cx);
        if let Some(focused) = focused.filter(|&focused| focused != side) {
            self.deactivate_dock_side(focused, window, cx);
        }
        self.dock.move_to(id, side, &mut self.focus, available);
        self.mark_dock_layout_dirty(cx);
        self.tooltips.hide_on_input();
        self.focus_dock(side, window, cx);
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
        self.view_mode.reveal(side);
        if self.focus.owns(FocusRegion::Dock) && self.dock.focused_side(&self.focus) != Some(side) {
            self.deactivate_dock_panel(window, cx);
        }
        self.dock.focus_side(side);
        if self.dock.active_on(side) == Some(ToolWindowId::Project) {
            self.focus_region(FocusRegion::Tree, window, cx);
        } else {
            self.cancel_tree_edit(cx);
            self.focus_region(FocusRegion::Dock, window, cx);
        }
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
        if self.git_log_key(event, window, cx) {
            return true;
        }
        if crate::dock_panels::console_key(self, key, cx) {
            return true;
        }
        if self.bookmarks_window_key(event, window, cx) {
            return true;
        }
        if self.todo_window_key(event, window, cx) {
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

    fn dock_limits(&self, a: &ThemeAdapter, window: &Window) -> (f32, Limits) {
        let metric = &a.scales.metric;
        let chrome = if self.view_mode.hides_chrome() {
            0.
        } else {
            metric.titlebar_height + metric.statusbar_height
        };
        (
            f32::from(window.viewport_size().height) - chrome,
            Limits {
                min: metric.dock_height_min,
                editor_min: metric.dock_editor_min_height,
            },
        )
    }

    fn stripe_width(&self, a: &ThemeAdapter) -> f32 {
        if self.view_mode.hides_chrome() {
            0.
        } else {
            a.scales.metric.stripe_width
        }
    }

    fn side_dock_limits(&self, a: &ThemeAdapter, viewport: Pixels) -> (f32, Limits) {
        let metric = &a.scales.metric;
        (
            f32::from(viewport) - 2. * self.stripe_width(a),
            Limits {
                min: metric.tree_width_min,
                editor_min: metric.dock_editor_min_width,
            },
        )
    }

    pub(crate) fn resize_dock(&mut self, height: f32, a: &ThemeAdapter, window: &Window) {
        let (body, limits) = self.dock_limits(a, window);
        self.dock.resize(Side::Bottom, height, body, limits);
    }

    fn resize_dock_by_key(&mut self, positive: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(side) = self.dock.focused_side(&self.focus) else {
            return;
        };
        let a = cx.global::<ThemeAdapter>();
        let (body, limits, extent) = if side == Side::Bottom {
            let (body, limits) = self.dock_limits(a, window);
            (body, limits, limits.clamp(self.dock.extent(side), body))
        } else {
            let (body, limits) = self.side_dock_limits(a, window.viewport_size().width);
            let Some(id) = self.dock.active_on(side) else {
                return;
            };
            (body, limits, self.dock.drawn_extent(id, body, limits))
        };
        let step = a.scales.metric.dock_resize_step;
        let delta = if positive == (side == Side::Left) {
            step
        } else {
            -step
        };
        let previous = self.dock.extent(side);
        self.dock.resize(side, extent + delta, body, limits);
        if previous != self.dock.extent(side) {
            self.mark_dock_layout_dirty(cx);
        }
        cx.notify();
    }

    fn drag_dock(&mut self, window: &Window, cx: &mut Context<Self>) {
        let a = cx.global::<ThemeAdapter>();
        let height = f32::from(window.viewport_size().height - window.mouse_position().y)
            - a.scales.metric.statusbar_height
            + a.scales.metric.dock_resize_handle / 2.;
        let previous = self.dock.extent(Side::Bottom);
        self.resize_dock(height, a, window);
        if self.dock.extent(Side::Bottom) != previous {
            if let Some(state) = &mut self.dock_persistence {
                state.resizing = true;
            }
            cx.notify();
        }
    }

    fn drag_side_dock(&mut self, side: Side, window: &Window, cx: &mut Context<Self>) {
        let a = cx.global::<ThemeAdapter>();
        let width = window.viewport_size().width;
        let x = window.mouse_position().x;
        let pointer = if side == Side::Left { x } else { width - x };
        let extent = f32::from(pointer) - self.stripe_width(a)
            + a.scales.metric.dock_resize_handle / 2.
            + a.scales.border.hairline;
        let (body, limits) = self.side_dock_limits(a, width);
        let previous = self.dock.extent(side);
        self.dock.resize(side, extent, body, limits);
        if self.dock.extent(side) != previous {
            if let Some(state) = &mut self.dock_persistence {
                state.resizing = true;
            }
            cx.notify();
        }
    }

    fn finish_dock_resize(&mut self, cx: &mut Context<Self>) {
        if self
            .dock_persistence
            .as_mut()
            .is_some_and(|state| std::mem::take(&mut state.resizing))
        {
            self.mark_dock_layout_dirty(cx);
        }
    }

    fn side_splitter(side: Side, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let id = if side == Side::Left {
            "dock-resize-left"
        } else {
            "dock-resize-right"
        };
        let zero = length(a.scales.space.step_0);
        let weak = cx.weak_entity();
        div()
            .id(id)
            .debug_selector(move || id.into())
            .absolute()
            .top(zero)
            .h_full()
            .w(length(a.scales.metric.dock_resize_handle))
            .when(side == Side::Left, |el| el.right(zero))
            .when(side == Side::Right, |el| el.left(zero))
            .cursor_ew_resize()
            .on_drag(SideResize(side), move |drag, _, window, cx| {
                let _ = weak.update(cx, |this, cx| this.drag_side_dock(drag.0, window, cx));
                cx.new(|_| EmptyView)
            })
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<SideResize>, window, cx| {
                    if event.drag(cx).0 == side {
                        this.drag_side_dock(side, window, cx);
                    }
                },
            ))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_dock_resize(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_dock_resize(cx)),
            )
    }

    pub(crate) fn visible_dock_maximized(&self) -> bool {
        !self.view_mode.suppresses(Side::Bottom) && self.dock.maximized()
    }

    fn dock_view(
        &mut self,
        side: Side,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if self.view_mode.suppresses(side) || !self.dock.visible_on(side) {
            return None;
        }
        let s = &a.scales;
        let c = &a.theme.color;
        let available = self.tool_window_available();
        let active = self.dock.active_on(side).filter(|&id| available(id))?;
        let (body, limits) = self.dock_limits(a, window);
        let maximized = self.visible_dock_maximized();
        let bottom_open =
            !self.view_mode.suppresses(Side::Bottom) && self.dock.visible_on(Side::Bottom);
        let bottom_height = if maximized {
            body.max(0.)
        } else if bottom_open {
            limits.clamp(self.dock.extent(Side::Bottom), body)
        } else {
            0.
        };
        let height = match side {
            Side::Bottom => bottom_height,
            _ => (body - bottom_height).max(0.),
        };
        let panel = crate::dock_panels::panel(self, active, side, height, a, cx);
        let (dock_id, panel_id, hide_id) = match side {
            Side::Left => ("dock-left", "dock-panel-left", "dock-hide-left"),
            Side::Right => ("dock-right", "dock-panel-right", "dock-hide-right"),
            Side::Bottom => ("dock", "dock-panel", "dock-hide"),
        };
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
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_dock_resize(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_dock_resize(cx)),
            );
        let dock_width = self.tool_window_width(active, window.viewport_size().width, a);
        let padding = length(s.metric.dock_tab_padding_x);
        let maximize_width = length(s.metric.icon_sm + 2. * s.space.step_2 + s.space.step_1);
        let mut tab_budget = dock_width - padding - length(s.metric.toolbar_button_width);
        tab_budget -= if side == Side::Bottom {
            maximize_width
        } else {
            length(s.border.hairline)
        };
        let label_style = &s.typography.ui_md;
        let tab_font = a.font(false, label_style, false);
        let text_system = window.text_system();
        let tabs: Vec<_> = TOOL_WINDOWS
            .iter()
            .filter(|spec| self.dock.side_of(spec.id) == side && available(spec.id))
            .map(|spec| {
                let icon = BUTTONS
                    .iter()
                    .find(|button| button.action == spec.action)
                    .map(|button| button.icon)
                    .or((spec.id == ToolWindowId::Coverage).then_some("icons/shield-check.svg"));
                let icon_width = if icon.is_some() {
                    length(s.metric.icon_sm)
                } else {
                    Pixels::ZERO
                };
                let label = text_system.shape_line(
                    spec.title.into(),
                    length(label_style.size),
                    &[TextRun {
                        len: spec.title.len(),
                        font: tab_font.clone(),
                        color: color(c.text_primary),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                );
                let icon_only = 2. * padding + icon_width;
                let labeled = icon_only
                    + label.width.ceil()
                    + if icon.is_some() {
                        length(s.space.step_1_5)
                    } else {
                        Pixels::ZERO
                    };
                (spec, icon, labeled, icon_only)
            })
            .collect();
        let full_width: Pixels = tabs.iter().map(|tab| tab.2).sum();
        let compact = full_width > tab_budget;
        let compact_width: Pixels = tabs
            .iter()
            .map(|(spec, _, labeled, icon_only)| {
                if spec.id == active {
                    *labeled
                } else {
                    *icon_only
                }
            })
            .sum();
        let scroll_inactive = compact && compact_width > tab_budget;
        let render_tab = |spec: &ToolWindowSpec, icon: Option<&'static str>| {
            let id = spec.id;
            let selected = id == active;
            let tint = color(if selected {
                c.text_primary
            } else {
                c.text_secondary
            });
            let tab = div()
                .id(spec.target)
                .debug_selector(move || spec.target.to_string())
                .relative()
                .flex()
                .h_full()
                .items_center()
                .gap(length(s.space.step_1_5))
                .px(length(s.metric.dock_tab_padding_x))
                .text_color(tint)
                .flex_shrink_0()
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
                .children(icon.map(|icon| {
                    svg()
                        .path(icon)
                        .size(length(s.metric.icon_sm))
                        .flex_shrink_0()
                        .text_color(tint)
                }))
                .when(!compact || selected, |tab| tab.child(spec.title))
                .whitespace_nowrap()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_tool_window(id, window, cx);
                    if id == ToolWindowId::Terminal {
                        this.ensure_shell_session(window, cx);
                    }
                }));
            if compact && !selected {
                self.tooltips
                    .anchor(spec.target, Content::Text(spec.title.into()), tab, a)
            } else {
                tab
            }
        };
        // Pin the active tab if the icon-only tabs still need to scroll.
        let pinned = tabs
            .iter()
            .find(|(spec, _, _, _)| scroll_inactive && spec.id == active)
            .map(|(spec, icon, _, _)| render_tab(spec, *icon));
        let tabs = tabs
            .iter()
            .filter(|(spec, _, _, _)| !scroll_inactive || spec.id != active)
            .map(|(spec, icon, _, _)| render_tab(spec, *icon));
        let hide = div()
            .id(hide_id)
            .group("dock-hide")
            .debug_selector(move || hide_id.into())
            .flex()
            .items_center()
            .justify_center()
            .w(length(s.metric.toolbar_button_width))
            .h(length(s.metric.toolbar_button_height))
            .flex_shrink_0()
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
            .on_click(
                cx.listener(move |this, _, window, cx| this.hide_dock_side(side, window, cx)),
            );
        let bar = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .h(length(s.metric.dock_tabstrip_height))
            .pr(length(s.metric.dock_tab_padding_x))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .h_full()
                    .min_w(length(s.space.step_0))
                    .children(pinned)
                    .child(
                        div()
                            .id("dock-tab-scroll")
                            .flex()
                            .flex_1()
                            .h_full()
                            .min_w(length(s.space.step_0))
                            .when(scroll_inactive, |el| el.overflow_x_scroll())
                            .children(tabs),
                    ),
            )
            .when(side == Side::Bottom, |el| {
                let id = "dock-maximize";
                let (icon, tooltip) = if maximized {
                    (
                        "icons/minimize-2.svg",
                        Content::Text("Restore Tool Window".into()),
                    )
                } else {
                    (
                        "icons/maximize-2.svg",
                        Content::Action(ActionId::MaximizeToolWindow),
                    )
                };
                let button = crate::dock_panels::header_control(id, "", icon, true, a).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.toggle_maximized_dock(window, cx);
                    }),
                );
                el.child(
                    self.tooltips
                        .anchor(id, tooltip, button.w(maximize_width), a),
                )
            })
            .child(self.tooltips.anchor(
                hide_id,
                Content::Action(ActionId::HideToolWindow),
                hide,
                a,
            ));
        Some(
            div()
                .id(dock_id)
                .debug_selector(move || dock_id.into())
                .flex()
                .flex_col()
                .flex_shrink_0()
                .when(side == Side::Bottom, |el| {
                    el.h(length(height)).when(!maximized, |el| el.child(handle))
                })
                .when(side != Side::Bottom, |el| {
                    el.relative()
                        .w(dock_width)
                        .when(side == Side::Left, |el| {
                            el.border_r(length(s.border.hairline))
                        })
                        .when(side == Side::Right, |el| {
                            el.border_l(length(s.border.hairline))
                        })
                        .border_color(color(c.border_subtle))
                })
                .overflow_hidden()
                .bg(color(c.surface_chrome))
                .child(bar)
                .child(
                    div()
                        .id(panel_id)
                        .debug_selector(move || panel_id.into())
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
                            cx.listener(move |this, _, window, cx| {
                                this.focus_dock(side, window, cx)
                            }),
                        )
                        .child(panel),
                )
                .when(side != Side::Bottom, |el| {
                    el.child(Self::side_splitter(side, a, cx))
                })
                .into_any_element(),
        )
    }

    pub(crate) fn dock_body(
        &mut self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        if self.welcome_visible() {
            return self.render_welcome(a, cx);
        }
        let maximized = self.visible_dock_maximized();
        let [editor] = self.editor_group_columns(a, window, cx);
        if self.is_projectless_workbench() {
            return div()
                .flex()
                .flex_1()
                .min_h(length(a.scales.space.step_0))
                .child(editor);
        }
        let hide_chrome = self.view_mode.hides_chrome();
        let editor = if hide_chrome {
            div()
                .flex()
                .flex_1()
                .min_w(length(a.scales.space.step_0))
                .justify_center()
                .bg(color(a.theme.color.surface_editor))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w(length(a.scales.space.step_0))
                        .max_w(length(a.scales.metric.distraction_free_max_width))
                        .child(editor),
                )
                .into_any_element()
        } else {
            editor
        };
        let sides: Vec<_> = TOOL_WINDOWS
            .iter()
            .map(|spec| self.dock.side_of(spec.id))
            .collect();
        div()
            .flex()
            .flex_1()
            .min_h(length(a.scales.space.step_0))
            .when(!hide_chrome, |el| {
                el.child(self.stripe(Side::Left, &sides, a, cx))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(length(a.scales.space.step_0))
                    .when(!maximized, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_1()
                                .min_h(length(a.scales.space.step_0))
                                .children(self.dock_view(Side::Left, a, window, cx))
                                .child(editor)
                                .children(self.dock_view(Side::Right, a, window, cx)),
                        )
                    })
                    .children(self.dock_view(Side::Bottom, a, window, cx)),
            )
            .when(!hide_chrome, |el| {
                el.child(self.stripe(Side::Right, &sides, a, cx))
            })
    }

    fn stripe_button(
        &mut self,
        entry: Entry<'_>,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let button = entry.button;
        let action = button.action;
        let live = entry.window.is_some();
        let open = entry.window.is_some_and(|id| self.dock.showing(id));
        let mut element = div()
            .id(button.target)
            .debug_selector({
                let target = button.target;
                move || target.to_string()
            })
            .size(length(a.scales.metric.stripe_button_size))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(length(a.scales.radius.sm))
            .when(open, |el| el.bg(color(a.theme.color.fill_active)))
            .child(
                svg()
                    .path(button.icon)
                    .size(length(a.scales.metric.icon_md))
                    .text_color(color(if open {
                        a.theme.color.text_primary
                    } else if live {
                        a.theme.color.text_secondary
                    } else {
                        a.theme.color.text_disabled
                    })),
            );
        if let Some(id) = entry.window {
            let source = self.dock.side_of(id);
            let icon = button.icon;
            element = element
                .cursor_pointer()
                .when(!open, |el| {
                    el.hover(|style| style.bg(color(a.theme.color.fill_hover)))
                })
                .active(|style| style.bg(color(a.theme.color.fill_active)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.open_stripe_menu(id, event.position, cx);
                    }),
                )
                .on_drag(StripeDrag { id, source }, move |_, _, _, cx| {
                    cx.new(|_| StripeDragPreview(icon))
                })
                .on_click(move |_, window, cx| window.dispatch_action(actions::action(action), cx));
        }
        self.tooltips
            .anchor(button.target, Content::Action(button.action), element, a)
            .into_any_element()
    }

    fn stripe(
        &mut self,
        side: Side,
        sides: &[Side],
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let right = side == Side::Right;
        let (id, groups) = if right {
            ("stripe-right", &[Side::Right][..])
        } else {
            ("stripe", &[Side::Left, Side::Bottom][..])
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_shrink_0()
            .w(length(a.scales.metric.stripe_width))
            .when(right, |el| el.border_l(length(a.scales.border.hairline)))
            .when(!right, |el| el.border_r(length(a.scales.border.hairline)))
            .border_color(color(a.theme.color.border_subtle))
            .py(length(a.scales.space.step_1_5))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .children(
                groups
                    .iter()
                    .map(|&side| self.stripe_group(side, sides, a, cx)),
            )
    }

    fn stripe_group(
        &mut self,
        side: Side,
        sides: &[Side],
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = match side {
            Side::Left => "stripe-left-group",
            Side::Right => "stripe-right-group",
            Side::Bottom => "stripe-bottom-group",
        };
        let entries = stripe::entries(
            TOOL_WINDOWS,
            BUTTONS,
            sides,
            side,
            self.tool_window_available(),
        );
        let highlight = color(a.theme.color.fill_hover);
        div()
            .id(id)
            .debug_selector(move || id.into())
            .min_h(length(a.scales.metric.stripe_button_size))
            .w(length(a.scales.metric.stripe_button_size))
            .flex()
            .flex_col()
            .gap(length(a.scales.space.step_1))
            .drag_over::<StripeDrag>(move |style, drag, _, _| {
                if drag.source == side {
                    style
                } else {
                    style.bg(highlight)
                }
            })
            .on_drop(cx.listener(move |this, drag: &StripeDrag, window, cx| {
                this.move_tool_window(drag.id, side, window, cx);
            }))
            .children(
                entries
                    .into_iter()
                    .map(|entry| self.stripe_button(entry, a, cx)),
            )
    }

    pub(crate) fn arrange_maximized_dock_scene(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.arrange_run_scene(crate::state::scenes::Step::DockTerminal, window, cx) {
            return false;
        }
        if !self.dock.maximized() {
            self.toggle_maximized_dock(window, cx);
        }
        self.dock.maximized()
    }
}
