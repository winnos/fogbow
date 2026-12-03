//! File Watchers Settings uses the same text input path as the other Settings pages.
use gpui::{prelude::*, *};

use crate::{
    commit_panel::{Check, checkbox},
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    settings_dialog::{page_heading, settings_button},
    state::{
        measurement::Target,
        settings_watchers::{Draft, Field, Focus, WatcherSettings},
    },
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Default)]
pub(crate) struct WatcherSettingsScroll {
    list: UniformListScrollHandle,
    form: ScrollHandle,
    pub(crate) sidebar: ScrollHandle,
}

impl Foundation {
    pub(crate) fn load_watcher_settings(&mut self) {
        let dialog = self.settings_dialog.as_mut().unwrap();
        if dialog.watchers.is_none() {
            dialog.watchers = self.project_root.clone().map(WatcherSettings::load);
            self.watcher_settings_scroll = WatcherSettingsScroll::default();
            self.watcher_settings_scroll.sidebar.scroll_to_bottom();
        }
    }

    fn watcher_settings(&self) -> Option<&WatcherSettings> {
        self.settings_dialog.as_ref()?.watchers.as_ref()
    }

    fn watcher_settings_mut(&mut self) -> Option<&mut WatcherSettings> {
        self.settings_dialog.as_mut()?.watchers.as_mut()
    }

    pub(crate) fn settings_watchers_list_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(settings) = self.watcher_settings() else {
            return false;
        };
        if settings.focus != Focus::List
            || self.text_target().is_some()
            || self.input_composition().is_some()
            || key.modifiers.modified()
        {
            return false;
        }
        let row = settings.selected;
        match key.key.as_str() {
            "up" | "down" if !settings.drafts.is_empty() => {
                let next = row.map_or(0, |row| {
                    if key.key == "up" {
                        row.saturating_sub(1)
                    } else {
                        (row + 1).min(settings.drafts.len() - 1)
                    }
                });
                self.select_watcher_settings_row(next, false, window, cx);
                self.scroll_watcher_settings_row();
            }
            "space" if row.is_some() => {
                self.select_watcher_settings_row(row.unwrap(), true, window, cx)
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn tab_watcher_settings(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.server_trust() != Some(true) {
            return;
        }
        let Some(settings) = self.watcher_settings_mut() else {
            return;
        };
        if !settings.selected().is_some_and(|draft| !draft.read_only) {
            return;
        }
        let next = match settings.focus {
            Focus::Field(field) if backwards => (field as usize).checked_sub(1),
            Focus::Field(field) => Some(field as usize + 1),
            _ if backwards => Some(Field::ALL.len() - 1),
            _ => Some(0),
        }
        .and_then(|index| Field::ALL.get(index).copied());
        settings.focus = next.map_or(Focus::List, Focus::Field);
        if let Some(field) = next {
            self.watcher_settings_scroll
                .form
                .scroll_to_item(field as usize);
        }
        self.watcher_settings_focus_changed(window, cx);
    }

    pub(crate) fn apply_watcher_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.server_trust() != Some(true) {
            return;
        }
        self.commit_composition();
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        let (Some(trust), Some(settings)) = (&self.folder_trust, self.watcher_settings()) else {
            return;
        };
        let Ok(loaded) = &settings.loaded else { return };
        let Some(entries) = settings
            .validate()
            .0
            .filter(|entries| settings.changed(entries))
        else {
            return;
        };
        let saved = tempest_watchers::save_rules(&settings.root, trust.store(), loaded, &entries);
        let settings = self.watcher_settings_mut().unwrap();
        match saved {
            Ok(saved) => settings.accept(saved),
            Err(error) => settings.write_error = Some(error.to_string()),
        }
    }

    fn watcher_settings_focus_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.watcher_settings_mut().unwrap().text_scroll.set(0.0);
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn scroll_watcher_settings_row(&self) {
        if let Some(row) = self
            .watcher_settings()
            .and_then(|settings| settings.selected)
        {
            self.watcher_settings_scroll
                .list
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    fn select_watcher_settings_row(
        &mut self,
        row: usize,
        toggle: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_composition();
        let trusted = self.server_trust() == Some(true);
        if let Some(settings) = self.watcher_settings_mut() {
            let changed = settings.selected != Some(row);
            settings.select(row);
            if toggle
                && trusted
                && let Some(draft) = settings
                    .drafts
                    .get_mut(row)
                    .filter(|draft| !draft.read_only)
            {
                draft.rule.enabled = !draft.rule.enabled;
            }
            if changed {
                self.watcher_settings_scroll.form.scroll_to_top_of_item(0);
            }
        }
        self.watcher_settings_focus_changed(window, cx);
    }

    fn edit_watcher_list(
        &mut self,
        edit: fn(&mut WatcherSettings),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.server_trust() != Some(true) {
            return;
        }
        self.commit_composition();
        if let Some(settings) = self
            .watcher_settings_mut()
            .filter(|settings| settings.loaded.is_ok())
        {
            edit(settings);
            self.scroll_watcher_settings_row();
            self.watcher_settings_focus_changed(window, cx);
        }
    }

    pub(crate) fn settings_watchers_page(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let page = div()
            .id("settings-file-watchers-page")
            .debug_selector(|| "settings-file-watchers-page".into())
            .size_full()
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .child(page_heading("File Watchers", a));
        let Some(settings) = self.watcher_settings() else {
            return page
                .child(detail("Open a folder to configure File Watchers", a))
                .into_any_element();
        };
        let trusted = self.server_trust() == Some(true);
        let page = page.when(!trusted, |page| {
            page.child(detail("Trust this folder to run File Watchers", a))
        });
        if let Err(error) = &settings.loaded {
            return page.child(error_message(error, a)).into_any_element();
        }

        let selected = settings.selected();
        let editable = trusted && selected.is_some_and(|draft| !draft.read_only);
        let (rules, errors) = settings.validate();
        let can_apply = trusted && rules.as_ref().is_some_and(|rules| settings.changed(rules));
        page.child(
            div()
                .flex()
                .flex_wrap()
                .gap(length(s.space.step_1))
                .child(settings_button(
                    "watcher-add",
                    "Add",
                    trusted,
                    a,
                    cx,
                    |this, window, cx| {
                        this.edit_watcher_list(WatcherSettings::add, window, cx);
                    },
                ))
                .child(settings_button(
                    "watcher-remove",
                    "Remove",
                    editable,
                    a,
                    cx,
                    |this, window, cx| {
                        this.edit_watcher_list(WatcherSettings::remove, window, cx);
                    },
                ))
                .child(settings_button(
                    "watcher-duplicate",
                    "Duplicate",
                    editable && errors.iter().all(Option::is_none),
                    a,
                    cx,
                    |this, window, cx| {
                        this.edit_watcher_list(WatcherSettings::duplicate, window, cx);
                    },
                ))
                .child(div().flex_1())
                .child(settings_button(
                    "watcher-apply",
                    "Apply",
                    can_apply,
                    a,
                    cx,
                    Self::apply_watcher_settings,
                )),
        )
        .when_some(settings.write_error.as_deref(), |page, error| {
            page.child(error_message(error, a))
        })
        .child(
            div()
                .flex_1()
                .min_h(length(s.space.step_0))
                .flex()
                .gap(length(s.space.step_3))
                .child(
                    div()
                        .w(length(s.metric.settings_postfix_key_width + s.space.step_5))
                        .flex_shrink_0()
                        .rounded(length(s.radius.sm))
                        .border(length(s.border.hairline))
                        .border_color(color(if settings.focus == Focus::List {
                            c.focus_ring
                        } else {
                            c.border_subtle
                        }))
                        .when(settings.drafts.is_empty(), |list| {
                            list.p(length(s.space.step_2))
                                .child(detail("No file watchers", a))
                        })
                        .when(!settings.drafts.is_empty(), |list| {
                            list.child(
                                uniform_list(
                                    "watcher-rules",
                                    settings.drafts.len(),
                                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                        range
                                            .map(|row| this.watcher_settings_row(row, cx))
                                            .collect()
                                    }),
                                )
                                .size_full()
                                .track_scroll(&self.watcher_settings_scroll.list),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(length(s.space.step_0))
                        .min_h(length(s.space.step_0))
                        .when_some(selected, |editor, draft| {
                            editor
                                .child(self.watcher_settings_form(draft, editable, &errors, a, cx))
                        }),
                ),
        )
        .into_any_element()
    }

    fn watcher_settings_row(&self, row: usize, cx: &Context<Self>) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let settings = self.watcher_settings().unwrap();
        let draft = &settings.drafts[row];
        let checked = if draft.rule.enabled {
            Check::On
        } else {
            Check::Off
        };
        let editable = self.server_trust() == Some(true) && !draft.read_only;
        div()
            .id(("watcher-rule", row))
            .debug_selector(move || format!("watcher-rule-{row}"))
            .w_full()
            .h(length(s.metric.tree_row_height))
            .px(length(s.space.step_2))
            .flex()
            .items_center()
            .gap(length(s.space.step_2))
            .cursor_pointer()
            .when(settings.selected == Some(row), |el| {
                el.bg(color(c.fill_selected))
            })
            .when(settings.selected != Some(row), |el| {
                el.hover(|el| el.bg(color(c.fill_hover)))
            })
            .child(
                div()
                    .id(("watcher-rule-enable", row))
                    .debug_selector(move || format!("watcher-rule-enable-{row}"))
                    .child(checkbox("watcher-enabled", checked, editable, a))
                    .when(editable, |el| {
                        el.on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.select_watcher_settings_row(row, true, window, cx);
                        }))
                    }),
            )
            .child(
                div()
                    .min_w(length(s.space.step_0))
                    .text_ellipsis()
                    .child(draft.name()),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_watcher_settings_row(row, false, window, cx);
            }))
    }

    fn watcher_settings_form(
        &self,
        draft: &Draft,
        editable: bool,
        errors: &[Option<String>; Field::ALL.len()],
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let settings = self.watcher_settings().unwrap();
        let s = &a.scales;
        div()
            .id("watcher-editor")
            .debug_selector(|| "watcher-editor".into())
            .size_full()
            .pr(length(s.space.step_1))
            .flex()
            .flex_col()
            .gap(length(s.space.step_1))
            .overflow_y_scroll()
            .track_scroll(&self.watcher_settings_scroll.form)
            .children(Field::ALL.into_iter().map(|field| {
                self.watcher_settings_field(field, draft, editable, errors[field as usize].as_deref(), a, cx)
            }))
            .when(draft.read_only, |form| form.child(detail("Edit this rule in .tempest/watchers.json", a)))
            .when(draft.output_matches_input(&settings.root), |form| {
                form.child(div().text_color(color(a.theme.color.diag_warning))
                    .child("An output path matches the file globs and can trigger this watcher again."))
            })
            .child(
                div().id("watcher-save-trigger")
                    .flex().items_center().gap(length(s.space.step_1))
                    .child(checkbox("watcher-on-save", Check::On, false, a))
                    .child("Run on save and on external changes"),
            )
            .child(
                div().id("watcher-auto-save")
                    .debug_selector(|| "watcher-auto-save".into())
                    .flex().items_center().gap(length(s.space.step_1))
                    .child(checkbox("watcher-auto-save-checkbox", if draft.rule.auto_save { Check::On } else { Check::Off }, editable, a))
                    .child("Auto-save edited files to trigger")
                    .when(editable, |el| el.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                        this.commit_composition();
                        let settings = this.watcher_settings_mut().unwrap();
                        let selected = settings.selected.unwrap();
                        settings.drafts[selected].rule.auto_save = !settings.drafts[selected].rule.auto_save;
                        cx.notify();
                    }))),
            )
            .child(detail("Separate globs and output paths with semicolons. Quote arguments with spaces.", a))
            .child(detail("Macros: $FilePath$, $FileDir$, $FileName$, $FileNameWithoutExtension$, $ProjectRoot$", a))
    }

    fn watcher_settings_field(
        &self,
        field: Field,
        draft: &Draft,
        editable: bool,
        error: Option<&str>,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let (label, id) = field.label();
        let s = &a.scales;
        let c = &a.theme.color;
        let active = editable && self.watcher_settings().unwrap().focus == Focus::Field(field);
        let input = &draft.form.as_ref().unwrap()[field as usize];
        let owner = cx.entity();
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_2))
                    .child(
                        div()
                            .w(length(s.metric.settings_postfix_key_width))
                            .flex_shrink_0()
                            .child(label),
                    )
                    .child(
                        div()
                            .id(id)
                            .debug_selector(move || id.into())
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .h(length(s.metric.button_height))
                            .rounded(length(s.radius.sm))
                            .border(length(s.border.hairline))
                            .border_color(color(if error.is_some() {
                                c.diag_error
                            } else if active {
                                c.focus_ring
                            } else {
                                c.border_subtle
                            }))
                            .bg(color(if editable {
                                c.surface_editor
                            } else {
                                c.surface_overlay
                            }))
                            .when(editable, |el| {
                                el.cursor(CursorStyle::IBeam).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                        let index = if active {
                                            this.character_index_for_point(
                                                event.position,
                                                window,
                                                cx,
                                            )
                                        } else {
                                            None
                                        };
                                        this.commit_composition();
                                        this.watcher_settings_mut().unwrap().focus =
                                            Focus::Field(field);
                                        if let Some(index) = index
                                            && let Some(input) = this.text_target_mut()
                                        {
                                            let byte = input.buffer.utf16_offset_to_byte(index);
                                            input.select_pointer(
                                                byte,
                                                event.modifiers.shift,
                                                event.click_count,
                                            );
                                        }
                                        this.watcher_settings_focus_changed(window, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                            })
                            .when(!active, |el| {
                                el.px(length(s.space.step_2))
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .min_w(length(s.space.step_0))
                                            .text_ellipsis()
                                            .child(input.text()),
                                    )
                            })
                            .when(active, |el| {
                                el.child(
                                    canvas(
                                        |_, _, _| (),
                                        move |bounds, _, window, cx| {
                                            let (focus, bounds) = owner.update(cx, |view, cx| {
                                                let settings = view.watcher_settings().unwrap();
                                                let input = settings.input().unwrap();
                                                let bounds = paint_query(
                                                    view,
                                                    QueryPaint {
                                                        input,
                                                        placeholder: "",
                                                        scroll: &settings.text_scroll,
                                                        target: Target::LineInput {
                                                            session: view.popup_generation,
                                                            revision: input.revision,
                                                            generation: view
                                                                .input
                                                                .composition_generation,
                                                        },
                                                    },
                                                    bounds,
                                                    window,
                                                    cx,
                                                );
                                                view.input.line_bounds = Some(bounds);
                                                (view.focus_handle.clone(), bounds)
                                            });
                                            window.handle_input(
                                                &focus,
                                                ElementInputHandler::new(bounds, owner),
                                                cx,
                                            );
                                        },
                                    )
                                    .size_full(),
                                )
                            }),
                    ),
            )
            .when_some(error, |el, error| {
                el.child(
                    div()
                        .pl(length(s.metric.settings_postfix_key_width + s.space.step_2))
                        .child(error_message(error, a)),
                )
            })
    }
}

fn error_message(message: &str, a: &ThemeAdapter) -> Stateful<Div> {
    div()
        .id("watcher-settings-error")
        .debug_selector(|| "watcher-settings-error".into())
        .text_color(color(a.theme.color.diag_error))
        .child(message.to_owned())
}

fn detail(message: &'static str, a: &ThemeAdapter) -> Div {
    div()
        .text_color(color(a.theme.color.text_muted))
        .child(message)
}
