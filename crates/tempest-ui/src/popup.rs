//! Centre pickers share the platform text-input target and the Squall list shell.
use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        focus::FocusRegion,
        popup::{Effect, ListState, Popup},
    },
    theme_adapter::{ThemeAdapter, color, length, no_fill, shadow},
};
use gpui::{prelude::*, *};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use std::cell::Cell;

pub(crate) struct Session {
    pub state: Popup,
    pub actions: Vec<ActionId>,
    scroll: UniformListScrollHandle,
    query_scroll: Cell<f32>,
}
impl Foundation {
    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut context = self.action_context();
        // Switching providers preserves the context behind the query.
        if self.popup.is_some() {
            self.close_popup(window, cx);
            context = self.action_context();
        }
        let (state, actions) = crate::state::popup::palette(
            &context,
            cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
        );
        self.clear_menu(cx);
        self.diagnostic_hover.hide();
        self.tooltips.hide_on_input();
        self.open_line_input(window, cx);
        self.focus_region(FocusRegion::Query, window, cx);
        self.popup = Some(Session {
            state,
            actions,
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
        });
        cx.notify();
    }
    pub(crate) fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.close_line_input(cx);
        self.focus_editor(window, cx);
    }
    pub(crate) fn sync_popup(&mut self, _: &mut Context<Self>) {
        if let (Some(popup), Some(input)) = (&mut self.popup, &self.line_input) {
            popup.state.filter(&input.text());
            if let Some(row) = popup.state.selected {
                popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
            }
        }
    }
    pub(crate) fn popup_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        if !matches!(
            key,
            "up" | "down" | "pageup" | "pagedown" | "enter" | "escape" | "tab"
        ) {
            return false;
        }
        if key == "enter"
            && self
                .line_input
                .as_ref()
                .is_some_and(|i| i.composition().is_some())
        {
            self.commit_composition();
            self.reset_caret(cx);
            return true;
        }
        self.sync_popup(cx);
        let effect = self.popup.as_mut().unwrap().state.key(key);
        self.popup_effect(effect, window, cx);
        true
    }
    fn popup_effect(&mut self, effect: Effect, window: &mut Window, cx: &mut Context<Self>) {
        match effect {
            Effect::Close => self.close_popup(window, cx),
            Effect::Accept(index) => {
                let id = self.popup.as_ref().unwrap().actions[index];
                self.close_popup(window, cx);
                // The next render restores conditional handlers before dispatch.
                self.popup_action = Some(id);
            }
            _ => {}
        }
        cx.notify();
    }
    fn popup_row(&self, row: usize, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let popup = self.popup.as_ref().unwrap();
        let matched = &popup.state.filtered[row];
        let item = &popup.state.items[matched.index];
        let selected = popup.state.selected == Some(row);
        let c = &a.theme.color;
        let s = &a.scales;
        let shortcut = popup.actions[matched.index]
            .spec()
            .shortcut
            .map(|key| key.text());
        div()
            .id(("picker-row", row))
            .debug_selector(move || format!("picker-row-{row}"))
            .h(length(s.metric.picker_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .flex()
            .items_center()
            .justify_between()
            .gap(length(s.metric.menu_shortcut_gap))
            .rounded(length(s.radius.sm))
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .text_color(color(if item.enabled {
                c.text_primary
            } else {
                c.text_disabled
            }))
            .child(highlight(
                &item.text,
                &matched.matched.positions,
                item.enabled,
                a,
            ))
            .children(shortcut.map(|text| {
                let selector = format!("picker-shortcut-{text}");
                div()
                    .debug_selector(move || selector.clone())
                    .flex_shrink_0()
                    .text_color(color(if !item.enabled {
                        c.text_disabled
                    } else if selected {
                        c.text_secondary
                    } else {
                        c.text_muted
                    }))
                    .font_features(crate::theme_adapter::tabular_figures())
                    .child(text)
            }))
            .when(item.enabled, |el| {
                el.on_hover(cx.listener(move |this, hovered, _, cx| {
                    if *hovered {
                        this.popup.as_mut().unwrap().state.select(row);
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let popup = this.popup.as_mut().unwrap();
                        popup.state.select(row);
                        let effect = popup.state.key("enter");
                        this.popup_effect(effect, window, cx);
                    }),
                )
            })
            .into_any_element()
    }
    pub(crate) fn render_popup(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let popup = self.popup.as_ref()?;
        let s = &a.scales;
        let c = &a.theme.color;
        let count = popup.state.filtered.len();
        let rows = count.max(1).min(s.metric.picker_max_rows as usize);
        let size = window.viewport_size();
        let panel = div()
            .id("picker-panel")
            .debug_selector(|| "picker-panel".into())
            .absolute()
            .left((size.width - length(s.metric.picker_width)) / 2.)
            .top(length(
                (f32::from(size.height) * s.metric.picker_top_fraction).round(),
            ))
            .w(length(s.metric.picker_width))
            .rounded(length(s.radius.md))
            .bg(color(c.surface_raised))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(a.theme.shadow.popover.ring.width))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("picker-input")
                    .debug_selector(|| "picker-input".into())
                    .relative()
                    .mx(length(-a.theme.shadow.popover.ring.width))
                    .mt(length(-a.theme.shadow.popover.ring.width))
                    .h(length(s.metric.picker_input_height))
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_default))
                    .overflow_hidden()
                    .child(self.line_input_element(cx)),
            )
            .child(
                div()
                    .px(length(
                        s.metric.menu_inset - a.theme.shadow.popover.ring.width,
                    ))
                    .pt(length(s.metric.menu_inset))
                    .pb(length(
                        s.metric.menu_inset - a.theme.shadow.popover.ring.width,
                    ))
                    .child(
                        div()
                            .relative()
                            .h(length(rows as f32 * s.metric.picker_row_height))
                            .when(popup.state.state() == ListState::Results, |el| {
                                el.child(
                                    uniform_list(
                                        "picker-list",
                                        count,
                                        cx.processor(
                                            |this, range: std::ops::Range<usize>, _, cx| {
                                                let a = cx.global::<ThemeAdapter>();
                                                range
                                                    .map(|row| this.popup_row(row, a, cx))
                                                    .collect()
                                            },
                                        ),
                                    )
                                    .size_full()
                                    .track_scroll(&popup.scroll),
                                )
                                .when(count > rows, |el| {
                                    el.child(
                                        Scrollbar::vertical(&popup.scroll)
                                            .mode(ScrollbarMode::Hover)
                                            .styles(|style| {
                                                style
                                                    .track(|style| {
                                                        style
                                                            .width(length(s.metric.scrollbar_width))
                                                            .bg(no_fill())
                                                            .border_color(no_fill())
                                                    })
                                                    .thumb(|style| {
                                                        style
                                                            .width(length(
                                                                s.metric.scrollbar_width
                                                                    - s.metric.scrollbar_inset,
                                                            ))
                                                            .inset(length(s.metric.scrollbar_inset))
                                                            .radius(length(s.radius.full))
                                                            .bg(color(c.scrollbar_thumb))
                                                    })
                                            }),
                                    )
                                })
                            })
                            .when(popup.state.state() == ListState::NoResults, |el| {
                                el.child(
                                    div()
                                        .h_full()
                                        .px(length(s.metric.menu_row_padding_x))
                                        .flex()
                                        .items_center()
                                        .text_color(color(c.text_muted))
                                        .child("No matching commands"),
                                )
                            }),
                    ),
            );
        Some(
            div()
                .id("picker-overlay")
                .absolute()
                .size_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_popup(window, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_popup(window, cx);
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }
}
fn highlight(
    text: &str,
    positions: &[std::ops::Range<usize>],
    enabled: bool,
    a: &ThemeAdapter,
) -> StyledText {
    let highlights = positions
        .iter()
        .map(|range| {
            (
                range.clone(),
                HighlightStyle {
                    color: Some(color(if enabled {
                        a.theme.color.picker_match
                    } else {
                        a.theme.color.picker_match_disabled
                    })),
                    font_weight: Some(crate::theme_adapter::weight(
                        &a.scales.typography.ui_md_strong,
                    )),
                    ..Default::default()
                },
            )
        })
        .collect::<Vec<_>>();
    StyledText::new(text.to_owned()).with_highlights(highlights)
}

/// Paint and register from the actual query row, including its horizontal scroll.
pub(crate) fn paint_query(
    view: &Foundation,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Bounds<Pixels> {
    let Some(popup) = &view.popup else {
        return bounds;
    };
    let Some(input) = &view.line_input else {
        return bounds;
    };
    let a = cx.global::<ThemeAdapter>();
    let s = &a.scales;
    let c = &a.theme.color;
    let (buffer, selections) = input.visible_snapshot();
    let value = buffer.serialize();
    let empty = value.is_empty();
    let text = if empty {
        "Type a command name".to_owned()
    } else {
        value
    };
    let shaped = window.text_system().shape_line(
        text.clone().into(),
        length(s.typography.ui_md.size),
        &[TextRun {
            len: text.len(),
            font: a.font(false, &s.typography.ui_md, false),
            color: color(if empty { c.text_muted } else { c.text_primary }),
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    );
    let selection = selections.selections[0];
    let head = shaped.x_for_index(selection.head);
    let padding = length(s.metric.picker_input_padding_x);
    let width = (bounds.size.width - padding * 2. - length(s.metric.caret_width))
        .max(length(s.space.step_0));
    let previous = length(popup.query_scroll.get());
    let scroll = previous
        .min(head)
        .max(head - width)
        .max(length(s.space.step_0));
    popup.query_scroll.set(scroll.into());
    let origin = bounds.origin
        + point(
            padding - scroll,
            (bounds.size.height - length(s.typography.ui_md.line)) / 2.,
        );
    let text_bounds = Bounds::new(
        origin,
        size(
            bounds.size.width - padding * 2.,
            length(s.typography.ui_md.line),
        ),
    );
    let clip = Bounds::new(
        bounds.origin + point(padding, length(s.space.step_0)),
        size(bounds.size.width - padding * 2., bounds.size.height),
    );
    let zero = length(s.space.step_0);
    let line = length(s.typography.ui_md.line);
    let radius = length(s.radius.xs);
    let hairline = length(s.border.hairline);
    let caret_width = length(s.metric.caret_width);
    let selection_color = color(c.editor_selection);
    let ink = color(c.text_primary);
    let caret_color = color(c.editor_caret);
    let caret_visible = view.caret_visible(cx);
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        if !selection.is_empty() {
            let range = selection.range();
            let left = shaped.x_for_index(range.start);
            let right = shaped.x_for_index(range.end);
            window.paint_quad(quad(
                Bounds::new(origin + point(left, zero), size(right - left, line)),
                radius,
                selection_color,
                zero,
                selection_color,
                BorderStyle::Solid,
            ));
        }
        shaped
            .paint(origin, line, TextAlign::Left, None, window, cx)
            .expect("picker text paint");
        if let Some(mark) = input.composition() {
            let left = shaped.x_for_index(mark.range.start);
            let right = shaped.x_for_index(mark.range.start + mark.text.len());
            window.paint_quad(fill(
                Bounds::new(
                    origin + point(left, line - hairline),
                    size(right - left, hairline),
                ),
                ink,
            ));
        }
        if caret_visible {
            window.paint_quad(fill(
                Bounds::new(origin + point(head, zero), size(caret_width, line)),
                caret_color,
            ));
        }
    });
    text_bounds
}
