use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        focus::FocusRegion,
        settings_dialog::{Page, SettingsDialog},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};
use gpui::{prelude::*, *};
use tempest_lsp::lifecycle::State;

impl Foundation {
    pub(crate) fn register_settings_dialog(
        &self,
        element: Stateful<Div>,
        context: &ActionContext,
        cx: &Context<Self>,
        open_settings: fn(&mut Self, &mut Context<Self>),
    ) -> Stateful<Div> {
        element
            .when(
                ActionId::TypeScriptServerSettings
                    .spec()
                    .enabled(context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::TypeScriptServerSettings, window, cx| {
                            this.open_settings_dialog(Page::TypeScriptServer, window, cx);
                        },
                    ))
                },
            )
            .when(self.settings_dialog.is_some(), |el| {
                el.on_action(cx.listener(move |this, _: &actions::Settings, window, cx| {
                    this.close_settings_dialog(window, cx);
                    open_settings(this, cx);
                }))
                .on_action(cx.listener(|this, _: &actions::Quit, _, cx| {
                    this.quit_when_refactor_idle(cx);
                }))
                .capture_key_down(cx.listener(|this, event, window, cx| {
                    if this.settings_dialog_key(event, window, cx) {
                        cx.stop_propagation();
                    }
                }))
            })
    }

    pub fn open_settings_dialog(
        &mut self,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.action_context().dialog_open
            || self.pending_project.is_some()
            || self.project_switch_waiting
            || self.project_prompt_open
        {
            return;
        }
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.cancel_tree_edit(cx);
        self.commit_composition();
        if self.line_input.is_some() {
            self.close_line_input(cx);
        }
        self.clear_menu(cx);
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        self.settings_dialog = Some(SettingsDialog::open(page, self.focus.owner()));
        self.focus_region(FocusRegion::Query, window, cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn close_settings_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.settings_dialog.take() {
            self.focus_region(dialog.previous_focus, window, cx);
            window.notify_text_input_changed(&self.focus_handle);
        }
    }

    pub(crate) fn sync_settings_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.quit_started || self.project_switch_waiting {
            self.close_settings_dialog(window, cx);
        }
    }

    pub(crate) fn settings_dialog_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.settings_dialog.is_none() || self.dialog.is_some() {
            return false;
        }
        if event.keystroke.key == "escape" {
            self.close_settings_dialog(window, cx);
        }
        true
    }

    pub(crate) fn render_settings_dialog(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.settings_dialog.as_ref()?;
        let s = &a.scales;
        let c = &a.theme.color;
        let page = match dialog.page {
            Page::TypeScriptServer => self.typescript_server_page(a, cx),
            Page::CodeStyle => self.code_style_page(a),
        };
        Some(
            div()
                .absolute()
                .inset(length(s.space.step_0))
                .size_full()
                .occlude()
                .bg(color(c.surface_scrim))
                .flex()
                .items_center()
                .justify_center()
                .p(length(s.space.step_4))
                .child(
                    div()
                        .id("settings-dialog")
                        .debug_selector(|| "settings-dialog".into())
                        .w(length(s.metric.settings_dialog_width))
                        .h(length(s.metric.settings_dialog_height))
                        .max_w_full()
                        .max_h_full()
                        .p(length(s.space.step_5))
                        .rounded(length(s.radius.lg))
                        .bg(color(c.surface_overlay))
                        .shadow(shadow(a.theme.shadow.dialog))
                        .border(length(a.theme.shadow.dialog.ring.width))
                        .border_color(color(a.theme.shadow.dialog.ring.color))
                        .flex()
                        .flex_col()
                        .gap(length(s.space.step_4))
                        .child(page_heading("Settings", a))
                        .child(
                            div()
                                .flex_1()
                                .min_h(length(s.space.step_0))
                                .flex()
                                .gap(length(s.space.step_4))
                                .child(
                                    div()
                                        .id("settings-page-list")
                                        .w(length(s.metric.settings_dialog_page_list_width))
                                        .flex_shrink_0()
                                        .p(length(s.space.step_1))
                                        .bg(color(c.surface_editor))
                                        .rounded(length(s.radius.sm))
                                        .border(length(s.border.hairline))
                                        .border_color(color(c.border_subtle))
                                        .overflow_y_scroll()
                                        .child(settings_group(dialog, Page::CodeStyle, a, cx))
                                        .child(settings_group(
                                            dialog,
                                            Page::TypeScriptServer,
                                            a,
                                            cx,
                                        )),
                                )
                                .child(
                                    div()
                                        .id("settings-page-content")
                                        .flex_1()
                                        .min_w(length(s.space.step_0))
                                        .overflow_y_scroll()
                                        .child(page),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(length(s.space.step_2))
                                .child(settings_button(
                                    "settings-open-json",
                                    "Open settings.json",
                                    self.config_directory.is_some(),
                                    a,
                                    cx,
                                    |_, window, cx| {
                                        window.dispatch_action(Box::new(actions::Settings), cx);
                                    },
                                ))
                                .child(settings_button(
                                    "settings-close",
                                    "Close",
                                    true,
                                    a,
                                    cx,
                                    Self::close_settings_dialog,
                                )),
                        ),
                )
                .into_any_element(),
        )
    }

    fn typescript_server_page(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let running_limit = self
            .server_memory
            .running_limit_mb
            .filter(|_| matches!(self.lsp_status.state, Some(State::Ready { .. })));
        let restart_pending =
            running_limit.is_some_and(|limit| limit != self.session_environment().memory_mb);
        let limit_text = match running_limit {
            Some(0) => "Automatic".into(),
            Some(limit) => format!("{limit} MB"),
            None => "Server is not running".into(),
        };
        div()
            .debug_selector(|| "settings-typescript-page".into())
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .child(page_heading("TypeScript Server", a))
            .when_some(self.visible_server_memory(), |el, reading| {
                el.child(
                    div()
                        .debug_selector(|| "settings-typescript-readout".into())
                        .text_color(color(if reading.warning {
                            c.status_memory_warning
                        } else {
                            c.text_secondary
                        }))
                        .child(format!("Memory in use · {}", reading.text)),
                )
            })
            .child(
                div()
                    .debug_selector(|| "settings-typescript-running-limit".into())
                    .text_color(color(c.text_secondary))
                    .child(format!("Running limit · {limit_text}")),
            )
            .when(restart_pending, |el| {
                el.child(
                    div()
                        .debug_selector(|| "settings-typescript-restart-note".into())
                        .text_color(color(c.text_secondary))
                        .child("Memory limit changed · restart to apply"),
                )
            })
            .child(div().flex().child(settings_button(
                "settings-typescript-restart",
                "Restart TypeScript Server",
                self.action_context().server_restartable,
                a,
                cx,
                |this, window, cx| {
                    this.close_settings_dialog(window, cx);
                    this.restart_language_server(cx);
                },
            )))
            .into_any_element()
    }

    pub(crate) fn code_style_page(&self, a: &ThemeAdapter) -> AnyElement {
        div()
            .debug_selector(|| "settings-code-style-page".into())
            .flex()
            .flex_col()
            .gap(length(a.scales.space.step_2))
            .child(page_heading("Code Style", a))
            .child(
                div()
                    .text_color(color(a.theme.color.text_secondary))
                    .child("No values yet"),
            )
            .into_any_element()
    }
}

fn page_heading(title: &'static str, a: &ThemeAdapter) -> Div {
    div()
        .flex_shrink_0()
        .text_size(length(a.scales.typography.ui_lg.size))
        .font_weight(weight(&a.scales.typography.ui_md_strong))
        .child(title)
}

fn settings_group(
    dialog: &SettingsDialog,
    page: Page,
    a: &ThemeAdapter,
    cx: &Context<Foundation>,
) -> Div {
    let (group, group_id, title, page_id) = match page {
        Page::CodeStyle => (
            "Editor",
            "settings-editor-group",
            "Code Style",
            "settings-code-style",
        ),
        Page::TypeScriptServer => (
            "Languages",
            "settings-languages-group",
            "TypeScript Server",
            "settings-typescript-server",
        ),
    };
    let s = &a.scales;
    let c = &a.theme.color;
    let expanded = dialog.group_expanded(page);
    div()
        .child(
            div()
                .id(group_id)
                .debug_selector(move || group_id.into())
                .h(length(s.metric.tree_row_height))
                .flex()
                .items_center()
                .gap(length(s.space.step_1))
                .px(length(s.space.step_1_5))
                .rounded(length(s.radius.sm))
                .hover(|el| el.bg(color(c.fill_hover)))
                .text_color(color(c.text_secondary))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(dialog) = &mut this.settings_dialog {
                        dialog.toggle_group(page);
                        cx.notify();
                    }
                }))
                .child(
                    svg()
                        .path(if expanded {
                            "icons/chevron-down.svg"
                        } else {
                            "icons/chevron-right.svg"
                        })
                        .size(length(s.metric.icon_sm))
                        .flex_shrink_0()
                        .text_color(color(c.text_muted)),
                )
                .child(group),
        )
        .when(expanded, |el| {
            el.child(
                div()
                    .id(page_id)
                    .debug_selector(move || page_id.into())
                    .w_full()
                    .h(length(s.metric.tree_row_height))
                    .flex()
                    .items_center()
                    .pl(length(s.space.step_1_5 + s.metric.tree_indent))
                    .rounded(length(s.radius.sm))
                    .when(dialog.page == page, |el| el.bg(color(c.fill_selected)))
                    .when(dialog.page != page, |el| {
                        el.hover(|style| style.bg(color(c.fill_hover)))
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(dialog) = &mut this.settings_dialog {
                            dialog.page = page;
                            cx.notify();
                        }
                    }))
                    .child(title),
            )
        })
}

fn settings_button(
    id: &'static str,
    title: &'static str,
    enabled: bool,
    a: &ThemeAdapter,
    cx: &Context<Foundation>,
    run: impl Fn(&mut Foundation, &mut Window, &mut Context<Foundation>) + 'static,
) -> Stateful<Div> {
    let s = &a.scales;
    let c = &a.theme.color;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .h(length(s.metric.button_height))
        .min_w(length(s.metric.button_min_width))
        .px(length(s.space.step_3))
        .flex()
        .items_center()
        .justify_center()
        .rounded(length(s.radius.md))
        .border(length(s.border.hairline))
        .border_color(color(c.border_default))
        .text_color(color(if enabled {
            c.text_primary
        } else {
            c.text_disabled
        }))
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(|style| style.bg(color(c.fill_hover)))
                .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))
        })
        .child(title)
}
