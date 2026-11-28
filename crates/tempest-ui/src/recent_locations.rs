//! A picker over the workbench's in-memory navigation history.
use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        navigation::Recent,
        popup::{Effect, Item},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};
use gpui::{prelude::*, *};

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::RecentLocations.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::RecentLocations, window, cx| {
                    this.open_recent_locations(window, cx);
                }),
            )
        },
    )
}

pub(crate) struct Session {
    pub entries: Vec<Entry>,
    pub shown: Vec<usize>,
    generation: u64,
}

pub(crate) struct Entry {
    pub recent: Recent,
    pub path: String,
}

impl Session {
    fn matches(&self, generation: u64) -> bool {
        self.generation == generation
    }
}

impl Foundation {
    pub(crate) fn recent_locations(&self) -> Option<&Session> {
        self.popup.as_ref()?;
        self.recent_locations
            .as_ref()
            .filter(|session| session.matches(self.popup_generation))
    }

    pub(crate) fn open_recent_locations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.menu.is_some() || self.recent_locations().is_some() {
            return;
        }
        self.flush_pending_command(cx);
        self.sync_navigation_history();
        let entries: Vec<_> = self
            .history
            .recent()
            .iter()
            .rev()
            .map(|recent| {
                let path = recent.location.key.path();
                let relative = self
                    .canonical_file_operation_root
                    .as_ref()
                    .and_then(|root| path.strip_prefix(root).ok())
                    .unwrap_or(path);
                Entry {
                    recent: recent.clone(),
                    path: relative.display().to_string(),
                }
            })
            .collect();
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.begin_popup(false, window, cx);
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let mut popup = crate::popup::Session::empty(max);
        popup.state.set_items(
            entries
                .iter()
                .map(|entry| Item {
                    text: entry.path.clone(),
                    enabled: true,
                })
                .collect(),
        );
        self.popup = Some(popup);
        self.recent_locations = Some(Session {
            shown: (0..entries.len()).collect(),
            entries,
            generation: self.popup_generation,
        });
        cx.notify();
    }

    pub(crate) fn recent_locations_key(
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
        let popup = self.popup.as_mut().unwrap();
        match popup.state.key(key) {
            Effect::Move => {
                if let Some(row) = popup.state.selected {
                    popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
                }
                cx.notify();
            }
            Effect::Accept(index) => self.accept_recent_location(index, window, cx),
            Effect::Close => self.close_popup(window, cx),
            Effect::None => {}
        }
        true
    }

    fn accept_recent_location(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self
            .recent_locations()
            .and_then(|session| session.entries.get(index))
        else {
            return;
        };
        let location = entry.recent.location.clone();
        self.close_popup(window, cx);
        self.navigate_to_location(location, cx);
    }

    fn recent_location_row(&self, row: usize, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let session = self.recent_locations().unwrap();
        let index = session.shown[row];
        let entry = &session.entries[index];
        let generation = session.generation;
        let popup = self.popup.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        let path_selector = format!("recent-locations-path-{}", entry.path);
        div()
            .id(("recent-locations-row", row))
            .debug_selector(move || format!("recent-locations-row-{row}"))
            .h(length(s.metric.picker_row_height))
            .w_full()
            .rounded(length(s.radius.sm))
            .hover(|el| el.bg(color(c.fill_hover)))
            .when(popup.state.selected == Some(row), |el| {
                el.bg(color(c.fill_selected))
            })
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if this.popup_generation == generation {
                        this.accept_recent_location(index, window, cx);
                    }
                }),
            )
            .child(
                div()
                    .debug_selector(move || path_selector.clone())
                    .h(length(s.metric.picker_row_height))
                    .px(length(s.metric.menu_row_padding_x))
                    .flex()
                    .items_center()
                    .truncate()
                    .child(entry.path.clone()),
            )
            .into_any_element()
    }

    pub(crate) fn render_recent_locations(
        &self,
        popup: &crate::popup::Session,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.recent_locations()?;
        let size = window.viewport_size();
        let s = &a.scales;
        let c = &a.theme.color;
        let ring = a.theme.shadow.popover.ring.width;
        let inset = length(s.metric.menu_inset - ring);
        let row_height = length(s.metric.picker_row_height);
        let width = length(s.metric.picker_width).min(size.width);
        let top = length((f32::from(size.height) * s.metric.picker_top_fraction).round());
        let fit = ((size.height - top - inset * 2.) / row_height) as usize;
        let count = session.shown.len();
        let rows = count
            .max(1)
            .min(fit.max(1))
            .min(s.metric.picker_max_rows as usize);
        let panel = div()
            .id("recent-locations")
            .debug_selector(|| "recent-locations".into())
            .absolute()
            .left((size.width - width) / 2.)
            .top(top)
            .w(width)
            .rounded(length(s.radius.md))
            .bg(color(c.surface_raised))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(ring))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .p(inset)
                    .when(count == 0, |el| {
                        el.child(
                            div()
                                .debug_selector(|| "No recent locations".into())
                                .h(length(s.metric.picker_row_height))
                                .px(length(s.metric.menu_row_padding_x))
                                .flex()
                                .items_center()
                                .text_color(color(c.text_muted))
                                .child("No recent locations"),
                        )
                    })
                    .when(count > 0, |el| {
                        el.child(
                            uniform_list(
                                "recent-locations-list",
                                count,
                                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                    let a = cx.global::<ThemeAdapter>();
                                    range
                                        .map(|row| this.recent_location_row(row, a, cx))
                                        .collect()
                                }),
                            )
                            .h(row_height * rows as f32)
                            .w_full()
                            .track_scroll(&popup.scroll),
                        )
                    }),
            );
        Some(
            div()
                .id("recent-locations-overlay")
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
