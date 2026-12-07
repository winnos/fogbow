//! The native multiline prompt field for Agent Chat.

use std::path::PathBuf;

use gpui::{prelude::*, *};
use tempest_text::{Buffer, EditCommand, EditKind, Selection};

use crate::{
    agent_chat::SelectionAttachment,
    agent_chat_mention::Mention,
    foundation::Foundation,
    state::{agent_chat::transcript::Status, dock::ToolWindowId, line_input::LineInput},
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) struct Composer {
    pub(crate) input: LineInput,
    pub(crate) focus: FocusHandle,
    pub(crate) omit_current_file: bool,
    pub(crate) attachment_task: Option<Task<()>>,
    pub(crate) attachment_error: Option<&'static str>,
    pub(crate) mentioned_files: Vec<PathBuf>,
    pub(crate) mention: Option<Mention>,
    pub(crate) dismissed_mention: Option<usize>,
    pub(crate) selection: Option<SelectionAttachment>,
    focused: bool,
    scroll: Point<Pixels>,
    bounds: Option<Bounds<Pixels>>,
}

impl Composer {
    pub(crate) fn new(focus: FocusHandle) -> Self {
        Self {
            input: LineInput::multiline(""),
            focus,
            omit_current_file: false,
            attachment_task: None,
            attachment_error: None,
            mentioned_files: Vec::new(),
            mention: None,
            dismissed_mention: None,
            selection: None,
            focused: false,
            scroll: Point::default(),
            bounds: None,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.input = LineInput::multiline("");
        self.scroll = Point::default();
        self.omit_current_file = false;
        self.attachment_task = None;
        self.attachment_error = None;
        self.mentioned_files.clear();
        self.mention = None;
        self.dismissed_mention = None;
        self.selection = None;
    }
}

pub(crate) fn attachment_chip(label: String, a: &ThemeAdapter) -> Div {
    let s = &a.scales;
    div()
        .flex()
        .items_center()
        .min_w(Pixels::ZERO)
        .gap(length(s.space.step_1))
        .px(length(s.space.step_2))
        .rounded(length(s.radius.sm))
        .bg(color(a.theme.color.fill_hover))
        .text_color(color(a.theme.color.text_secondary))
        .child(div().min_w(Pixels::ZERO).truncate().child(label))
}

impl Foundation {
    pub(crate) fn focus_agent_chat_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tool_window_focused(ToolWindowId::AgentChat) {
            self.focus_tool_window(ToolWindowId::AgentChat, window, cx);
        }
        self.agent_chat.composer.focused = true;
        window.focus(&self.agent_chat.composer.focus, cx);
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.agent_chat.composer.focus);
    }

    pub(crate) fn agent_chat_composer_focused(&self) -> bool {
        self.agent_chat.composer.focused && self.tool_window_focused(ToolWindowId::AgentChat)
    }

    pub(crate) fn blur_agent_chat_composer(&mut self) {
        if !self.agent_chat.composer.focused {
            return;
        }
        let start = self.input_started();
        let now = self.input_now();
        let composer = &mut self.agent_chat.composer;
        composer.focused = false;
        self.input.line_bounds = None;
        let input = &mut composer.input;
        let transaction = input.composition().map(|mark| mark.transaction());
        if input.composition.take().is_some() {
            self.input.composition_generation += 1;
            if transaction.is_some_and(|tx| input.apply(&tx, EditKind::Isolated, now)) {
                self.record_edit(start);
            }
        }
    }

    fn agent_chat_composer_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let marked = self.agent_chat.composer.input.composition().is_some();
        match key.key.as_str() {
            "up" | "down" if marked => return true,
            "enter" | "tab" if marked => self.commit_composition(),
            "escape" if marked => self.clear_composition(),
            _ if key.modifiers.platform => return false,
            _ if self.agent_mention_key(event, cx) => {}
            "enter" if key.modifiers.shift => self.edit(EditCommand::Newline, EditKind::Typing, cx),
            "enter" => self.send_agent_chat_prompt(window, cx),
            "escape" => {
                if !self.stop_agent_chat_turn() {
                    return false;
                }
            }
            _ if !self.line_input_key(event, cx) => return false,
            _ => {}
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.agent_chat.composer.focus);
        true
    }

    pub(crate) fn agent_chat_turn_controls(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let running = self.agent_chat.active.conversation.session.status == Status::Working;
        let s = &a.scales;
        div()
            .id("agent-chat-turn-controls")
            .track_focus(&self.agent_chat.composer.focus)
            .flex()
            .flex_col()
            .flex_shrink_0()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.agent_chat_composer_focused()
                    && this.agent_chat_composer_key(event, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .when(running, |el| {
                el.child(
                    div()
                        .debug_selector(|| "agent-chat-working".into())
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(length(s.space.step_3))
                        .py(length(s.space.step_1))
                        .text_color(color(a.theme.color.text_muted))
                        .child("Working…")
                        .child(
                            div()
                                .id("agent-chat-stop")
                                .debug_selector(|| "agent-chat-stop".into())
                                .px(length(s.space.step_2))
                                .py(length(s.space.step_1))
                                .rounded(length(s.radius.sm))
                                .bg(color(a.theme.color.surface_chrome))
                                .text_color(color(a.theme.color.text_primary))
                                .hover(|style| style.bg(color(a.theme.color.fill_hover)))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.stop_agent_chat_turn();
                                }))
                                .child("Stop"),
                        ),
                )
            })
            .children(self.agent_chat.composer.attachment_error.map(|message| {
                div()
                    .px(length(s.space.step_3))
                    .text_color(color(a.theme.color.text_muted))
                    .child(message)
            }))
            .children(self.agent_mention_view(a, cx))
            .child(self.agent_chat_composer_chips(a, cx))
            .child(self.agent_chat_composer_view(a, cx))
            .into_any_element()
    }

    fn agent_chat_composer_chips(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .gap(length(a.scales.space.step_1))
            .px(length(a.scales.space.step_2))
            .children(self.agent_chat_current_file_chip(a, cx))
            .children(
                self.agent_chat
                    .composer
                    .selection
                    .as_ref()
                    .map(|selection| {
                        let label = crate::state::agent_chat::attachments::selection_label(
                            &selection.path,
                            &selection.lines,
                        );
                        attachment_chip(label, a)
                            .debug_selector(|| "agent-chat-selection-chip".into())
                            .child(
                                div()
                                    .id("agent-chat-remove-selection")
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let composer = &mut this.agent_chat.composer;
                                        composer.selection = None;
                                        composer.attachment_task = None;
                                        composer.attachment_error = None;
                                        cx.notify();
                                    }))
                                    .child("×"),
                            )
                    }),
            )
            .children(self.agent_chat.composer.mentioned_files.iter().map(|path| {
                let label = path.display().to_string();
                let selector = format!("agent-chat-mentioned-file-{label}");
                let remove = path.clone();
                attachment_chip(label, a)
                    .debug_selector(move || selector.clone())
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "agent-chat-remove-file-{}",
                                path.display()
                            )))
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let composer = &mut this.agent_chat.composer;
                                composer.mentioned_files.retain(|path| *path != remove);
                                composer.attachment_task = None;
                                composer.attachment_error = None;
                                cx.notify();
                            }))
                            .child("×"),
                    )
            }))
    }

    fn agent_chat_current_file_chip(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Option<Div> {
        if self.agent_chat.composer.omit_current_file {
            return None;
        }
        let (path, _) = self.agent_chat_current_file()?;
        Some(
            attachment_chip(path.display().to_string(), a)
                .debug_selector(|| "agent-chat-current-file".into())
                .child(
                    div()
                        .id("agent-chat-remove-current-file")
                        .debug_selector(|| "agent-chat-remove-current-file".into())
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            let composer = &mut this.agent_chat.composer;
                            composer.omit_current_file = true;
                            composer.attachment_task = None;
                            composer.attachment_error = None;
                            cx.notify();
                        }))
                        .child("×"),
                ),
        )
    }

    fn agent_chat_composer_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let line_height = length(s.typography.ui_md.line);
        let padding = length(s.space.step_2);
        let lines = self
            .agent_chat
            .composer
            .input
            .visible_snapshot()
            .0
            .line_count() as f32;
        let lines = lines.min(s.metric.debug_console_input_max_lines);
        let owner = cx.entity();
        let paint_owner = owner.clone();
        div()
            .id("agent-chat-composer")
            .debug_selector(|| "agent-chat-composer".into())
            .relative()
            .flex_shrink_0()
            .h(line_height * lines + padding * 2. + length(s.border.hairline))
            .border_t(length(s.border.hairline))
            .border_color(color(if self.agent_chat_composer_focused() {
                c.focus_ring
            } else {
                c.border_subtle
            }))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.commit_composition();
                    if !this.agent_chat_composer_focused() {
                        this.focus_agent_chat_composer(window, cx);
                    }
                    this.input.line_bounds = this.agent_chat.composer.bounds;
                    if let Some(offset) = this.character_index_for_point(event.position, window, cx)
                    {
                        let input = &mut this.agent_chat.composer.input;
                        input.select_pointer(
                            input.buffer.utf16_offset_to_byte(offset),
                            event.modifiers.shift,
                            event.click_count,
                        );
                    }
                    this.reset_caret(cx);
                    window.notify_text_input_changed(&this.agent_chat.composer.focus);
                    cx.stop_propagation();
                }),
            )
            .child(
                canvas(
                    move |bounds, window, cx| {
                        owner.update(cx, |view, cx| {
                            view.layout_agent_chat_composer(bounds, window, cx)
                        })
                    },
                    move |_, layout, window, cx| {
                        let registration = paint_owner.update(cx, |view, cx| {
                            view.paint_agent_chat_composer(layout, window, cx)
                        });
                        if let Some((focus, bounds)) = registration {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, paint_owner),
                                cx,
                            );
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
    }

    fn layout_agent_chat_composer(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &App,
    ) -> ComposerLayout {
        let s = &cx.global::<ThemeAdapter>().scales;
        let padding = length(s.space.step_2);
        let line = length(s.typography.ui_md.line);
        let zero = Pixels::ZERO;
        let viewport = Bounds::new(
            bounds.origin + point(padding, padding),
            size(
                (bounds.size.width - padding * 2.).max(zero),
                (bounds.size.height - padding * 2.).max(zero),
            ),
        );
        let composer = &mut self.agent_chat.composer;
        let (buffer, selections) = composer.input.visible_snapshot();
        let selection = selections.selections[0];
        let caret_row = buffer.byte_to_line(selection.head);
        let caret_line = crate::ime::shape_field_row(&buffer, caret_row, window, cx);
        let x = caret_line.x_for_index(selection.head - buffer.line_to_byte(caret_row));
        let y = line * caret_row as f32;
        let scroll = &mut composer.scroll;
        scroll.x = scroll
            .x
            .min(x)
            .max(x + length(s.metric.caret_width) - viewport.size.width)
            .max(zero);
        scroll.y = scroll
            .y
            .min(y)
            .max(y + line - viewport.size.height)
            .max(zero);
        ComposerLayout {
            buffer,
            selection,
            viewport,
            origin: viewport.origin - *scroll,
            caret_row,
            caret_x: x,
            caret_line,
        }
    }

    fn paint_agent_chat_composer(
        &mut self,
        layout: ComposerLayout,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(FocusHandle, Bounds<Pixels>)> {
        let focused = self.agent_chat_composer_focused();
        let caret_visible = focused && self.caret_visible(cx);
        let a = cx.global::<ThemeAdapter>();
        let line = length(a.scales.typography.ui_md.line);
        let caret_width = length(a.scales.metric.caret_width);
        let hairline = length(a.scales.border.hairline);
        let placeholder_ink = color(a.theme.color.text_muted);
        let selection_ink = color(a.theme.color.editor_selection);
        let mark_ink = color(a.theme.color.text_primary);
        let caret_ink = color(a.theme.color.editor_caret);
        let zero = Pixels::ZERO;
        let ComposerLayout {
            buffer,
            selection,
            viewport,
            origin,
            caret_row,
            caret_x,
            caret_line,
        } = layout;
        let composer = &mut self.agent_chat.composer;
        let mark = composer
            .input
            .composition()
            .map(|mark| mark.range.start..mark.range.start + mark.text.len());
        let bounds = Bounds::new(origin, viewport.size);
        composer.bounds = Some(bounds);
        window.with_content_mask(Some(ContentMask { bounds: viewport }), |window| {
            if buffer.is_empty() && mark.is_none() {
                crate::ime::shape_field_text("Ask the agent…".into(), placeholder_ink, window, cx)
                    .paint(viewport.origin, line, TextAlign::Left, None, window, cx)
                    .expect("Agent Chat placeholder paint");
            }
            let first_row = (f32::from(composer.scroll.y) / f32::from(line)).floor() as usize;
            let last_row = (f32::from(composer.scroll.y + viewport.size.height) / f32::from(line))
                .ceil() as usize;
            for row in first_row..last_row.min(buffer.line_count()) {
                let shaped = if row == caret_row {
                    caret_line.clone()
                } else {
                    crate::ime::shape_field_row(&buffer, row, window, cx)
                };
                let start = buffer.line_to_byte(row);
                let end = start + shaped.text.len();
                let origin = origin + point(zero, line * row as f32);
                let paint_range =
                    |range: std::ops::Range<usize>, y, height, ink, window: &mut Window| {
                        if range.start < range.end && range.start <= end && range.end > start {
                            let left = shaped.x_for_index(range.start.max(start) - start);
                            let right = if range.end > end {
                                shaped.width + caret_width
                            } else {
                                shaped.x_for_index(range.end - start)
                            };
                            window.paint_quad(fill(
                                Bounds::new(origin + point(left, y), size(right - left, height)),
                                ink,
                            ));
                        }
                    };
                if focused {
                    paint_range(selection.range(), zero, line, selection_ink, window);
                }
                shaped
                    .paint(origin, line, TextAlign::Left, None, window, cx)
                    .expect("Agent Chat composer paint");
                if let Some(mark) = &mark {
                    paint_range(mark.clone(), line - hairline, hairline, mark_ink, window);
                }
                if caret_visible && row == caret_row {
                    window.paint_quad(fill(
                        Bounds::new(origin + point(caret_x, zero), size(caret_width, line)),
                        caret_ink,
                    ));
                }
            }
        });
        if focused {
            self.input.line_bounds = Some(bounds);
            Some((composer.focus.clone(), bounds))
        } else {
            None
        }
    }
}

struct ComposerLayout {
    buffer: Buffer,
    selection: Selection,
    viewport: Bounds<Pixels>,
    origin: Point<Pixels>,
    caret_row: usize,
    caret_x: Pixels,
    caret_line: ShapedLine,
}
