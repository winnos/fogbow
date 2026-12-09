//! One in-window tooltip host for live and handler-free controls.
use crate::{
    state::tooltip::{Content, Rect, Target, TooltipState, place},
    theme_adapter::{ThemeAdapter, color, length, shadow},
};
use gpui::{
    AnyElement, App, Bounds, Div, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Position, Stateful, Style, TextLayout, Window, canvas, div,
    point, prelude::*,
};
use std::{cell::RefCell, collections::BTreeMap, ops::Range, rc::Rc, time::Instant};

pub struct TooltipHost {
    anchors: Rc<RefCell<BTreeMap<String, Target>>>,
    state: TooltipState,
    hovered_target: Option<String>,
    started: Instant,
    delay_ms: u64,
}
impl TooltipHost {
    pub fn new(delay_ms: f32) -> Self {
        Self {
            anchors: Rc::default(),
            state: TooltipState::default(),
            hovered_target: None,
            started: Instant::now(),
            delay_ms: delay_ms as u64,
        }
    }
    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
    pub fn begin_frame(&self) {
        self.anchors.borrow_mut().clear();
    }
    pub(crate) fn anchor_bounds(&self, id: String, content: Content, bounds: Bounds<Pixels>) {
        self.anchors.borrow_mut().insert(
            id.clone(),
            Target {
                id,
                content,
                bounds: Rect {
                    x: bounds.origin.x.into(),
                    y: bounds.origin.y.into(),
                    width: bounds.size.width.into(),
                    height: bounds.size.height.into(),
                },
            },
        );
    }

    pub fn anchor(
        &self,
        id: &str,
        content: Content,
        element: Stateful<Div>,
        a: &ThemeAdapter,
    ) -> Stateful<Div> {
        let anchors = self.anchors.clone();
        let id = id.to_owned();
        element.relative().child(
            canvas(
                move |bounds, window, _| {
                    let bounds = bounds.intersect(&window.content_mask().bounds);
                    if bounds.size.width <= Pixels::ZERO || bounds.size.height <= Pixels::ZERO {
                        return;
                    }
                    anchors.borrow_mut().insert(
                        id.clone(),
                        Target {
                            id,
                            content,
                            bounds: Rect {
                                x: bounds.origin.x.into(),
                                y: bounds.origin.y.into(),
                                width: bounds.size.width.into(),
                                height: bounds.size.height.into(),
                            },
                        },
                    );
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top(length(a.scales.space.step_0))
            .left(length(a.scales.space.step_0))
            .size_full(),
        )
    }
    /// Anchors byte ranges of one laid-out text, one target for each line a range occupies.
    /// A range's first line is registered under its id, so the pointer finds the
    /// range wherever it wraps and the tooltip sits on the line under the pointer.
    pub fn anchor_text(
        &self,
        layout: TextLayout,
        ranges: Vec<(String, Range<usize>, Content)>,
        a: &ThemeAdapter,
    ) -> impl IntoElement + use<> {
        let anchors = self.anchors.clone();
        canvas(
            move |_, _, _| {
                let line = f32::from(layout.line_height());
                let left = f32::from(layout.bounds().left());
                let right = f32::from(layout.bounds().right());
                for (id, range, content) in ranges {
                    let (Some(start), Some(end)) = (
                        layout.position_for_index(range.start),
                        layout.position_for_index(range.end),
                    ) else {
                        continue;
                    };
                    let (start, end) = (
                        [f32::from(start.x), f32::from(start.y)],
                        [f32::from(end.x), f32::from(end.y)],
                    );
                    let lines = ((end[1] - start[1]) / line).round() as usize;
                    for n in 0..=lines {
                        let x = if n == 0 { start[0] } else { left };
                        let stop = if n == lines { end[0] } else { right };
                        if n > 0 && stop <= x {
                            continue;
                        }
                        let key = if n == 0 {
                            id.clone()
                        } else {
                            format!("{id}-line-{n}")
                        };
                        anchors.borrow_mut().insert(
                            key,
                            Target {
                                id: id.clone(),
                                content: content.clone(),
                                bounds: Rect {
                                    x,
                                    y: start[1] + line * n as f32,
                                    width: stop - x,
                                    height: line,
                                },
                            },
                        );
                    }
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top(length(a.scales.space.step_0))
        .left(length(a.scales.space.step_0))
        .size_full()
    }
    pub(crate) fn bounds_for(&self, id: &str) -> Option<Rect> {
        self.anchors.borrow().get(id).map(|t| t.bounds)
    }
    #[cfg(test)]
    pub(crate) fn content_for(&self, id: &str) -> Option<Content> {
        self.anchors.borrow().get(id).map(|t| t.content.clone())
    }
    /// The key of the anchor under a point; `hover` with it places the tooltip on that anchor.
    pub fn target_at(&self, x: f32, y: f32) -> Option<String> {
        self.anchors
            .borrow()
            .iter()
            .find(|(_, t)| t.bounds.contains(x, y))
            .map(|(key, _)| key.clone())
    }
    pub fn has_target(&self, id: &str) -> bool {
        self.anchors.borrow().contains_key(id)
    }
    pub fn hover(&mut self, id: Option<&str>) -> bool {
        let target = id.and_then(|id| self.anchors.borrow().get(id).cloned());
        if self.hovered_target.as_deref() != target.as_ref().map(|target| target.id.as_str()) {
            self.hovered_target = target.as_ref().map(|target| target.id.clone());
        }
        self.state.hover(target, self.now())
    }
    pub(crate) fn clear_targets(&mut self, ids: &[&str]) {
        if self
            .hovered_target
            .as_deref()
            .is_some_and(|id| ids.contains(&id))
        {
            self.hover(None);
        }
    }
    pub fn tick(&mut self) {
        self.state.tick(self.now(), self.delay_ms);
    }
    pub fn hide_on_input(&mut self) {
        self.state.hide_on_input();
    }
    pub fn visible(&self) -> bool {
        self.state.visible().is_some()
    }
    pub fn delay_ms(&self) -> u64 {
        self.delay_ms
    }
    pub fn render(
        &self,
        a: &ThemeAdapter,
        keymap: &crate::state::keymap::Keymap,
    ) -> Option<TooltipLayer> {
        let target = self.state.visible()?;
        let s = &a.scales;
        let mut panel = div()
            .id("tooltip-panel")
            .debug_selector(|| "tooltip-panel".into())
            .max_w(length(s.metric.tooltip_max_width))
            .bg(color(a.theme.color.surface_overlay))
            .rounded(length(s.radius.sm))
            .border(length(a.theme.shadow.popover.ring.width))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .shadow(shadow(a.theme.shadow.popover))
            .py(length(s.space.step_1))
            .px(length(s.space.step_2))
            .font_family(a.ui_family())
            .text_size(length(s.typography.ui_sm.size))
            .line_height(length(s.typography.ui_sm.line))
            .text_color(color(a.theme.color.text_primary))
            .flex()
            .flex_col();
        match &target.content {
            Content::Text(text) => panel = panel.child(text.clone()),
            Content::Action(id) | Content::ToolbarAction(id) => {
                let spec = id.spec();
                let lines = spec.effective_tooltip_lines(keymap);
                let toolbar = matches!(target.content, Content::ToolbarAction(_));
                let title = if toolbar && *id == crate::state::actions::ActionId::Settings {
                    "Settings"
                } else {
                    spec.title
                };
                let shortcut = if toolbar
                    && matches!(
                        id,
                        crate::state::actions::ActionId::Run
                            | crate::state::actions::ActionId::Debug
                    ) {
                    None
                } else {
                    spec.effective_tooltip_shortcut(keymap)
                };
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(length(s.space.step_1_5))
                        .child(title)
                        .when_some(shortcut, |el, shortcut| {
                            let selector = format!("tooltip-shortcut-{shortcut}");
                            el.child(
                                div()
                                    .debug_selector(move || selector.clone())
                                    .text_color(color(a.theme.color.text_muted))
                                    .child(shortcut),
                            )
                        }),
                );
                if let Some(detail) = lines.get(1) {
                    panel = panel.child(
                        div()
                            .text_color(color(a.theme.color.text_muted))
                            .child(detail.clone()),
                    );
                }
            }
        }
        Some(TooltipLayer {
            target: target.bounds,
            gap: s.space.step_1_5,
            margin: s.space.step_2,
            child: panel.into_any_element(),
        })
    }
}

/// Placement uses the panel's actual laid-out dimensions, including wrapped
/// plain text, before prepainting it in window coordinates.
pub struct TooltipLayer {
    target: Rect,
    gap: f32,
    margin: f32,
    child: AnyElement,
}
impl IntoElement for TooltipLayer {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for TooltipLayer {
    type RequestLayoutState = LayoutId;
    type PrepaintState = ();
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
    ) -> (LayoutId, LayoutId) {
        let child = self.child.request_layout(window, cx);
        let parent = window.request_layout(
            Style {
                position: Position::Absolute,
                ..Default::default()
            },
            [child],
            cx,
        );
        (parent, child)
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) {
        let bounds = window.layout_bounds(*child);
        let viewport = window.viewport_size();
        let [x, y] = place(
            self.target,
            [bounds.size.width.into(), bounds.size.height.into()],
            [viewport.width.into(), viewport.height.into()],
            self.gap,
            self.margin,
        );
        let offset = point(length(x) - bounds.origin.x, length(y) - bounds.origin.y);
        window.with_element_offset(offset, |window| self.child.prepaint(window, cx));
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut LayoutId,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::theme::Appearance;
    use gpui::{TestAppContext, VisualTestContext};
    struct TooltipView {
        host: TooltipHost,
        adapter: ThemeAdapter,
    }
    impl Render for TooltipView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .relative()
                .children(self.host.render(&self.adapter, &Default::default()))
        }
    }
    #[gpui::test]
    fn laid_out_panel_flips_above_the_control_and_stays_in_window(cx: &mut TestAppContext) {
        let window = cx.add_window(|window, _| {
            let adapter = ThemeAdapter::new(Appearance::Dark);
            let viewport = window.viewport_size();
            let mut host = TooltipHost::new(0.);
            host.anchors.borrow_mut().insert(
                "back".into(),
                Target {
                    id: "back".into(),
                    content: Content::Action(crate::state::actions::ActionId::Back),
                    bounds: Rect {
                        x: f32::from(viewport.width) - adapter.scales.metric.toolbar_button_width,
                        y: f32::from(viewport.height) - adapter.scales.metric.toolbar_button_height,
                        width: adapter.scales.metric.toolbar_button_width,
                        height: adapter.scales.metric.toolbar_button_height,
                    },
                },
            );
            host.hover(Some("back"));
            host.tick();
            TooltipView { host, adapter }
        });
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let panel = visual
            .debug_bounds("tooltip-panel")
            .expect("tooltip is in the app window");
        let viewport = visual.update(|w, _| w.viewport_size());
        let margin = length(ThemeAdapter::new(Appearance::Dark).scales.space.step_2);
        assert!(panel.left() >= margin && panel.right() <= viewport.width - margin);
        assert!(panel.top() >= length(0.));
        let adapter = ThemeAdapter::new(Appearance::Dark);
        assert_eq!(
            panel.bottom(),
            viewport.height
                - length(
                    adapter.scales.metric.toolbar_button_height + adapter.scales.space.step_1_5
                )
        );
        assert!(panel.size.width > length(0.));
    }
}
