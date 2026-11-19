//! Token-styled tabs over the document set; retained close slots prevent label shifts.
use crate::{
    foundation::Foundation,
    state::{
        documents::DocumentId,
        tooltip::Content,
        tree::{FileTint, file_glyph},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
impl Foundation {
    pub(crate) fn tabstrip(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        self.tab_bounds.borrow_mut().clear();
        let tabs =
            self.documents
                .tabs
                .iter()
                .map(|doc| {
                    let id = doc.id;
                    let tab_bounds = self.tab_bounds.clone();
                    let active = self.documents.active == Some(id);
                    let hovered = self.hovered_tab == Some(id);
                    let (icon, tint) = file_glyph(&doc.path);
                    let tint = match tint {
                        FileTint::TypeScript => c.file_ts,
                        FileTint::Tsx => c.file_tsx,
                        FileTint::JavaScript => c.file_js,
                        FileTint::Json => c.file_json,
                        FileTint::Default => c.file_default,
                    };
                    let lock = doc.read_only_reason.as_ref().map(|reason| {
                        self.tooltips.anchor(
                            &format!("tab-lock-{id}"),
                            Content::Text(reason.clone()),
                            div()
                                .id(("tab-lock", id))
                                .size(length(s.metric.tab_lock))
                                .child(
                                    svg()
                                        .path("icons/lock.svg")
                                        .size_full()
                                        .text_color(color(c.text_muted)),
                                ),
                            a,
                        )
                    });
                    div()
                        .id(("document-tab", id))
                        .debug_selector(move || format!("document-tab-{id}"))
                        .h(length(s.metric.tabstrip_height))
                        .min_w(length(s.metric.tab_min_width))
                        .max_w(length(s.metric.tab_max_width))
                        .flex_shrink_0()
                        .px(length(s.metric.tab_padding_x))
                        .flex()
                        .items_center()
                        .gap(length(s.space.step_1_5))
                        .bg(color(if active {
                            c.surface_editor
                        } else {
                            c.surface_chrome
                        }))
                        .border_r(length(s.border.hairline))
                        .border_color(color(c.border_subtle))
                        .when(active, |el| {
                            el.child(
                                div()
                                    .debug_selector(move || format!("tab-indicator-{id}"))
                                    .absolute()
                                    .top(length(s.space.step_0))
                                    .left(length(s.space.step_0))
                                    .right(length(s.space.step_0))
                                    .h(length(s.border.indicator))
                                    .bg(color(c.accent_fg)),
                            )
                        })
                        .when(!active, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .bottom(length(s.space.step_0))
                                    .left(length(s.space.step_0))
                                    .right(length(s.space.step_0))
                                    .h(length(s.border.hairline))
                                    .bg(color(c.border_subtle)),
                            )
                        })
                        .relative()
                        .on_hover(cx.listener(move |this, hovered, _, cx| {
                            this.hovered_tab = if *hovered { Some(id) } else { None };
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if !event.modifiers().control {
                                this.switch_document(id, window, cx)
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.request_tab_menu(id, event.position, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                if event.modifiers.control {
                                    this.request_tab_menu(id, event.position, cx);
                                    cx.stop_propagation();
                                }
                            }),
                        )
                        .child(
                            canvas(move |bounds, _, _| {
                                tab_bounds.borrow_mut().insert(id, crate::state::tooltip::Rect {
                                    x: bounds.origin.x.into(), y: bounds.origin.y.into(),
                                    width: bounds.size.width.into(), height: bounds.size.height.into(),
                                });
                            }, |_, _, _, _| {})
                            .absolute()
                            .top(length(s.space.step_0))
                            .left(length(s.space.step_0))
                            .size_full(),
                        )
                        .child(
                            svg()
                                .path(icon)
                                .size(length(s.metric.icon_sm))
                                .flex_shrink_0()
                                .text_color(color(tint)),
                        )
                        .child(
                            div()
                                .min_w(length(s.space.step_0))
                                .text_ellipsis()
                                .child(doc.name()),
                        )
                        .when_some(
                            self.project_root
                                .as_ref()
                                .and_then(|root| self.documents.description(id, root)),
                            |el, description| {
                                el.child(
                                    div()
                                        .min_w(length(s.space.step_0))
                                        .text_ellipsis()
                                        .text_size(length(s.typography.ui_sm.size))
                                        .text_color(color(c.text_muted))
                                        .child(description),
                                )
                            },
                        )
                        .children(lock)
                        .child(
                            div()
                                .id(("close-tab", id))
                                .size(length(s.metric.tab_close_box))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close_document(id, cx);
                                    cx.stop_propagation();
                                }))
                                .when(doc.dirty && !hovered, |el| {
                                    el.child(
                                        div()
                                            .size(length(s.metric.tab_dirty_dot))
                                            .rounded(length(s.radius.full))
                                            .bg(color(c.text_secondary)),
                                    )
                                })
                                .when((active || hovered) && (!doc.dirty || hovered), |el| {
                                    el.child(
                                        svg()
                                            .path("icons/x.svg")
                                            .size(length(s.metric.icon_sm))
                                            .text_color(color(c.text_secondary)),
                                    )
                                }),
                        )
                })
                .collect::<Vec<_>>();
        div()
            .id("tabstrip")
            .h(length(s.metric.tabstrip_height))
            .flex_shrink_0()
            .relative()
            .bg(color(c.surface_chrome))
            .child(
                div()
                    .absolute()
                    .bottom(length(s.space.step_0))
                    .left(length(s.space.step_0))
                    .right(length(s.space.step_0))
                    .h(length(s.border.hairline))
                    .bg(color(c.border_subtle)),
            )
            .child(
                div()
                    .id("tabstrip-scroll")
                    .h(length(s.metric.tabstrip_height))
                    .w_full()
                    .flex()
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(tabs),
            )
            .into_any_element()
    }
    pub(crate) fn ensure_active_tab_visible(&self) {
        if let Some(index) = self
            .documents
            .tabs
            .iter()
            .position(|d| Some(d.id) == self.documents.active)
        {
            self.tab_scroll.scroll_to_item(index);
        }
    }
    pub fn switch_document(&mut self, id: DocumentId, window: &mut Window, cx: &mut Context<Self>) {
        self.break_edit_run();
        self.documents.switch(id);
        self.ensure_active_tab_visible();
        self.focus_editor(window, cx);
        cx.notify();
    }
}
