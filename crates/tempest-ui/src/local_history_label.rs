//! Label the current project's history from a single-line popup.
use gpui::{prelude::*, *};
use tempest_history::EventKind;

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    state::popup::Popup,
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

const TITLE: &str = "Put Label";

impl Foundation {
    pub(crate) fn open_put_label(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history_recorder().is_some() {
            self.open_owned_popup(Owned::PutLabel, Popup::input_only(), window, cx);
        }
    }

    pub(crate) fn put_label_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            "enter" => {
                let Some(input) = &self.line_input else {
                    return true;
                };
                let label = input.text();
                if !label.trim().is_empty()
                    && let Some(recorder) = self.history_recorder()
                {
                    recorder.record(EventKind::Label, Some(label), Vec::new());
                    self.close_popup(window, cx);
                }
            }
            "escape" => self.close_popup(window, cx),
            _ => return false,
        }
        true
    }

    pub(crate) fn render_put_label(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        self.render_line_popup("put-label", TITLE, "Label name", a, window, cx)
    }

    pub(crate) fn render_line_popup(
        &self,
        id: &'static str,
        title: &'static str,
        placeholder: &'static str,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let ring = a.theme.shadow.popover.ring;
        let size = window.viewport_size();
        let width = length(s.metric.go_to_line_width).min(size.width);
        let panel = div()
            .id(SharedString::from(format!("{id}-card")))
            .debug_selector(move || format!("{id}-card"))
            .absolute()
            .left((size.width - width) / 2.)
            .top(length(
                (f32::from(size.height) * s.metric.picker_top_fraction).round(),
            ))
            .w(width)
            .rounded(length(s.radius.md))
            .bg(color(c.surface_raised))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(ring.width))
            .border_color(color(ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .debug_selector(move || title.into())
                    .h(length(s.metric.picker_row_height))
                    .px(length(s.metric.picker_input_padding_x))
                    .flex()
                    .items_center()
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_default))
                    .text_color(color(c.text_primary))
                    .child(title),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{id}-input")))
                    .debug_selector(move || format!("{id}-input"))
                    .relative()
                    .h(length(s.metric.picker_input_height))
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.query_pointer(
                                event.position,
                                event.modifiers.shift,
                                event.click_count,
                                window,
                                cx,
                            );
                            if let Some(popup) = &mut this.popup {
                                popup.query_dragging = true;
                            }
                        }),
                    )
                    .child(self.owned_popup_query(placeholder, true, cx)),
            );
        let dismiss = cx.listener(|this, _: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            this.close_popup(window, cx);
        });
        div()
            .id(SharedString::from(format!("{id}-overlay")))
            .absolute()
            .size_full()
            .on_mouse_down(MouseButton::Left, dismiss)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_popup(window, cx);
                }),
            )
            .child(panel)
            .into_any_element()
    }
}
