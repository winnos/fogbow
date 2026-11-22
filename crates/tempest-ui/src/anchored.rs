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
            return false;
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
