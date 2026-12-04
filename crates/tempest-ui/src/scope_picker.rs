//! Shared scope choices anchored to the control that opened them.

use gpui::{prelude::*, *};
use tempest_scopes::{BuiltIn, Membership, ScopeRef};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    popup::{highlight, state_text},
    state::{
        dock::ToolWindowId,
        find_results::Source,
        find_usages::Scope,
        git::Repo,
        menu::place,
        popup::{Effect, Item, Popup},
        scopes::{Dynamic, PickerChoice, PickerRow, picker_rows, rename},
        settings_dialog::Page,
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Site {
    Todo,
    Find,
    Usages,
    Problems,
}

impl From<ScopeRef> for PickerChoice<()> {
    fn from(scope: ScopeRef) -> Self {
        Self::Scope(scope)
    }
}

pub(crate) fn scope_name(scope: &ScopeRef) -> &str {
    match scope {
        ScopeRef::BuiltIn(scope) => scope.label(),
        ScopeRef::User(name) => name,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Picker {
    pub(crate) site: Site,
    anchor: Bounds<Pixels>,
    selected: PickerChoice<()>,
    changed_files_ready: bool,
    pub(crate) rows: Vec<PickerRow<()>>,
    #[cfg(test)]
    pub(crate) rows_built: std::cell::Cell<usize>,
}

impl Foundation {
    pub(crate) fn open_scope_picker(
        &mut self,
        site: Site,
        anchor: Bounds<Pixels>,
        selected: impl Into<PickerChoice<()>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = selected.into();
        let rows = self.scope_picker_rows(site, &selected);
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let mut state = Popup::new(picker_items(&rows), max);
        if let Some(row) = state
            .filtered
            .iter()
            .position(|matched| rows[matched.index].checked)
        {
            state.select(row);
        }
        self.open_owned_popup(
            Owned::ScopePicker(Box::new(Picker {
                site,
                anchor,
                selected,
                changed_files_ready: self.picker_changed_files_ready(),
                rows,
                #[cfg(test)]
                rows_built: std::cell::Cell::default(),
            })),
            state,
            window,
            cx,
        );
        self.scroll_scope_picker_selection(ScrollStrategy::Nearest);
    }

    fn picker_changed_files_ready(&self) -> bool {
        self.canonical_file_operation_root.is_some()
            && matches!(self.git.state.repo, Repo::Ready(_))
    }

    fn scope_picker_rows(&self, site: Site, selected: &PickerChoice<()>) -> Vec<PickerRow<()>> {
        let changed = match self.scope_membership(&ScopeRef::BuiltIn(BuiltIn::ChangedFiles)) {
            Ok(Membership::Paths(paths)) => Some(paths),
            _ => None,
        };
        let dynamic = Dynamic {
            changed,
            ..Dynamic::default()
        };
        let extras: &[((), &str)] = match site {
            Site::Todo | Site::Problems => &[],
            Site::Find => &[((), "Directory…")],
            Site::Usages => &[((), "All places")],
        };
        picker_rows(&self.scopes, &dynamic, extras, Some(selected))
    }

    pub(crate) fn refresh_scope_picker(&mut self, renames: &[(String, String)]) {
        let Some(picker) = self.scope_picker() else {
            return;
        };
        let state = &self.popup.as_ref().unwrap().state;
        let mut highlighted = state
            .selected
            .map(|row| picker.rows[state.filtered[row].index].choice.clone());
        if let Some(PickerChoice::Scope(scope)) = &mut highlighted {
            rename(scope, renames);
        }
        let selected = match picker.site {
            Site::Todo => self.todo_window.scope.clone().into(),
            Site::Problems => self.problems_window.scope.clone().into(),
            Site::Find | Site::Usages => {
                let Some(session) = self.find_window.window.active() else {
                    return;
                };
                match (picker.site, &session.source) {
                    (Site::Find, Source::Text(_)) if session.header.directory_shown => {
                        PickerChoice::Extra(())
                    }
                    (Site::Find, Source::Text(_)) => session
                        .header
                        .scope
                        .clone()
                        .unwrap_or(ScopeRef::BuiltIn(BuiltIn::ProjectFiles))
                        .into(),
                    (Site::Usages, Source::Usages(query)) => match &query.scope {
                        Scope::AllPlaces => PickerChoice::Extra(()),
                        Scope::Named(scope) => scope.clone().into(),
                    },
                    _ => return,
                }
            }
        };
        let rows = self.scope_picker_rows(picker.site, &selected);
        let changed_files_ready = self.picker_changed_files_ready();
        let Some((_, Owned::ScopePicker(picker))) = self.diff.owned_popup.as_mut() else {
            return;
        };
        let state = &mut self.popup.as_mut().unwrap().state;
        state.set_items(picker_items(&rows));
        if let Some(row) = state.filtered.iter().position(|matched| {
            let row = &rows[matched.index];
            row.enabled && highlighted.as_ref() == Some(&row.choice)
        }) {
            state.select(row);
        }
        picker.rows = rows;
        picker.selected = selected;
        picker.changed_files_ready = changed_files_ready;
        self.scroll_scope_picker_selection(ScrollStrategy::Nearest);
    }

    pub(crate) fn scope_picker(&self) -> Option<&Picker> {
        match self.owned_popup()? {
            Owned::ScopePicker(picker) => Some(picker),
            _ => None,
        }
    }

    pub(crate) fn focus_scope_picker_opener(
        &mut self,
        site: Site,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match site {
            Site::Todo if self.dock.showing(ToolWindowId::Todo) => {
                self.focus_tool_window(ToolWindowId::Todo, window, cx);
            }
            Site::Find | Site::Usages if self.dock.showing(ToolWindowId::Find) => {
                self.focus_find_window(self.find_window.focus, window, cx);
            }
            Site::Problems if self.dock.showing(ToolWindowId::Problems) => {
                self.focus_tool_window(ToolWindowId::Problems, window, cx);
            }
            _ => self.focus_editor(window, cx),
        }
    }

    pub(crate) fn sync_scope_picker_filter(&mut self) {
        if self
            .scope_picker()
            .is_some_and(|picker| picker.changed_files_ready != self.picker_changed_files_ready())
        {
            self.refresh_scope_picker(&[]);
        }
        let (Some(popup), Some(input)) = (&mut self.popup, &self.line_input) else {
            return;
        };
        let query = input.text();
        if popup.state.query() != query {
            popup.state.filter(&query);
            popup.scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.scroll_scope_picker_selection(ScrollStrategy::Nearest);
        }
    }

    fn scroll_scope_picker_selection(&self, strategy: ScrollStrategy) {
        let popup = self.popup.as_ref().unwrap();
        if let Some(row) = popup.state.selected {
            popup.scroll.scroll_to_item(row, strategy);
        }
    }

    pub(crate) fn scope_picker_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sync_scope_picker_filter();
        match self.popup.as_mut().unwrap().state.key(key) {
            Effect::Accept(index) => self.accept_scope_picker_row(index, window, cx),
            Effect::Move => {
                self.scroll_scope_picker_selection(ScrollStrategy::Nearest);
                cx.notify();
            }
            Effect::Close => self.close_popup(window, cx),
            Effect::None => {
                return matches!(key, "up" | "down" | "pageup" | "pagedown" | "enter" | "tab");
            }
        }
        true
    }

    fn accept_scope_picker_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.scope_picker() else {
            return;
        };
        let Some(row) = picker.rows.get(index).filter(|row| row.enabled) else {
            return;
        };
        if let PickerChoice::Scope(scope) = &row.choice
            && self.scope_membership(scope).is_err()
        {
            return;
        }
        self.scope_picked(picker.site, row.choice.clone(), window, cx);
    }

    fn scope_picked(
        &mut self,
        site: Site,
        choice: PickerChoice<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = match (self.scope_picker(), &choice) {
            (Some(picker), PickerChoice::EditScopes) => Some(picker.selected.clone()),
            _ => None,
        };
        self.close_popup(window, cx);
        match choice {
            PickerChoice::EditScopes => {
                self.open_settings_dialog(Page::Scopes, window, cx);
                if let Some(PickerChoice::Scope(ScopeRef::User(name))) = selected
                    && let Some(settings) = self.scope_settings()
                    && let Some(index) = settings
                        .drafts
                        .iter()
                        .position(|draft| draft.name() == name)
                {
                    self.select_scope_settings_row(BuiltIn::ALL.len() + index, window, cx);
                }
            }
            PickerChoice::Scope(scope) => match site {
                Site::Todo => self.set_todo_scope(scope, cx),
                Site::Find => self.set_find_scope(Some(scope), window, cx),
                Site::Usages => self.set_find_usage_scope(Scope::Named(scope), cx),
                Site::Problems => self.set_problems_scope(scope, cx),
            },
            PickerChoice::Extra(()) => match site {
                Site::Find => self.set_find_scope(None, window, cx),
                Site::Usages => self.set_find_usage_scope(Scope::AllPlaces, cx),
                Site::Todo | Site::Problems => {}
            },
        }
    }

    pub(crate) fn render_scope_picker(
        &self,
        picker: &Picker,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let popup = self.popup.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        let size = window.viewport_size();
        let margin = s.space.step_2.min(f32::from(size.width) / 2.);
        let width = length(s.metric.menu_max_width).min(size.width - length(2. * margin));
        let [left, _] = place(
            Rect {
                x: picker.anchor.left().into(),
                width: picker.anchor.size.width.into(),
                ..Rect::default()
            },
            [width.into(), 0.],
            [size.width.into(), size.height.into()],
            margin,
            None,
            true,
        );
        let row_height = length(s.metric.tree_row_height);
        let input_height = length(s.metric.picker_input_height);
        let ring = a.theme.shadow.popover.ring;
        let chrome = input_height + length(2. * ring.width);
        let count = popup.state.filtered.len();
        let rows = count.clamp(1, s.metric.picker_max_rows as usize);
        let list_height = row_height * rows as f32;
        let below = size.height - picker.anchor.bottom();
        let above = picker.anchor.top();
        let (top, list_height) = if below < chrome + list_height && above > below {
            let list_height = list_height.min((above - chrome).max(Pixels::ZERO));
            (
                (above - chrome - list_height).max(Pixels::ZERO),
                list_height,
            )
        } else {
            (
                picker.anchor.bottom(),
                list_height.min((below - chrome).max(Pixels::ZERO)),
            )
        };

        #[cfg(test)]
        picker.rows_built.set(0);
        let panel = div()
            .id("scope-picker")
            .debug_selector(|| "scope-picker".into())
            .absolute()
            .left(length(left))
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
                    .debug_selector(|| "scope-picker-filter".into())
                    .relative()
                    .h(input_height)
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
                    .child(self.owned_popup_query("Filter scopes", false, cx)),
            )
            .child(if count == 0 {
                div()
                    .debug_selector(|| "scope-picker-empty".into())
                    .h(list_height)
                    .flex()
                    .items_center()
                    .px(length(s.space.step_2))
                    .text_color(color(c.text_muted))
                    .child(state_text("No matching scopes"))
                    .into_any_element()
            } else {
                uniform_list(
                    "scope-picker-rows",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let picker = this.scope_picker().unwrap();
                        #[cfg(test)]
                        picker.rows_built.set(picker.rows_built.get() + range.len());
                        range
                            .map(|row| this.scope_picker_row(picker, row, cx))
                            .collect()
                    }),
                )
                .track_scroll(&popup.scroll)
                .h(list_height)
                .into_any_element()
            });

        let mut overlay = div().absolute().size_full();
        for button in [MouseButton::Left, MouseButton::Right] {
            overlay = overlay.on_mouse_down(
                button,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_popup(window, cx);
                }),
            );
        }
        overlay.child(panel).into_any_element()
    }

    fn scope_picker_row(
        &self,
        picker: &Picker,
        visible_row: usize,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let state = &self.popup.as_ref().unwrap().state;
        let matched = &state.filtered[visible_row];
        let index = matched.index;
        let row = &picker.rows[index];
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        div()
            .id(("scope-picker-row", index))
            .debug_selector(move || format!("scope-picker-row-{index}"))
            .w_full()
            .h(length(s.metric.tree_row_height))
            .px(length(s.space.step_2))
            .flex()
            .items_center()
            .gap(length(s.space.step_2))
            .when(
                row.section_start && visible_row > 0 && state.query().is_empty(),
                |el| {
                    el.border_t(length(s.border.hairline))
                        .border_color(color(c.border_subtle))
                },
            )
            .when(state.selected == Some(visible_row), |el| {
                el.bg(color(c.fill_selected))
            })
            .when(row.enabled, |el| {
                el.cursor_pointer()
                    .hover(|el| el.bg(color(c.fill_hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.accept_scope_picker_row(index, window, cx);
                    }))
            })
            .when(!row.enabled, |el| el.text_color(color(c.text_muted)))
            .child(
                div()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .truncate()
                    .child(highlight(
                        &row.label,
                        &matched.matched.positions,
                        row.enabled,
                        a,
                    )),
            )
            .when_some(row.reason, |el, reason| {
                el.child(
                    div()
                        .debug_selector(move || format!("scope-picker-reason-{index}"))
                        .text_color(color(c.text_muted))
                        .child(state_text(reason)),
                )
            })
            .when(row.checked, |el| {
                el.child(
                    div()
                        .debug_selector(move || format!("scope-picker-check-{index}"))
                        .text_color(color(c.accent_fg))
                        .child(state_text("✓")),
                )
            })
    }
}

fn picker_items(rows: &[PickerRow<()>]) -> Vec<Item> {
    rows.iter()
        .map(|row| Item {
            text: row.label.clone(),
            enabled: row.enabled,
        })
        .collect()
}
