//! Token-styled tabs over the document set; retained close slots prevent label shifts.
use crate::{
    foundation::Foundation,
    state::{
        documents::DocumentId,
        editor_groups::GroupId,
        tooltip::Content,
        tree::{FileTint, file_glyph},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
impl Foundation {
    pub(crate) fn tabstrip(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        self.group_tabstrip(self.documents.groups.focused(), a, cx)
    }

    pub(crate) fn group_tabstrip(
        &self,
        group: GroupId,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let focused = self.documents.groups.focused() == group;
        let prefix = if focused {
            String::new()
        } else {
            format!("group-{group}-")
        };
        if focused {
            self.tab_bounds.borrow_mut().clear();
        }
        if self.view_mode.hides_chrome() {
            return div().into_any_element();
        }
        let group_state = self.documents.groups.group(group).unwrap();
        let tabs = group_state
            .tabs
            .iter()
            .filter_map(|&id| self.documents.get(id))
            .map(|doc| {
                let id = doc.id;
                let tab_bounds = self.tab_bounds.clone();
                let active = group_state.active == Some(id);
                let hovered = self.hovered_tab == Some((group, id));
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
                        &format!("{prefix}tab-lock-{id}"),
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
                    .debug_selector(|| format!("{prefix}document-tab-{id}"))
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
                                .debug_selector(|| format!("{prefix}tab-indicator-{id}"))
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
                        if *hovered {
                            this.hovered_tab = Some((group, id));
                        } else if this.hovered_tab == Some((group, id)) {
                            this.hovered_tab = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if !event.modifiers().control {
                            this.switch_group_document(group, id, window, cx)
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.request_group_tab_menu(group, id, event.position, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if event.modifiers.control {
                                this.request_group_tab_menu(group, id, event.position, cx);
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .when(focused, |el| {
                        el.child(
                            canvas(
                                move |bounds, _, _| {
                                    tab_bounds.borrow_mut().insert(
                                        id,
                                        crate::state::tooltip::Rect {
                                            x: bounds.origin.x.into(),
                                            y: bounds.origin.y.into(),
                                            width: bounds.size.width.into(),
                                            height: bounds.size.height.into(),
                                        },
                                    );
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top(length(s.space.step_0))
                            .left(length(s.space.step_0))
                            .size_full(),
                        )
                    })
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
                                this.close_group_document(group, id, cx);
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
            .debug_selector(move || format!("{prefix}tabstrip"))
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
                    .track_scroll(&self.editor_panes.tab_scroll(group))
                    .children(tabs),
            )
            .into_any_element()
    }
    pub(crate) fn ensure_active_tab_visible(&self) {
        let group = self.documents.groups.focused();
        let state = self.documents.groups.group(group).unwrap();
        if let Some(index) = state
            .active
            .and_then(|id| state.tabs.binary_search(&id).ok())
        {
            self.editor_panes.tab_scroll(group).scroll_to_item(index);
        }
    }
    pub fn switch_document(&mut self, id: DocumentId, window: &mut Window, cx: &mut Context<Self>) {
        if self.documents.active == Some(id) {
            self.flush_pending_command(cx);
        }
        self.break_edit_run();
        self.documents.switch(id);
        self.ensure_active_tab_visible();
        self.focus_editor(window, cx);
        cx.notify();
    }
}
