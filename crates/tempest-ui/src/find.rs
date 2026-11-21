//! The docked find bar uses the shell's single-line input and focus paths.
use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        find::{Field, FindBar},
        focus::FocusRegion,
        measurement::Target,
        tooltip::{Content, Rect},
    },
    theme_adapter::{ThemeAdapter, color, length, rotation},
};
use gpui::{prelude::*, *};
use tempest_text::{Buffer, Selection, SelectionSet};

macro_rules! find_actions {
    ($($id:ident => $method:ident),* $(,)?) => {
        pub(crate) fn register(mut element: Stateful<Div>, context: &ActionContext, cx: &Context<Foundation>) -> Stateful<Div> {
            $(if ActionId::$id.spec().enabled(context, true) {
                element = element.on_action(cx.listener(|this, _: &actions::$id, window, cx| this.$method(window, cx)));
            })*
            element
        }
    };
}
find_actions! { Find => open_find }

impl Foundation {
    pub fn find_open(&self) -> bool {
        self.find.as_ref().is_some_and(|bar| !bar.closed)
    }

    pub(crate) fn line_measurement_target(&self) -> Option<Target> {
        let input = self.text_target()?;
        Some(if self.line_input.is_some() {
            Target::LineInput {
                session: self.popup_generation,
                revision: input.revision,
                generation: self.input.composition_generation,
            }
        } else {
            Target::FindField {
                replace: self.find.as_ref()?.focused == Field::Replace,
                revision: input.revision,
                generation: self.input.composition_generation,
            }
        })
    }

    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_syntax(cx);
        self.commit_composition();
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(buffer) = &doc.buffer else { return };
        let selection = doc.selections.selections[0];
        let range = if selection.is_empty() {
            tempest_text::word_range_at_offset(buffer, selection.head).ok()
        } else {
            Some(selection.range())
        };
        let seed = range
            .and_then(|range| buffer.slice(range).ok())
            .map(|text| text.to_string())
            .filter(|text| !text.is_empty() && !text.contains(['\n', '\r']));
        let anchor = selection.range().start;
        let bar = self.find.get_or_insert_with(FindBar::default);
        bar.closed = false;
        bar.focused = Field::Find;
        bar.changed_since_navigation = false;
        if let Some(seed) = seed {
            let seed = if bar.options.regex {
                tempest_text::escape(&seed)
            } else {
                seed
            };
            let revision = bar.query.revision + 1;
            bar.query = Default::default();
            bar.query.buffer = Buffer::new(&seed);
            bar.query.revision = revision;
        }
        bar.query.selections = SelectionSet {
            selections: vec![Selection {
                anchor: 0,
                head: bar.query.buffer.len_bytes(),
            }],
        };
        self.documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            .unwrap()
            .find
            .anchor = anchor;
        self.focus_region(FocusRegion::Find, window, cx);
        self.reset_caret(cx);
    }

    pub(crate) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_syntax(cx);
        self.commit_composition();
        if let Some(bar) = &mut self.find {
            bar.closed = true;
            bar.in_selection = false;
            bar.requests.wanted = None;
            bar.requests.queued = None;
            if let Some(running) = &bar.requests.running {
                running
                    .cancelled
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        for doc in &mut self.documents.tabs {
            doc.find = Default::default();
        }
        self.input.line_bounds = None;
        self.focus_editor(window, cx);
    }

    pub(crate) fn sync_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_open() && self.documents.active().is_none() {
            self.close_find(window, cx);
        }
    }

    pub(crate) fn find_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.find_open() || self.popup.is_some() {
            return false;
        }
        if self.find_focused() {
            match event.keystroke.key.as_str() {
                "escape" => self.close_find(window, cx),
                "enter" => {
                    self.commit_composition();
                    self.reset_caret(cx);
                }
                "tab" => {
                    self.commit_composition();
                    self.reset_caret(cx);
                }
                _ => return self.line_input_key(event, cx),
            }
            true
        } else if self.editor_focused()
            && event.keystroke.key == "escape"
            && self.composition().is_none()
            && self
                .documents
                .active()
                .is_some_and(|doc| doc.selections.selections.len() == 1)
        {
            self.close_find(window, cx);
            true
        } else {
            false
        }
    }

    fn find_pointer(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_syntax(cx);
        self.focus_region(FocusRegion::Find, window, cx);
        let rect = self.find.as_ref().unwrap().query_bounds.get();
        self.input.line_bounds = Some(Bounds::new(
            point(length(rect.x), length(rect.y)),
            size(length(rect.width), length(rect.height)),
        ));
        if let Some(utf16) = self.character_index_for_point(event.position, window, cx) {
            let input = &mut self.find.as_mut().unwrap().query;
            let byte = input.buffer.utf16_offset_to_byte(utf16);
            input.select_pointer(byte, event.modifiers.shift, event.click_count);
        }
        self.reset_caret(cx);
    }

    pub(crate) fn find_bar(&mut self, a: &ThemeAdapter, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.find_open() {
            return None;
        }
        let s = &a.scales;
        let c = &a.theme.color;
        let focused = self.find_focused();
        let owner = cx.entity();
        let field = div()
            .id("find-field")
            .debug_selector(|| "find-field".into())
            .relative()
            .w(length(s.metric.find_field_width))
            .min_w(length(s.metric.find_field_min_width))
            .h(length(s.metric.find_field_height))
            .rounded(length(s.radius.sm))
            .bg(color(c.surface_editor))
            .border(length(if focused {
                s.border.focus
            } else {
                s.border.hairline
            }))
            .border_color(color(if focused {
                c.focus_ring
            } else {
                c.border_default
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, window, cx| this.find_pointer(event, window, cx)),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let focused = owner.read(cx).find_focused();
                        let focus = owner.read(cx).focus_handle.clone();
                        let text_bounds = owner.update(cx, |view, cx| {
                            let bar = view.find.as_ref().unwrap();
                            let bounds = crate::popup::paint_query(
                                view,
                                crate::popup::QueryPaint {
                                    input: &bar.query,
                                    placeholder: "Find",
                                    scroll: &bar.query_scroll,
                                    target: Target::FindField {
                                        replace: false,
                                        revision: bar.query.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            bar.query_bounds.set(Rect {
                                x: bounds.origin.x.into(),
                                y: bounds.origin.y.into(),
                                width: bounds.size.width.into(),
                                height: bounds.size.height.into(),
                            });
                            bounds
                        });
                        if focused {
                            owner.update(cx, |view, _| view.input.line_bounds = Some(text_bounds));
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(text_bounds, owner.clone()),
                                cx,
                            );
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        let previous = find_button("find-previous", "icons/arrow-left.svg", 0.25, false, a);
        let next = find_button("find-next", "icons/arrow-left.svg", -0.25, false, a);
        let close = find_button("find-close", "icons/x.svg", 0., true, a)
            .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx)));
        let close = self.tooltips.anchor(
            "find-close",
            Content::Text("Close Find Bar ⎋".into()),
            close,
            a,
        );
        Some(
            div()
                .id("find-bar")
                .debug_selector(|| "find-bar".into())
                .flex_shrink_0()
                .h(length(s.metric.find_row_height))
                .flex()
                .items_center()
                .gap(length(s.space.step_2))
                .px(length(s.space.step_2))
                .bg(color(c.surface_chrome))
                .border_b(length(s.border.hairline))
                .border_color(color(c.border_subtle))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(field)
                .child(
                    div()
                        .id("find-counter")
                        .debug_selector(|| "find-counter".into())
                        .min_w(length(s.metric.find_counter_min_width)),
                )
                .child(
                    div()
                        .flex()
                        .gap(length(s.space.step_1))
                        .child(previous)
                        .child(next),
                )
                .child(div().flex_1())
                .child(close)
                .into_any_element(),
        )
    }
}

fn find_button(
    id: &'static str,
    icon: &'static str,
    turns: f32,
    enabled: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let ink = if enabled {
        a.theme.color.text_secondary
    } else {
        a.theme.color.text_disabled
    };
    div()
        .id(id)
        .debug_selector(move || id.into())
        .w(length(a.scales.metric.toolbar_button_width))
        .h(length(a.scales.metric.toolbar_button_height))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(length(a.scales.radius.sm))
        .when(enabled, |el| {
            el.hover(|style| style.bg(color(a.theme.color.fill_hover)))
                .active(|style| style.bg(color(a.theme.color.fill_active)))
        })
        .child(
            svg()
                .path(icon)
                .size(length(a.scales.metric.icon_sm))
                .text_color(color(ink))
                .with_transformation(rotation(turns)),
        )
}
