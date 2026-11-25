//! A measured, non-modal overlay constrained to the editor region.
use crate::{
    state::{
        anchored::{Side, place, room},
        tooltip::Rect,
    },
    theme_adapter::length,
};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

impl crate::foundation::Foundation {
    pub(crate) fn caret_anchor_rect(
        &self,
        byte: usize,
        window: &Window,
        cx: &App,
    ) -> Option<(Rect, Rect)> {
        let doc = self.documents.active()?;
        let (buffer, _) = self.visible_snapshot()?;
        let (_, bounds) = self.input.bounds.filter(|(id, _)| *id == doc.id)?;
        let offset = buffer.byte_to_utf16_offset(byte);
        let bounds = self.input_range_bounds(offset..offset, bounds, window, cx)?;
        Some((
            Rect {
                x: bounds.origin.x.into(),
                y: bounds.origin.y.into(),
                width: bounds.size.width.into(),
                height: bounds.size.height.into(),
            },
            self.hover_editor_area()?,
        ))
    }
}

pub struct AnchoredLayer {
    pub anchor: Rect,
    pub area: Rect,
    pub prefer: Side,
    pub gap: f32,
    pub margin: f32,
    pub bounds: Rc<Cell<Rect>>,
    pub child: AnyElement,
}
impl IntoElement for AnchoredLayer {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for AnchoredLayer {
    type RequestLayoutState = ();
    type PrepaintState = bool;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (
            window.request_layout(
                Style {
                    position: Position::Absolute,
                    ..Default::default()
                },
                [],
                cx,
            ),
            (),
        )
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        if self.measure(window, cx).is_none() {
            return false;
        }
        self.prepaint_child(window, cx);
        true
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        visible: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if *visible {
            self.paint_child(window, cx);
        }
    }
}
impl AnchoredLayer {
    fn measure(&mut self, window: &mut Window, cx: &mut App) -> Option<Side> {
        if place(
            self.anchor,
            [0., 0.],
            self.area,
            self.prefer,
            self.gap,
            self.margin,
        )
        .is_none()
        {
            self.bounds.set(Rect::default());
            return None;
        }
        let height = room(self.anchor, self.area, Side::Above, self.gap, self.margin).max(room(
            self.anchor,
            self.area,
            Side::Below,
            self.gap,
            self.margin,
        ));
        let width = (self.area.width - self.margin * 2.).max(0.);
        let measured = self.child.layout_as_root(
            size(
                AvailableSpace::Definite(length(width)),
                AvailableSpace::Definite(length(height)),
            ),
            window,
            cx,
        );
        let ([x, y], side) = place(
            self.anchor,
            [measured.width.into(), measured.height.into()],
            self.area,
            self.prefer,
            self.gap,
            self.margin,
        )
        .unwrap();
        let bounds = Rect {
            x,
            y,
            width: f32::from(measured.width).min(width),
            height: f32::from(measured.height).min(room(
                self.anchor,
                self.area,
                side,
                self.gap,
                self.margin,
            )),
        };
        self.bounds.set(bounds);
        Some(side)
    }
    fn prepaint_child(&mut self, window: &mut Window, cx: &mut App) {
        let bounds = self.bounds.get();
        let (x, y) = (bounds.x, bounds.y);
        window.with_content_mask(
            Some(ContentMask {
                bounds: Bounds::new(
                    point(length(x), length(y)),
                    size(length(bounds.width), length(bounds.height)),
                ),
            }),
            |window| {
                self.child
                    .prepaint_at(point(length(x), length(y)), window, cx);
            },
        );
    }
    fn paint_child(&mut self, window: &mut Window, cx: &mut App) {
        {
            let b = self.bounds.get();
            window.with_content_mask(
                Some(ContentMask {
                    bounds: Bounds::new(
                        point(length(b.x), length(b.y)),
                        size(length(b.width), length(b.height)),
                    ),
                }),
                |window| self.child.paint(window, cx),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AnchoredLayer;
    use crate::state::{anchored::Side, tooltip::Rect};
    use crate::theme_adapter::length;
    use crate::{state::theme::Appearance, theme_adapter::ThemeAdapter};
    use gpui::{
        Context, IntoElement, Render, TestAppContext, VisualTestContext, Window, div, prelude::*,
    };
    use std::{cell::Cell, rc::Rc};

    #[gpui::test]
    fn caret_anchor_rect_is_the_signature_anchor(cx: &mut TestAppContext) {
        use gpui::EntityInputHandler;
        let (_temp, owner, mut v) =
            crate::input::tests::setup(cx, format!("😀ab\n{}", "word\n".repeat(100)).as_bytes());
        // First exercise the registered platform input handler, then its marked-text half.
        v.simulate_input("x");
        assert!(crate::input::tests::state(&owner, &v).0.starts_with('x'));
        for scene in [
            "fixed",
            "scroll",
            "find",
            "zoom",
            "composition",
            "committed",
        ] {
            v.update(|window, app| {
                owner.update(app, |view, cx| {
                    match scene {
                        "scroll" => {
                            view.select_at(500, false, false, cx);
                        }
                        "find" => {
                            view.open_find(window, cx);
                            view.focus_editor(window, cx);
                        }
                        "zoom" => crate::theme_adapter::zoom_editor(Some(2), cx),
                        "composition" => {
                            view.select_at(5, false, false, cx);
                            view.replace_and_mark_text_in_range(None, "ế", None, window, cx);
                        }
                        "committed" => view.replace_text_in_range(None, "ế", window, cx),
                        _ => view.select_at(5, false, false, cx),
                    }
                    cx.notify();
                })
            });
            v.run_until_parked();
            v.update(|window, app| {
                owner.update(app, |view, cx| {
                    let (visible, selections) = view.visible_snapshot().unwrap();
                    let byte = selections.selections[0].head;
                    let (_, bounds) = view.input.bounds.unwrap();
                    let offset = visible.byte_to_utf16_offset(byte);
                    let old = view
                        .input_range_bounds(offset..offset, bounds, window, cx)
                        .unwrap();
                    let expected = Rect {
                        x: old.origin.x.into(),
                        y: old.origin.y.into(),
                        width: old.size.width.into(),
                        height: old.size.height.into(),
                    };
                    assert_eq!(
                        view.caret_anchor_rect(byte, window, cx),
                        Some((expected, view.hover_editor_area().unwrap())),
                        "{scene}"
                    );
                    if scene == "scroll" {
                        assert!(view.documents.active().unwrap().viewport.borrow().y > 0.);
                    }
                })
            });
        }
    }
    struct View {
        bounds: Rc<Cell<Rect>>,
        anchor: Rect,
        area: Rect,
    }
    impl Render for View {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let a = ThemeAdapter::new(Appearance::Dark);
            div().size_full().child(AnchoredLayer {
                anchor: self.anchor,
                area: self.area,
                prefer: Side::Below,
                gap: a.scales.metric.anchored_gap,
                margin: a.scales.space.step_2,
                bounds: self.bounds.clone(),
                child: div()
                    .id("measured-panel")
                    .debug_selector(|| "measured-panel".into())
                    .w(length(a.scales.metric.signature_max_width))
                    .h(length(a.scales.metric.hovercard_max_height))
                    .into_any_element(),
            })
        }
    }
    #[gpui::test]
    fn laid_out_panel_uses_its_measured_size_for_placement(cx: &mut TestAppContext) {
        let bounds = Rc::new(Cell::new(Rect::default()));
        let window = cx.add_window(|window, _| {
            let viewport = window.viewport_size();
            View {
                bounds: bounds.clone(),
                area: Rect {
                    x: 0.,
                    y: 0.,
                    width: viewport.width.into(),
                    height: viewport.height.into(),
                },
                anchor: Rect {
                    x: f32::from(viewport.width) - 20.,
                    y: f32::from(viewport.height) - 40.,
                    width: 1.,
                    height: 20.,
                },
            }
        });
        cx.run_until_parked();
        let mut v = VisualTestContext::from_window(window.into(), cx);
        let panel = v.debug_bounds("measured-panel").unwrap();
        let measured = bounds.get();
        assert_eq!(f32::from(panel.size.width), measured.width);
        assert_eq!(f32::from(panel.size.height), measured.height);
        let viewport = v.update(|window, _| window.viewport_size());
        let a = ThemeAdapter::new(Appearance::Dark);
        assert_eq!(
            measured.x,
            f32::from(viewport.width) - a.scales.space.step_2 - measured.width
        );
        assert_eq!(
            measured.y + measured.height,
            f32::from(viewport.height) - 40. - a.scales.metric.anchored_gap
        );
    }
}

/// All caret panels are measured together before any visibility decision.
pub(crate) struct CaretOverlays {
    pub signature: Option<AnchoredLayer>,
    pub completion: Option<AnchoredLayer>,
    pub documentation: Option<AnyElement>,
    pub documentation_bounds: Rc<Cell<Rect>>,
    pub panel_gap: f32,
}
impl IntoElement for CaretOverlays {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
fn intersects(a: Rect, b: Rect) -> bool {
    a.width > 0.
        && a.height > 0.
        && b.width > 0.
        && b.height > 0.
        && a.x < b.x + b.width
        && b.x < a.x + a.width
        && a.y < b.y + b.height
        && b.y < a.y + a.height
}
impl Element for CaretOverlays {
    type RequestLayoutState = ();
    type PrepaintState = (bool, bool, bool);
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (
            window.request_layout(
                Style {
                    position: Position::Absolute,
                    ..Default::default()
                },
                [],
                cx,
            ),
            (),
        )
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.documentation_bounds.set(Rect::default());
        let mut list_visible = false;
        let mut doc_visible = false;
        if let Some(list) = &mut self.completion
            && let Some(side) = list.measure(window, cx)
        {
            list_visible = true;
            if let Some(panel) = &mut self.documentation {
                let b = list.bounds.get();
                let area = list.area;
                let available = (area.width - list.margin * 2.).max(0.);
                let wanted = f32::from(
                    panel
                        .layout_as_root(
                            size(
                                AvailableSpace::Definite(length(available)),
                                AvailableSpace::MinContent,
                            ),
                            window,
                            cx,
                        )
                        .width,
                )
                .min(available);
                let right = b.x + b.width + self.panel_gap;
                let left = b.x - self.panel_gap - wanted;
                let beside = if right + wanted <= area.x + area.width - list.margin {
                    Some(right)
                } else if left >= area.x + list.margin {
                    Some(left)
                } else {
                    None
                };
                let height = if beside.is_some() {
                    room(list.anchor, area, side, list.gap, list.margin)
                } else {
                    (room(list.anchor, area, side, list.gap, list.margin)
                        - b.height
                        - self.panel_gap)
                        .max(0.)
                };
                if height > 0. {
                    let measured = panel.layout_as_root(
                        size(
                            AvailableSpace::Definite(length(wanted)),
                            AvailableSpace::Definite(length(height)),
                        ),
                        window,
                        cx,
                    );
                    let h = f32::from(measured.height).min(height);
                    let x = beside
                        .unwrap_or(b.x)
                        .min(area.x + area.width - list.margin - wanted)
                        .max(area.x + list.margin);
                    let y = match (side, beside.is_some()) {
                        (Side::Below, true) => b.y,
                        (Side::Above, true) => b.y + b.height - h,
                        (Side::Below, false) => b.y + b.height + self.panel_gap,
                        (Side::Above, false) => b.y - self.panel_gap - h,
                    };
                    self.documentation_bounds.set(Rect {
                        x,
                        y,
                        width: wanted,
                        height: h,
                    });
                    doc_visible = true;
                }
            }
        }
        let signature_visible = self.signature.as_mut().is_some_and(|signature| {
            signature.measure(window, cx).is_some()
                && !self.completion.as_ref().is_some_and(|list| {
                    list_visible && intersects(signature.bounds.get(), list.bounds.get())
                })
                && !(doc_visible
                    && intersects(signature.bounds.get(), self.documentation_bounds.get()))
        });
        if signature_visible {
            self.signature.as_mut().unwrap().prepaint_child(window, cx);
        }
        if list_visible {
            self.completion.as_mut().unwrap().prepaint_child(window, cx);
        }
        if doc_visible {
            let b = self.documentation_bounds.get();
            window.with_content_mask(
                Some(ContentMask {
                    bounds: Bounds::new(
                        point(length(b.x), length(b.y)),
                        size(length(b.width), length(b.height)),
                    ),
                }),
                |window| {
                    self.documentation.as_mut().unwrap().prepaint_at(
                        point(length(b.x), length(b.y)),
                        window,
                        cx,
                    );
                },
            );
        }
        (signature_visible, list_visible, doc_visible)
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        visible: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        #[cfg(test)]
        PAINTED_CARET_OVERLAYS.with(|frames| {
            frames.borrow_mut().push(PaintedCaretOverlays {
                signature: visible.0,
                signature_bounds: self.signature.as_ref().map(|panel| panel.bounds.get()),
                documentation: visible.2.then(|| self.documentation_bounds.get()),
                completion: visible
                    .1
                    .then(|| self.completion.as_ref().unwrap().bounds.get()),
            })
        });
        if visible.0 {
            self.signature.as_mut().unwrap().paint_child(window, cx);
        }
        if visible.1 {
            self.completion.as_mut().unwrap().paint_child(window, cx);
        }
        if visible.2 {
            let b = self.documentation_bounds.get();
            window.with_content_mask(
                Some(ContentMask {
                    bounds: Bounds::new(
                        point(length(b.x), length(b.y)),
                        size(length(b.width), length(b.height)),
                    ),
                }),
                |window| self.documentation.as_mut().unwrap().paint(window, cx),
            );
        }
    }
}

#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct PaintedCaretOverlays {
    pub signature: bool,
    pub signature_bounds: Option<Rect>,
    pub completion: Option<Rect>,
    pub documentation: Option<Rect>,
}
#[cfg(test)]
thread_local! { pub(crate) static PAINTED_CARET_OVERLAYS: std::cell::RefCell<Vec<PaintedCaretOverlays>> = const { std::cell::RefCell::new(Vec::new()) }; }
