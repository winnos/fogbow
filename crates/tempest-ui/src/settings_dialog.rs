use crate::{
    actions,
    commit_panel::{Check, checkbox},
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    state::{
        actions::{ActionContext, ActionId},
        code_style::{Formatter, Row, rows},
        focus::FocusRegion,
        measurement::Target,
        settings::{TodoPattern, compile_todo_patterns},
        settings_dialog::{Group, Page, SettingsDialog, Sizing, size as dialog_size},
        settings_write::edit_todo_patterns,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};
use gpui::{prelude::*, *};
use tempest_lsp::lifecycle::State;

const SIDEBAR: &[(Group, &[Page])] = &[
    (Group::Editor, &[Page::CodeStyle]),
    (
        Group::Languages,
        &[
            Page::TypeScriptServer,
            Page::WebLanguages,
            Page::Python,
            Page::Rust,
        ],
    ),
    (Group::VersionControl, &[Page::VersionControl]),
    (Group::Completion, &[Page::PostfixTemplates]),
    (Group::Debugger, &[Page::Debugger]),
    (Group::Todo, &[Page::Todo]),
    (Group::CodeVision, &[Page::CodeVision]),
    (Group::Scopes, &[Page::Scopes]),
    (Group::Frameworks, &[Page::Frameworks]),
    (Group::Tools, &[Page::FileWatchers, Page::Agents]),
];

#[cfg(test)]
mod tests {
    use super::{Group, Page, SIDEBAR};

    #[test]
    fn python_follows_web_languages_in_the_only_languages_group() {
        let mut groups = SIDEBAR.iter().filter(|(group, pages)| {
            matches!(group, Group::Languages) || pages.contains(&Page::Python)
        });
        let (group, pages) = groups.next().unwrap();
        assert!(matches!(group, Group::Languages));
        assert_eq!(
            *pages,
            [
                Page::TypeScriptServer,
                Page::WebLanguages,
                Page::Python,
                Page::Rust
            ]
        );
        assert!(groups.next().is_none());
    }
}

#[derive(IntoElement)]
struct SettingsDialogFrame {
    dialog: Stateful<Div>,
    sizing: Sizing,
    margin: f32,
}

impl RenderOnce for SettingsDialogFrame {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let viewport = window.viewport_size();
        let (width, height) = dialog_size(
            (viewport.width.into(), viewport.height.into()),
            self.sizing,
            self.margin,
        );
        self.dialog.w(length(width)).h(length(height))
    }
}

pub(crate) struct CodeStylePage {
    pub(crate) header: String,
    pub(crate) rows: Vec<Row>,
    pub(crate) unread: bool,
    pub(crate) refreshing: bool,
    pub(crate) deferred: bool,
    formatter: Formatter,
}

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
            .when(
                ActionId::CodeStyleSettings.spec().enabled(context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::CodeStyleSettings, window, cx| {
                            this.open_settings_dialog(Page::CodeStyle, window, cx);
                        }),
                    )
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
            .when(
                ActionId::PostfixTemplateSettings
                    .spec()
                    .enabled(context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::PostfixTemplateSettings, window, cx| {
                            this.open_settings_dialog(Page::PostfixTemplates, window, cx);
                        },
                    ))
                },
            )
            .map(|el| self.register_web_language_actions(el, context, cx))
            .when(
                ActionId::FrameworksSettings.spec().enabled(context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::FrameworksSettings, window, cx| {
                            this.open_settings_dialog(Page::Frameworks, window, cx);
                        },
                    ))
                },
            )
            .when(
                ActionId::FileWatchersSettings.spec().enabled(context, true),
                |el| {
                    el.on_action(cx.listener(
                        |this, _: &actions::FileWatchersSettings, window, cx| {
                            this.open_settings_dialog(Page::FileWatchers, window, cx);
                        },
                    ))
                },
            )
            .when(
                ActionId::PythonSettings.spec().enabled(context, true),
                |el| {
                    el.on_action(
                        cx.listener(|this, _: &actions::PythonSettings, window, cx| {
                            this.open_settings_dialog(Page::Python, window, cx);
                        }),
                    )
                },
            )
            .when(ActionId::RustSettings.spec().enabled(context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::RustSettings, window, cx| {
                    this.open_settings_dialog(Page::Rust, window, cx);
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
        self.settings_dialog = Some(SettingsDialog::open(
            page,
            self.focus.owner(),
            self.settings.typescript_max_memory,
        ));
        if page == Page::FileWatchers {
            self.load_watcher_settings();
        }
        if page == Page::Frameworks {
            self.load_alias_settings();
        }
        if page == Page::Python {
            self.load_python_settings(cx);
        }
        if page == Page::Rust {
            self.load_rust_settings();
        }
        if page == Page::Agents {
            self.load_agent_settings();
        }
        self.load_scope_settings();
        self.focus_region(FocusRegion::Query, window, cx);
        if self.text_target().is_some() {
            self.reset_caret(cx);
        }
        window.notify_text_input_changed(&self.focus_handle);
        self.reveal_settings_page(cx);
    }

    pub(crate) fn reveal_settings_page(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.settings_sidebar_index() {
            self.watcher_settings_scroll.sidebar.scroll_to_item(index);
            self.watcher_settings_scroll
                .sidebar_reveal_pending
                .set(true);
            cx.notify();
        }
    }

    fn settings_sidebar_index(&self) -> Option<usize> {
        let page = self.settings_dialog.as_ref()?.page;
        SIDEBAR.iter().position(|(_, pages)| pages.contains(&page))
    }

    pub(crate) fn settings_sidebar_revealed(&self) -> bool {
        let sidebar = &self.watcher_settings_scroll.sidebar;
        let viewport = sidebar.bounds();
        self.settings_sidebar_index()
            .and_then(|index| sidebar.bounds_for_item(index))
            .is_some_and(|row| {
                let offset = sidebar.offset().y;
                row.top() + offset >= viewport.top() && row.bottom() + offset <= viewport.bottom()
            })
    }

    fn close_settings_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.settings_dialog.take() {
            self.input.line_bounds = None;
            self.focus_region(dialog.previous_focus, window, cx);
            window.notify_text_input_changed(&self.focus_handle);
        }
    }

    pub(crate) fn sync_settings_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.quit_started || self.project_switch_waiting {
            self.close_settings_dialog(window, cx);
        }
        self.load_scope_settings();
        self.sync_scope_preview(cx);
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
        let key = &event.keystroke;
        if self.settings_dialog.as_ref().unwrap().page == Page::PostfixTemplates
            && self.settings_postfix_key(key, cx)
        {
            return true;
        }
        let watchers = self.settings_dialog.as_ref().unwrap().page == Page::FileWatchers;
        if watchers && self.settings_watchers_list_key(key, window, cx) {
            return true;
        }
        let scopes = self.settings_dialog.as_ref().unwrap().page == Page::Scopes;
        if scopes && self.scope_settings_list_key(key, window, cx) {
            return true;
        }
        let input = self.text_target();
        let marked = input.is_some_and(|input| input.composition().is_some());
        let aliases = self.settings_dialog.as_ref().unwrap().page == Page::Frameworks;
        let python = self.settings_dialog.as_ref().unwrap().page == Page::Python;
        let rust = self.settings_dialog.as_ref().unwrap().page == Page::Rust;
        let agents = self.settings_dialog.as_ref().unwrap().page == Page::Agents;
        match key.key.as_str() {
            "enter" | "tab" if marked => self.commit_composition(),
            "escape" if marked => self.clear_composition(),
            "escape" => {
                self.close_settings_dialog(window, cx);
                return true;
            }
            "enter" if self.settings_dialog.as_ref().unwrap().page == Page::Todo => {
                self.add_todo_pattern(window, cx);
                return true;
            }
            "enter" if watchers && input.is_some() => {
                self.apply_watcher_settings(window, cx);
                return true;
            }
            "tab" if watchers => {
                self.tab_watcher_settings(key.modifiers.shift, window, cx);
                return true;
            }
            "enter" if scopes => {
                self.apply_scope_settings(window, cx);
                return true;
            }
            "tab" if scopes => {
                self.tab_scope_settings(key.modifiers.shift, window, cx);
                return true;
            }
            "enter" if aliases && input.is_some() => {
                self.apply_alias_settings(window, cx);
                return true;
            }
            "up" | "down" if aliases && input.is_some() => {
                return self.line_input_key(event, cx);
            }
            "enter" if python && input.is_some() => {
                self.apply_python_conda_path(window, cx);
                return true;
            }
            "tab" if python => return true,
            _ if rust && (input.is_none() || matches!(key.key.as_str(), "enter" | "tab")) => {
                self.rust_settings_key(key, window, cx);
                return true;
            }
            _ if agents && (input.is_none() || matches!(key.key.as_str(), "enter" | "tab")) => {
                self.agent_settings_key(key, window, cx);
                return true;
            }
            "enter" if input.is_some() => {
                self.apply_settings_memory(window, cx);
                return true;
            }
            "up" | "down" => return true,
            _ if input.is_some() => {
                if !self.line_input_key(event, cx) {
                    return key.modifiers.platform || key.modifiers.control;
                }
            }
            _ => return true,
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    fn apply_settings_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.settings_dialog.as_ref().unwrap();
        if dialog.memory.composition().is_some() {
            return;
        }
        let result = dialog.parsed().map_err(str::to_owned).and_then(|mb| {
            self.write_memory_limit(mb, cx)
                .map_err(|(message, detail)| format!("{message}. {detail}"))?;
            Ok(mb)
        });
        let dialog = self.settings_dialog.as_mut().unwrap();
        match result {
            Ok(mb) => {
                dialog.set_automatic(mb == 0);
                if mb == 0 {
                    self.input.line_bounds = None;
                }
            }
            Err(message) => dialog.error = Some(message),
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn render_settings_dialog(
        &self,
        a: &ThemeAdapter,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.settings_dialog.as_ref()?;
        if self
            .watcher_settings_scroll
            .sidebar_reveal_pending
            .replace(false)
        {
            // The next-frame callback runs before drawing. Schedule it from render
            // so the sidebar has already completed a layout at this size when it fires.
            cx.on_next_frame(window, |this, _, cx| {
                let scroll = &this.watcher_settings_scroll;
                if !scroll.sidebar_reveal_pending.get()
                    && let Some(index) = this.settings_sidebar_index()
                {
                    scroll.sidebar.scroll_to_item(index);
                    cx.notify();
                }
            });
        }
        let s = &a.scales;
        let c = &a.theme.color;
        let page = match dialog.page {
            Page::TypeScriptServer => self.typescript_server_page(a, cx),
            Page::CodeStyle => self.code_style_page(a),
            Page::VersionControl => self.version_control_page(a, cx),
            Page::PostfixTemplates => self.settings_postfix_page(a, cx),
            Page::WebLanguages => self.web_settings_page(a, cx),
            Page::Debugger => self.debugger_page(a, cx),
            Page::Todo => self.todo_settings_page(a, cx),
            Page::CodeVision => self.code_vision_settings_page(a, cx),
            Page::Scopes => self.settings_scopes_page(a, cx),
            Page::Frameworks => self.frameworks_settings_page(a, cx),
            Page::FileWatchers => self.settings_watchers_page(a, cx),
            Page::Python => self.python_settings_page(a, cx),
            Page::Rust => self.rust_settings_page(a, cx),
            Page::Agents => self.agent_settings_page(a, cx),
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
                .child(SettingsDialogFrame {
                    sizing: Sizing {
                        min_width: s.metric.settings_dialog_width,
                        max_width: s.metric.settings_dialog_max_width,
                        width_ratio: s.metric.settings_dialog_width_ratio,
                        min_height: s.metric.settings_dialog_height,
                        max_height: s.metric.settings_dialog_max_height,
                        height_ratio: s.metric.settings_dialog_height_ratio,
                    },
                    margin: s.space.step_4,
                    dialog: div()
                        .id("settings-dialog")
                        .debug_selector(|| "settings-dialog".into())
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
                                        .debug_selector(|| "settings-page-list".into())
                                        .w(length(s.metric.settings_dialog_page_list_width))
                                        .flex_shrink_0()
                                        .p(length(s.space.step_1))
                                        .bg(color(c.surface_editor))
                                        .rounded(length(s.radius.sm))
                                        .border(length(s.border.hairline))
                                        .border_color(color(c.border_subtle))
                                        .overflow_y_scroll()
                                        .track_scroll(&self.watcher_settings_scroll.sidebar)
                                        .children(SIDEBAR.iter().map(|&(group, pages)| {
                                            settings_group(dialog, group, pages, a, cx)
                                        })),
                                )
                                .child(
                                    div()
                                        .id("settings-page-content")
                                        .debug_selector(|| "settings-page-content".into())
                                        .flex_1()
                                        .min_w(length(s.space.step_0))
                                        .overflow_y_scroll()
                                        .when(dialog.page == Page::WebLanguages, |content| {
                                            content.track_scroll(&self.web_lsp.settings_scroll)
                                        })
                                        .when(dialog.page == Page::Frameworks, |content| {
                                            content.track_scroll(&self.alias_settings_scroll)
                                        })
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
                })
                .into_any_element(),
        )
    }

    fn version_control_page(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let checked = self.settings.git_annotate_inline_author;
        let error = self
            .settings_dialog
            .as_ref()
            .unwrap()
            .inline_author_error
            .clone();
        div()
            .debug_selector(|| "settings-version-control-page".into())
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .child(page_heading("Version Control", a))
            .child(
                div()
                    .id("settings-inline-author")
                    .debug_selector(|| "settings-inline-author".into())
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1))
                    .cursor_pointer()
                    .child(checkbox(
                        "settings-inline-author-checkbox",
                        if checked { Check::On } else { Check::Off },
                        true,
                        a,
                    ))
                    .child("Show inline author hint")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let enabled = !this.settings.git_annotate_inline_author;
                        let error = this
                            .write_setting(
                                |source| {
                                    crate::state::settings_write::edit_inline_author(
                                        source, enabled,
                                    )
                                },
                                crate::typescript::SettingWrite::InlineAuthor,
                                cx,
                            )
                            .err()
                            .map(|(title, detail)| format!("{title}. {detail}"));
                        this.settings_dialog.as_mut().unwrap().inline_author_error = error;
                        cx.notify();
                    })),
            )
            .when_some(error, |page, message| {
                page.child(div().text_color(color(c.diag_error)).child(message))
            })
            .into_any_element()
    }

    fn debugger_page(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let checked = self.settings.debugger_inline_values;
        let error = self
            .settings_dialog
            .as_ref()
            .unwrap()
            .inline_values_error
            .clone();
        div()
            .debug_selector(|| "settings-debugger-page".into())
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .child(page_heading("Debugger", a))
            .child(
                div()
                    .id("settings-inline-values")
                    .debug_selector(|| "settings-inline-values".into())
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1))
                    .cursor_pointer()
                    .child(
                        checkbox(
                            "settings-inline-values-checkbox",
                            if checked { Check::On } else { Check::Off },
                            true,
                            a,
                        )
                        .debug_selector(|| "settings-inline-values-checkbox".into()),
                    )
                    .child("Show inline values")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let enabled = !this.settings.debugger_inline_values;
                        let error = this
                            .write_setting(
                                |source| {
                                    crate::state::settings_write::edit_inline_values(
                                        source, enabled,
                                    )
                                },
                                crate::typescript::SettingWrite::InlineValues,
                                cx,
                            )
                            .err()
                            .map(|(title, detail)| format!("{title}. {detail}"));
                        this.settings_dialog.as_mut().unwrap().inline_values_error = error;
                        cx.notify();
                    })),
            )
            .when_some(error, |page, message| {
                page.child(div().text_color(color(c.diag_error)).child(message))
            })
            .into_any_element()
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
            .child(self.settings_memory_controls(a, cx))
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

    fn settings_memory_controls(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let dialog = self.settings_dialog.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        div()
            .flex()
            .flex_col()
            .gap(length(s.space.step_1))
            .child(
                div()
                    .text_color(color(c.text_secondary))
                    .child("Memory limit (MB)"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_2))
                    .child(self.settings_memory_field(a, cx))
                    .child(
                        div()
                            .id("settings-memory-automatic")
                            .debug_selector(|| "settings-memory-automatic".into())
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(length(s.space.step_1))
                            .cursor_pointer()
                            .child(checkbox(
                                "settings-memory-checkbox",
                                if dialog.auto { Check::On } else { Check::Off },
                                true,
                                a,
                            ))
                            .child("Automatic")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let dialog = this.settings_dialog.as_mut().unwrap();
                                dialog.set_automatic(!dialog.auto);
                                this.input.line_bounds = None;
                                this.reset_caret(cx);
                                window.notify_text_input_changed(&this.focus_handle);
                            })),
                    )
                    .child(settings_button(
                        "settings-memory-apply",
                        "Apply",
                        dialog.memory.composition().is_none(),
                        a,
                        cx,
                        Self::apply_settings_memory,
                    )),
            )
            .when_some(dialog.error.clone(), |el, message| {
                el.child(
                    div()
                        .debug_selector(|| "settings-memory-error".into())
                        .text_color(color(c.diag_error))
                        .child(message),
                )
            })
    }

    fn settings_memory_field(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let dialog = self.settings_dialog.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        let owner = cx.entity();
        div()
            .id("settings-memory-field")
            .debug_selector(|| "settings-memory-field".into())
            .flex_1()
            .min_w(length(s.space.step_0))
            .h(length(s.metric.button_height))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(if dialog.auto {
                c.border_subtle
            } else if dialog.error.is_some() {
                c.diag_error
            } else {
                c.focus_ring
            }))
            .bg(color(if dialog.auto {
                c.surface_overlay
            } else {
                c.surface_editor
            }))
            .when(!dialog.auto, |el| {
                el.cursor(CursorStyle::IBeam)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            let index = this.character_index_for_point(event.position, window, cx);
                            this.commit_composition();
                            if let Some(index) = index {
                                let input = &mut this.settings_dialog.as_mut().unwrap().memory;
                                let byte = input.buffer.utf16_offset_to_byte(index);
                                input.select_pointer(
                                    byte,
                                    event.modifiers.shift,
                                    event.click_count,
                                );
                            }
                            this.reset_caret(cx);
                            window.notify_text_input_changed(&this.focus_handle);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                let (focus, bounds) = owner.update(cx, |view, cx| {
                                    let dialog = view.settings_dialog.as_ref().unwrap();
                                    let bounds = paint_query(
                                        view,
                                        QueryPaint {
                                            input: &dialog.memory,
                                            placeholder: "",
                                            scroll: &dialog.memory_scroll,
                                            target: Target::LineInput {
                                                session: view.popup_generation,
                                                revision: dialog.memory.revision,
                                                generation: view.input.composition_generation,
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
            })
    }

    pub(crate) fn code_style_page(&self, a: &ThemeAdapter) -> AnyElement {
        let page = self.code_style_page_data();
        let s = &a.scales;
        let c = &a.theme.color;
        let muted = color(c.text_secondary);
        div()
            .debug_selector(|| "settings-code-style-page".into())
            .flex()
            .flex_col()
            .gap(length(s.space.step_1))
            .text_size(length(s.typography.ui_sm.size))
            .line_height(length(s.typography.ui_sm.line))
            .child(page_heading("Code Style", a))
            .child(div().text_color(muted).child(page.header))
            .when(page.unread, |el| {
                el.child(
                    div()
                        .debug_selector(|| "code-style-unread".into())
                        .text_color(muted)
                        .child("Prettier and ESLint are not read · folder not trusted"),
                )
            })
            .when(page.refreshing, |el| {
                el.child(
                    div()
                        .text_color(muted)
                        .child("Refreshing code style…"),
                )
            })
            .when(page.deferred, |el| {
                el.child(
                    div()
                        .text_color(muted)
                        .debug_selector(|| "code-style-tool-values-deferred".into())
                        .child("Tool values refresh when Power Save ends"),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(style_columns("Preference", "Value", "Source", a)
                        .font_weight(weight(&s.typography.ui_sm_strong)))
                    .children(page.rows.into_iter().map(|row| {
                        div()
                            .debug_selector(move || row.label.into())
                            .child(style_columns(row.label, row.value, row.source, a))
                            .children(row.note.map(|note| {
                                div()
                                    .pl(length(s.metric.tree_indent))
                                    .text_color(color(c.text_muted))
                                    .text_size(length(s.typography.ui_xs.size))
                                    .line_height(length(s.typography.ui_xs.line))
                                    .child(div().debug_selector(move || note.into()).child(note))
                            }))
                    })),
            )
            .child(
                div()
                    .debug_selector(|| "code-style-precedence".into())
                    .flex()
                    .flex_col()
                    .gap(length(s.space.step_1))
                    .text_color(muted)
                    .child(div().font_weight(weight(&s.typography.ui_sm_strong)).child("Precedence"))
                    .child(match page.formatter {
                        Formatter::Prettier => "Formatting uses Prettier config, then EditorConfig as read by Prettier, then Prettier defaults. Prettier leaves brackets unpadded.",
                        Formatter::TypeScript => "Indentation uses EditorConfig, then ESLint, then Tempest settings. Other formatting preferences use ESLint, then Tempest settings.",
                    })
                    .child("Type-only imports use ESLint, then Tempest settings. Import paths use Tempest settings. Built-in defaults fill any remaining gaps."),
            )
            .into_any_element()
    }

    pub(crate) fn code_style_page_data(&self) -> CodeStylePage {
        let crate::code_style::PageSnapshot {
            style,
            formatter,
            refreshing,
            deferred,
        } = self.code_style_snapshot_for_page();
        let root = self.canonical_file_operation_root.as_deref();
        let header = self.code_style_document_for_page().map_or_else(
            || "Project default".into(),
            |doc| {
                let path = root
                    .and_then(|root| doc.path.strip_prefix(root).ok())
                    .or_else(|| doc.path.file_name().map(std::path::Path::new));
                let file =
                    path.map_or_else(|| "Untitled".into(), |path| path.display().to_string());
                let label = match (formatter, style.formatter) {
                    (Formatter::TypeScript, _) => "formatted by TypeScript",
                    (Formatter::Prettier, Formatter::Prettier) => "formatted by Prettier",
                    (Formatter::Prettier, Formatter::TypeScript) if refreshing || deferred => {
                        "Prettier selected"
                    }
                    (Formatter::Prettier, Formatter::TypeScript) => {
                        "Prettier selected (unavailable)"
                    }
                };
                format!("{file} · {label}")
            },
        );
        CodeStylePage {
            header,
            rows: rows(&style, root),
            unread: style.unread.is_some() && self.server_trust() == Some(false),
            refreshing,
            deferred,
            formatter,
        }
    }
}

fn style_columns(
    label: &'static str,
    value: impl Into<SharedString>,
    source: impl Into<SharedString>,
    a: &ThemeAdapter,
) -> Div {
    let space = &a.scales.space;
    let value: SharedString = value.into();
    let source: SharedString = source.into();
    div()
        .flex()
        .gap(length(space.step_2))
        .border_t(length(a.scales.border.hairline))
        .border_color(color(a.theme.color.border_subtle))
        .child(div().flex_1().min_w(length(space.step_0)).child(label))
        .child(div().flex_1().min_w(length(space.step_0)).child(value))
        .child(
            div()
                .flex_1()
                .min_w(length(space.step_0))
                .text_color(color(a.theme.color.text_secondary))
                .child(source),
        )
}

pub(crate) fn page_heading(title: &'static str, a: &ThemeAdapter) -> Div {
    div()
        .flex_shrink_0()
        .text_size(length(a.scales.typography.ui_lg.size))
        .font_weight(weight(&a.scales.typography.ui_md_strong))
        .child(title)
}

fn settings_group(
    dialog: &SettingsDialog,
    group: Group,
    pages: &[Page],
    a: &ThemeAdapter,
    cx: &Context<Foundation>,
) -> Div {
    let (title, group_id) = match group {
        Group::Editor => ("Editor", "settings-editor-group"),
        Group::Languages => ("Languages", "settings-languages-group"),
        Group::VersionControl => ("Version Control", "settings-version-control-group"),
        Group::Completion => ("Completion", "settings-completion-group"),
        Group::Debugger => ("Debugger", "settings-debugger-group"),
        Group::Todo => ("TODO", "settings-todo-group"),
        Group::CodeVision => ("Code Vision", "settings-code-vision-group"),
        Group::Scopes => ("Scopes", "settings-scopes-group"),
        Group::Frameworks => ("Frameworks", "settings-frameworks-group"),
        Group::Tools => ("Tools", "settings-tools-group"),
    };
    let s = &a.scales;
    let c = &a.theme.color;
    if let &[page] = pages
        && settings_page_identity(page).0 == title
    {
        return div().child(settings_page_row(dialog, page, s.space.step_1_5, a, cx));
    }
    let expanded = dialog.group_expanded(group);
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
                        dialog.toggle_group(group);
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
                .child(title),
        )
        .when(expanded, |el| {
            el.children(pages.iter().copied().map(|page| {
                settings_page_row(dialog, page, s.space.step_1_5 + s.metric.tree_indent, a, cx)
            }))
        })
}

fn settings_page_identity(page: Page) -> (&'static str, &'static str) {
    match page {
        Page::CodeStyle => ("Code Style", "settings-code-style"),
        Page::TypeScriptServer => ("TypeScript Server", "settings-typescript-server"),
        Page::VersionControl => ("Version Control", "settings-version-control"),
        Page::PostfixTemplates => ("Postfix Templates", "settings-postfix-templates"),
        Page::WebLanguages => ("Web Languages", "settings-web-languages"),
        Page::Debugger => ("Debugger", "settings-debugger"),
        Page::Todo => ("TODO", "settings-todo"),
        Page::CodeVision => ("Code Vision", "settings-code-vision"),
        Page::Scopes => ("Scopes", "settings-scopes"),
        Page::Frameworks => ("Frameworks", "settings-frameworks"),
        Page::FileWatchers => ("File Watchers", "settings-file-watchers"),
        Page::Python => ("Python", "settings-python"),
        Page::Rust => ("Rust", "settings-rust"),
        Page::Agents => ("Agents", "settings-agents"),
    }
}

fn settings_page_row(
    dialog: &SettingsDialog,
    page: Page,
    indent: f32,
    a: &ThemeAdapter,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    let (title, page_id) = settings_page_identity(page);
    let s = &a.scales;
    let c = &a.theme.color;
    div()
        .id(page_id)
        .debug_selector(move || page_id.into())
        .w_full()
        .h(length(s.metric.tree_row_height))
        .flex()
        .items_center()
        .pl(length(indent))
        .rounded(length(s.radius.sm))
        .when(dialog.page == page, |el| el.bg(color(c.fill_selected)))
        .when(dialog.page != page, |el| {
            el.hover(|style| style.bg(color(c.fill_hover)))
        })
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.commit_composition();
            this.settings_dialog.as_mut().unwrap().page = page;
            if page == Page::FileWatchers {
                this.load_watcher_settings();
            }
            if page == Page::Frameworks {
                this.load_alias_settings();
            }
            if page == Page::Python {
                this.load_python_settings(cx);
            }
            if page == Page::Rust {
                this.load_rust_settings();
            }
            if page == Page::Agents {
                this.load_agent_settings();
            }
            this.load_scope_settings();
            this.input.line_bounds = None;
            this.reset_caret(cx);
            window.notify_text_input_changed(&this.focus_handle);
            this.reveal_settings_page(cx);
        }))
        .child(title)
}

pub(crate) fn settings_button(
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

impl Foundation {
    fn todo_settings_page(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let dialog = self.settings_dialog.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        div()
            .debug_selector(|| "settings-todo-page".into())
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .child(page_heading("TODO", a))
            .children(["TODO", "FIXME"].map(|label| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(length(s.metric.button_height))
                    .child(label)
                    .child(div().text_color(color(c.text_muted)).child("Built in"))
            }))
            .children(
                self.settings
                    .todo_patterns
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        div()
                            .id(("settings-todo-pattern", index))
                            .flex()
                            .items_center()
                            .gap(length(s.space.step_2))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(length(s.space.step_0))
                                    .overflow_hidden()
                                    .child(entry.pattern.clone()),
                            )
                            .child(
                                div()
                                    .id("case")
                                    .debug_selector(move || format!("settings-todo-case-{index}"))
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap(length(s.space.step_1))
                                    .cursor_pointer()
                                    .child(checkbox(
                                        "settings-todo-case-checkbox",
                                        if entry.case_sensitive {
                                            Check::On
                                        } else {
                                            Check::Off
                                        },
                                        true,
                                        a,
                                    ))
                                    .child("Case sensitive")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let mut patterns = this.settings.todo_patterns.clone();
                                        if let Some(entry) = patterns.get_mut(index) {
                                            entry.case_sensitive = !entry.case_sensitive;
                                            this.save_todo_patterns(&patterns, cx);
                                        }
                                    })),
                            )
                            .child(
                                settings_button(
                                    "settings-todo-remove",
                                    "Remove",
                                    true,
                                    a,
                                    cx,
                                    move |this, _, cx| {
                                        let mut patterns = this.settings.todo_patterns.clone();
                                        if index < patterns.len() {
                                            patterns.remove(index);
                                            this.save_todo_patterns(&patterns, cx);
                                        }
                                    },
                                )
                                .debug_selector(move || format!("settings-todo-remove-{index}")),
                            )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_2))
                    .child(self.todo_pattern_field(a, cx))
                    .child(settings_button(
                        "settings-todo-add",
                        "Add Pattern",
                        dialog.todo_input.composition().is_none(),
                        a,
                        cx,
                        Self::add_todo_pattern,
                    )),
            )
            .when_some(dialog.todo_error.clone(), |page, message| {
                page.child(
                    div()
                        .debug_selector(|| "settings-todo-error".into())
                        .text_color(color(c.diag_error))
                        .child(message),
                )
            })
            .into_any_element()
    }

    fn todo_pattern_field(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let owner = cx.entity();
        div()
            .id("settings-todo-field")
            .debug_selector(|| "settings-todo-field".into())
            .flex_1()
            .min_w(length(s.space.step_0))
            .h(length(s.metric.button_height))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(c.focus_ring))
            .bg(color(c.surface_editor))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let index = this.character_index_for_point(event.position, window, cx);
                    this.commit_composition();
                    if let Some(index) = index {
                        let input = &mut this.settings_dialog.as_mut().unwrap().todo_input;
                        let byte = input.buffer.utf16_offset_to_byte(index);
                        input.select_pointer(byte, event.modifiers.shift, event.click_count);
                    }
                    this.reset_caret(cx);
                    window.notify_text_input_changed(&this.focus_handle);
                    cx.stop_propagation();
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let (focus, bounds) = owner.update(cx, |view, cx| {
                            let dialog = view.settings_dialog.as_ref().unwrap();
                            let bounds = paint_query(
                                view,
                                QueryPaint {
                                    input: &dialog.todo_input,
                                    placeholder: "Regular expression",
                                    scroll: &dialog.todo_scroll,
                                    target: Target::LineInput {
                                        session: view.popup_generation,
                                        revision: dialog.todo_input.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            view.input.line_bounds = Some(bounds);
                            (view.focus_handle.clone(), bounds)
                        });
                        window.handle_input(&focus, ElementInputHandler::new(bounds, owner), cx);
                    },
                )
                .size_full(),
            )
    }

    pub(crate) fn add_todo_pattern(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.settings_dialog.as_ref().unwrap();
        if dialog.todo_input.composition().is_some() {
            return;
        }
        let mut patterns = self.settings.todo_patterns.clone();
        patterns.push(TodoPattern {
            pattern: dialog.todo_input.buffer.serialize(),
            case_sensitive: false,
        });
        if self.save_todo_patterns(&patterns, cx) {
            let dialog = self.settings_dialog.as_mut().unwrap();
            dialog.todo_input = Default::default();
            dialog.todo_scroll.set(0.);
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn save_todo_patterns(&mut self, patterns: &[TodoPattern], cx: &mut Context<Self>) -> bool {
        let error = match compile_todo_patterns(patterns) {
            Err(error) => Some(error.to_string()),
            Ok(_) => {
                let current = self.settings.todo_patterns.clone();
                self.write_setting(
                    |source| edit_todo_patterns(source, &current, patterns),
                    crate::typescript::SettingWrite::Setting("TODO patterns"),
                    cx,
                )
                .err()
                .map(|(title, detail)| format!("{title}. {detail}"))
            }
        };
        let saved = error.is_none();
        self.settings_dialog.as_mut().unwrap().todo_error = error;
        cx.notify();
        saved
    }
}

impl Foundation {
    fn code_vision_settings_page(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let s = &a.scales;
        let checked = self.settings.code_vision_enabled;
        let error = self
            .settings_dialog
            .as_ref()
            .unwrap()
            .code_vision_error
            .clone();
        div()
            .debug_selector(|| "settings-code-vision-page".into())
            .flex()
            .flex_col()
            .gap(length(s.space.step_2))
            .child(page_heading("Code Vision", a))
            .child(
                div()
                    .id("settings-code-vision-enabled")
                    .debug_selector(|| "settings-code-vision-enabled".into())
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1))
                    .cursor_pointer()
                    .child(checkbox(
                        "settings-code-vision-checkbox",
                        if checked { Check::On } else { Check::Off },
                        true,
                        a,
                    ))
                    .child("Show usages and implementations above declarations")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let enabled = !this.settings.code_vision_enabled;
                        let error = this
                            .write_setting(
                                |source| {
                                    crate::state::settings_write::edit_code_vision(source, enabled)
                                },
                                crate::typescript::SettingWrite::Setting("code vision"),
                                cx,
                            )
                            .err()
                            .map(|(title, detail)| format!("{title}. {detail}"));
                        this.settings_dialog.as_mut().unwrap().code_vision_error = error;
                        cx.notify();
                    })),
            )
            .when_some(error, |page, message| {
                page.child(
                    div()
                        .text_color(color(a.theme.color.diag_error))
                        .child(message),
                )
            })
            .into_any_element()
    }
}
