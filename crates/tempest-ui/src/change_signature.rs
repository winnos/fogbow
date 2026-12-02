//! Host the signature form on the shared native popup input.
use std::path::PathBuf;

use gpui::{prelude::*, *};
use tempest_syntax::call_sites::{Refusal, Signature, signature_at};
use tempest_text::{Buffer, SelectionSet};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    state::{
        change_signature::{Cell, Column, Form},
        dialog::Dialog,
        line_input::LineInput,
        popup::Popup,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Declaration {
    pub(crate) path: PathBuf,
    pub(crate) version: Option<u64>,
    pub(crate) signature: Signature,
}

pub(crate) struct Session {
    declaration: Option<Declaration>,
    pub(crate) form: Form,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FormCommand {
    Add,
    Remove,
    Up,
    Down,
    Cancel,
}

impl Foundation {
    pub(crate) fn open_change_signature(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::refactor_gen::script_language;

        self.flush_pending_command(cx);
        self.break_edit_run();
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some((key, buffer, selection)) = doc
            .key()
            .zip(doc.buffer.as_ref())
            .zip(doc.selections.selections.first())
            .map(|((key, buffer), selection)| (key, buffer, selection))
        else {
            return;
        };
        let path = key.path().to_owned();
        if !crate::state::move_symbol::is_script(&path)
            || self
                .canonical_file_operation_root
                .as_ref()
                .is_none_or(|root| !path.starts_with(root))
            || path
                .components()
                .any(|component| component.as_os_str() == "node_modules")
        {
            self.change_signature_notice(
                "Change Signature requires a declaration in project source.",
                cx,
            );
            return;
        }
        let Some(language) = script_language(&path) else {
            return;
        };
        let tree = doc.syntax.tree(doc.version).cloned();
        let buffer = buffer.snapshot();
        let (id, version, byte) = (doc.id, doc.version, selection.head);
        let generation = self.popup_generation;
        let prepare = cx.background_spawn(async move {
            let tree = tree
                .or_else(|| crate::state::move_symbol::parse(&path, &buffer))
                .ok_or(Refusal::NoDeclaration)?;
            let signature = signature_at(&tree, &buffer, byte)?;
            let form = Form::from_signature(
                &signature,
                &buffer,
                matches!(language.id, "typescript" | "tsx"),
            );
            Ok::<_, Refusal>((
                Declaration {
                    path,
                    version: Some(version),
                    signature,
                },
                form,
            ))
        });
        cx.spawn_in(window, async move |owner, cx| {
            let result = prepare.await;
            let _ = owner.update_in(cx, |view, window, cx| {
                if view.popup_generation != generation
                    || view
                        .documents
                        .active()
                        .is_none_or(|doc| doc.id != id || doc.version != version)
                {
                    return;
                }
                match result {
                    Ok((declaration, form)) => {
                        view.show_change_signature(Some(declaration), form, window, cx)
                    }
                    Err(reason) => view.change_signature_notice(reason.to_string(), cx),
                }
            });
        })
        .detach();
    }

    fn change_signature_notice(&mut self, reason: impl Into<String>, cx: &mut Context<Self>) {
        self.replace_dialog(Some(Dialog::notice(
            "Change Signature".into(),
            reason.into(),
        )));
        cx.notify();
    }

    pub(crate) fn show_change_signature(
        &mut self,
        declaration: Option<Declaration>,
        form: Form,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if declaration.is_none()
            || !self
                .refactor_gen
                .signature
                .as_ref()
                .is_some_and(|session| session.declaration == declaration)
        {
            self.refactor_gen.signature = Some(Session { declaration, form });
        }
        self.open_owned_popup(Owned::ChangeSignature, Popup::input_only(), window, cx);
        self.load_change_signature_cell(window, cx);
    }

    fn load_change_signature_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = &self.refactor_gen.signature.as_ref().unwrap().form;
        let text = form.text(form.focus);
        self.line_input = form.editable(form.focus).then(|| LineInput {
            buffer: Buffer::new(text),
            selections: SelectionSet::caret(text.len()),
            ..LineInput::default()
        });
        self.popup.as_ref().unwrap().query_scroll.set(0.);
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn sync_change_signature(&mut self) {
        if let (Some(session), Some(input)) = (&mut self.refactor_gen.signature, &self.line_input) {
            session.form.set_text(input.buffer.serialize());
        }
    }

    fn focus_change_signature_cell(
        &mut self,
        cell: Cell,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_composition();
        self.sync_change_signature();
        self.refactor_gen.signature.as_mut().unwrap().form.focus = cell;
        self.load_change_signature_cell(window, cx);
    }

    pub(crate) fn change_signature_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        match key.key.as_str() {
            "tab" => {
                let next = self
                    .refactor_gen
                    .signature
                    .as_ref()
                    .unwrap()
                    .form
                    .next(key.modifiers.shift);
                self.focus_change_signature_cell(next, window, cx);
            }
            "up" if key.modifiers.alt => self.signature_command(FormCommand::Up, window, cx),
            "down" if key.modifiers.alt => self.signature_command(FormCommand::Down, window, cx),
            "escape" => self.signature_command(FormCommand::Cancel, window, cx),
            _ => return false,
        }
        true
    }

    fn signature_command(
        &mut self,
        command: FormCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_composition();
        self.sync_change_signature();
        if command == FormCommand::Cancel {
            self.refactor_gen.signature = None;
            self.close_popup(window, cx);
            return;
        }
        let form = &mut self.refactor_gen.signature.as_mut().unwrap().form;
        match command {
            FormCommand::Add => form.add(),
            FormCommand::Remove => form.remove(),
            FormCommand::Up => form.move_row(-1),
            FormCommand::Down => form.move_row(1),
            FormCommand::Cancel => unreachable!(),
        }
        self.load_change_signature_cell(window, cx);
    }

    pub(crate) fn render_change_signature(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.refactor_gen.signature.as_ref()?;
        let form = &session.form;
        let s = &a.scales;
        let c = &a.theme.color;
        let ring = a.theme.shadow.popover.ring;
        let margin = length(s.space.step_4) * 2.;
        let columns = [
            ("Parameter", Column::Name),
            ("Type", Column::Type),
            ("Default value", Column::Default),
            ("Call-site value", Column::CallValue),
        ];
        let row = || div().flex().items_center().gap(length(s.space.step_2));
        let label = |text| div().text_color(color(c.text_muted)).child(text);
        let heading = row().children(columns.into_iter().filter_map(|(name, column)| {
            (form.typescript || column != Column::Type)
                .then(|| signature_column(label(name), column, a))
        }));
        let parameters = div()
            .id("change-signature-parameters")
            .flex()
            .flex_col()
            .gap(length(s.space.step_1))
            .min_h(length(s.space.step_0))
            .overflow_y_scroll()
            .child(heading)
            .when(form.rows.is_empty(), |el| el.child(label("No parameters")))
            .children(form.rows.iter().enumerate().map(|(index, _)| {
                row().children(Column::ALL.into_iter().filter_map(|column| {
                    (form.typescript || column != Column::Type).then(|| {
                        signature_column(
                            self.signature_cell(Cell::Param(index, column), form, "", a, cx),
                            column,
                            a,
                        )
                    })
                }))
            }));
        let selected = form.row();
        let problem = form.validate().err();
        Some(
            div()
                .absolute()
                .size_full()
                .flex()
                .justify_center()
                .items_center()
                .on_mouse_down(MouseButton::Left, cx.listener(Self::dismiss_signature))
                .on_mouse_down(MouseButton::Right, cx.listener(Self::dismiss_signature))
                .child(
                    div()
                        .id("change-signature-dialog")
                        .debug_selector(|| "change-signature-dialog".into())
                        .w(length(s.metric.change_signature_width)
                            .min(window.viewport_size().width - margin))
                        .max_h(window.viewport_size().height - margin)
                        .p(length(s.space.step_4))
                        .flex()
                        .flex_col()
                        .gap(length(s.space.step_3))
                        .bg(color(c.surface_raised))
                        .rounded(length(s.radius.md))
                        .border(length(ring.width))
                        .border_color(color(ring.color))
                        .shadow(shadow(a.theme.shadow.popover))
                        .text_size(length(s.typography.ui_sm.size))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .text_size(length(s.typography.ui_md.size))
                                .child("Change Signature"),
                        )
                        .child(
                            row()
                                .child(
                                    div()
                                        .flex_1()
                                        .child(label("Name"))
                                        .child(self.signature_cell(Cell::Name, form, "", a, cx)),
                                )
                                .when(form.editable(Cell::ReturnType), |el| {
                                    el.child(div().flex_1().child(label("Return type")).child(
                                        self.signature_cell(
                                            Cell::ReturnType,
                                            form,
                                            "Unchanged",
                                            a,
                                            cx,
                                        ),
                                    ))
                                }),
                        )
                        .child(parameters)
                        .child(
                            row().children(
                                [
                                    (FormCommand::Add, "Add", true),
                                    (FormCommand::Remove, "Remove", selected.is_some()),
                                    (
                                        FormCommand::Up,
                                        "Up",
                                        selected.is_some_and(|index| index > 0),
                                    ),
                                    (
                                        FormCommand::Down,
                                        "Down",
                                        selected.is_some_and(|index| index + 1 < form.rows.len()),
                                    ),
                                ]
                                .into_iter()
                                .map(|(command, text, enabled)| {
                                    self.signature_button(command, text, enabled, a, cx)
                                }),
                            ),
                        )
                        .when_some(form.warning(), |el, warning| {
                            el.child(
                                div()
                                    .id("change-signature-warning")
                                    .debug_selector(|| "change-signature-warning".into())
                                    .text_color(color(c.diag_warning))
                                    .child(warning),
                            )
                        })
                        .child(
                            div()
                                .id("change-signature-line")
                                .debug_selector(|| "change-signature-line".into())
                                .font_family(a.code_family())
                                .text_color(color(c.text_primary))
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(form.preview_line()),
                        )
                        .child(
                            row()
                                .justify_end()
                                .when_some(problem, |el, message| {
                                    el.child(
                                        div()
                                            .flex_1()
                                            .text_color(color(c.diag_error))
                                            .child(message),
                                    )
                                })
                                .child(self.signature_button(
                                    FormCommand::Cancel,
                                    "Cancel",
                                    true,
                                    a,
                                    cx,
                                )),
                        ),
                )
                .into_any_element(),
        )
    }

    fn dismiss_signature(
        &mut self,
        _: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.commit_composition();
        self.sync_change_signature();
        self.close_popup(window, cx);
    }

    fn signature_button(
        &self,
        command: FormCommand,
        label: &'static str,
        enabled: bool,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        div()
            .id(label)
            .debug_selector(move || format!("change-signature-{label}"))
            .h(length(s.metric.button_height))
            .px(length(s.space.step_3))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(c.border_default))
            .flex()
            .items_center()
            .text_color(color(if enabled {
                c.text_primary
            } else {
                c.text_disabled
            }))
            .child(label)
            .when(enabled, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.signature_command(command, window, cx);
                    }))
            })
    }

    fn signature_cell(
        &self,
        cell: Cell,
        form: &Form,
        placeholder: &'static str,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let s = &a.scales;
        let c = &a.theme.color;
        let enabled = form.editable(cell);
        let focused = enabled && form.focus == cell;
        div()
            .relative()
            .h(length(s.metric.change_signature_row_height))
            .min_w(length(s.space.step_0))
            .overflow_hidden()
            .border(length(s.border.hairline))
            .border_color(color(if focused {
                c.focus_ring
            } else {
                c.border_default
            }))
            .when(enabled, |el| {
                el.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        if focused {
                            this.query_pointer(
                                event.position,
                                event.modifiers.shift,
                                event.click_count,
                                window,
                                cx,
                            );
                            this.popup.as_mut().unwrap().query_dragging = true;
                        } else {
                            this.focus_change_signature_cell(cell, window, cx);
                        }
                    }),
                )
            })
            .when(focused, |el| {
                el.child(self.owned_popup_query(placeholder, false, cx))
            })
            .when(!focused, |el| {
                el.flex()
                    .items_center()
                    .when(!enabled, |el| el.text_color(color(c.text_disabled)))
                    .px(length(s.metric.menu_row_padding_x))
                    .child(div().text_ellipsis().child(form.text(cell).to_owned()))
            })
    }
}

fn signature_column(cell: Div, column: Column, a: &ThemeAdapter) -> Div {
    let metric = &a.scales.metric;
    match column {
        Column::Name => cell.w(length(metric.change_signature_column_name_width)),
        Column::Type => cell.w(length(metric.change_signature_column_type_width)),
        Column::Default => cell.w(length(metric.change_signature_column_default_width)),
        Column::CallValue => cell.flex_1(),
    }
}
