use crate::{
    anchored::AnchoredLayer,
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    state::{
        anchored::{Side, room},
        color_picker::{Control, Hsva, Key, KeyEffect, Session},
        editor_groups::GroupId,
        focus::FocusRegion,
        measurement::Target,
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, ops::Range, rc::Rc};
use tempest_syntax::color::Rgba as LiteralColor;

pub(crate) struct ColorPicker {
    pub(crate) session: Session,
    group: GroupId,
    anchor: Rect,
    area: Rect,
    bounds: Rc<Cell<Rect>>,
    pub(crate) hue_bounds: Rc<Cell<Bounds<Pixels>>>,
    scroll: Cell<f32>,
    drag: Option<(Control, Bounds<Pixels>)>,
    pending: Option<(Control, f64, f64)>,
}

impl Foundation {
    pub(crate) fn color_picker_active(&self) -> bool {
        self.color_picker.as_ref().is_some_and(|picker| {
            self.focus.owns(FocusRegion::Editor)
                && self.documents.groups.focused() == picker.group
                && self
                    .documents
                    .active()
                    .is_some_and(|doc| picker.session.matches(doc))
        })
    }

    pub(crate) fn color_picker_focused(&self) -> bool {
        self.color_picker_active()
            && self.color_picker.as_ref().unwrap().session.control == Control::Literal
    }

    pub(crate) fn open_color_picker(
        &mut self,
        range: Range<usize>,
        square: Bounds<Pixels>,
        editor: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.active_refactor_document_busy() {
            return false;
        }
        self.commit_document_composition();
        let area = Rect {
            x: editor.origin.x.into(),
            y: editor.origin.y.into(),
            width: editor.size.width.into(),
            height: editor.size.height.into(),
        };
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let Some(session) = Session::open(doc, range) else {
            return false;
        };
        let viewport = doc.viewport.borrow();
        let anchor = Rect {
            x: f32::from(square.origin.x) - area.x + viewport.x,
            y: f32::from(square.origin.y) - area.y + viewport.y,
            width: square.size.width.into(),
            height: square.size.height.into(),
        };
        drop(viewport);
        self.close_completion();
        self.close_signature();
        self.diagnostic_hover.hide();
        self.popup_generation += 1;
        self.input.drag = None;
        self.input.line_bounds = None;
        self.color_picker = Some(ColorPicker {
            session,
            group: self.documents.groups.focused(),
            anchor,
            area,
            bounds: Rc::default(),
            hue_bounds: Rc::default(),
            scroll: Cell::default(),
            drag: None,
            pending: None,
        });
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
        true
    }

    pub(crate) fn open_color_picker_for_swatch(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((line, _)) = self.caret_anchor_rect(range.start, window, cx) else {
            return false;
        };
        let a = cx.global::<ThemeAdapter>();
        let zoom = crate::editor::fold_zoom(a);
        let side = (a.scales.metric.color_swatch_size * zoom).min(line.height);
        let square = Bounds::new(
            point(length(line.x), length(line.y + (line.height - side) / 2.)),
            size(length(side), length(side)),
        );
        self.open_color_picker(range, square, self.input.bounds.unwrap().1, window, cx)
    }

    pub(crate) fn color_picker_painted(&self) -> bool {
        self.color_picker
            .as_ref()
            .is_some_and(|picker| picker.bounds.get().width > 0.)
    }

    pub(crate) fn sync_color_picker(&mut self) {
        if !self.color_picker_active() && self.color_picker.take().is_some() {
            self.input.line_bounds = None;
        }
        if let Some(picker) = &mut self.color_picker {
            let doc = self.documents.get_mut(picker.session.document).unwrap();
            picker.session.sync_field(doc);
        }
    }

    pub(crate) fn close_color_picker(
        &mut self,
        cancel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !cancel && self.color_picker_active() {
            self.commit_composition();
            self.sync_color_picker();
            self.flush_color_picker_drag(cx);
        }
        if let Some(picker) = self.color_picker.take() {
            if let Some(doc) = self.documents.get_mut(picker.session.document) {
                picker.session.finish(doc, cancel);
            }
            self.input.line_bounds = None;
            self.reset_caret(cx);
            window.notify_text_input_changed(&self.focus_handle);
        }
    }

    pub(crate) fn dismiss_color_picker_at(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.color_picker.as_ref().is_some_and(|picker| {
            !picker
                .bounds
                .get()
                .contains(position.x.into(), position.y.into())
        }) {
            self.close_color_picker(false, window, cx);
        }
    }

    pub(crate) fn color_picker_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sync_color_picker();
        let Some(picker) = &mut self.color_picker else {
            return false;
        };
        let key = match event.keystroke.key.as_str() {
            "enter" => Key::Enter,
            "escape" => Key::Escape,
            "tab" => Key::Tab {
                backwards: event.keystroke.modifiers.shift,
            },
            "left" => Key::Arrow { x: -1, y: 0 },
            "right" => Key::Arrow { x: 1, y: 0 },
            "up" => Key::Arrow { x: 0, y: -1 },
            "down" => Key::Arrow { x: 0, y: 1 },
            _ => Key::Other,
        };
        match picker.session.key(key) {
            KeyEffect::Commit => self.close_color_picker(false, window, cx),
            KeyEffect::Cancel => self.close_color_picker(true, window, cx),
            KeyEffect::CommitMark => self.commit_composition(),
            KeyEffect::ClearMark => self.clear_composition(),
            KeyEffect::Field => return self.line_input_key(event, cx),
            KeyEffect::Move(control, x, y) => self.set_picker_control(control, x, y, cx),
            KeyEffect::Consume => {}
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    fn set_picker_control(&mut self, control: Control, x: f64, y: f64, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.color_picker else {
            return;
        };
        if let Some(doc) = self.documents.get_mut(picker.session.document) {
            picker.session.set(doc, control, x, y);
            cx.notify();
        }
    }

    fn flush_color_picker_drag(&mut self, cx: &mut Context<Self>) {
        if let Some((control, x, y)) = self
            .color_picker
            .as_mut()
            .and_then(|picker| picker.pending.take())
        {
            let before = self.documents.active().map(|doc| doc.version);
            self.set_picker_control(control, x, y, cx);
            if let Some(doc) = self.documents.active()
                && Some(doc.version) != before
            {
                crate::web_perf::record_picker_drag_edit(doc.version);
            }
        }
    }

    fn color_picker_drag(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = &mut self.color_picker else {
            return;
        };
        let Some((control, bounds)) = picker.drag else {
            return;
        };
        let coordinate = coordinates(position, bounds);
        if picker
            .pending
            .replace((control, coordinate.0, coordinate.1))
            .is_none()
        {
            let bounds = picker.bounds.clone();
            cx.on_next_frame(window, move |this, _, cx| {
                if this
                    .color_picker
                    .as_ref()
                    .is_some_and(|picker| Rc::ptr_eq(&picker.bounds, &bounds))
                {
                    this.flush_color_picker_drag(cx);
                }
            });
        }
        cx.notify();
    }

    pub(crate) fn render_color_picker(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnchoredLayer> {
        let picker = self.color_picker.as_ref()?;
        // The mouse-down in a sibling pane runs before that pane is repainted as primary.
        let area = if picker.bounds.get().width > 0. {
            self.hover_editor_area().unwrap_or(picker.area)
        } else {
            picker.area
        };
        let viewport = self.documents.active()?.viewport.borrow();
        let anchor = Rect {
            x: picker.anchor.x + area.x - viewport.x,
            y: picker.anchor.y + area.y - viewport.y,
            ..picker.anchor
        };
        let s = &a.scales;
        let c = &a.theme.color;
        let margin = s.space.step_2;
        let gap = s.metric.anchored_gap;
        let edges = 2. * (s.space.step_2 + s.border.hairline);
        let vertical = room(anchor, area, Side::Above, gap, margin).max(room(
            anchor,
            area,
            Side::Below,
            gap,
            margin,
        ));
        let fixed = edges
            + s.metric.color_picker_strip * 2.
            + s.metric.button_height
            + 3. * s.space.step_2
            + if picker.session.invalid {
                s.typography.ui_sm.line + s.space.step_2
            } else {
                0.
            };
        let width = s
            .metric
            .color_picker_width
            .min((area.width - 2. * margin).max(0.));
        let square = s
            .metric
            .color_picker_square
            .min(width - edges)
            .min(vertical - fixed)
            .max(s.metric.color_picker_strip);
        Some(AnchoredLayer {
            anchor,
            area,
            prefer: Side::Below,
            gap,
            margin,
            bounds: picker.bounds.clone(),
            child: div()
                .id("color-picker")
                .debug_selector(|| "color-picker".into())
                .occlude()
                .w(length(width))
                .max_w_full()
                .flex()
                .flex_col()
                .gap(length(s.space.step_2))
                .p(length(s.space.step_2))
                .bg(color(c.surface_overlay))
                .rounded(length(s.radius.md))
                .border(length(s.border.hairline))
                .border_color(color(c.border_subtle))
                .child(self.picker_track(Control::SaturationValue, square, picker, a, cx))
                .child(self.picker_track(Control::Hue, s.metric.color_picker_strip, picker, a, cx))
                .child(self.picker_track(
                    Control::Alpha,
                    s.metric.color_picker_strip,
                    picker,
                    a,
                    cx,
                ))
                .child(self.picker_field(picker, a, cx))
                .when(picker.session.invalid, |el| {
                    el.child(
                        div()
                            .debug_selector(|| "color-picker-invalid".into())
                            .text_size(length(s.typography.ui_sm.size))
                            .line_height(length(s.typography.ui_sm.line))
                            .text_color(color(c.diag_error))
                            .child("Enter a valid colour literal"),
                    )
                })
                .into_any_element(),
        })
    }

    fn picker_track(
        &self,
        control: Control,
        height: f32,
        picker: &ColorPicker,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let id = match control {
            Control::SaturationValue => "color-picker-sv",
            Control::Hue => "color-picker-hue",
            Control::Alpha => "color-picker-alpha",
            Control::Literal => unreachable!(),
        };
        let owner = cx.entity();
        let hsv = picker.session.color;
        let version = self.documents.active().map(|doc| doc.version);
        let active = picker.session.control == control;
        let bounds = if control == Control::Hue {
            picker.hue_bounds.clone()
        } else {
            Rc::default()
        };
        let hit_bounds = bounds.clone();
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_shrink_0()
            .h(length(height))
            .when(control == Control::SaturationValue, |el| {
                el.w(length(height)).self_center()
            })
            .when(control != Control::SaturationValue, |el| el.w_full())
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.commit_composition();
                    this.sync_color_picker();
                    if let Some(picker) = &mut this.color_picker {
                        picker.session.control = control;
                        let bounds = hit_bounds.get();
                        picker.drag = Some((control, bounds));
                        this.color_picker_drag(event.position, window, cx);
                        this.input.line_bounds = None;
                        window.notify_text_input_changed(&this.focus_handle);
                    }
                    cx.stop_propagation();
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |track, _, window, cx| {
                        bounds.set(track);
                        paint_track(control, hsv, track, window, cx);
                        if active && let Some(version) = version {
                            crate::web_perf::record_picker_drag_paint(version);
                        }
                        if active {
                            let view = owner.clone();
                            window.on_mouse_event(
                                move |event: &MouseMoveEvent, phase, window, cx| {
                                    if phase == DispatchPhase::Capture
                                        && event.pressed_button == Some(MouseButton::Left)
                                        && view
                                            .read(cx)
                                            .color_picker
                                            .as_ref()
                                            .is_some_and(|picker| picker.drag.is_some())
                                    {
                                        view.update(cx, |this, cx| {
                                            this.color_picker_drag(event.position, window, cx)
                                        });
                                        cx.stop_propagation();
                                    }
                                },
                            );
                            let view = owner.clone();
                            window.on_mouse_event(
                                move |event: &MouseUpEvent, phase, window, cx| {
                                    if phase == DispatchPhase::Capture
                                        && event.button == MouseButton::Left
                                        && view
                                            .read(cx)
                                            .color_picker
                                            .as_ref()
                                            .is_some_and(|picker| picker.drag.is_some())
                                    {
                                        view.update(cx, |this, cx| {
                                            this.color_picker_drag(event.position, window, cx);
                                            this.color_picker.as_mut().unwrap().drag = None;
                                        });
                                    }
                                },
                            );
                        }
                    },
                )
                .size_full(),
            )
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(if active {
                c.focus_ring
            } else {
                c.border_subtle
            }))
    }

    fn picker_field(
        &self,
        picker: &ColorPicker,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let owner = cx.entity();
        let focused = self.color_picker_focused();
        div()
            .id("color-picker-literal")
            .debug_selector(|| "color-picker-literal".into())
            .h(length(s.metric.button_height))
            .bg(color(c.surface_editor))
            .border(length(s.border.hairline))
            .border_color(color(if picker.session.invalid {
                c.diag_error
            } else if focused {
                c.focus_ring
            } else {
                c.border_subtle
            }))
            .rounded(length(s.radius.sm))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.commit_composition();
                    if let Some(picker) = &mut this.color_picker {
                        picker.session.control = Control::Literal;
                        if let Some(index) =
                            this.character_index_for_point(event.position, window, cx)
                        {
                            let input = &mut this.color_picker.as_mut().unwrap().session.input;
                            let byte = input.buffer.utf16_offset_to_byte(index);
                            input.select_pointer(byte, event.modifiers.shift, event.click_count);
                        }
                        this.reset_caret(cx);
                        window.notify_text_input_changed(&this.focus_handle);
                    }
                    cx.stop_propagation();
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let (focus, bounds) = owner.update(cx, |view, cx| {
                            let picker = view.color_picker.as_ref().unwrap();
                            let bounds = paint_query(
                                view,
                                QueryPaint {
                                    input: &picker.session.input,
                                    placeholder: "",
                                    scroll: &picker.scroll,
                                    target: Target::LineInput {
                                        session: view.popup_generation,
                                        revision: picker.session.input.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            view.input.line_bounds = Some(bounds);
                            (view.focus_handle.clone(), bounds)
                        });
                        if focused {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, owner),
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            )
    }
}

fn coordinates(position: Point<Pixels>, bounds: Bounds<Pixels>) -> (f64, f64) {
    let x = f64::from((position.x - bounds.origin.x) / bounds.size.width);
    let y = f64::from((position.y - bounds.origin.y) / bounds.size.height);
    (x, y)
}

fn display(rgba: LiteralColor) -> Hsla {
    gpui::Rgba {
        r: rgba.red as f32,
        g: rgba.green as f32,
        b: rgba.blue as f32,
        a: rgba.alpha as f32,
    }
    .into()
}

fn pure_hue(hue: f64) -> Hsla {
    display(
        Hsva {
            hue,
            saturation: 1.,
            value: 1.,
            alpha: 1.,
        }
        .into(),
    )
}

fn shade(from: Hsla, to: Hsla, angle: f32) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(from, 0.),
        linear_color_stop(to, 1.),
    )
}

fn paint_track(control: Control, hsv: Hsva, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) {
    let a = cx.global::<ThemeAdapter>();
    let c = &a.theme.color;
    let s = &a.scales;
    let light = color(c.color_picker_light);
    let dark = color(c.color_picker_dark);
    let clear = Hsla { a: 0., ..dark };
    let (x, y) = match control {
        Control::SaturationValue => {
            window.paint_quad(fill(bounds, shade(light, pure_hue(hsv.hue), 90.)));
            window.paint_quad(fill(bounds, shade(clear, dark, 180.)));
            (hsv.saturation as f32, (1. - hsv.value) as f32)
        }
        Control::Hue => {
            const SECTORS: u8 = 6;
            let width = bounds.size.width / f32::from(SECTORS);
            for sector in 0..SECTORS {
                let segment = Bounds::new(
                    bounds.origin + point(width * f32::from(sector), length(0.)),
                    size(width, bounds.size.height),
                );
                let from = pure_hue(f64::from(sector) / f64::from(SECTORS));
                let to = pure_hue(f64::from(sector + 1) / f64::from(SECTORS));
                window.paint_quad(fill(segment, shade(from, to, 90.)));
            }
            (hsv.hue as f32, 0.5)
        }
        Control::Alpha => {
            window.paint_quad(fill(bounds, color(c.editor_swatch_checker_light)));
            let tile = bounds.size.height / 2.;
            let dark_check = color(c.editor_swatch_checker_dark);
            for col in 0..(bounds.size.width / tile).ceil() as usize {
                let x = tile * col as f32;
                window.paint_quad(fill(
                    Bounds::new(
                        bounds.origin + point(x, tile * (col % 2) as f32),
                        size(tile.min(bounds.size.width - x), tile),
                    ),
                    dark_check,
                ));
            }
            let opaque = display(Hsva { alpha: 1., ..hsv }.into());
            window.paint_quad(fill(bounds, shade(Hsla { a: 0., ..opaque }, opaque, 90.)));
            (hsv.alpha as f32, 0.5)
        }
        Control::Literal => unreachable!(),
    };
    let thumb = length(s.metric.color_picker_thumb);
    let ring = length(s.metric.color_picker_thumb_ring);
    let thumb_bounds = Bounds::new(
        bounds.origin
            + point(
                bounds.size.width * x - thumb / 2.,
                bounds.size.height * y - thumb / 2.,
            ),
        size(thumb, thumb),
    );
    window.paint_quad(quad(
        thumb_bounds,
        thumb / 2.,
        clear,
        ring,
        dark,
        BorderStyle::Solid,
    ));
    let inner = thumb_bounds.inset(ring);
    window.paint_quad(quad(
        inner,
        thumb / 2. - ring,
        clear,
        ring,
        light,
        BorderStyle::Solid,
    ));
}
