//! The workbench's numbered settings and view-mode picker.
use gpui::{prelude::*, *};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    popup::highlight,
    state::{
        dialog::Dialog,
        popup::Effect,
        quick_switch::{Choice, Level},
        scenes::NavWorkbenchScene,
        settings_write::{edit_theme, toggle_look},
        vcs_operations::digit,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, tabular_figures},
    typescript::SettingWrite,
};

impl Foundation {
    pub(crate) fn open_quick_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Finish the editor's composition before giving the popup its own input.
        if self.input_composition().is_some() {
            self.commit_composition();
        }
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let state = Level::Root.popup(&self.action_context(), max);
        self.open_owned_popup(Owned::QuickSwitch(Level::Root), state, window, cx);
    }

    pub(crate) fn quick_switch_level(&self) -> Option<Level> {
        match self.owned_popup()? {
            Owned::QuickSwitch(level) => Some(*level),
            _ => None,
        }
    }

    fn show_quick_switch_level(
        &mut self,
        level: Level,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let mut context = self.action_context();
        context.popup_open = false;
        let popup = self.popup.as_mut().unwrap();
        popup.state = level.popup(&context, max);
        popup.scroll = UniformListScrollHandle::new();
        popup.query_dragging = false;
        self.diff.owned_popup = Some((self.popup_generation, Owned::QuickSwitch(level)));
        self.load_owned_form_line(Some(""), window, cx);
        cx.notify();
    }

    pub(crate) fn sync_quick_switch(&mut self) {
        let (Some(popup), Some(input)) = (&mut self.popup, &self.line_input) else {
            return;
        };
        let query = input.text();
        if popup.state.query() != query {
            popup.state.filter(&query);
            popup.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    pub(crate) fn quick_switch_key(
        &mut self,
        level: Level,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sync_quick_switch();
        let composing = self.input_composition().is_some();
        let popup = self.popup.as_mut().unwrap();
        let key = keystroke.key.as_str();
        if !keystroke.modifiers.modified()
            && let Some(index) = digit(key, popup.state.query().is_empty(), composing)
        {
            self.accept_quick_switch(level, index, window, cx);
            return true;
        }
        match popup.state.key(key) {
            Effect::Accept(index) => self.accept_quick_switch(level, index, window, cx),
            Effect::Close => match level.parent() {
                Some(parent) => self.show_quick_switch_level(parent, window, cx),
                None => self.close_popup(window, cx),
            },
            Effect::Move => {
                popup
                    .scroll
                    .scroll_to_item(popup.state.selected.unwrap(), ScrollStrategy::Nearest);
                cx.notify();
            }
            Effect::None => {
                return matches!(key, "up" | "down" | "pageup" | "pagedown" | "enter" | "tab");
            }
        }
        true
    }

    fn accept_quick_switch(
        &mut self,
        level: Level,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.quick_switch_level() != Some(level)
            || self.input_composition().is_some()
            || !self
                .popup
                .as_ref()
                .unwrap()
                .state
                .items
                .get(index)
                .is_some_and(|item| item.enabled)
        {
            return;
        }
        let choice = level.choices()[index];
        if let Choice::Open(child) = choice {
            self.show_quick_switch_level(child, window, cx);
            return;
        }
        self.close_popup(window, cx);
        let result = match choice {
            Choice::Theme(theme) => self.write_setting(
                |source| edit_theme(source, theme),
                SettingWrite::Setting("the theme"),
                cx,
            ),
            Choice::Look(look) => self.write_setting(
                |source| toggle_look(source, look),
                SettingWrite::Setting(look.label()),
                cx,
            ),
            Choice::View(action, _) => {
                self.popup_action = Some(action);
                return;
            }
            Choice::EditKeymap => {
                self.open_quick_switch_keymap(cx);
                return;
            }
            Choice::DefaultKeymap => return,
            Choice::Open(_) => unreachable!("levels are handled before closing the popup"),
        };
        if let Err((title, detail)) = result {
            self.replace_dialog(Some(Dialog::notice(title.into(), detail)));
            cx.notify();
        }
    }

    pub(crate) fn render_quick_switch(
        &self,
        level: Level,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let popup = self.popup.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        let size = window.viewport_size();
        let width = length(s.metric.quick_switch_width).min(size.width);
        let top = length((f32::from(size.height) * s.metric.picker_top_fraction).round());
        let ring = a.theme.shadow.popover.ring;
        let row_height = length(s.metric.picker_row_height);
        let count = popup.state.filtered.len();
        let fullscreen = window.is_fullscreen();
        let available =
            size.height - top - row_height - length(s.metric.picker_input_height + 2. * ring.width);
        let panel = div()
            .id("quick-switch")
            .debug_selector(|| "quick-switch".into())
            .absolute()
            .left((size.width - width) / 2.)
            .top(top)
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
                    .h(row_height)
                    .flex()
                    .items_center()
                    .px(length(s.metric.menu_row_padding_x))
                    .text_color(color(c.text_primary))
                    .text_ellipsis()
                    .child(level.title()),
            )
            .child(
                div()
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
                            this.popup.as_mut().unwrap().query_dragging = true;
                        }),
                    )
                    .child(self.owned_popup_query("Filter", false, cx)),
            )
            .child(if count == 0 {
                div()
                    .px(length(s.metric.menu_row_padding_x))
                    .py(length(s.space.step_1))
                    .text_color(color(c.text_muted))
                    .child("No matching options")
                    .into_any_element()
            } else {
                uniform_list(
                    "quick-switch-rows",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|row| this.quick_switch_row(level, row, fullscreen, cx))
                            .collect()
                    }),
                )
                .track_scroll(&popup.scroll)
                .h((row_height * count as f32).min(available.max(row_height)))
                .into_any_element()
            });
        div()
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
            .into_any_element()
    }

    fn quick_switch_row(
        &self,
        level: Level,
        row: usize,
        fullscreen: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let state = &self.popup.as_ref().unwrap().state;
        let matched = &state.filtered[row];
        let index = matched.index;
        let item = &state.items[index];
        let choice = level.choices()[index];
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        div()
            .id(("quick-switch-row", index))
            .debug_selector(|| format!("quick-switch-row-{}", index + 1))
            .h(length(s.metric.picker_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .flex()
            .items_center()
            .gap(length(s.metric.menu_shortcut_gap))
            .text_color(color(if item.enabled {
                c.text_primary
            } else {
                c.text_disabled
            }))
            .when(state.selected == Some(row), |el| {
                el.bg(color(c.fill_selected))
            })
            .when(item.enabled, |el| {
                el.cursor_pointer()
                    .hover(|el| el.bg(color(c.fill_hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.accept_quick_switch(level, index, window, cx);
                    }))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .font_features(tabular_figures())
                    .child((index + 1).to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .text_ellipsis()
                    .child(highlight(
                        &item.text,
                        &matched.matched.positions,
                        item.enabled,
                        a,
                    )),
            )
            .when(matches!(choice, Choice::Open(_)), |el| {
                el.child(
                    svg()
                        .path("icons/chevron-right.svg")
                        .size(length(s.metric.menu_chevron_size))
                        .flex_shrink_0()
                        .text_color(color(c.text_muted)),
                )
            })
            .when(
                choice.checked(&self.settings, self.view_mode.mode(), fullscreen),
                |el| {
                    el.child(
                        div()
                            .debug_selector(|| format!("quick-switch-check-{}", index + 1))
                            .text_color(color(c.accent_fg))
                            .child("✓"),
                    )
                },
            )
    }
}

impl Foundation {
    pub(crate) fn arrange_quick_switch_scene(
        &mut self,
        kind: NavWorkbenchScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.quick_switch_level().is_none() {
            self.open_quick_switch(window, cx);
        }
        let level = quick_switch_scene_level(kind);
        if self.quick_switch_level() != Some(level) {
            self.show_quick_switch_level(level, window, cx);
        }
        if kind == NavWorkbenchScene::QuickSwitchFilterTelex && self.input_composition().is_none() {
            self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            self.sync_quick_switch();
        }
        self.hold_scene_caret(cx);
    }

    pub(crate) fn quick_switch_scene_ready(&self, kind: NavWorkbenchScene) -> bool {
        self.quick_switch_level() == Some(quick_switch_scene_level(kind))
            && self.input.line_bounds.is_some()
            && (kind != NavWorkbenchScene::QuickSwitchFilterTelex
                || self
                    .input_composition()
                    .is_some_and(|mark| mark.text == "tiếng")
                    && self
                        .popup
                        .as_ref()
                        .is_some_and(|popup| popup.state.query() == "tiếng"))
    }
}

fn quick_switch_scene_level(kind: NavWorkbenchScene) -> Level {
    match kind {
        NavWorkbenchScene::QuickSwitchTheme => Level::Theme,
        NavWorkbenchScene::QuickSwitchViewMode => Level::ViewMode,
        NavWorkbenchScene::QuickSwitchKeymap => Level::Keymap,
        NavWorkbenchScene::QuickSwitchLook => Level::Look,
        _ => Level::Root,
    }
}
