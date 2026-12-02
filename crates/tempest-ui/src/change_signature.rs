//! Host the signature form on the shared native popup input.
use std::path::PathBuf;

use gpui::{prelude::*, *};
use tempest_project::DocumentKey;
use tempest_syntax::call_sites::{Kind, Refusal, Signature, invocation_at, signature_at};
use tempest_text::Buffer;
use tokio::sync::oneshot;

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    refactor::Origin,
    state::{
        change_signature::{
            self, CAPPED, CallChecks, Cell, Column, Form, PROJECT_SOURCE, Rename, Rewrite,
            definition_source, project_script, source_position,
        },
        dialog::Dialog,
        intention_bulb::Target,
        lsp::{Answer, DefinitionTarget, Query, SignatureQuery},
        popup::Popup,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

#[derive(Clone, Debug)]
pub(crate) struct Declaration {
    pub(crate) path: PathBuf,
    pub(crate) version: Option<u64>,
    pub(crate) signature: Signature,
    pub(crate) before: Buffer,
}

impl Declaration {
    fn same(&self, other: &Self) -> bool {
        self.path == other.path
            && self.version == other.version
            && self.signature == other.signature
            && self.before.serialize() == other.before.serialize()
    }
}

enum Entry {
    Declaration(Declaration),
    Call(usize),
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
    Accept,
}

impl Foundation {
    pub(crate) fn open_change_signature(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_command(cx);
        self.break_edit_run();
        self.sync_language_server(cx);
        let Some(target) = self.intentions_target() else {
            return;
        };
        let Some(root) = self.canonical_file_operation_root.clone() else {
            self.change_signature_notice(PROJECT_SOURCE, cx);
            return;
        };
        let path = target.key.path().to_owned();
        if !project_script(&path, &root) {
            self.change_signature_notice(PROJECT_SOURCE, cx);
            return;
        }
        let doc = self.documents.get(target.document).unwrap();
        let Some(buffer) = doc.buffer.as_ref().map(Buffer::snapshot) else {
            return;
        };
        let prepared_tree = doc.syntax.tree(doc.version).cloned();
        let (byte, version) = (target.selection.head, target.version);
        let generation = self.popup_generation;
        let prepare: Task<Result<Entry, Refusal>> = cx.background_spawn(async move {
            let tree = prepared_tree
                .or_else(|| crate::state::move_symbol::parse(&path, &buffer))
                .ok_or(Refusal::NoDeclaration)?;
            if let Some(byte) = invocation_at(&tree, byte) {
                return Ok(Entry::Call(byte));
            }
            let signature = signature_at(&tree, &buffer, byte)?;
            Ok(Entry::Declaration(Declaration {
                path,
                version: Some(version),
                signature,
                before: buffer,
            }))
        });
        cx.spawn_in(window, async move |owner, cx| {
            let result = match prepare.await {
                Ok(Entry::Declaration(declaration)) => Ok(declaration),
                Ok(Entry::Call(byte)) => {
                    let setup = owner
                        .update_in(cx, |view, _, _| {
                            if !view.signature_entry_is_live(&target, generation) {
                                return None;
                            }
                            Some((
                                view.intentions_request(&target, Query::Definitions { byte })?,
                                view.refactor_sources().versions(),
                            ))
                        })
                        .ok()
                        .flatten();
                    let Some((incoming, versions)) = setup else {
                        return;
                    };
                    match signature_answer(incoming).await {
                        Ok(Answer::Definitions(mut definitions)) if definitions.len() == 1 => {
                            let definition = definitions.remove(0).target;
                            let worker = owner
                                .update_in(cx, |view, _, cx| {
                                    if !view.signature_entry_is_live(&target, generation) {
                                        return None;
                                    }
                                    let root = root.clone();
                                    let sources =
                                        view.refactor_sources().at_request(&versions, None);
                                    Some(cx.background_spawn(async move {
                                        let (before, signature, version) =
                                            definition_source(&definition, &sources, &root)?;
                                        Ok(Declaration {
                                            path: definition.key.path().to_owned(),
                                            version,
                                            signature,
                                            before,
                                        })
                                    }))
                                })
                                .ok()
                                .flatten();
                            let Some(worker) = worker else { return };
                            worker.await
                        }
                        Ok(Answer::Definitions(definitions)) if definitions.len() > 1 => {
                            Err(Refusal::Overload.to_string())
                        }
                        Ok(_) => Err(Refusal::NoDeclaration.to_string()),
                        Err(error) => Err(error),
                    }
                }
                Err(error) => Err(error.to_string()),
            };
            let _ = owner.update_in(cx, |view, window, cx| {
                if !view.signature_entry_is_live(&target, generation) {
                    return;
                }
                match result {
                    Ok(declaration) => {
                        let typescript = crate::refactor_gen::script_language(&declaration.path)
                            .is_some_and(|language| matches!(language.id, "typescript" | "tsx"));
                        let form = Form::from_signature(
                            &declaration.signature,
                            &declaration.before,
                            typescript,
                        );
                        view.show_change_signature(Some(declaration), form, window, cx);
                    }
                    Err(reason) => view.change_signature_notice(reason, cx),
                }
            });
        })
        .detach();
    }

    fn signature_entry_is_live(&self, target: &Target, generation: u64) -> bool {
        self.popup_generation == generation
            && self.action_document_is_live(target)
            && self
                .documents
                .active()
                .is_some_and(|doc| doc.id == target.document && doc.version == target.version)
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
                .and_then(|session| session.declaration.as_ref())
                .zip(declaration.as_ref())
                .is_some_and(|(previous, next)| previous.same(next))
        {
            self.refactor_gen.signature = Some(Session { declaration, form });
        }
        self.open_owned_popup(Owned::ChangeSignature, Popup::input_only(), window, cx);
        self.load_change_signature_cell(window, cx);
    }

    fn load_change_signature_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = &self.refactor_gen.signature.as_ref().unwrap().form;
        let text = form
            .editable(form.focus)
            .then(|| form.text(form.focus).to_owned());
        self.load_owned_form_line(text.as_deref(), window, cx);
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
            "enter" => self.signature_command(FormCommand::Accept, window, cx),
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
            FormCommand::Accept => {
                self.accept_change_signature(window, cx);
                return;
            }
            FormCommand::Cancel => unreachable!(),
        }
        self.load_change_signature_cell(window, cx);
    }

    fn accept_change_signature(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.refactor_gen.signature.as_ref() else {
            return;
        };
        if session.form.validate().is_err() {
            return;
        }
        let Some(declaration) = session.declaration.clone() else {
            return;
        };
        let form = session.form.clone();
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        self.flush_pending_command(cx);
        self.sync_language_server(cx);
        let Some(target) = self.intentions_target() else {
            self.change_signature_notice("TypeScript references are unavailable.", cx);
            return;
        };
        let Some(connection) = self.lsp_status.connection.as_ref() else {
            return;
        };
        let encoding = tempest_lsp::lifecycle::Encoding::Utf16;
        let implementation_capability = connection.capabilities.implementation;
        let key = match DocumentKey::new(&declaration.path) {
            Ok(key) => key,
            Err(error) => {
                self.change_signature_notice(error.to_string(), cx);
                return;
            }
        };
        let byte = declaration.signature.symbol.start;
        let position = source_position(
            &declaration.before,
            encoding,
            byte,
            declaration.version.is_none(),
        );
        let remote = DefinitionTarget {
            key,
            position,
            encoding,
        };
        let same = remote.key == target.key && declaration.version == Some(target.version);
        let references_query = if same {
            Query::References { byte }
        } else {
            Query::SignatureSource {
                target: remote.clone(),
                operation: SignatureQuery::References,
            }
        };
        let Some(references) = self.intentions_request(&target, references_query) else {
            self.change_signature_notice("TypeScript references are unavailable.", cx);
            return;
        };
        let implementations =
            if implementation_capability && declaration.signature.kind == Kind::Method {
                self.intentions_request(
                    &target,
                    if same {
                        Query::Locations {
                            kind: tempest_lsp::locations::Kind::Implementation,
                            byte,
                        }
                    } else {
                        Query::SignatureSource {
                            target: remote.clone(),
                            operation: SignatureQuery::Implementations,
                        }
                    },
                )
            } else {
                None
            };
        let original =
            Form::from_signature(&declaration.signature, &declaration.before, form.typescript);
        let mut names_to_change = Vec::new();
        if form.name != original.name {
            names_to_change.push((declaration.signature.name.start, form.name.clone()));
        }
        for row in &form.rows {
            if let Some(index) = row.origin
                && row.name != original.rows[index].name
                && let Some(name) = &declaration.signature.parameters[index].name
            {
                names_to_change.push((name.range.start, row.name.clone()));
            }
        }
        let requests = names_to_change
            .into_iter()
            .map(|(byte, new_name)| {
                if same {
                    Query::Rename { byte, new_name }
                } else {
                    let mut target = remote.clone();
                    target.position = source_position(
                        &declaration.before,
                        encoding,
                        byte,
                        declaration.version.is_none(),
                    );
                    Query::SignatureSource {
                        target,
                        operation: SignatureQuery::Rename { new_name },
                    }
                }
            })
            .collect::<Vec<_>>();
        let versions = self.refactor_sources().versions();
        self.close_popup(window, cx);
        let generation = self.popup_generation;
        cx.spawn_in(window, async move |owner, cx| {
            let replies: Result<_, String> = async {
                let references = match signature_answer(references).await? {
                    Answer::References { capped: true, .. } => return Err(CAPPED.into()),
                    Answer::References { targets, .. } => targets,
                    _ => return Err("TypeScript did not return references.".into()),
                };
                let implementations = if let Some(reply) = implementations {
                    match signature_answer(reply).await? {
                        Answer::Locations(targets) => targets,
                        _ => return Err("TypeScript did not return method implementations.".into()),
                    }
                } else {
                    Vec::new()
                };
                Ok((references, implementations))
            }
            .await;
            let renames: Result<Vec<_>, String> = async {
                if replies.is_err() {
                    return Ok(Vec::new());
                }
                let requests = owner
                    .update_in(cx, |view, _, _| {
                        if !view.signature_entry_is_live(&target, generation) {
                            return Err(
                                "The declaration changed while checking references.".to_owned()
                            );
                        }
                        requests
                            .into_iter()
                            .map(|query| {
                                view.intentions_request(&target, query)
                                    .ok_or_else(|| "TypeScript rename is unavailable.".to_owned())
                            })
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .map_err(|error| error.to_string())??;
                let mut renames = Vec::new();
                for reply in requests {
                    match signature_answer(reply).await? {
                        Answer::WorkspaceEdit {
                            edit: Some(edit),
                            encoding,
                        } if !edit.operations.is_empty() => {
                            renames.push(Rename { edit, encoding });
                        }
                        _ => return Err("TypeScript did not return rename edits.".to_owned()),
                    }
                }
                Ok(renames)
            }
            .await;
            let worker = owner
                .update_in(cx, |view, _, cx| {
                    if !view.signature_entry_is_live(&target, generation) {
                        return None;
                    }
                    let ((references, implementations), renames) = match replies
                        .and_then(|replies| renames.map(|renames| (replies, renames)))
                    {
                        Ok(replies) => replies,
                        Err(error) => {
                            view.change_signature_notice(error, cx);
                            return None;
                        }
                    };
                    let sources = view.refactor_sources().at_request(&versions, None);
                    Some((sources, references, implementations, renames))
                })
                .ok()
                .flatten();
            let Some((sources, references, implementations, renames)) = worker else {
                return;
            };
            let executor = cx.background_executor().clone();
            let (declaration, form, sources, references, root, mut checks) = executor
                .spawn(async move {
                    let checks = CallChecks::prepare(
                        &Rewrite {
                            path: &declaration.path,
                            version: declaration.version,
                            before: &declaration.before,
                            signature: &declaration.signature,
                            form: &form,
                        },
                        &references,
                        &sources,
                        &root,
                    );
                    (declaration, form, sources, references, root, checks)
                })
                .await;
            if let Some(query) = checks.query() {
                let reply = owner
                    .update_in(cx, |view, _, _| {
                        view.signature_entry_is_live(&target, generation)
                            .then(|| view.intentions_request(&target, query))
                            .flatten()
                    })
                    .ok()
                    .flatten();
                if let Some(reply) = reply
                    && let Ok(answer) = signature_answer(reply).await
                {
                    checks.accept(answer);
                }
            }
            let plan = executor
                .spawn(async move {
                    change_signature::plan_with_checked_calls(
                        Rewrite {
                            path: &declaration.path,
                            version: declaration.version,
                            before: &declaration.before,
                            signature: &declaration.signature,
                            form: &form,
                        },
                        references,
                        implementations,
                        renames,
                        &sources,
                        &root,
                        Some(&checks),
                    )
                })
                .await;
            let _ = owner.update_in(cx, |view, _, cx| {
                if !view.signature_entry_is_live(&target, generation) {
                    return;
                }
                match plan {
                    Ok(plan) if !plan.files.is_empty() || !plan.conflicts.is_empty() => {
                        view.refactor_gen.signature = None;
                        let mut origin = Origin::new("Change Signature");
                        origin.preview = true;
                        origin.atomic_preview = true;
                        view.start_refactor(plan, origin, cx);
                    }
                    Ok(_) => {
                        view.refactor_gen.signature = None;
                        view.change_signature_notice("The signature is unchanged.", cx);
                    }
                    Err(error) => view.change_signature_notice(error, cx),
                }
            });
        })
        .detach();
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
                                ))
                                .child(self.signature_button(
                                    FormCommand::Accept,
                                    "OK",
                                    problem.is_none(),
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
        let primary = enabled && command == FormCommand::Accept;
        div()
            .id(label)
            .debug_selector(move || format!("change-signature-{label}"))
            .h(length(s.metric.button_height))
            .px(length(s.space.step_3))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(if primary {
                c.accent_base
            } else {
                c.border_default
            }))
            .flex()
            .items_center()
            .when(primary, |el| el.bg(color(c.accent_base)))
            .text_color(color(if primary {
                c.text_on_accent
            } else if enabled {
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

async fn signature_answer(
    incoming: oneshot::Receiver<Result<Answer, tempest_lsp::rpc::Error>>,
) -> Result<Answer, String> {
    incoming
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}
