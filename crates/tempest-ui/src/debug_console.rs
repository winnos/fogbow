use gpui::{prelude::*, *};
use tempest_dap::OutputCategory;
use tempest_text::{Buffer, Change, EditCommand, EditKind, Selection, SelectionSet, Transaction};

use crate::{
    debug_panel::DebugTab,
    dock_panels::empty_panel,
    foundation::Foundation,
    state::{
        debug::ConsoleInputState, debug_console::RowView, dock::ToolWindowId, evaluate::History,
        line_input::LineInput, popup::Effect, virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) struct ConsoleInput {
    pub(crate) input: LineInput,
    focus: FocusHandle,
    focused: bool,
    pub(crate) scroll: Point<Pixels>,
    bounds: Option<Bounds<Pixels>>,
    history: History,
}

struct ConsoleInputLayout {
    buffer: Buffer,
    selection: Selection,
    viewport: Bounds<Pixels>,
    origin: Point<Pixels>,
    caret: Point<Pixels>,
    caret_row: usize,
    caret_line: ShapedLine,
}

impl ConsoleInput {
    pub(crate) fn new(cx: &Context<Foundation>) -> Self {
        Self {
            input: LineInput::multiline(""),
            focus: cx.focus_handle(),
            focused: false,
            scroll: Point::default(),
            bounds: None,
            history: History::default(),
        }
    }

    fn walk_history(&mut self, key: &str) -> bool {
        let input = &self.input;
        let line = input
            .buffer
            .byte_to_line(input.selections.selections[0].head);
        let expression = match key {
            "up" if line == 0 => self.history.older(input.text()),
            "down" if line + 1 == input.buffer.line_count() => self.history.newer(),
            _ => return false,
        };
        if let Some(expression) = expression {
            self.input = LineInput::multiline(expression);
            self.scroll = Point::default();
        }
        true
    }
}

impl Foundation {
    pub(crate) fn debug_console_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let console = self.debug.controller.console();

        let content = if console.is_empty() {
            if self.debug.controller.live() {
                div()
                    .flex_1()
                    .child(
                        div()
                            .debug_selector(|| "debug-console-empty".into())
                            .flex()
                            .items_center()
                            .h(length(s.metric.tree_row_height))
                            .px(length(s.metric.dock_tab_padding_x))
                            .text_color(color(c.text_muted))
                            .child("Program output and evaluation results appear here"),
                    )
                    .into_any_element()
            } else {
                empty_panel(ToolWindowId::Debug, a)
            }
        } else {
            let scroll = &self.debug.console_scroll;
            // The handle still describes the previous layout, before this update's rows arrive.
            self.debug
                .console_pinned
                .set(scroll.is_scrolled_to_end().unwrap_or(true));
            if self.debug.console_pinned.get() {
                scroll.scroll_to_bottom();
            }
            uniform_list(
                "debug-console-rows",
                console.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|index| this.debug_console_row(index, cx))
                        .collect()
                }),
            )
            .with_width_from_item(console.widest())
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .track_scroll(scroll)
            .flex_1()
            .min_h(length(s.space.step_0))
            .w_full()
            .into_any_element()
        };

        div()
            .id("debug-console")
            .debug_selector(|| "debug-console".into())
            .track_focus(&self.debug.console_input.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.debug_console_focused() && this.debug_console_key(event, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .min_w(length(s.space.step_0))
            .overflow_hidden()
            .bg(color(c.surface_editor))
            .pt(length(s.space.step_2))
            .child(content)
            .child(self.console_input_view(a, cx))
            .children(crate::measurement::debug_console_perf_paint(
                console.len(),
                &self.debug.console_scroll,
            ))
            .into_any_element()
    }

    fn debug_console_row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        #[cfg(test)]
        self.debug
            .console_rows_built
            .set(self.debug.console_rows_built.get() + 1);

        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let row = div()
            .id(("debug-console-row", index))
            .debug_selector(move || format!("debug-console-row-{index}"))
            .flex()
            .items_center()
            .w_full()
            .h(length(s.metric.tree_row_height))
            .px(length(s.metric.dock_tab_padding_x))
            .font_family(a.code_family())
            .text_size(length(s.typography.code_md.size))
            .line_height(length(s.typography.code_md.line))
            .whitespace_nowrap();

        match self
            .debug
            .controller
            .console_row(index)
            .expect("visible console row")
        {
            RowView::Text { category, text } => {
                let stderr = *category == OutputCategory::Stderr;
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(if stderr {
                            c.debug_console_stderr
                        } else {
                            c.text_primary
                        }))
                        .when(stderr, |el| {
                            el.debug_selector(move || format!("debug-console-stderr-{index}"))
                        })
                        .child(text.into_owned()),
                )
            }
            RowView::Input {
                text,
                first,
                pending,
            } => {
                let prompt = if first { "› " } else { "  " };
                let suffix = if pending { " …" } else { "" };
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.debug_console_input))
                        .child(format!("{prompt}{text}{suffix}")),
                )
            }
            RowView::Pending => row.child(
                div()
                    .debug_selector(|| "debug-console-pending".into())
                    .text_color(color(c.text_muted))
                    .child("…"),
            ),
            RowView::Error(error) => row.child(
                div()
                    .flex_shrink_0()
                    .text_color(color(c.debug_console_error))
                    .child(error.to_owned()),
            ),
            RowView::Value {
                seq,
                key,
                depth,
                name,
                value,
                type_name,
                expandable,
                expanded,
                loading,
            } => {
                let selection = (seq, key.clone());
                let selected = self.debug.console_selected.as_ref() == Some(&selection);
                let toggle = key.clone();
                row.pl(length(
                    s.metric.dock_tab_padding_x + depth as f32 * s.metric.debug_tree_indent,
                ))
                .gap(length(s.space.step_2))
                .when(selected, |el| el.bg(color(c.fill_selected)))
                .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_console_value(selection.clone(), window, cx);
                }))
                .child(
                    div()
                        .id(("debug-console-toggle", index))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .w(length(s.metric.tree_chevron_box))
                        .h_full()
                        .when(expandable, |el| {
                            el.debug_selector(move || format!("debug-console-toggle-{index}"))
                                .cursor_pointer()
                                .child(
                                    svg()
                                        .path(if expanded {
                                            "icons/chevron-down.svg"
                                        } else {
                                            "icons/chevron-right.svg"
                                        })
                                        .size(length(s.metric.icon_sm))
                                        .text_color(color(c.text_secondary)),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_console_value((seq, toggle.clone()), window, cx);
                                    let commands =
                                        this.debug.controller.console_toggle(seq, &toggle);
                                    this.send_debug_commands(commands, cx);
                                    cx.stop_propagation();
                                }))
                        }),
                )
                .children(name.map(|name| {
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.debug_variable_name))
                        .child(name.to_owned())
                }))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.debug_variable_value))
                        .child(value.to_owned()),
                )
                .children(type_name.map(|name| {
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.debug_variable_type))
                        .child(name.to_owned())
                }))
                .when(loading, |el| {
                    el.child(div().text_color(color(c.debug_variable_type)).child("…"))
                })
            }
        }
    }

    fn select_console_value(
        &mut self,
        selection: (u64, Key),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.debug.console_selected = Some(selection);
        self.focus_tool_window(ToolWindowId::Debug, window, cx);
        cx.notify();
    }
}

impl Foundation {
    pub(crate) fn debug_console_focused(&self) -> bool {
        self.debug.console_input.focused
            && self.tool_window_focused(ToolWindowId::Debug)
            && self.debug.tab == DebugTab::Console
            && self.run_dialog.is_none()
            && self.clone_dialog.is_none()
            && !self.project_prompt_open
            && self.console_input_enabled()
    }

    pub(crate) fn focus_console_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_tool_window(ToolWindowId::Debug, window, cx);
        self.debug.console_input.focused = true;
        window.focus(&self.debug.console_input.focus, cx);
    }

    pub(crate) fn blur_console_input(&mut self) {
        if !self.debug.console_input.focused {
            return;
        }
        let start = self.input_started();
        let now = self.input_now();
        let input = &mut self.debug.console_input.input;
        let transaction = input.composition().map(|mark| mark.transaction());
        if input.composition.take().is_some() {
            self.input.composition_generation += 1;
            if transaction.is_some_and(|tx| input.apply(&tx, EditKind::Isolated, now)) {
                self.record_edit(start);
            }
        }
        self.debug.console_completion = None;
        self.debug.console_input.focused = false;
        self.input.line_bounds = None;
    }

    fn console_input_enabled(&self) -> bool {
        !matches!(
            self.debug.controller.console_input_state(),
            ConsoleInputState::Disabled(_) | ConsoleInputState::Connecting { .. }
        )
    }

    pub(crate) fn console_input_placeholder(&self) -> SharedString {
        match self.debug.controller.console_input_state() {
            ConsoleInputState::Disabled(reason) | ConsoleInputState::LoadingStack(reason) => {
                reason.into()
            }
            ConsoleInputState::Paused => "Evaluate an expression".into(),
            ConsoleInputState::Running => {
                "Running — expressions evaluate in the global scope".into()
            }
            ConsoleInputState::Connecting { host, port } => {
                format!("Connecting to {host}:{port}…").into()
            }
        }
    }

    fn sync_console_completion(&mut self) {
        let debug = &mut self.debug;
        if debug.console_completion.as_mut().is_some_and(|completion| {
            !completion.sync(
                debug.controller.console_completion_target(),
                &debug.console_input.input,
            )
        }) {
            debug.console_completion = None;
        }
    }

    fn accept_console_completion(&mut self, index: usize) {
        let now = self.input_now();
        let completion = self
            .debug
            .console_completion
            .take()
            .expect("open completion");
        let input = &mut self.debug.console_input.input;
        let (range, text) = completion.replacement(input, index);
        let change = Change::new(range, text);
        let caret = change.range.start + change.text().len();
        let transaction = Transaction::new(
            vec![change],
            input.selections.clone(),
            SelectionSet::caret(caret),
        );
        input.apply(&transaction, EditKind::Isolated, now);
    }

    fn debug_console_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let marked = self.debug.console_input.input.composition().is_some();
        let ctrl_space = key.key == "space"
            && key.modifiers.control
            && !key.modifiers.platform
            && !key.modifiers.alt
            && !key.modifiers.shift;
        self.sync_console_completion();
        match key.key.as_str() {
            "up" | "down" if marked => return true,
            "enter" | "tab" if marked => self.commit_composition(),
            "escape" if marked => self.clear_composition(),
            _ if marked && ctrl_space => return true,
            _ if key.modifiers.platform => return false,
            _ if ctrl_space => self.debug.request_console_completion(),
            key_name if self.console_completion_key(key_name, key.modifiers) => {}
            "escape" => {
                self.debug.console_completion = None;
                return false;
            }
            arrow @ ("up" | "down")
                if !key.modifiers.modified() && self.debug.console_input.walk_history(arrow) => {}
            "enter" if key.modifiers.shift => self.edit(EditCommand::Newline, EditKind::Typing, cx),
            "enter" => {
                let text = self.debug.console_input.input.text();
                let expression = text.trim();
                if expression.is_empty() {
                    return true;
                }
                let commands = self.debug.controller.console_submit(expression);
                if !commands.is_empty() {
                    let console = &mut self.debug.console_input;
                    console.history.push(expression.to_owned());
                    console.input = LineInput::multiline("");
                    console.scroll = Point::default();
                    self.send_debug_commands(commands, cx);
                }
            }
            "tab" => self.debug.request_console_completion(),
            _ => {
                if !self.line_input_key(event, cx) {
                    return false;
                }
            }
        }
        self.sync_console_completion();
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.debug.console_input.focus);
        true
    }

    fn console_completion_key(&mut self, key: &str, modifiers: Modifiers) -> bool {
        let Some(list) = self
            .debug
            .console_completion
            .as_mut()
            .and_then(|completion| completion.list.as_mut())
        else {
            return false;
        };
        match key {
            "escape" => self.debug.console_completion = None,
            "up" | "down" if !modifiers.modified() => {
                list.key(key);
            }
            "tab" | "enter" if key == "tab" || !modifiers.shift => {
                if let Effect::Accept(index) = list.key("enter") {
                    self.accept_console_completion(index);
                }
            }
            _ => return false,
        }
        true
    }

    fn console_input_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let enabled = self.console_input_enabled();
        let input = &self.debug.console_input.input;
        let lines = if enabled {
            input.visible_snapshot().0.line_count() as f32
        } else {
            1.
        };
        let lines = lines.min(s.metric.debug_console_input_max_lines);
        let padding = length(s.space.step_2);
        let line_height = length(s.typography.ui_md.line);
        let border = length(s.border.hairline);
        let owner = cx.entity();
        let layout_owner = owner.clone();

        div()
            .id("debug-console-input")
            .debug_selector(|| "debug-console-input".into())
            .flex()
            .flex_shrink_0()
            .h(line_height * lines + padding * 2. + border)
            .gap(padding)
            .px(length(s.metric.dock_tab_padding_x))
            .border_t(border)
            .border_color(color(if self.debug_console_focused() {
                c.focus_ring
            } else {
                c.border_subtle
            }))
            .when(enabled, |el| {
                el.cursor(CursorStyle::IBeam).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        this.commit_composition();
                        if !this.debug_console_focused() {
                            this.focus_console_input(window, cx);
                        }
                        this.input.line_bounds = this.debug.console_input.bounds;
                        if let Some(offset) =
                            this.character_index_for_point(event.position, window, cx)
                        {
                            let input = &mut this.debug.console_input.input;
                            input.select_pointer(
                                input.buffer.utf16_offset_to_byte(offset),
                                event.modifiers.shift,
                                event.click_count,
                            );
                        }
                        this.sync_console_completion();
                        this.reset_caret(cx);
                        window.notify_text_input_changed(&this.debug.console_input.focus);
                        cx.stop_propagation();
                    }),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .mt(padding)
                    .h(line_height)
                    .line_height(line_height)
                    .text_color(color(if enabled {
                        c.debug_console_input
                    } else {
                        c.text_muted
                    }))
                    .child("›"),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .child(
                        canvas(
                            move |bounds, window, cx| {
                                layout_owner.update(cx, |view, cx| {
                                    let layout = view.layout_console_input(bounds, window, cx);
                                    if view.debug_console_focused() {
                                        view.sync_console_completion();
                                        view.defer_console_completion(
                                            layout.origin + layout.caret,
                                            window,
                                            cx,
                                        );
                                    }
                                    layout
                                })
                            },
                            move |_, layout, window, cx| {
                                let registration = owner.update(cx, |view, cx| {
                                    view.paint_console_input(layout, window, cx)
                                });
                                if let Some((focus, bounds)) = registration {
                                    window.handle_input(
                                        &focus,
                                        ElementInputHandler::new(bounds, owner),
                                        cx,
                                    );
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    ),
            )
    }

    fn layout_console_input(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &App,
    ) -> ConsoleInputLayout {
        let s = &cx.global::<ThemeAdapter>().scales;
        let zero = Pixels::ZERO;
        let padding = length(s.space.step_2);
        let line_height = length(s.typography.ui_md.line);
        let caret_width = length(s.metric.caret_width);
        let viewport = Bounds::new(
            bounds.origin + point(zero, padding),
            size(
                bounds.size.width,
                (bounds.size.height - padding * 2.).max(zero),
            ),
        );
        let console = &mut self.debug.console_input;
        let input = &console.input;
        let (buffer, selections) = input.visible_snapshot();
        let selection = selections.selections[0];
        let caret_row = buffer.byte_to_line(selection.head);
        let caret_line = crate::ime::shape_field_row(&buffer, caret_row, window, cx);
        let caret_x = caret_line.x_for_index(selection.head - buffer.line_to_byte(caret_row));
        let caret_y = line_height * caret_row as f32;
        let scroll = &mut console.scroll;
        scroll.x = scroll
            .x
            .min(caret_x)
            .max(caret_x + caret_width - viewport.size.width)
            .max(zero);
        scroll.y = scroll
            .y
            .min(caret_y)
            .max(caret_y + line_height - viewport.size.height)
            .max(zero);
        let origin = viewport.origin - *scroll;
        ConsoleInputLayout {
            buffer,
            selection,
            viewport,
            origin,
            caret: point(caret_x, caret_y),
            caret_row,
            caret_line,
        }
    }

    fn defer_console_completion(
        &self,
        caret: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(completion) = &self.debug.console_completion else {
            return;
        };
        let Some(list) = &completion.list else { return };
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let row_height = length(s.metric.completion_row_height);
        let margin = length(s.space.step_2);
        let gap = margin + length(s.metric.anchored_gap);
        let inset = length(s.metric.menu_inset);
        let border = length(a.theme.shadow.popover.ring.width);
        let chrome = (inset + border) * 2.;
        let viewport = window.viewport_size();
        let bottom = (caret.y - gap).min(viewport.height - margin);
        let available_rows =
            (f32::from(bottom - margin - chrome) / f32::from(row_height)).max(0.) as usize;
        let rows = list.visible.len().max(1).min(available_rows);
        let width = length(s.metric.completion_width_min).min(viewport.width - margin * 2.);
        if rows == 0 || width <= chrome {
            return;
        }
        let height = row_height * rows as f32 + chrome;
        let x = caret.x.min(viewport.width - margin - width).max(margin);
        let start = list.visible.start.max(
            list.selected
                .map_or(0, |row| (row + 1).saturating_sub(rows)),
        );
        let mut panel = div()
            .id("debug-console-completion")
            .debug_selector(|| "debug-console-completion".into())
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .w(width)
            .h(height)
            .bg(color(c.surface_raised))
            .border(border)
            .border_color(color(a.theme.shadow.popover.ring.color))
            .rounded(length(s.radius.md))
            .shadow(crate::theme_adapter::shadow(a.theme.shadow.popover))
            .p(inset)
            .font_family(a.code_family())
            .text_size(length(s.typography.code_sm.size))
            .line_height(row_height)
            .text_color(color(c.text_primary))
            .when(list.filtered.is_empty(), |el| {
                el.child(
                    div()
                        .text_color(color(c.text_muted))
                        .child("No suggestions"),
                )
            })
            .children((start..(start + rows).min(list.visible.end)).map(|row| {
                let item = &completion.items[list.filtered[row].index];
                let (glyph, ink) = crate::completion::kind_glyph(
                    crate::state::debug_console::completion_kind(item.kind.as_deref()),
                );
                let ink = if ink == "text.secondary" {
                    c.text_secondary
                } else {
                    a.theme.syntax.color_for(ink)
                };
                div()
                    .debug_selector(move || format!("debug-console-completion-row-{row}"))
                    .flex()
                    .items_center()
                    .h(row_height)
                    .w_full()
                    .gap(length(s.space.step_1_5))
                    .when(list.selected == Some(row), |el| {
                        el.bg(color(c.fill_selected))
                    })
                    .child(
                        svg()
                            .path(format!("icons/{glyph}.svg"))
                            .size(length(s.metric.completion_kind_icon))
                            .flex_shrink_0()
                            .text_color(color(ink)),
                    )
                    .child(
                        div()
                            .min_w(Pixels::ZERO)
                            .text_ellipsis()
                            .overflow_hidden()
                            .child(item.label.clone()),
                    )
            }))
            .into_any_element();
        panel.layout_as_root(
            size(
                AvailableSpace::Definite(width),
                AvailableSpace::Definite(height),
            ),
            window,
            cx,
        );
        window.defer_draw(panel, point(x, bottom - height), 0, None);
    }

    fn paint_console_input(
        &mut self,
        layout: ConsoleInputLayout,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(FocusHandle, Bounds<Pixels>)> {
        let enabled = self.console_input_enabled();
        let focused = self.debug_console_focused();
        let caret_visible = focused && self.caret_visible(cx);
        let placeholder = self.console_input_placeholder();
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let zero = Pixels::ZERO;
        let line_height = length(s.typography.ui_md.line);
        let caret_width = length(s.metric.caret_width);
        let mark_height = length(s.border.hairline);
        let placeholder_ink = color(c.text_muted);
        let selection_ink = color(c.editor_selection);
        let mark_ink = color(c.text_primary);
        let caret_ink = color(c.editor_caret);
        let ConsoleInputLayout {
            buffer,
            selection,
            viewport,
            origin,
            caret,
            caret_row,
            caret_line,
        } = layout;
        let console = &mut self.debug.console_input;
        let scroll = console.scroll;
        let mark = console
            .input
            .composition()
            .map(|mark| mark.range.start..mark.range.start + mark.text.len());
        let input_bounds = Bounds::new(origin, viewport.size);
        console.bounds = Some(input_bounds);
        window.with_content_mask(Some(ContentMask { bounds: viewport }), |window| {
            if !enabled || buffer.is_empty() && mark.is_none() {
                crate::ime::shape_field_text(placeholder, placeholder_ink, window, cx)
                    .paint(
                        viewport.origin,
                        line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    )
                    .expect("console placeholder paint");
            }
            if !enabled {
                return;
            }
            let first_row = (f32::from(scroll.y) / f32::from(line_height)).floor() as usize;
            let end_row = (f32::from(scroll.y + viewport.size.height) / f32::from(line_height))
                .ceil() as usize;
            for row in first_row..end_row.min(buffer.line_count()) {
                let start = buffer.line_to_byte(row);
                let shaped = if row == caret_row {
                    caret_line.clone()
                } else {
                    crate::ime::shape_field_row(&buffer, row, window, cx)
                };
                let end = start + shaped.text.len();
                let row_origin = origin + point(zero, line_height * row as f32);
                let paint_range = |range: std::ops::Range<usize>,
                                   y,
                                   height,
                                   ink,
                                   window: &mut Window| {
                    if range.start < range.end && range.start <= end && range.end > start {
                        let left = shaped.x_for_index(range.start.max(start) - start);
                        let right = if range.end > end {
                            shaped.width + caret_width
                        } else {
                            shaped.x_for_index(range.end - start)
                        };
                        window.paint_quad(fill(
                            Bounds::new(row_origin + point(left, y), size(right - left, height)),
                            ink,
                        ));
                    }
                };
                if focused {
                    paint_range(selection.range(), zero, line_height, selection_ink, window);
                }
                shaped
                    .paint(row_origin, line_height, TextAlign::Left, None, window, cx)
                    .expect("console input paint");
                if let Some(mark) = &mark {
                    paint_range(
                        mark.clone(),
                        line_height - mark_height,
                        mark_height,
                        mark_ink,
                        window,
                    );
                }
                if caret_visible && row == caret_row {
                    window.paint_quad(fill(
                        Bounds::new(
                            row_origin + point(caret.x, zero),
                            size(caret_width, line_height),
                        ),
                        caret_ink,
                    ));
                }
            }
        });
        if focused {
            self.input.line_bounds = Some(input_bounds);
            Some((console.focus.clone(), input_bounds))
        } else {
            None
        }
    }
}
