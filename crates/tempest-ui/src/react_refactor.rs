//! Extract Component on the shared owned-popup form.
use std::{collections::HashMap, path::PathBuf};

use gpui::{prelude::*, *};
use tempest_text::Buffer;

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    refactor::Origin,
    state::{
        change_signature::project_script,
        dialog::Dialog,
        intention_bulb::Target,
        lsp::{Answer, Query},
        move_symbol::parse,
        popup::Popup,
        react_refactor::{Conversion, Extraction, Kind, Options, REFERENCES_UNAVAILABLE, TITLE},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Field {
    #[default]
    Name,
    Kind,
    SeparateFile,
    Path,
}

pub(crate) struct Session {
    target: Target,
    pub(crate) extraction: Extraction,
    pub(crate) name: String,
    pub(crate) kind: Kind,
    pub(crate) field: Field,
    root: PathBuf,
    types: HashMap<usize, String>,
    pub(crate) separate: bool,
    pub(crate) path: Option<String>,
    pub(crate) separate_reason: Option<String>,
}

impl Session {
    pub(crate) fn path_text(&self) -> String {
        self.path.clone().unwrap_or_else(|| {
            let name = if self.name.is_empty() {
                "Component"
            } else {
                &self.name
            };
            Extraction::default_path(&self.root, self.target.key.path(), name).unwrap_or_default()
        })
    }

    fn validation(&self) -> Result<(), String> {
        self.extraction.validate_name(&self.name)?;
        if self.separate {
            Extraction::separate_path(&self.root, self.target.key.path(), &self.path_text())?;
        }
        Ok(())
    }

    fn next_field(&self, backwards: bool) -> Field {
        let fields = match (self.separate_reason.is_none(), self.separate) {
            (true, true) => &[Field::Name, Field::Kind, Field::SeparateFile, Field::Path][..],
            (true, false) => &[Field::Name, Field::Kind, Field::SeparateFile][..],
            (false, _) => &[Field::Name, Field::Kind][..],
        };
        let index = fields
            .iter()
            .position(|&field| field == self.field)
            .unwrap_or(0);
        let offset = if backwards { fields.len() - 1 } else { 1 };
        fields[(index + offset) % fields.len()]
    }
}

impl Foundation {
    pub(crate) fn convert_react_component(
        &mut self,
        conversion: Conversion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_command(cx);
        self.break_edit_run();
        if matches!(conversion, Conversion::ToClass) {
            self.sync_language_server(cx);
        }
        let (Some(doc), Some(root)) = (
            self.documents.active(),
            self.canonical_file_operation_root.as_ref(),
        ) else {
            return;
        };
        let (Some(key), Some(selection)) = (doc.key(), doc.selections.selections.first()) else {
            return;
        };
        if doc.read_only_reason.is_some() || !project_script(key.path(), root) {
            self.replace_dialog(Some(Dialog::notice(
                conversion.title().into(),
                "Component conversion requires a writable file in project source.".into(),
            )));
            cx.notify();
            return;
        }

        let (id, version, selection) = (doc.id, doc.version, *selection);
        let root = root.clone();
        let path = key.path().to_owned();
        let sources = self.refactor_sources();
        let generation = self.popup_generation;
        let live = move |view: &Foundation| {
            view.popup_generation == generation
                && view.documents.active().is_some_and(|doc| {
                    doc.id == id
                        && doc.version == version
                        && doc.selections.selections.first() == Some(&selection)
                })
        };
        let task = cx.background_spawn(async move {
            conversion.prepare(&path, version, selection.head, &sources, &root)
        });
        cx.spawn_in(window, async move |owner, cx| {
            let plan = async {
                let prepared = task.await?;
                if matches!(conversion, Conversion::ToFunction) {
                    return prepared.finish(None);
                }
                let (target, requests, versions) = owner
                    .update_in(cx, |view, _, _| {
                        let connection = view.lsp_status.connection.as_ref()?;
                        if !live(view)
                            || view.server_trust() != Some(true)
                            || !connection.capabilities.references
                            || !view.documents.get(id)?.mode.language_features_enabled()
                        {
                            return None;
                        }
                        let target = Target {
                            epoch: view.lsp_epoch,
                            generation: connection.generation,
                            document: id,
                            version,
                            key: view.lsp_attached.get(&id)?.clone(),
                            selection,
                        };
                        let requests = prepared
                            .reference_bytes()
                            .map(|byte| {
                                view.intentions_request(&target, Query::References { byte })
                            })
                            .collect::<Option<Vec<_>>>()?;
                        Some((target, requests, view.refactor_sources().versions()))
                    })
                    .ok()
                    .flatten()
                    .ok_or(REFERENCES_UNAVAILABLE)?;
                let mut references = Vec::new();
                for request in requests {
                    match request.await {
                        Ok(Ok(Answer::References {
                            capped: false,
                            targets,
                            ..
                        })) => references.extend(targets),
                        Ok(Ok(Answer::References { capped: true, .. })) => {
                            return Err(
                                "TypeScript returned too many references to check this component."
                                    .into(),
                            );
                        }
                        _ => return Err(REFERENCES_UNAVAILABLE.into()),
                    }
                }
                let check = owner
                    .update_in(cx, |view, _, cx| {
                        if !live(view)
                            || view.lsp_epoch != target.epoch
                            || view
                                .lsp_status
                                .connection
                                .as_ref()
                                .map(|connection| connection.generation)
                                != Some(target.generation)
                        {
                            return None;
                        }
                        let sources = view.refactor_sources().at_request(&versions, None);
                        Some(cx.background_spawn(async move {
                            prepared.finish(Some((references, &sources)))
                        }))
                    })
                    .ok()
                    .flatten()
                    .ok_or(REFERENCES_UNAVAILABLE)?;
                check.await
            }
            .await;
            let _ = owner.update_in(cx, |view, _, cx| {
                if !live(view) {
                    return;
                }
                match plan {
                    Ok(plan) => {
                        let mut origin = Origin::new(conversion.title());
                        origin.preview = true;
                        origin.atomic_preview = true;
                        view.start_refactor(plan, origin, cx);
                    }
                    Err(reason) => {
                        view.replace_dialog(Some(Dialog::notice(
                            conversion.title().into(),
                            reason,
                        )));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_extract_component(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_command(cx);
        self.break_edit_run();
        self.sync_language_server(cx);
        let Some(target) = self.intentions_target() else {
            return;
        };
        let Some(root) = self
            .canonical_file_operation_root
            .as_ref()
            .filter(|root| project_script(target.key.path(), root))
            .cloned()
        else {
            self.extract_component_notice(
                "Extract Component requires a file in project source.",
                cx,
            );
            return;
        };
        let doc = self.documents.get(target.document).unwrap();
        if doc.selections.selections.len() != 1 {
            self.extract_component_notice("Select one complete JSX fragment to extract.", cx);
            return;
        }
        let Some(buffer) = doc.buffer.as_ref().map(Buffer::snapshot) else {
            return;
        };
        let tree = doc.syntax.tree(target.version).cloned();
        let path = target.key.path().to_owned();
        let range = target.selection.range();
        let generation = self.popup_generation;
        let prepare = cx.background_spawn(async move {
            let tree = tree
                .or_else(|| parse(&path, &buffer))
                .ok_or("The JSX syntax is unavailable.")?;
            Extraction::prepare(&path, &tree, &buffer, range)
        });
        cx.spawn_in(window, async move |owner, cx| {
            let result = prepare.await;
            let mut types = HashMap::new();
            if let Ok(extraction) = &result
                && extraction.typescript()
            {
                let requests = owner
                    .update_in(cx, |view, _, _| {
                        view.extract_component_target_is_live(&target, generation)
                            .then(|| {
                                if !view
                                    .lsp_status
                                    .connection
                                    .as_ref()
                                    .is_some_and(|connection| connection.capabilities.hover)
                                {
                                    return Vec::new();
                                }
                                extraction
                                    .props
                                    .iter()
                                    .filter_map(|prop| {
                                        view.intentions_request(
                                            &target,
                                            Query::Hover { byte: prop.hover },
                                        )
                                        .map(|request| (prop, request))
                                    })
                                    .collect::<Vec<_>>()
                            })
                    })
                    .ok()
                    .flatten();
                let Some(requests) = requests else { return };
                for (prop, request) in requests {
                    if let Ok(Ok(Answer::Hover(Some(answer)))) = request.await
                        && let Some(annotation) = extraction.infer_type(prop, &answer)
                    {
                        types.insert(prop.hover, annotation);
                    }
                }
            }
            let _ = owner.update_in(cx, |view, window, cx| {
                if !view.extract_component_target_is_live(&target, generation) {
                    return;
                }
                match result {
                    Ok(extraction) => {
                        let separate_reason = extraction.separate_file_reason(&types);
                        view.show_extract_component(
                            Session {
                                target,
                                extraction,
                                name: String::new(),
                                kind: Kind::Functional,
                                field: Field::Name,
                                root,
                                types,
                                separate: false,
                                path: None,
                                separate_reason,
                            },
                            window,
                            cx,
                        );
                    }
                    Err(reason) => view.extract_component_notice(reason, cx),
                }
            });
        })
        .detach();
    }

    fn show_extract_component(
        &mut self,
        session: Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refactor_gen.extract_component = Some(session);
        self.open_owned_popup(Owned::ExtractComponent, Popup::input_only(), window, cx);
        self.load_extract_component_field(window, cx);
    }

    pub(crate) fn seed_extract_component_scene(
        &mut self,
        compose: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc = self.documents.active().expect("React scene document");
        let target = Target {
            key: doc.key().expect("React scene file key").clone(),
            document: doc.id,
            version: doc.version,
            epoch: self.lsp_epoch,
            generation: 0,
            selection: doc.selections.selections[0],
        };
        let root = self
            .canonical_file_operation_root
            .clone()
            .expect("React scene root");
        let extraction = Extraction::prepare(
            target.key.path(),
            doc.syntax.tree(target.version).expect("React scene syntax"),
            doc.buffer.as_ref().expect("React scene buffer"),
            target.selection.range(),
        )
        .expect("React scene selection");
        let types = HashMap::new();
        let separate_reason = extraction.separate_file_reason(&types);
        self.show_extract_component(
            Session {
                target,
                extraction,
                name: "ScorePanel".into(),
                kind: Kind::Functional,
                field: Field::Name,
                root,
                types,
                separate: !compose && separate_reason.is_none(),
                path: None,
                separate_reason,
            },
            window,
            cx,
        );
        if compose {
            self.replace_and_mark_text_in_range(Some(0..10), "Điểm", None, window, cx);
        }
    }

    fn extract_component_target_is_live(&self, target: &Target, generation: u64) -> bool {
        self.popup_generation == generation && self.intentions_target().as_ref() == Some(target)
    }

    fn extract_component_notice(&mut self, reason: impl Into<String>, cx: &mut Context<Self>) {
        self.replace_dialog(Some(Dialog::notice(TITLE.into(), reason.into())));
        cx.notify();
    }

    pub(crate) fn sync_extract_component(&mut self) {
        if let (Some(session), Some(input)) =
            (&mut self.refactor_gen.extract_component, &self.line_input)
        {
            match session.field {
                Field::Name => session.name = input.buffer.serialize(),
                Field::Path => {
                    let value = input.buffer.serialize();
                    if value != session.path_text() {
                        session.path = Some(value);
                    }
                }
                _ => {}
            }
        }
    }

    fn load_extract_component_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.refactor_gen.extract_component.as_ref().unwrap();
        let text = match session.field {
            Field::Name => Some(session.name.clone()),
            Field::Path => Some(session.path_text()),
            _ => None,
        };
        self.load_owned_form_line(text.as_deref(), window, cx);
    }

    fn focus_extract_component_field(
        &mut self,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_composition();
        self.sync_extract_component();
        self.refactor_gen.extract_component.as_mut().unwrap().field = field;
        self.load_extract_component_field(window, cx);
    }

    pub(crate) fn extract_component_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let session = self.refactor_gen.extract_component.as_ref().unwrap();
        match event.keystroke.key.as_str() {
            "tab" => {
                let next = session.next_field(event.keystroke.modifiers.shift);
                self.focus_extract_component_field(next, window, cx);
            }
            "left" | "right" | "space" if session.field == Field::Kind => {
                self.choose_extract_component_kind(
                    match session.kind {
                        Kind::Functional => Kind::Class,
                        Kind::Class => Kind::Functional,
                    },
                    window,
                    cx,
                );
            }
            "escape" => self.cancel_extract_component(window, cx),
            "space" if session.field == Field::SeparateFile => {
                self.toggle_extract_component_file(window, cx);
            }
            "enter" => self.accept_extract_component(window, cx),
            _ => return false,
        }
        true
    }

    fn choose_extract_component_kind(
        &mut self,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_extract_component_field(Field::Kind, window, cx);
        self.refactor_gen.extract_component.as_mut().unwrap().kind = kind;
        cx.notify();
    }

    fn cancel_extract_component(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refactor_gen.extract_component = None;
        self.close_popup(window, cx);
    }

    fn toggle_extract_component_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_extract_component_field(Field::SeparateFile, window, cx);
        let session = self.refactor_gen.extract_component.as_mut().unwrap();
        if session.separate_reason.is_none() {
            session.separate = !session.separate;
        }
        cx.notify();
    }

    fn accept_extract_component(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition();
        self.sync_extract_component();
        let Some(session) = self.refactor_gen.extract_component.as_ref() else {
            return;
        };
        if session.validation().is_err() {
            return;
        }
        if !self.extract_component_target_is_live(&session.target, self.popup_generation) {
            self.cancel_extract_component(window, cx);
            self.extract_component_notice("The source selection changed.", cx);
            return;
        }
        let session = self.refactor_gen.extract_component.take().unwrap();
        let destination = session.separate.then(|| session.path_text());
        let sources = self.refactor_sources();
        let trusted = self.server_trust() == Some(true);
        self.close_popup(window, cx);
        let generation = self.popup_generation;
        let target = session.target.clone();
        let worker = cx.background_spawn(async move {
            session.extraction.plan(
                session.target.key.path(),
                session.target.version,
                Options {
                    name: &session.name,
                    kind: session.kind,
                    destination: destination.as_deref(),
                    types: &session.types,
                    trusted,
                },
                &sources,
                &session.root,
            )
        });
        cx.spawn_in(window, async move |owner, cx| {
            let plan = worker.await;
            let _ = owner.update_in(cx, |view, _, cx| {
                if !view.extract_component_target_is_live(&target, generation) {
                    return;
                }
                match plan {
                    Ok(plan) => {
                        let mut origin = Origin::new(TITLE);
                        origin.preview = true;
                        origin.atomic_preview = true;
                        view.start_refactor(plan, origin, cx);
                    }
                    Err(reason) => view.extract_component_notice(reason, cx),
                }
            });
        })
        .detach();
    }

    pub(crate) fn render_extract_component(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.refactor_gen.extract_component.as_ref()?;
        let s = &a.scales;
        let c = &a.theme.color;
        let ring = a.theme.shadow.popover.ring;
        let margin = 2. * length(s.space.step_4);
        let problem = session.validation().err();
        let row = || div().flex().items_center().gap(length(s.space.step_2));
        let label = |text| {
            div()
                .w(length(s.metric.extract_component_label_width))
                .text_color(color(c.text_muted))
                .child(text)
        };
        let dismiss = cx.listener(|this, _: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            this.cancel_extract_component(window, cx);
        });
        Some(
            div()
                .absolute()
                .size_full()
                .flex()
                .justify_center()
                .items_center()
                .on_mouse_down(MouseButton::Left, dismiss)
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.cancel_extract_component(window, cx);
                    }),
                )
                .child(
                    div()
                        .id("extract-component-dialog")
                        .debug_selector(|| "extract-component-dialog".into())
                        .w(length(s.metric.extract_component_width)
                            .min(window.viewport_size().width - margin))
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
                                .child(TITLE),
                        )
                        .child(
                            row()
                                .child(label("Name"))
                                .child(self.extract_component_text(
                                    Field::Name,
                                    &session.name,
                                    "Component name",
                                    a,
                                    cx,
                                )),
                        )
                        .child(row().child(label("Kind")).children(
                            [(Kind::Functional, "Functional"), (Kind::Class, "Class")].map(
                                |(kind, text)| {
                                    extract_button(text, session.kind == kind, true, a)
                                        .when(
                                            session.field == Field::Kind && session.kind == kind,
                                            |el| el.border_color(color(c.focus_ring)),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.choose_extract_component_kind(kind, window, cx);
                                        }))
                                },
                            ),
                        ))
                        .child(
                            row().child(
                                div()
                                    .id("extract-component-separate-file")
                                    .debug_selector(|| {
                                        "extract-component-Create in a separate file".into()
                                    })
                                    .h(length(s.metric.button_height))
                                    .px(length(s.space.step_2))
                                    .flex()
                                    .items_center()
                                    .gap(length(s.space.step_2))
                                    .rounded(length(s.radius.sm))
                                    .border(length(s.border.hairline))
                                    .when(session.field == Field::SeparateFile, |el| {
                                        el.border_color(color(c.focus_ring))
                                    })
                                    .child(crate::commit_panel::checkbox(
                                        "extract-component-separate-check",
                                        if session.separate {
                                            crate::commit_panel::Check::On
                                        } else {
                                            crate::commit_panel::Check::Off
                                        },
                                        session.separate_reason.is_none(),
                                        a,
                                    ))
                                    .child("Create in a separate file")
                                    .when(session.separate_reason.is_some(), |el| {
                                        el.text_color(color(c.text_disabled))
                                    })
                                    .when(session.separate_reason.is_none(), |el| {
                                        el.cursor_pointer().on_click(cx.listener(
                                            |this, _, window, cx| {
                                                this.toggle_extract_component_file(window, cx);
                                            },
                                        ))
                                    }),
                            ),
                        )
                        .when_some(session.separate_reason.clone(), |el, reason| {
                            el.child(
                                div()
                                    .id("extract-component-separate-reason")
                                    .debug_selector(|| "extract-component-separate-reason".into())
                                    .text_color(color(c.text_muted))
                                    .child(reason),
                            )
                        })
                        .when(session.separate, |el| {
                            el.child(
                                row()
                                    .child(label("Path"))
                                    .child(self.extract_component_text(
                                        Field::Path,
                                        &session.path_text(),
                                        "Project-relative path",
                                        a,
                                        cx,
                                    )),
                            )
                        })
                        .child(
                            row()
                                .justify_end()
                                .when_some(problem.clone(), |el, problem| {
                                    el.child(
                                        div()
                                            .id("extract-component-error")
                                            .debug_selector(|| "extract-component-error".into())
                                            .flex_1()
                                            .text_color(color(c.diag_error))
                                            .child(problem),
                                    )
                                })
                                .child(extract_button("Cancel", false, true, a).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.cancel_extract_component(window, cx)
                                    }),
                                ))
                                .child(
                                    extract_button("OK", problem.is_none(), problem.is_none(), a)
                                        .when(problem.is_none(), |el| {
                                            el.on_click(cx.listener(|this, _, window, cx| {
                                                this.accept_extract_component(window, cx)
                                            }))
                                        }),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn extract_component_text(
        &self,
        field: Field,
        text: &str,
        placeholder: &'static str,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let focused = self.refactor_gen.extract_component.as_ref().unwrap().field == field;
        div()
            .id(placeholder)
            .debug_selector(move || format!("extract-component-{placeholder}"))
            .flex_1()
            .relative()
            .h(length(s.metric.change_signature_row_height))
            .overflow_hidden()
            .border(length(s.border.hairline))
            .border_color(color(if focused {
                c.focus_ring
            } else {
                c.border_default
            }))
            .on_mouse_down(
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
                        this.focus_extract_component_field(field, window, cx);
                    }
                }),
            )
            .when(focused, |el| {
                el.child(self.owned_popup_query(placeholder, false, cx))
            })
            .when(!focused, |el| {
                el.flex()
                    .items_center()
                    .px(length(s.metric.menu_row_padding_x))
                    .child(div().text_ellipsis().child(text.to_owned()))
            })
    }
}

fn extract_button(
    label: &'static str,
    selected: bool,
    enabled: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let s = &a.scales;
    let c = &a.theme.color;
    div()
        .id(label)
        .debug_selector(move || format!("extract-component-{label}"))
        .h(length(s.metric.button_height))
        .px(length(s.space.step_3))
        .rounded(length(s.radius.sm))
        .border(length(s.border.hairline))
        .border_color(color(if selected {
            c.accent_base
        } else {
            c.border_default
        }))
        .flex()
        .items_center()
        .when(selected, |el| el.bg(color(c.accent_base)))
        .when(enabled, |el| el.cursor_pointer())
        .text_color(color(if !enabled {
            c.text_disabled
        } else if selected {
            c.text_on_accent
        } else {
            c.text_primary
        }))
        .child(label)
}
