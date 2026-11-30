use crate::{
    actions,
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    project_switch::{OpenRecentProject, recent_projects},
    state::{
        BRAND_MARK_PATH,
        actions::ActionId,
        label::single_line,
        measurement::Target,
        welcome::{Row, State},
    },
    theme_adapter::{ThemeAdapter, color, length, weight},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, path::PathBuf};

const LINKS: [(&str, ActionId, &str); 4] = [
    ("welcome-open-folder", ActionId::OpenFolder, "Open Folder"),
    (
        "welcome-clone",
        ActionId::CloneRepository,
        "Clone Repository",
    ),
    ("welcome-settings", ActionId::Settings, "Settings"),
    ("welcome-keymap", ActionId::KeyboardShortcuts, "Keymap"),
];

pub(crate) struct Welcome {
    pub state: State,
    pub home: Option<PathBuf>,
    scroll: UniformListScrollHandle,
    search_scroll: Cell<f32>,
}

impl Welcome {
    pub fn new() -> Self {
        Self {
            state: State::default(),
            home: std::env::home_dir().map(|home| home.canonicalize().unwrap_or(home)),
            scroll: UniformListScrollHandle::new(),
            search_scroll: Cell::default(),
        }
    }

    pub fn rows(&self, cx: &App) -> Vec<Row> {
        self.state.rows(recent_projects(cx), self.home.as_deref())
    }
}

impl Foundation {
    pub(crate) fn is_projectless_workbench(&self) -> bool {
        self.welcome.is_some() && self.project_root.is_none()
    }

    pub(crate) fn welcome_visible(&self) -> bool {
        self.is_projectless_workbench() && self.documents.tabs.is_empty()
    }

    pub(crate) fn welcome_search_focused(&self) -> bool {
        self.welcome_visible()
            && self
                .welcome
                .as_ref()
                .is_some_and(|welcome| welcome.state.focused_link.is_none())
            && self.dialog.is_none()
            && self.popup.is_none()
            && self.menu.is_none()
            && self.run_dialog.is_none()
            && self.clone_dialog.is_none()
            && !self.project_prompt_open
            && !self.project_switch_waiting
            && !self.quit_started
    }

    pub(crate) fn welcome_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.welcome_visible() || self.popup.is_some() || self.project_prompt_open {
            return false;
        }
        let key = &event.keystroke;
        let searching = self.welcome_search_focused();
        let marked = searching && self.input_composition().is_some();
        let unmodified = key.modifiers == Modifiers::default();
        let tab = key.key == "tab"
            && (unmodified
                || key.modifiers
                    == Modifiers {
                        shift: true,
                        ..Modifiers::default()
                    });
        if tab {
            if marked {
                self.commit_composition();
            }
            self.welcome
                .as_mut()
                .unwrap()
                .state
                .tab(key.modifiers.shift, LINKS.len());
        } else if !searching {
            if unmodified
                && matches!(key.key.as_str(), "enter" | "space")
                && let Some(index) = self.welcome.as_ref().unwrap().state.focused_link
            {
                self.activate_welcome_link(LINKS[index].1, window, cx);
                return true;
            }
            return false;
        } else {
            match (key.key.as_str(), unmodified) {
                ("enter", true) if marked => self.commit_composition(),
                ("escape", true) if marked => self.clear_composition(),
                ("escape", true) => {
                    let welcome = self.welcome.as_mut().unwrap();
                    if !welcome.state.query.buffer.is_empty() {
                        welcome.state.query = Default::default();
                    }
                }
                ("up" | "down" | "enter", true) => {
                    let welcome = self.welcome.as_mut().unwrap();
                    let rows = welcome.rows(cx);
                    if key.key == "enter" {
                        if let Some(row) =
                            rows.get(welcome.state.selected.min(rows.len().saturating_sub(1)))
                        {
                            self.request_project_switch(row.path.clone(), window, cx);
                        }
                    } else if !rows.is_empty() {
                        let selected = welcome.state.move_selection(rows.len(), key.key == "down");
                        welcome
                            .scroll
                            .scroll_to_item(selected, ScrollStrategy::Nearest);
                    }
                }
                _ => {
                    let handled = self.line_input_key(event, cx);
                    if handled {
                        window.notify_text_input_changed(&self.focus_handle);
                    }
                    return handled;
                }
            }
        }
        self.refresh_welcome_search(window, cx);
        true
    }

    fn activate_welcome_link(
        &mut self,
        action: ActionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handler = action != ActionId::OpenFolder || self.can_switch_project(action.spec(), cx);
        if !action.spec().enabled(&self.action_context(), handler) {
            return;
        }
        if self.welcome_search_focused() {
            self.commit_composition();
        }
        self.welcome.as_mut().unwrap().state.focused_link = None;
        self.refresh_welcome_search(window, cx);
        window.dispatch_action(actions::action(action), cx);
    }

    fn refresh_welcome_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn welcome_search_field(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let owner = cx.entity();
        div()
            .id("welcome-search")
            .debug_selector(|| "welcome-search".into())
            .h(length(s.metric.picker_input_height))
            .flex_shrink_0()
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(if self.welcome_search_focused() {
                c.focus_ring
            } else {
                c.border_default
            }))
            .bg(color(c.surface_raised))
            .cursor(CursorStyle::IBeam)
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let index = this
                        .welcome_search_focused()
                        .then(|| this.character_index_for_point(event.position, window, cx))
                        .flatten();
                    if this.welcome_search_focused() {
                        this.commit_composition();
                    }
                    this.welcome.as_mut().unwrap().state.focused_link = None;
                    if let (Some(index), Some(input)) = (index, this.text_target_mut()) {
                        let byte = input.buffer.utf16_offset_to_byte(index);
                        input.select_pointer(byte, event.modifiers.shift, event.click_count);
                    }
                    window.focus(&this.focus_handle, cx);
                    this.refresh_welcome_search(window, cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let focus = owner.update(cx, |view, cx| {
                            let welcome = view.welcome.as_ref().unwrap();
                            let input = &welcome.state.query;
                            let bounds = paint_query(
                                view,
                                QueryPaint {
                                    input,
                                    placeholder: "Search recent projects",
                                    scroll: &welcome.search_scroll,
                                    target: Target::LineInput {
                                        session: 0,
                                        revision: input.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            view.welcome_search_focused().then(|| {
                                view.input.line_bounds = Some(bounds);
                                (view.focus_handle.clone(), bounds)
                            })
                        });
                        if let Some((focus, bounds)) = focus {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, owner),
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            )
    }

    pub(crate) fn render_welcome(&mut self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let welcome = self.welcome.as_mut().unwrap();
        if welcome.state.sync_query() {
            welcome.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        let welcome = self.welcome.as_ref().unwrap();
        let rows = welcome.rows(cx);
        let count = rows.len();
        let selected = welcome.state.selected.min(count.saturating_sub(1));
        let search_focused = self.welcome_search_focused();
        let s = &a.scales;
        let c = &a.theme.color;
        let context = self.action_context();
        let link = |index: usize| {
            let item = LINKS[index];
            let action = item.1;
            let handler =
                action != ActionId::OpenFolder || self.can_switch_project(action.spec(), cx);
            welcome_link(
                item,
                action.spec().enabled(&context, handler),
                welcome.state.focused_link == Some(index),
                a,
                cx,
            )
        };
        let actions = div().flex().flex_wrap().gap(length(s.space.step_2));
        let actions = if recent_projects(cx).is_empty() {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(length(s.space.step_0))
                .items_center()
                .justify_center()
                .gap(length(s.space.step_3))
                .child(
                    div()
                        .debug_selector(|| "welcome-empty".into())
                        .text_color(color(c.text_secondary))
                        .text_center()
                        .child(welcome.state.empty_message(false)),
                )
                .child(link(0))
                .child(
                    actions
                        .justify_center()
                        .children((1..LINKS.len()).map(link)),
                )
        } else {
            div()
                .flex()
                .flex_col()
                .gap(length(s.space.step_3))
                .child(actions.children((0..LINKS.len()).map(link)))
                .when(count == 0, |el| {
                    el.child(
                        div()
                            .debug_selector(|| "welcome-empty".into())
                            .text_color(color(c.text_muted))
                            .child(welcome.state.empty_message(true)),
                    )
                })
        };
        div()
            .debug_selector(|| "welcome".into())
            .flex()
            .flex_1()
            .min_h(length(s.space.step_0))
            .justify_center()
            .bg(color(c.surface_editor))
            .px(length(s.space.step_4))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(length(s.metric.welcome_width))
                    .py(length(s.space.step_8))
                    .gap(length(s.space.step_3))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(length(s.space.step_3))
                            .child(
                                svg()
                                    .debug_selector(|| "welcome-mark".into())
                                    .path(BRAND_MARK_PATH)
                                    .size(length(s.metric.welcome_mark_size))
                                    .flex_shrink_0()
                                    .text_color(color(c.accent_fg)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .debug_selector(|| "welcome-app-name".into())
                                            .text_size(length(s.typography.ui_welcome_title.size))
                                            .line_height(length(s.typography.ui_welcome_title.line))
                                            .font_weight(weight(&s.typography.ui_welcome_title))
                                            .child("Tempest"),
                                    )
                                    .child(
                                        div()
                                            .debug_selector(|| "welcome-version".into())
                                            .text_size(length(s.typography.ui_sm.size))
                                            .line_height(length(s.typography.ui_sm.line))
                                            .text_color(color(c.text_muted))
                                            .child(concat!("Version ", env!("CARGO_PKG_VERSION"))),
                                    ),
                            ),
                    )
                    .child(self.welcome_search_field(a, cx))
                    .child(actions)
                    .when(count > 0, |el| {
                        el.child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h(length(s.space.step_0))
                                .child(
                                    uniform_list(
                                        "welcome-projects",
                                        count,
                                        cx.processor(
                                            move |_, range: std::ops::Range<usize>, _, cx| {
                                                let a = cx.global::<ThemeAdapter>();
                                                range
                                                    .map(|i| {
                                                        recent_row(
                                                            i,
                                                            &rows[i],
                                                            i == selected,
                                                            search_focused,
                                                            a,
                                                        )
                                                    })
                                                    .collect()
                                            },
                                        ),
                                    )
                                    .debug_selector(|| "welcome-projects".into())
                                    .size_full()
                                    .track_scroll(&welcome.scroll),
                                ),
                        )
                    }),
            )
    }
}

fn welcome_link(
    (id, action, label): (&'static str, ActionId, &'static str),
    enabled: bool,
    focused: bool,
    a: &ThemeAdapter,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    let s = &a.scales;
    let c = &a.theme.color;
    let primary = action == ActionId::OpenFolder && enabled;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .h(length(s.metric.button_height))
        .px(length(s.space.step_3))
        .rounded(length(s.radius.md))
        .flex()
        .items_center()
        .bg(color(if primary {
            c.accent_base
        } else {
            c.surface_raised
        }))
        .border(length(s.border.hairline))
        .border_color(color(if focused {
            c.focus_ring
        } else if primary {
            c.accent_base
        } else {
            c.border_strong
        }))
        .text_color(color(if primary {
            c.text_on_accent
        } else if enabled {
            c.text_primary
        } else {
            c.text_disabled
        }))
        .when(enabled, |el| {
            el.cursor_pointer()
                .when(primary, |el| {
                    el.font_weight(weight(&s.typography.ui_md_strong))
                })
                .hover(|style| {
                    style.bg(color(if primary {
                        c.accent_hover
                    } else {
                        c.fill_hover
                    }))
                })
                .active(|style| {
                    style.bg(color(if primary {
                        c.accent_pressed
                    } else {
                        c.fill_active
                    }))
                })
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.activate_welcome_link(action, window, cx)
                }))
        })
        .child(label)
}

fn recent_row(
    index: usize,
    row: &Row,
    selected: bool,
    focused: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let s = &a.scales;
    let c = &a.theme.color;
    let path = row.path.clone();
    div()
        .id(("welcome-row", index))
        .debug_selector(move || format!("welcome-row-{index}"))
        .w_full()
        .h(length(s.metric.tree_row_height))
        .px(length(s.space.step_1_5))
        .rounded(length(s.radius.sm))
        .flex()
        .items_center()
        .gap(length(s.space.step_1_5))
        .when(selected, |el| {
            el.bg(color(if focused {
                c.fill_selected
            } else {
                c.fill_selected_inactive
            }))
        })
        .when(!selected, |el| {
            el.hover(|style| style.bg(color(c.fill_hover)))
        })
        .on_click(move |_, window, cx| {
            window.dispatch_action(Box::new(OpenRecentProject { path: path.clone() }), cx)
        })
        .child(
            svg()
                .path("icons/folder.svg")
                .size(length(s.metric.icon_sm))
                .flex_shrink_0()
                .text_color(color(c.folder)),
        )
        .child(
            div()
                .min_w(length(s.space.step_0))
                .truncate()
                .child(single_line(&row.name)),
        )
        .children(row.parent.as_ref().map(|parent| {
            div()
                .min_w(length(s.space.step_0))
                .truncate()
                .text_color(color(c.text_muted))
                .child(single_line(parent))
        }))
}
