//! Tempest's viewport-only editor element. The rope is shared, never flattened.
use crate::state::editor::{display_byte, expand_tabs};
use crate::{
    foundation::Foundation,
    state::{
        documents::DocumentId,
        editor::{Viewport, gutter_width, visible_lines},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{cell::RefCell, rc::Rc};
use tempest_text::{Buffer, SelectionSet};

pub(crate) struct EditorElement {
    owner: Entity<Foundation>,
    document: DocumentId,
    buffer: Buffer,
    selections: SelectionSet,
    viewport: Rc<RefCell<Viewport>>,
    focused: bool,
}
struct Row {
    index: usize,
    start: usize,
    text: ShapedLine,
    number: ShapedLine,
    tabs: Vec<(usize, usize)>,
}
impl Row {
    fn display(&self, byte: usize) -> usize {
        display_byte(byte, &self.tabs)
    }
}
pub(crate) struct Layout {
    rows: Vec<Row>,
    hitbox: Hitbox,
    gutter: f32,
    line_height: f32,
    top: f32,
}
impl Foundation {
    pub(crate) fn editor(&self, focused: bool, cx: &Context<Self>) -> Option<EditorElement> {
        let doc = self.documents.active()?;
        Some(EditorElement {
            owner: cx.entity(),
            document: doc.id,
            buffer: doc.buffer.as_ref()?.snapshot(),
            selections: doc.selections.clone(),
            viewport: doc.viewport.clone(),
            focused,
        })
    }
    pub fn scroll_editor(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        if let Some(doc) = self.documents.active() {
            doc.viewport.borrow_mut().scroll_to(x, y);
            cx.notify();
        }
    }
}
fn shape(text: String, ink: Hsla, a: &ThemeAdapter, window: &Window) -> ShapedLine {
    let len = text.len();
    window.text_system().shape_line(
        text.into(),
        length(a.scales.typography.code_md.size),
        &[TextRun {
            len,
            font: {
                let mut font = a.font(true, &a.scales.typography.code_md, false);
                font.features = crate::theme_adapter::tabular_figures();
                font
            },
            color: ink,
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    )
}
impl IntoElement for EditorElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Layout;
    fn id(&self) -> Option<ElementId> {
        Some("editor-text".into())
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            size: size(relative(1.).into(), relative(1.).into()),
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Layout {
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let line_height = s.typography.code_md.line;
        let cell: f32 = shape("0".into(), color(a.theme.color.text_primary), a, window)
            .width()
            .into();
        let gutter = gutter_width(
            self.buffer.line_count(),
            cell,
            s.metric.gutter_number_min_digits as usize,
            s.metric.gutter_pad_left + s.metric.gutter_marker_lane + s.metric.gutter_pad_right,
        );
        let mut v = self.viewport.borrow_mut();
        v.width = (f32::from(bounds.size.width) - gutter).max(0.);
        v.height = (f32::from(bounds.size.height) - s.space.step_1).max(0.);
        v.content_height = self.buffer.line_count() as f32 * line_height;
        let (x, y) = (v.x, v.y);
        v.scroll_to(x, y);
        let selection = self.selections.selections[0];
        let caret_row = self.buffer.byte_to_line(selection.head);
        if v.last_head
            .replace(selection.head)
            .is_some_and(|previous| previous != selection.head)
        {
            v.reveal_caret = true;
        }
        // Reveal only after a caret move, never in response to a scroll.
        if v.reveal_caret {
            let text = self.buffer.line(caret_row).unwrap().to_string();
            let (text, tabs) = expand_tabs(text.trim_end_matches('\n'));
            let shaped = shape(text, color(a.theme.color.text_primary), a, window);
            let x = f32::from(shaped.x_for_index(display_byte(
                selection.head - self.buffer.line_to_byte(caret_row),
                &tabs,
            )));
            v.content_width = v.content_width.max(x + line_height);
            v.reveal(x, caret_row as f32 * line_height, line_height);
        }
        v.visible = visible_lines(v.y, v.height, line_height, self.buffer.line_count());
        let rows = v
            .visible
            .clone()
            .map(|index| {
                let text = self.buffer.line(index).unwrap().to_string();
                let (text, tabs) = expand_tabs(text.trim_end_matches('\n'));
                let text = shape(text, color(a.theme.color.text_primary), a, window);
                v.content_width = v
                    .content_width
                    .max(f32::from(text.width()) + s.space.step_4);
                Row {
                    index,
                    start: self.buffer.line_to_byte(index),
                    tabs,
                    text,
                    number: shape(
                        (index + 1).to_string(),
                        color(if index == caret_row {
                            a.theme.color.editor_line_number_active
                        } else {
                            a.theme.color.editor_line_number
                        }),
                        a,
                        window,
                    ),
                }
            })
            .collect();
        Layout {
            rows,
            hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
            gutter,
            line_height,
            top: s.space.step_1,
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        layout: &mut Layout,
        window: &mut Window,
        cx: &mut App,
    ) {
        cx.update_global::<ThemeAdapter, _>(|a, cx| {
            let s = &a.scales;
            let c = &a.theme.color;
            let v = self.viewport.borrow();
            let (scroll_x, scroll_y) = (v.x, v.y);
            let selection = self.selections.selections[0];
            let range = selection.range();
            let multi_line =
                self.buffer.byte_to_line(range.start) != self.buffer.byte_to_line(range.end);
            let origin = bounds.origin;
            let text_left = origin.x + length(layout.gutter);
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                if !multi_line {
                    let row = self.buffer.byte_to_line(selection.head);
                    window.paint_quad(fill(
                        Bounds::new(
                            point(
                                origin.x,
                                origin.y
                                    + length(
                                        layout.top + row as f32 * layout.line_height - scroll_y,
                                    ),
                            ),
                            size(bounds.size.width, length(layout.line_height)),
                        ),
                        color(c.editor_current_line),
                    ));
                }
                let text_bounds = Bounds::new(
                    point(text_left, origin.y),
                    size(
                        (bounds.size.width - length(layout.gutter)).max(length(s.space.step_0)),
                        bounds.size.height,
                    ),
                );
                window.with_content_mask(
                    Some(ContentMask {
                        bounds: text_bounds,
                    }),
                    |window| {
                        for row in &layout.rows {
                            let y = origin.y
                                + length(
                                    layout.top + row.index as f32 * layout.line_height - scroll_y,
                                );
                            let x = text_left - length(scroll_x);
                            let end = self.buffer.line_to_byte(row.index + 1);
                            if range.start < end && range.end > row.start {
                                let left = row.text.x_for_index(row.display(
                                    range.start.saturating_sub(row.start).min(row.text.len()),
                                ));
                                let right = if range.end >= end
                                    && row.index + 1 < self.buffer.line_count()
                                {
                                    length(v.width + scroll_x)
                                } else {
                                    row.text.x_for_index(row.display(
                                        range.end.saturating_sub(row.start).min(row.text.len()),
                                    ))
                                };
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(x + left, y),
                                        size(
                                            (right - left).max(length(s.border.indicator)),
                                            length(layout.line_height),
                                        ),
                                    ),
                                    length(s.radius.xs),
                                    color(if self.focused {
                                        c.editor_selection
                                    } else {
                                        c.editor_selection_inactive
                                    }),
                                    length(s.space.step_0),
                                    color(c.editor_selection),
                                    BorderStyle::Solid,
                                ));
                            }
                            row.text
                                .paint(
                                    point(x, y),
                                    length(layout.line_height),
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                )
                                .expect("editor glyph paint");
                            if self.focused && self.buffer.byte_to_line(selection.head) == row.index
                            {
                                let caret = row
                                    .text
                                    .x_for_index(row.display(selection.head - row.start));
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(x + caret, y),
                                        size(
                                            length(s.border.indicator),
                                            length(layout.line_height),
                                        ),
                                    ),
                                    color(c.editor_caret),
                                ));
                            }
                        }
                    },
                );
                for row in &layout.rows {
                    let y = origin.y
                        + length(layout.top + row.index as f32 * layout.line_height - scroll_y);
                    row.number
                        .paint(
                            point(
                                text_left - length(s.metric.gutter_pad_right) - row.number.width(),
                                y,
                            ),
                            length(layout.line_height),
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        )
                        .expect("gutter paint");
                }
                if v.hovered || v.scrolling {
                    let inset = s.metric.scrollbar_inset;
                    let thickness = s.metric.scrollbar_width - inset;
                    let ink = color(if v.hovered {
                        c.scrollbar_thumb_hover
                    } else {
                        c.scrollbar_thumb
                    });
                    for vertical in [true, false] {
                        let (viewport, content, offset) = if vertical {
                            (v.height, v.content_height, v.y)
                        } else {
                            (v.width, v.content_width, v.x)
                        };
                        if content <= viewport || viewport <= 0. {
                            continue;
                        }
                        let track = viewport - inset * 2.;
                        let thumb = (track * viewport / content).max(thickness).min(track);
                        let position = (track - thumb) * offset / (content - viewport);
                        let (x, y, w, h) = if vertical {
                            (
                                f32::from(bounds.size.width) - inset - thickness,
                                layout.top + inset + position,
                                thickness,
                                thumb,
                            )
                        } else {
                            (
                                layout.gutter + inset + position,
                                f32::from(bounds.size.height) - inset - thickness,
                                thumb,
                                thickness,
                            )
                        };
                        window.paint_quad(quad(
                            Bounds::new(
                                origin + point(length(x), length(y)),
                                size(length(w), length(h)),
                            ),
                            length(s.radius.full),
                            ink,
                            length(s.space.step_0),
                            ink,
                            BorderStyle::Solid,
                        ));
                    }
                }
            });
            drop(v);
        });
        let document = self.document;
        let at = crate::measurement::now();
        crate::measurement::record(|m| m.text_drawn(document, at));
        let owner = self.owner.clone();
        let hitbox = layout.hitbox.clone();
        let line_height = layout.line_height;
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                let delta = match event.delta {
                    ScrollDelta::Pixels(p) => p,
                    ScrollDelta::Lines(p) => {
                        point(length(p.x * line_height), length(p.y * line_height))
                    }
                };
                owner.update(cx, |this, cx| {
                    if this.dialog.is_some() || this.menu.is_some() {
                        return;
                    }
                    if let Some(doc) = this.documents.active() {
                        let mut v = doc.viewport.borrow_mut();
                        let (x, y) = (v.x - f32::from(delta.x), v.y - f32::from(delta.y));
                        v.scroll_to(x, y);
                        v.scrolling = event.touch_phase != TouchPhase::Ended;
                    }
                    cx.notify();
                });
                cx.stop_propagation();
            }
        });
        let owner = self.owner.clone();
        let viewport = self.viewport.clone();
        let hitbox = layout.hitbox.clone();
        window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let hovered = hitbox.is_hovered(window);
                if viewport.borrow().hovered != hovered {
                    viewport.borrow_mut().hovered = hovered;
                    viewport.borrow_mut().scrolling = false;
                    owner.update(cx, |_, cx| cx.notify());
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::{foundation::Foundation, state::theme::Appearance, theme_adapter::ThemeAdapter};
    use gpui::{TestAppContext, VisualTestContext};
    use tempest_text::SelectionSet;
    #[gpui::test]
    fn editor_only_lays_out_visible_rows_and_keeps_each_tabs_viewport(cx: &mut TestAppContext) {
        let temp = tempfile::Builder::new()
            .prefix("Dự án thử ")
            .tempdir()
            .unwrap();
        let path = temp.path().join("a.ts");
        // A wide line outside the viewport must not affect the initial extent.
        let text = format!(
            "{}{}\n{}",
            "const a = 1;\n".repeat(500),
            "x".repeat(4000),
            "ếạđ\tend\n".repeat(500)
        );
        std::fs::write(&path, text).unwrap();
        let other = temp.path().join("b.ts");
        std::fs::write(&other, "other\n").unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_document(path.clone(), cx);
            view
        });
        let owner = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let (height, first_width) = owner.read_with(&visual, |view, _| {
            let v = view.documents.active().unwrap().viewport.borrow();
            assert!(
                v.visible.end > 1 && v.visible.end < 100,
                "only viewport plus overscan"
            );
            assert!(
                v.content_width < 1000.,
                "offscreen wide line must not be scanned"
            );
            (v.height, v.content_width)
        });
        owner.update(&mut visual, |view, cx| {
            view.scroll_editor(0., 500. * 20., cx)
        });
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            let v = view.documents.active().unwrap().viewport.borrow();
            assert_eq!(v.visible.start, 499);
            assert!(v.content_width > first_width * 10.);
            assert_eq!(v.height, height);
        });
        owner.update(&mut visual, |view, cx| view.open_document(other, cx));
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            assert_eq!(view.documents.active().unwrap().viewport.borrow().y, 0.)
        });
        owner.update(&mut visual, |view, cx| {
            view.documents.switch(1);
            cx.notify();
        });
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            assert_eq!(view.documents.active().unwrap().viewport.borrow().y, 10000.)
        });
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.focus_editor(window, cx);
                let doc = view.documents.get_mut(1).unwrap();
                doc.selections = SelectionSet::caret(doc.buffer.as_ref().unwrap().line_to_byte(1));
                cx.notify();
            })
        });
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            assert_eq!(view.documents.active().unwrap().viewport.borrow().y, 20.)
        });
        owner.update(&mut visual, |view, cx| {
            view.documents.get_mut(1).unwrap().selections = SelectionSet {
                selections: vec![tempest_text::Selection { anchor: 0, head: 5 }],
            };
            cx.notify();
        });
        visual.run_until_parked();
        visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let scale = window.scale_factor();
            let quads = window.painted_quads();
            let caret = quads
                .iter()
                .find(|q| {
                    q.background == crate::theme_adapter::color(a.theme.color.editor_caret).into()
                        && q.bounds.size.height == (a.scales.typography.code_md.line * scale).into()
                })
                .expect("painted editor caret");
            assert_eq!(
                caret.bounds.size.width,
                (a.scales.border.indicator * scale).into()
            );
            assert_eq!(
                caret.bounds.size.height,
                (a.scales.typography.code_md.line * scale).into()
            );
            let selection = quads
                .iter()
                .find(|q| {
                    q.background
                        == crate::theme_adapter::color(a.theme.color.editor_selection).into()
                })
                .expect("focused selection");
            assert_eq!(
                selection.bounds.size.height,
                (a.scales.typography.code_md.line * scale).into()
            );
            assert_eq!(
                selection.corner_radii.top_left,
                (a.scales.radius.xs * scale).into()
            );
        });
    }
}
