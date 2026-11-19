//! Diagnostic hover cards use measured editor ranges and the actual panel size.
use crate::{
    foundation::Foundation,
    state::{
        diagnostics::{Target, message_pieces, place_hover},
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc, time::Duration};

impl Foundation {
    pub(crate) fn receive_diagnostics(
        &mut self,
        key: tempest_project::DocumentKey,
        batch: tempest_lsp::diagnostics::Batch,
        local: u64,
        buffer: tempest_text::Buffer,
        encoding: tempest_lsp::lifecycle::Encoding,
    ) {
        if let Some(doc) = self
            .documents
            .tabs
            .iter_mut()
            .find(|d| d.key() == Some(&key))
        {
            // Without a protocol version, the server's range is interpreted in
            // the current document, as required by the versionless contract.
            let snapshot = if batch.version.is_none() {
                doc.buffer.as_ref().unwrap_or(&buffer)
            } else {
                &buffer
            };
            doc.diagnostics
                .receive(batch, local, doc.version, snapshot, encoding);
        }
    }
    pub(crate) fn validate_diagnostic_hover(&mut self) {
        self.diagnostic_targets.retain(|target| {
            self.documents.active().is_some_and(|doc| {
                doc.id == target.document
                    && doc.version == target.version
                    && doc.diagnostics.entries.contains(&target.diagnostic)
            })
        });

        if let Some(target) = self.diagnostic_hover.target() {
            let valid = self.dialog.is_none()
                && self.menu.is_none()
                && self.composition().is_none()
                && self.documents.active().is_some_and(|doc| {
                    doc.id == target.document
                        && doc.version == target.version
                        && doc.diagnostics.entries.contains(&target.diagnostic)
                        && target
                            .related
                            .iter()
                            .all(|d| doc.diagnostics.entries.contains(d))
                });
            if !valid {
                self.diagnostic_hover.hide();
            }
        }
    }
    pub(crate) fn hover_diagnostic_at(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.menu.is_some() || self.input.drag.is_some() {
            self.diagnostic_hover.hide();
            return;
        }
        let target = self
            .diagnostic_targets
            .iter()
            .filter(|t| t.bounds.contains(x, y))
            .min_by_key(|t| t.diagnostic.severity)
            .cloned()
            .map(|mut target| {
                target.related = self
                    .diagnostic_targets
                    .iter()
                    .filter(|t| t.bounds.contains(x, y) && t.diagnostic != target.diagnostic)
                    .map(|t| t.diagnostic.clone())
                    .collect();
                target
            });
        let over_card = self.diagnostic_hover.visible().is_some()
            && self.diagnostic_card_bounds.get().contains(x, y);
        let now = self.input.epoch.elapsed().as_millis() as u64;
        if !self.diagnostic_hover.point(target, over_card, now) {
            return;
        }
        let delay = cx
            .global::<ThemeAdapter>()
            .scales
            .motion
            .hover_card_delay_ms as u64;
        let hide = cx.global::<ThemeAdapter>().scales.motion.hover_ms as u64;
        self.diagnostic_hover.tick(now, delay, hide);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(hide))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.diagnostic_hover.tick(
                    this.input.epoch.elapsed().as_millis() as u64,
                    delay,
                    hide,
                );
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(delay.saturating_sub(hide)))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.diagnostic_hover.tick(
                    this.input.epoch.elapsed().as_millis() as u64,
                    delay,
                    hide,
                );
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub fn diagnostic_hover_visible(&self) -> bool {
        self.diagnostic_hover.visible().is_some()
    }
    pub fn active_diagnostic_codes(&self) -> Vec<String> {
        self.documents
            .active()
            .map(|doc| {
                doc.diagnostics
                    .entries
                    .iter()
                    .filter_map(|d| d.code.clone())
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn arrange_diagnostic_hover(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(target) = self
            .diagnostic_targets
            .iter()
            .find(|t| t.diagnostic.code.as_deref() == Some("2322"))
            .cloned()
        else {
            return false;
        };
        self.hover_diagnostic_at(
            target.bounds.x + target.bounds.width / 2.,
            target.bounds.y + target.bounds.height / 2.,
            cx,
        );
        true
    }
    pub(crate) fn render_diagnostic_hover(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<HoverLayer> {
        let target = self.diagnostic_hover.visible()?;
        let s = &a.scales;
        let mut panel = div()
            .id("diagnostic-hover")
            .debug_selector(|| "diagnostic-hover".into())
            .occlude()
            .on_hover(cx.listener(|this, _, window, cx| {
                let position = window.mouse_position();
                this.hover_diagnostic_at(position.x.into(), position.y.into(), cx);
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .max_w(length(s.metric.hovercard_max_width))
            .bg(color(a.theme.color.surface_raised))
            .rounded(length(s.radius.md))
            .border(length(a.theme.shadow.popover.ring.width))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .shadow(shadow(a.theme.shadow.popover))
            .py(length(s.space.step_2))
            .px(length(s.space.step_3))
            .font_family(a.ui_family())
            .text_size(length(s.typography.ui_md.size))
            .line_height(length(s.typography.ui_md.line))
            .text_color(color(a.theme.color.text_primary))
            .flex()
            .flex_col()
            .gap(length(s.space.step_1));
        for d in std::iter::once(&target.diagnostic).chain(&target.related) {
            panel = panel.child(
                div()
                    .debug_selector({
                        let code = d.code.clone().unwrap_or_default();
                        move || format!("diagnostic-message-{code}")
                    })
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1_5))
                    .text_size(length(s.typography.ui_sm.size))
                    .line_height(length(s.typography.ui_sm.line))
                    .child(
                        svg()
                            .path(d.severity.icon())
                            .size(length(s.metric.icon_sm))
                            .text_color(color(d.severity.color(&a.theme.color))),
                    )
                    .child(
                        div()
                            .font_weight(weight(&s.typography.ui_sm_strong))
                            .text_color(color(d.severity.color(&a.theme.color)))
                            .child(d.severity.label()),
                    )
                    .child(
                        div()
                            .text_color(color(a.theme.color.text_muted))
                            .child(d.header_detail()),
                    ),
            );
            for (i, line) in d.message.lines().enumerate() {
                let mut row = div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .min_w(length(s.space.step_0))
                    .min_h(length(s.typography.ui_md.line))
                    .when(i > 0, |el| {
                        el.pl(length(s.space.step_3))
                            .text_color(color(a.theme.color.text_secondary))
                    });
                for piece in message_pieces(if i > 0 { line.trim_start() } else { line }) {
                    row = row.child(
                        div()
                            .min_w(length(s.space.step_0))
                            .max_w_full()
                            .when(piece.code, |el| {
                                el.font_family(a.code_family())
                                    .text_size(length(s.typography.code_sm.size))
                                    .line_height(length(s.typography.code_sm.line))
                            })
                            .child(piece.text),
                    );
                }
                panel = panel.child(row);
            }
        }
        Some(HoverLayer {
            target: target.clone(),
            bounds: self.diagnostic_card_bounds.clone(),
            child: panel.into_any_element(),
            offset: s.space.step_3,
            gap: s.space.step_1,
            margin: s.space.step_2,
        })
    }
}
pub(crate) struct HoverLayer {
    target: Target,
    bounds: Rc<Cell<Rect>>,
    child: AnyElement,
    offset: f32,
    gap: f32,
    margin: f32,
}
impl IntoElement for HoverLayer {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for HoverLayer {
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
        (
            window.request_layout(
                Style {
                    position: Position::Absolute,
                    ..Default::default()
                },
                [child],
                cx,
            ),
            child,
        )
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
        let [x, y] = place_hover(
            self.target.bounds,
            [bounds.size.width.into(), bounds.size.height.into()],
            [viewport.width.into(), viewport.height.into()],
            self.offset,
            self.gap,
            self.margin,
        );
        self.bounds.set(Rect {
            x,
            y,
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
        });
        window.with_element_offset(
            point(length(x) - bounds.origin.x, length(y) - bounds.origin.y),
            |window| self.child.prepaint(window, cx),
        );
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
mod tests;
