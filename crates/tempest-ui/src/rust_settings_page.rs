use crate::{
    clipboard_history,
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    settings_dialog::{page_heading, settings_button},
    state::{
        measurement::Target,
        rust_settings::{CheckCommand, Draft, Field},
        settings_write::edit_rust_setting,
    },
    theme_adapter::{ThemeAdapter, color, length},
    typescript::SettingWrite,
    web_status::{install_command, server_detail},
};
use gpui::{prelude::*, *};
use std::{ffi::OsStr, path::Path};
use tempest_lsp::{lifecycle::State, web::ServerKind};

impl Foundation {
    pub(crate) fn load_rust_settings(&mut self) {
        self.settings_dialog
            .as_mut()
            .unwrap()
            .rust
            .get_or_insert_with(|| Draft::new(&self.settings));
    }

    fn rust_draft_mut(&mut self) -> &mut Draft {
        self.settings_dialog
            .as_mut()
            .unwrap()
            .rust
            .as_mut()
            .unwrap()
    }

    fn rust_focus_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub(crate) fn rust_settings_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.rust_draft_mut();
        match key.key.as_str() {
            "tab" => {
                let index = draft
                    .focus
                    .and_then(|field| Field::ALL.iter().position(|&item| item == field));
                let next = if key.modifiers.shift {
                    index.map_or(Some(Field::ALL.len() - 1), |i| i.checked_sub(1))
                } else {
                    Some(index.map_or(0, |i| i + 1))
                };
                draft.focus = next.and_then(|i| Field::ALL.get(i)).copied();
                draft.scroll.set(0.);
                self.rust_focus_changed(window, cx);
            }
            "left" | "up" if draft.focus == Some(Field::Command) => {
                draft.command = CheckCommand::Check;
                cx.notify();
            }
            "right" | "down" if draft.focus == Some(Field::Command) => {
                draft.command = CheckCommand::Clippy;
                cx.notify();
            }
            "enter" => self.apply_rust_settings(window, cx),
            _ => {}
        }
    }

    fn apply_rust_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition();
        let changes = self.rust_draft_mut().changes();
        let invalid_path = changes.iter().any(|(field, value)| {
            if *field != Field::Path || value.is_empty() {
                return false;
            }
            let path = Path::new(value);
            let root = self
                .canonical_file_operation_root
                .as_deref()
                .or(self.project_root.as_deref())
                .or_else(|| path.is_absolute().then_some(Path::new("/")));
            root.is_some_and(|root| {
                tempest_process::find_executable_in(path.as_os_str(), OsStr::new(""), root)
                    .is_none()
            })
        });
        if invalid_path {
            self.rust_draft_mut().error =
                Some("Server path must point to an executable file.".into());
        } else if !changes.is_empty() {
            match self.write_setting(
                |source| edit_rust_setting(source, &changes),
                SettingWrite::Setting("Rust settings"),
                cx,
            ) {
                Ok(()) => {
                    let mut saved = Draft::new(&self.settings);
                    saved.focus = self.rust_draft_mut().focus;
                    *self.rust_draft_mut() = saved;
                }
                Err((summary, detail)) => {
                    self.rust_draft_mut().error = Some(format!("{summary}. {detail}"));
                }
            }
        } else {
            self.rust_draft_mut().error = None;
        }
        self.rust_focus_changed(window, cx);
    }

    pub(crate) fn rust_settings_page(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let draft = self
            .settings_dialog
            .as_ref()
            .unwrap()
            .rust
            .as_ref()
            .unwrap();
        let s = &a.scales;
        div()
            .debug_selector(|| "settings-rust-page".into())
            .flex()
            .flex_col()
            .gap(length(s.space.step_3))
            .child(page_heading("Rust", a))
            .child(self.rust_server_status(a, cx))
            .children(Field::ALL.map(|field| {
                div()
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_2))
                    .child(
                        div()
                            .w(length(s.metric.settings_postfix_key_width))
                            .flex_shrink_0()
                            .child(field.label()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .child(match field {
                                Field::Command => {
                                    self.rust_check_command(draft, a, cx).into_any_element()
                                }
                                _ => self.rust_text_field(field, draft, a, cx).into_any_element(),
                            }),
                    )
            }))
            .child(div().flex().child(settings_button(
                "settings-rust-apply",
                "Apply",
                true,
                a,
                cx,
                Self::apply_rust_settings,
            )))
            .when_some(draft.error.as_ref(), |el, error| {
                el.child(
                    div()
                        .debug_selector(|| "settings-rust-error".into())
                        .text_color(color(a.theme.color.diag_error))
                        .child(error.clone()),
                )
            })
            .into_any_element()
    }

    fn rust_check_command(&self, draft: &Draft, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let c = &a.theme.color;
        div().flex().gap(length(a.scales.space.step_1)).children(
            [
                (CheckCommand::Check, "settings-rust-check"),
                (CheckCommand::Clippy, "settings-rust-clippy"),
            ]
            .map(|(command, id)| {
                settings_button(id, command.name(), true, a, cx, move |this, window, cx| {
                    this.commit_composition();
                    let draft = this.rust_draft_mut();
                    draft.focus = Some(Field::Command);
                    draft.command = command;
                    this.rust_focus_changed(window, cx);
                })
                .when(draft.command == command, |el| {
                    el.bg(color(c.fill_selected))
                        .when(draft.focus == Some(Field::Command), |el| {
                            el.border_color(color(c.focus_ring))
                        })
                })
            }),
        )
    }

    fn rust_text_field(
        &self,
        field: Field,
        draft: &Draft,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = field.key();
        let s = &a.scales;
        let c = &a.theme.color;
        let active = draft.focus == Some(field);
        let owner = cx.entity();
        let placeholder = if field == Field::Path {
            "Automatic discovery"
        } else {
            ""
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .w_full()
            .h(length(s.metric.button_height))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(if active {
                c.focus_ring
            } else {
                c.border_subtle
            }))
            .bg(color(c.surface_editor))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let index = if this.rust_draft_mut().focus == Some(field) {
                        this.character_index_for_point(event.position, window, cx)
                    } else {
                        None
                    };
                    this.commit_composition();
                    let draft = this.rust_draft_mut();
                    draft.focus = Some(field);
                    if let Some(index) = index {
                        let input = draft.input_mut().unwrap();
                        let byte = input.buffer.utf16_offset_to_byte(index);
                        input.select_pointer(byte, event.modifiers.shift, event.click_count);
                    } else {
                        draft.scroll.set(0.);
                    }
                    this.rust_focus_changed(window, cx);
                    cx.stop_propagation();
                }),
            )
            .when(!active, |el| {
                let text = draft.input(field).unwrap().text();
                el.px(length(s.space.step_2))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(
                        div()
                            .min_w(length(s.space.step_0))
                            .text_ellipsis()
                            .when(text.is_empty(), |el| el.text_color(color(c.text_muted)))
                            .child(if text.is_empty() {
                                placeholder.into()
                            } else {
                                text
                            }),
                    )
            })
            .when(active, |el| {
                el.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            let (focus, bounds) = owner.update(cx, |view, cx| {
                                let draft = view
                                    .settings_dialog
                                    .as_ref()
                                    .unwrap()
                                    .rust
                                    .as_ref()
                                    .unwrap();
                                let input = draft.input(field).unwrap();
                                let bounds = paint_query(
                                    view,
                                    QueryPaint {
                                        input,
                                        placeholder,
                                        scroll: &draft.scroll,
                                        target: Target::LineInput {
                                            session: view.popup_generation,
                                            revision: input.revision,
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

    fn rust_server_status(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let s = &a.scales;
        let state = self.web_server_state(ServerKind::Rust);
        let detail = match (state, self.project_root.as_ref(), self.server_trust()) {
            (None, Some(_), None) => "Waiting for folder trust",
            (None, Some(_), Some(false)) => "Requires a trusted folder",
            _ => server_detail(state),
        };
        let row = div()
            .debug_selector(|| "settings-rust-server".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(length(s.space.step_2))
            .text_color(color(a.theme.color.text_secondary));
        let Some((reason, command)) =
            install_command(detail).filter(|_| matches!(state, Some(State::NotFound(_))))
        else {
            return row.child(format!("rust-analyzer · {detail}"));
        };
        let command = command.to_owned();
        row.child(format!("{reason}. Run"))
            .child(
                div()
                    .debug_selector(|| "settings-rust-install-command".into())
                    .font_family(a.code_family())
                    .text_size(length(s.typography.code_sm.size))
                    .line_height(length(s.typography.code_sm.line))
                    .px(length(s.space.step_1))
                    .rounded(length(s.radius.sm))
                    .bg(color(a.theme.color.surface_chrome))
                    .child(command.clone()),
            )
            .child(settings_button(
                "settings-rust-install-copy",
                "Copy",
                true,
                a,
                cx,
                move |this, window, cx| {
                    this.commit_composition();
                    window.notify_text_input_changed(&this.focus_handle);
                    clipboard_history::write(ClipboardItem::new_string(command.clone()), cx);
                    cx.notify();
                },
            ))
    }
}
