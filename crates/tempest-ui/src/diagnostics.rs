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
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use std::{cell::Cell, rc::Rc};

impl Foundation {
    pub(crate) fn receive_diagnostics(
        &mut self,
        key: tempest_project::DocumentKey,
        batch: tempest_lsp::diagnostics::Batch,
        local: u64,
        buffer: tempest_text::Buffer,
        encoding: tempest_lsp::lifecycle::Encoding,
    ) {
        let generation = self
            .lsp_status
            .connection
            .as_ref()
            .map(|connection| connection.generation);
        if let Some(doc) = self
            .documents
            .tabs
            .iter_mut()
            .find(|d| d.key() == Some(&key))
        {
            // Without a protocol version, the server's range is interpreted in
            // the current document, as required by the versionless contract.
            let snapshot = if batch.version.is_none() {
                doc.buffer.as_ref().map(tempest_text::Buffer::snapshot)
            } else {
                None
            };
            let (id, server) = (doc.id, batch.server);
            let version = doc.version;
            if doc.diagnostic_store(server).receive(
                batch,
                local,
                version,
                snapshot.as_ref().unwrap_or(&buffer),
                encoding,
            ) {
                if self.lsp_status.server == Some(server) {
                    doc.typescript_published = generation;
                    doc.typescript_diagnostics_revision =
                        doc.typescript_diagnostics_revision.wrapping_add(1);
                }
                self.note_problems_publish(id, server);
            }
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

        if let Some(word) = self.diagnostic_hover.word() {
            let valid = self.dialog.is_none()
                && self.menu.is_none()
                && self.popup.is_none()
                && self.composition().is_none()
                && self.documents.active().is_some_and(|doc| {
                    doc.id == word.document
                        && doc.version == word.version
                        && doc.selections == word.selections
                });
            if !valid {
                self.diagnostic_hover.hide();
            }
        }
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
                self.diagnostic_hover.remove_target();
            }
        }
    }
    pub(crate) fn hover_diagnostic_at(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.menu.is_some() || self.input.drag.is_some() {
            self.diagnostic_hover.hide();
            return;
        }
        let target = self.diagnostic_target_at(x, y);
        let over_card = self.diagnostic_hover.visible().is_some()
            && self.diagnostic_card_bounds.get().contains(x, y);
        let now = self.input.epoch.elapsed().as_millis() as u64;
        if !self.diagnostic_hover.point(target, over_card, now) {
            return;
        }
        self.schedule_hover_tick(cx);
    }
    pub(crate) fn diagnostic_target_at(&self, x: f32, y: f32) -> Option<Target> {
        self.diagnostic_targets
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
            })
    }
    pub fn diagnostic_hover_visible(&self) -> bool {
        self.diagnostic_hover.visible().is_some()
            || (self.diagnostic_hover.shown() && self.hover_documentation.documentation.is_some())
            || self.visible_value_hover().is_some()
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
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let value = self.visible_value_hover();
        let (target, documentation) = if value.is_some() {
            (None, None)
        } else {
            (
                self.diagnostic_hover.visible(),
                self.documentation_section(a, cx),
            )
        };
        if target.is_none() && documentation.is_none() && value.is_none() {
            return None;
        }
        let caret = self.diagnostic_hover.caret_anchored();
        let anchor = if caret {
            self.hover_word_bounds(window, cx)?
        } else {
            target
                .map(|t| t.bounds)
                .or_else(|| self.hover_word_bounds(window, cx))?
        };
        let s = &a.scales;
        let area = self.hover_editor_area()?;
        let max_height = if caret {
            use crate::state::anchored::{Side, room};
            s.metric.hovercard_max_height.min(
                room(
                    anchor,
                    area,
                    Side::Above,
                    s.metric.anchored_gap,
                    s.space.step_2,
                )
                .max(room(
                    anchor,
                    area,
                    Side::Below,
                    s.metric.anchored_gap,
                    s.space.step_2,
                )),
            )
        } else {
            s.metric.hovercard_max_height
        };
        let mut panel = div()
            .id("diagnostic-hover")
            .debug_selector(|| "diagnostic-hover".into())
            .occlude()
            .on_hover(cx.listener(|this, _, window, cx| {
                this.hover_at(window.mouse_position(), window, cx);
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
        if let Some(value) = value {
            panel = panel.child(self.render_value_result(value, a, cx));
        }
        for d in target
            .into_iter()
            .flat_map(|target| std::iter::once(&target.diagnostic).chain(&target.related))
        {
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
                let ink = if i > 0 {
                    a.theme.color.text_secondary
                } else {
                    a.theme.color.text_primary
                };
                let pieces = message_pieces(if i > 0 { line.trim_start() } else { line });
                // One text element per message line, so the platform text layout wraps it.
                let runs: Vec<TextRun> = pieces
                    .iter()
                    .filter(|piece| !piece.text.is_empty())
                    .map(|piece| TextRun {
                        len: piece.text.len(),
                        font: if piece.code {
                            a.font(true, &s.typography.code_sm, false)
                        } else {
                            a.font(false, &s.typography.ui_md, false)
                        },
                        color: color(ink),
                        ..Default::default()
                    })
                    .collect();
                let text: String = pieces.into_iter().map(|piece| piece.text).collect();
                let row = div()
                    .debug_selector({
                        let code = d.code.clone().unwrap_or_default();
                        move || format!("diagnostic-text-{code}-{i}")
                    })
                    .min_w(length(s.space.step_0))
                    .min_h(length(s.typography.ui_md.line))
                    // A scrolling card must not squeeze a message row below its text.
                    .flex_shrink_0()
                    .when(i > 0, |el| el.pl(length(s.space.step_3)))
                    .child(StyledText::new(text).with_runs(runs));
                panel = panel.child(row);
            }
        }
        if let Some(documentation) = documentation {
            if target.is_some() {
                panel = panel.child(
                    crate::hover::separator(a).debug_selector(|| "hover-section-separator".into()),
                );
            }
            panel = panel.child(documentation);
        }
        let panel = div()
            .id("hover-scroll-frame")
            .relative()
            .max_w(length(s.metric.hovercard_max_width))
            .when(caret, |el| {
                el.w(length(
                    s.metric
                        .hovercard_max_width
                        .min((area.width - s.space.step_2 * 2.).max(0.)),
                ))
            })
            .child(
                panel
                    .max_h(length(max_height))
                    .overflow_y_scroll()
                    .track_scroll(&self.hover_scroll),
            )
            .child(
                Scrollbar::vertical(&self.hover_scroll)
                    .mode(ScrollbarMode::Always)
                    .styles(|style| {
                        style
                            .track(|style| {
                                style
                                    .width(length(s.metric.scrollbar_width))
                                    .bg(crate::theme_adapter::no_fill())
                                    .border_color(crate::theme_adapter::no_fill())
                            })
                            .thumb(|style| {
                                style
                                    .width(length(
                                        s.metric.scrollbar_width - s.metric.scrollbar_inset,
                                    ))
                                    .inset(length(s.metric.scrollbar_inset))
                                    .radius(length(s.radius.full))
                                    .bg(color(a.theme.color.scrollbar_thumb))
                            })
                    }),
            );
        if caret {
            return Some(
                crate::anchored::AnchoredLayer {
                    anchor,
                    area,
                    prefer: crate::state::anchored::Side::Below,
                    gap: s.metric.anchored_gap,
                    margin: s.space.step_2,
                    bounds: self.diagnostic_card_bounds.clone(),
                    child: panel.into_any_element(),
                }
                .into_any_element(),
            );
        }
        Some(
            HoverLayer {
                anchor,
                bounds: self.diagnostic_card_bounds.clone(),
                child: panel.into_any_element(),
                offset: s.space.step_3,
                gap: s.space.step_1,
                margin: s.space.step_2,
            }
            .into_any_element(),
        )
    }
}
pub(crate) struct HoverLayer {
    anchor: Rect,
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
            self.anchor,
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
