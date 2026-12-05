use std::ops::Range;

use gpui::{prelude::*, *};

use crate::{
    foundation::Foundation,
    state::tooltip::Rect,
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Ports,
    BackgroundTasks,
}

pub(crate) struct Panel {
    kind: Kind,
    anchor: Rect,
    scroll: UniformListScrollHandle,
}

impl Panel {
    pub(crate) fn kind(&self) -> Kind {
        self.kind
    }

    fn new(kind: Kind, anchor: Rect) -> Self {
        Self {
            kind,
            anchor,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub(crate) fn render(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        count: usize,
        empty: &'static str,
        rows: impl Fn(Range<usize>, &mut Window, &mut App) -> Vec<Stateful<Div>> + 'static,
        close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let inset = s.metric.menu_inset - s.border.hairline;
        let gap = s.space.step_2;
        let width: f32 = window.viewport_size().width.into();
        let available =
            (self.anchor.y - gap * 2. - (inset + a.theme.shadow.popover.ring.width) * 2.).max(0.);
        let height =
            (count.max(1) as f32).min(s.metric.status_popover_max_rows) * s.metric.menu_row_height;
        let panel = div()
            .id("status-popover")
            .debug_selector(|| "status-popover".into())
            .flex()
            .flex_col()
            .w(length(
                s.metric
                    .status_popover_width
                    .min((width - gap * 2.).max(0.)),
            ))
            .p(length(inset))
            .bg(color(c.surface_raised))
            .rounded(length(s.radius.md))
            .border(length(a.theme.shadow.popover.ring.width))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .shadow(shadow(a.theme.shadow.popover))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(length(height.min(available)))
                    .overflow_hidden()
                    .when(count == 0, |el| {
                        el.flex()
                            .items_center()
                            .px(length(s.metric.menu_row_padding_x))
                            .text_color(color(c.text_muted))
                            .child(div().debug_selector(move || empty.into()).child(empty))
                    })
                    .when(count > 0, |el| {
                        el.child(
                            uniform_list("status-popover-list", count, rows)
                                .size_full()
                                .track_scroll(&self.scroll),
                        )
                    }),
            );
        div()
            .id("status-popover-overlay")
            .absolute()
            .top(length(s.space.step_0))
            .left(length(s.space.step_0))
            .size_full()
            .occlude()
            .on_any_mouse_down(close)
            .child(
                anchored()
                    .anchor(Anchor::BottomRight)
                    .position(point(
                        length(self.anchor.x + self.anchor.width),
                        length(self.anchor.y - gap),
                    ))
                    .snap_to_window_with_margin(length(gap))
                    .child(panel),
            )
            .into_any_element()
    }
}

impl Foundation {
    pub(crate) fn toggle_status_popover(
        &mut self,
        kind: Kind,
        anchor: Rect,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.action_context().dialog_open {
            return false;
        }
        if self
            .status_items
            .popover
            .as_ref()
            .is_some_and(|panel| panel.kind == kind)
        {
            self.close_status_popover(cx);
            return false;
        }
        self.commit_composition();
        self.clear_menu(cx);
        self.status_items.popover = Some(Panel::new(kind, anchor));
        cx.notify();
        true
    }

    pub(crate) fn close_status_popover(&mut self, cx: &mut Context<Self>) -> bool {
        if self.status_items.popover.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    pub(crate) fn render_status_popover(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let panel = self.status_items.popover.as_ref()?;
        Some(match panel.kind {
            Kind::Ports => self.render_ports_popover(panel, a, window, cx),
            Kind::BackgroundTasks => self.render_background_tasks_popover(panel, a, window, cx),
        })
    }
}
