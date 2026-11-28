use std::{cell::Cell, path::Path, rc::Rc};

use gpui::{prelude::*, *};
use tempest_text::{Buffer, Selection, SelectionSet};

use crate::{
    anchored::AnchoredLayer,
    commit_panel::{self, Check},
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    state::{
        anchored::Side,
        breakpoints::{BreakpointId, BreakpointKind, LineBreakpoint, Options},
        documents::{Document, DocumentId},
        focus::FocusRegion,
        line_input::LineInput,
        measurement::Target,
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};

fn default_log_message(doc: &Document, root: Option<&Path>, row: usize) -> String {
    let path = doc.key().map_or(doc.path.as_path(), |key| key.path());
    let relative = root
        .and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or(path);
    let mut escaped = String::new();
    for character in relative.to_string_lossy().chars() {
        // js-debug evaluates braces as expressions, including doubled braces.
        // Constant string expressions preserve the braces without evaluating path text.
        match character {
            '{' => escaped.push_str(r#"{"\u007B"}"#),
            '}' => escaped.push_str(r#"{"\u007D"}"#),
            character => escaped.push(character),
        }
    }
    format!("Breakpoint reached: {escaped}:{}", row + 1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Condition,
    HitCount,
    LogMessage,
}

impl Field {
    fn label(self) -> &'static str {
        match self {
            Self::Condition => "Condition",
            Self::HitCount => "Hit count",
            Self::LogMessage => "Log message",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Condition => "breakpoint-popover-condition",
            Self::HitCount => "breakpoint-popover-hit-count",
            Self::LogMessage => "breakpoint-popover-log-message",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Enabled,
    Suspend,
    Text(Field),
    Remove,
}

const CONTROLS: [Control; 6] = [
    Control::Enabled,
    Control::Suspend,
    Control::Text(Field::Condition),
    Control::Text(Field::HitCount),
    Control::Text(Field::LogMessage),
    Control::Remove,
];

struct TextField {
    input: LineInput,
    scroll: Cell<f32>,
    bounds: Cell<Option<Bounds<Pixels>>>,
}

impl TextField {
    fn new(text: Option<&str>) -> Self {
        let text = text.unwrap_or_default();
        Self {
            input: LineInput {
                buffer: Buffer::new(text),
                selections: SelectionSet::caret(text.len()),
                ..Default::default()
            },
            scroll: Cell::default(),
            bounds: Cell::default(),
        }
    }

    fn value(&self) -> Option<String> {
        let text = self.input.text();
        (!text.is_empty()).then_some(text)
    }
}

pub(crate) struct BreakpointPopover {
    document: DocumentId,
    breakpoint: BreakpointId,
    enabled: bool,
    suspend: bool,
    fields: [TextField; 3],
    focus: Control,
    bounds: Rc<Cell<Rect>>,
}

impl BreakpointPopover {
    fn row(&self, doc: &Document) -> Option<usize> {
        doc.breakpoints
            .rows()
            .iter()
            .find(|line| line.id == self.breakpoint)
            .map(|line| line.row)
    }

    fn focused_field(&self) -> Option<Field> {
        match self.focus {
            Control::Text(field) => Some(field),
            _ => None,
        }
    }

    pub(crate) fn text(&self) -> Option<&LineInput> {
        Some(&self.fields[self.focused_field()? as usize].input)
    }

    pub(crate) fn text_mut(&mut self) -> Option<&mut LineInput> {
        Some(&mut self.fields[self.focused_field()? as usize].input)
    }

    fn next_focus(&self, reverse: bool) -> Control {
        let index = CONTROLS
            .iter()
            .position(|&control| control == self.focus)
            .unwrap();
        let step = if reverse { CONTROLS.len() - 1 } else { 1 };
        let next = (index + step) % CONTROLS.len();
        if self.suspend && CONTROLS[next] == Control::Text(Field::LogMessage) {
            CONTROLS[(next + step) % CONTROLS.len()]
        } else {
            CONTROLS[next]
        }
    }

    pub(crate) fn painted(&self) -> bool {
        self.bounds.get().height > 0.
            && self
                .focused_field()
                .is_some_and(|field| self.fields[field as usize].bounds.get().is_some())
    }
}

impl Foundation {
    pub(crate) fn breakpoint_popover_focused(&self) -> bool {
        self.breakpoint_popover.is_some()
            && self.focus.owns(FocusRegion::Query)
            && self.line_input.is_none()
            && self.popup.is_none()
            && self.dialog.is_none()
            && self.run_dialog.is_none()
            && self.clone_dialog.is_none()
            && self.menu.is_none()
            && !self.project_prompt_open
            && !self.evaluate_focused()
    }

    pub(crate) fn open_breakpoint_popover(
        &mut self,
        row: usize,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        let document = doc.id;
        let create = shift && doc.breakpoints.at(row).is_none();
        if create {
            let root = self
                .canonical_file_operation_root
                .as_deref()
                .or(self.project_root.as_deref());
            let message = default_log_message(doc, root, row);
            let Some(lines) = self.line_breakpoints_mut(row) else {
                return;
            };
            lines.toggle_with_options(
                row,
                Options {
                    log_message: Some(message),
                    ..Options::default()
                },
            );
        }
        let Some(LineBreakpoint {
            id,
            enabled,
            options,
            ..
        }) = self
            .documents
            .active()
            .and_then(|doc| doc.breakpoints.at(row))
            .cloned()
        else {
            return;
        };
        let mut message = TextField::new(options.log_message.as_deref());
        if create {
            message.input.selections.selections[0] = Selection {
                anchor: 0,
                head: message.input.buffer.len_bytes(),
            };
        }
        self.focus_region(FocusRegion::Query, window, cx);
        self.breakpoint_popover = Some(BreakpointPopover {
            document,
            breakpoint: id,
            enabled,
            suspend: options.kind() != BreakpointKind::Logpoint,
            fields: [
                TextField::new(options.condition.as_deref()),
                TextField::new(options.hit_condition.as_deref()),
                message,
            ],
            focus: Control::Text(if create {
                Field::LogMessage
            } else {
                Field::Condition
            }),
            bounds: Default::default(),
        });
        self.input.drag_additive = false;
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn sync_breakpoint_popover(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<(Bounds<Pixels>, f32)> {
        let popup = self.breakpoint_popover.as_ref()?;
        let geometry = self
            .documents
            .active()
            .filter(|doc| doc.id == popup.document && self.breakpoint_popover_focused())
            .and_then(|doc| popup.row(doc))
            .and_then(|row| self.breakpoint_geometry(row, window, cx))
            .filter(|(disc, _)| {
                self.hover_editor_area().is_some_and(|area| {
                    f32::from(disc.origin.y) >= area.y
                        && f32::from(disc.bottom()) <= area.y + area.height
                })
            });
        if geometry.is_none() {
            self.finish_breakpoint_popover(false, cx);
        }
        geometry
    }

    fn finish_breakpoint_popover(&mut self, remove: bool, cx: &mut Context<Self>) {
        let focused = self.breakpoint_popover_focused();
        if focused && !remove {
            self.commit_composition();
        }
        let Some(popup) = self.breakpoint_popover.take() else {
            return;
        };
        let root = self
            .canonical_file_operation_root
            .as_deref()
            .or(self.project_root.as_deref());
        if let Some(doc) = self.documents.get_mut(popup.document)
            && let Some(row) = popup.row(doc)
        {
            if remove {
                doc.breakpoints.toggle(row);
            } else {
                let [condition, hit_count, message] = &popup.fields;
                let options = Options {
                    condition: condition.value(),
                    hit_condition: hit_count.value(),
                    log_message: (!popup.suspend).then(|| {
                        message
                            .value()
                            .unwrap_or_else(|| default_log_message(doc, root, row))
                    }),
                };
                if doc
                    .breakpoints
                    .at(row)
                    .is_some_and(|line| line.enabled != popup.enabled)
                {
                    doc.breakpoints.toggle_enabled(row);
                }
                doc.breakpoints.set_options(row, options);
            }
        }
        if focused {
            self.focus.set(FocusRegion::Editor);
            self.input.line_bounds = None;
            self.reset_caret(cx);
        }
        cx.notify();
    }

    pub(crate) fn breakpoint_popover_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let marked = self
            .text_target()
            .is_some_and(|input| input.composition().is_some());
        let popup = self.breakpoint_popover.as_ref().unwrap();
        match event.keystroke.key.as_str() {
            "enter" | "tab" if marked => self.commit_composition(),
            "escape" if marked => self.clear_composition(),
            "tab" => {
                self.focus_breakpoint_control(popup.next_focus(event.keystroke.modifiers.shift))
            }
            "enter" | "space" if popup.focused_field().is_none() => {
                self.activate_breakpoint_control(popup.focus, cx)
            }
            "enter" | "escape" => self.finish_breakpoint_popover(false, cx),
            _ if event.keystroke.modifiers.platform || popup.focused_field().is_none() => {
                return false;
            }
            _ => return self.line_input_key(event, cx),
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    fn focus_breakpoint_control(&mut self, control: Control) {
        self.commit_composition();
        let popup = self.breakpoint_popover.as_mut().unwrap();
        popup.focus = control;
        self.input.line_bounds = popup
            .focused_field()
            .and_then(|field| popup.fields[field as usize].bounds.get());
    }

    fn activate_breakpoint_control(&mut self, control: Control, cx: &mut Context<Self>) {
        if control == Control::Remove {
            self.finish_breakpoint_popover(true, cx);
            return;
        }
        self.focus_breakpoint_control(control);
        let popup = self.breakpoint_popover.as_mut().unwrap();
        match control {
            Control::Enabled => popup.enabled = !popup.enabled,
            Control::Suspend => popup.suspend = !popup.suspend,
            _ => unreachable!(),
        }
    }

    pub(crate) fn breakpoint_popover_warning(&self) -> Option<&str> {
        let popup = self.breakpoint_popover.as_ref()?;
        let doc = self.documents.active()?;
        let index = doc
            .breakpoints
            .rows()
            .iter()
            .filter(|line| line.enabled)
            .position(|line| line.id == popup.breakpoint)?;
        self.debug.controller.message(doc.key()?.path(), index)
    }

    pub(crate) fn render_breakpoint_popover(
        &self,
        geometry: (Bounds<Pixels>, f32),
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnchoredLayer> {
        let popup = self.breakpoint_popover.as_ref()?;
        let area = self.hover_editor_area()?;
        let (disc, gutter_right) = geometry;
        let (s, c) = (&a.scales, &a.theme.color);
        let panel = div()
            .id("breakpoint-popover")
            .debug_selector(|| "breakpoint-popover".into())
            .w(length(s.metric.breakpoint_popover_width))
            .max_w_full()
            .max_h_full()
            .overflow_y_scroll()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.finish_breakpoint_popover(false, cx);
                    window.notify_text_input_changed(&this.focus_handle);
                    let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
                    if area.contains(x, y) && x < gutter_right {
                        cx.stop_propagation();
                    }
                }),
            )
            .bg(color(c.surface_overlay))
            .border(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .rounded(length(s.radius.md))
            .shadow(shadow(a.theme.shadow.popover))
            .p(length(s.space.step_3))
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .text_size(length(s.typography.ui_md.size))
            .text_color(color(c.text_primary))
            .child(
                div()
                    .font_weight(weight(&s.typography.ui_md_strong))
                    .child("Edit Breakpoint"),
            )
            .child(
                div()
                    .flex()
                    .gap(length(s.space.step_3))
                    .child(self.breakpoint_checkbox(
                        "breakpoint-popover-enabled",
                        "Enabled",
                        Control::Enabled,
                        popup.enabled,
                        a,
                        cx,
                    ))
                    .child(self.breakpoint_checkbox(
                        "breakpoint-popover-suspend",
                        "Suspend",
                        Control::Suspend,
                        popup.suspend,
                        a,
                        cx,
                    )),
            )
            .child(self.breakpoint_field(Field::Condition, "Expression", a, cx))
            .child(self.breakpoint_field(Field::HitCount, "Hit count expression", a, cx))
            .child(self.breakpoint_field(
                Field::LogMessage,
                "Use {expr} to interpolate a value",
                a,
                cx,
            ))
            .children(self.breakpoint_popover_warning().map(|message| {
                div()
                    .debug_selector(|| "breakpoint-popover-warning".into())
                    .text_size(length(s.typography.ui_sm.size))
                    .text_color(color(c.diag_warning))
                    .child(message.to_owned())
            }))
            .child(
                div().flex().justify_end().child(
                    commit_panel::button(
                        "breakpoint-popover-remove",
                        "Remove",
                        true,
                        popup.focus == Control::Remove,
                        a,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.finish_breakpoint_popover(true, cx);
                        window.notify_text_input_changed(&this.focus_handle);
                    })),
                ),
            );
        Some(AnchoredLayer {
            anchor: Rect {
                x: disc.origin.x.into(),
                y: disc.origin.y.into(),
                width: disc.size.width.into(),
                height: disc.size.height.into(),
            },
            area,
            prefer: Side::Below,
            gap: s.space.step_1,
            margin: s.space.step_2,
            bounds: popup.bounds.clone(),
            child: panel.into_any_element(),
        })
    }

    fn breakpoint_checkbox(
        &self,
        id: &'static str,
        label: &'static str,
        control: Control,
        checked: bool,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (s, c) = (&a.scales, &a.theme.color);
        let focused = self
            .breakpoint_popover
            .as_ref()
            .is_some_and(|popup| popup.focus == control);
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex()
            .items_center()
            .gap(length(s.space.step_1))
            .px(length(s.space.step_1))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(if focused {
                c.focus_ring
            } else {
                c.surface_overlay
            }))
            .cursor_pointer()
            .hover(|style| style.bg(color(c.fill_hover)))
            .child(commit_panel::checkbox(
                id,
                if checked { Check::On } else { Check::Off },
                true,
                a,
            ))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.activate_breakpoint_control(control, cx);
                this.reset_caret(cx);
                window.notify_text_input_changed(&this.focus_handle);
            }))
    }

    fn breakpoint_field(
        &self,
        field: Field,
        placeholder: &'static str,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let popup = self.breakpoint_popover.as_ref().unwrap();
        let enabled = field != Field::LogMessage || !popup.suspend;
        let focused = popup.focused_field() == Some(field);
        let (s, c) = (&a.scales, &a.theme.color);
        let owner = cx.entity();
        let id = field.id();
        let input = div()
            .id(id)
            .debug_selector(move || id.into())
            .h(length(s.metric.form_field_height))
            .flex_shrink_0()
            .border(length(s.border.hairline))
            .border_color(color(if !enabled {
                c.border_disabled
            } else if focused {
                c.focus_ring
            } else {
                c.border_subtle
            }))
            .rounded(length(s.radius.xs))
            .bg(color(if enabled {
                c.surface_editor
            } else {
                c.surface_overlay
            }))
            .when(enabled, |input| {
                input
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                let painted = owner.update(cx, |view, cx| {
                                    let popup = view.breakpoint_popover.as_ref()?;
                                    let input = &popup.fields[field as usize];
                                    let bounds = paint_query(
                                        view,
                                        QueryPaint {
                                            input: &input.input,
                                            placeholder,
                                            scroll: &input.scroll,
                                            target: Target::LineInput {
                                                session: popup.document,
                                                revision: input.input.revision,
                                                generation: view.input.composition_generation,
                                            },
                                        },
                                        bounds,
                                        window,
                                        cx,
                                    );
                                    input.bounds.set(Some(bounds));
                                    if view.breakpoint_popover_focused()
                                        && popup.focused_field() == Some(field)
                                    {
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
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.focus_breakpoint_control(Control::Text(field));
                            if let Some(index) =
                                this.character_index_for_point(event.position, window, cx)
                                && let Some(input) = this.text_target_mut()
                            {
                                let byte = input.buffer.utf16_offset_to_byte(index);
                                input.select_pointer(
                                    byte,
                                    event.modifiers.shift,
                                    event.click_count,
                                );
                            }
                            this.reset_caret(cx);
                            window.notify_text_input_changed(&this.focus_handle);
                            cx.stop_propagation();
                        }),
                    )
            })
            .when(!enabled, |input| {
                let text = popup.fields[field as usize]
                    .value()
                    .unwrap_or_else(|| placeholder.into());
                input
                    .flex()
                    .items_center()
                    .px(length(s.metric.picker_input_padding_x))
                    .line_height(length(s.typography.ui_md.line))
                    .text_color(color(c.text_disabled))
                    .child(
                        div()
                            .debug_selector(|| "breakpoint-popover-log-message-disabled".into())
                            .truncate()
                            .child(text),
                    )
            });
        div()
            .flex()
            .flex_col()
            .gap(length(s.space.step_1))
            .child(
                div()
                    .text_size(length(s.typography.ui_sm.size))
                    .text_color(color(if enabled {
                        c.text_secondary
                    } else {
                        c.text_disabled
                    }))
                    .child(field.label()),
            )
            .child(input)
    }
}
