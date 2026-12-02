//! Caret-anchored Generate picker and member checklist.
use std::{collections::HashMap, ops::Range, sync::Arc};

use gpui::{prelude::*, *};
use tempest_syntax::{
    SyntaxState,
    class_shape::{ClassShape, class_at, in_class_body},
};
use tempest_text::{EditKind, SelectionSet};
use tokio::sync::oneshot;

use crate::{
    anchored::AnchoredLayer,
    commit_panel::{Check, button, checkbox},
    foundation::Foundation,
    owned_popup::Owned,
    refactor::Origin,
    refactor_gen::{List, script_language},
    state::{
        anchored::{Side, room},
        dialog::Dialog,
        documents::{Document, DocumentId},
        generate::{
            AccessorTarget, Checklist, Command, accessor_plan, generate,
            generate_overrides_checked, hover_type,
            implement::{Implementations, implementations},
            rows,
            test_file::{self, TestFile},
        },
        lsp::{Answer, Command as LspCommand, Query},
        override_members::{
            self, Base, BaseSnapshot, OpenSource, Override, Source, UNRESOLVED_BASE,
        },
        popup::{Effect, Item, Popup},
        snippet::SnippetSession,
        test_subject::is_test_path,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

pub(crate) struct Session {
    document: DocumentId,
    version: u64,
    selections: SelectionSet,
    anchor: usize,
    typescript: bool,
    shape: Option<ClassShape>,
    commands: Vec<Option<Command>>,
    rows: Vec<Item>,
    checklist: Option<Checklist>,
    implementations: Option<Implementations>,
    overrides: Vec<Override>,
    override_bases: Vec<BaseSnapshot>,
}

impl Session {
    fn current<'a>(&self, view: &'a Foundation) -> Option<&'a Document> {
        view.documents.active().filter(|doc| {
            doc.id == self.document
                && doc.version == self.version
                && doc.selections == self.selections
                && view.action_context().document_writable
        })
    }
}

impl Foundation {
    pub(crate) fn open_generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_document_composition();
        let Some(doc) = self.documents.active() else {
            return;
        };
        let (Some(buffer), Some(language), Some(selection)) = (
            doc.buffer.as_ref(),
            script_language(&doc.path),
            doc.selections.selections.first(),
        ) else {
            return;
        };
        let anchor = selection.head;
        let tree = doc.syntax.tree(doc.version).cloned().or_else(|| {
            if !doc.mode.language_features_enabled() {
                return None;
            }
            SyntaxState::new(language, buffer)
                .ok()
                .map(|syntax| syntax.snapshot())
        });
        let in_class = tree
            .as_ref()
            .is_some_and(|tree| in_class_body(tree, anchor));
        let shape = tree
            .as_ref()
            .filter(|_| in_class)
            .and_then(|tree| class_at(tree, buffer, anchor));
        let typescript = language.id != "javascript";
        let declaration_file = doc
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                [".d.ts", ".d.mts", ".d.cts"]
                    .iter()
                    .any(|suffix| name.ends_with(suffix))
            });
        let test_file = TestFile::find(self.project_root.as_deref(), &doc.path);
        let (commands, rows) = rows(
            in_class,
            shape.as_ref(),
            is_test_path(&doc.path),
            declaration_file,
            typescript,
            self.intentions_target().is_some(),
            test_file.as_ref().err().copied(),
        )
        .into_iter()
        .unzip();
        self.refactor_gen.generate = Some(Session {
            document: doc.id,
            version: doc.version,
            selections: doc.selections.clone(),
            anchor,
            typescript,
            shape,
            commands,
            rows,
            checklist: None,
            implementations: None,
            overrides: Vec::new(),
            override_bases: Vec::new(),
        });
        self.show_generate_menu(window, cx);
    }

    pub(crate) fn open_generate_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_generate(window, cx);
        if let Some(index) = self.refactor_gen.generate.as_ref().and_then(|session| {
            session
                .commands
                .iter()
                .position(|row| *row == Some(command))
        }) {
            self.popup.as_mut().unwrap().state.select(index);
            self.accept_generate(index, window, cx);
        }
    }

    fn show_generate_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.refactor_gen.generate.as_mut().unwrap();
        session.checklist = None;
        let items = session.rows.clone();
        self.refactor_gen.list_bounds.set(Default::default());
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.open_owned_popup(Owned::Generate, Popup::new(items, max), window, cx);
    }

    pub(crate) fn generate_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            key,
            "up" | "down" | "pageup" | "pagedown" | "enter" | "escape" | "tab"
        ) {
            return false;
        }
        self.sync_owned_popup(cx);
        match self.generate_list_key(key) {
            Effect::Accept(index) => self.accept_generate(index, window, cx),
            Effect::Close => self.close_popup(window, cx),
            _ => {}
        }
        cx.notify();
        true
    }

    fn generate_list_key(&mut self, key: &str) -> Effect {
        let popup = self.popup.as_mut().unwrap();
        let effect = popup.state.key(key);
        if effect == Effect::Move {
            popup
                .scroll
                .scroll_to_item(popup.state.selected.unwrap(), ScrollStrategy::Nearest);
        }
        effect
    }

    pub(crate) fn accept_generate(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.refactor_gen.generate.as_ref() else {
            return;
        };
        if !session.rows.get(index).is_some_and(|row| row.enabled) {
            return;
        }
        let Some(command) = session.commands[index] else {
            return;
        };
        if command == Command::TestFile {
            self.create_or_open_test_file(window, cx);
            return;
        }
        let Some(shape) = session.shape.as_ref() else {
            return;
        };
        if command == Command::Implement {
            let shape = shape.clone();
            self.load_implementations(shape, window, cx);
            return;
        }
        if command == Command::Override {
            let shape = shape.clone();
            self.load_overrides(shape, window, cx);
            return;
        }
        let checklist = Checklist::new(command, shape, session.typescript);
        self.show_generate_checklist(checklist, window, cx);
    }

    fn show_generate_checklist(
        &mut self,
        checklist: Checklist,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = checklist.items();
        self.refactor_gen.generate.as_mut().unwrap().checklist = Some(checklist);
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.open_owned_popup(
            Owned::GenerateMembers,
            Popup::list_only(items, max),
            window,
            cx,
        );
    }

    fn create_or_open_test_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.refactor_gen.generate.take().unwrap();
        self.close_popup(window, cx);
        let (Some(doc), Some(root)) = (session.current(self), self.project_root.as_deref()) else {
            return;
        };
        match TestFile::find(Some(root), &doc.path) {
            Ok(TestFile::Open(path)) => self.open_document(path, cx),
            Ok(TestFile::Create { path, runner }) => {
                let sources = self.refactor_sources();
                let result = test_file::plan(
                    root,
                    &path,
                    runner,
                    &doc.path,
                    doc.syntax.tree(doc.version),
                    doc.buffer.as_ref().unwrap(),
                    &sources,
                );
                let mut origin = Origin::new("Create Test File");
                origin.open_created = Some((doc.id, path));
                match result {
                    Ok(plan) => self.start_refactor(plan, origin, cx),
                    Err(error) => self.generate_failed(Command::TestFile, error, cx),
                }
            }
            Err(reason) => self.generate_failed(Command::TestFile, reason.into(), cx),
        }
    }

    fn generate_checklist(&self) -> Option<&Checklist> {
        self.refactor_gen.generate.as_ref()?.checklist.as_ref()
    }

    fn generate_checklist_mut(&mut self) -> Option<&mut Checklist> {
        self.refactor_gen.generate.as_mut()?.checklist.as_mut()
    }

    pub(crate) fn generate_members_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let modifiers = key.modifiers;
        if modifiers.platform && !modifiers.alt && !modifiers.control && key.key == "a" {
            self.set_all_generate_members(!modifiers.shift, cx);
        } else if modifiers == Modifiers::default() {
            match key.key.as_str() {
                "space" => {
                    if let Some(row) = self.popup.as_ref().unwrap().state.selected {
                        self.toggle_generate_member(row, cx);
                    }
                }
                "enter" => self.insert_generate_members(window, cx),
                "escape" => self.show_generate_menu(window, cx),
                key => {
                    self.generate_list_key(key);
                }
            }
        } else if key.key_char.is_none() {
            return false;
        }
        cx.notify();
        true
    }

    pub(crate) fn set_all_generate_members(&mut self, checked: bool, cx: &mut Context<Self>) {
        if let Some(checklist) = self.generate_checklist_mut() {
            checklist.set_all(checked);
            cx.notify();
        }
    }

    fn toggle_generate_member(&mut self, row: usize, cx: &mut Context<Self>) {
        self.popup.as_mut().unwrap().state.select(row);
        self.generate_checklist_mut().unwrap().toggle(row);
        cx.notify();
    }

    fn insert_generate_members(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .generate_checklist()
            .is_some_and(|list| list.selected().next().is_some())
        {
            return;
        }
        let session = self.refactor_gen.generate.take().unwrap();
        self.close_popup(window, cx);
        let Some(doc) = session.current(self) else {
            return;
        };
        let checklist = session.checklist.as_ref().unwrap();
        if checklist.command == Command::Accessors {
            self.start_generate_accessors(session, window, cx);
            return;
        }
        if checklist.command == Command::Implement {
            if let (Some(key), Some(root), Some(connection)) = (
                doc.key(),
                self.project_root.as_ref(),
                self.lsp_status.connection.as_ref(),
            ) {
                let sources = self.refactor_sources();
                let result = session.implementations.as_ref().unwrap().plan(
                    AccessorTarget {
                        key,
                        version: session.version,
                        encoding: connection.encoding,
                        sources: &sources,
                        root,
                    },
                    checklist.selected(),
                );
                match result {
                    Ok(plan) => self.start_refactor(plan, Origin::new("Implement Members"), cx),
                    Err(error) => self.generate_failed(Command::Implement, error, cx),
                }
            }
            return;
        }
        if checklist.command == Command::Override {
            if session
                .override_bases
                .iter()
                .any(|base| !base.current(&self.documents))
            {
                self.generate_failed(
                    Command::Override,
                    "A base declaration changed. Open Override Methods again.".into(),
                    cx,
                );
                return;
            }
            match generate_overrides_checked(
                doc.buffer.as_ref().unwrap(),
                &doc.selections,
                session.shape.as_ref().unwrap(),
                doc.indentation(&self.settings),
                checklist.selected().map(|index| &session.overrides[index]),
            ) {
                Ok(Some(transaction)) => {
                    self.apply_editor_transaction(transaction, EditKind::Isolated, cx);
                    window.notify_text_input_changed(&self.focus_handle);
                }
                Ok(None) => {}
                Err(reason) => self.generate_failed(Command::Override, reason, cx),
            }
            return;
        }
        let shape = session.shape.as_ref().unwrap();
        let requests = if checklist.command == Command::Setter && session.typescript {
            checklist
                .selected()
                .filter_map(|index| {
                    let member = &shape.members[index];
                    let name = member.name.as_ref()?;
                    if member.annotation.is_some() {
                        return None;
                    }
                    let reply = self.generate_request(
                        doc,
                        Query::Hover {
                            byte: name.range.start,
                        },
                    )?;
                    Some((index, name.text.clone(), reply))
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        if requests.is_empty() {
            self.apply_generate(&session, &HashMap::new(), window, cx);
            return;
        }
        let epoch = self.lsp_epoch;
        let generation = self.popup_generation;
        cx.spawn_in(window, async move |this, cx| {
            let mut types = HashMap::new();
            for (index, field, incoming) in requests {
                if let Ok(Ok(Answer::Hover(Some(answer)))) = incoming.await
                    && let Some(annotation) = hover_type(&answer, &field)
                {
                    types.insert(index, annotation);
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if this.lsp_epoch == epoch && this.popup_generation == generation {
                    this.apply_generate(&session, &types, window, cx);
                }
            });
        })
        .detach();
    }

    fn generate_request(
        &self,
        doc: &Document,
        query: Query,
    ) -> Option<oneshot::Receiver<Result<Answer, tempest_lsp::rpc::Error>>> {
        if self.server_trust() != Some(true) {
            return None;
        }
        let (reply, incoming) = oneshot::channel();
        self.lsp_session.as_ref()?.send(LspCommand::Request {
            key: Some(self.lsp_attached.get(&doc.id)?.clone()),
            version: doc.version,
            generation: self.lsp_status.connection.as_ref()?.generation,
            query,
            reply,
        });
        Some(incoming)
    }

    fn start_generate_accessors(
        &mut self,
        session: Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(target), Some(connection), Some(root)) = (
            self.intentions_target(),
            self.lsp_status.connection.as_ref(),
            self.project_root.clone(),
        ) else {
            self.generate_failed(
                Command::Accessors,
                "TypeScript server unavailable".into(),
                cx,
            );
            return;
        };
        let encoding = connection.encoding;
        let popup_generation = self.popup_generation;
        let sources = self.refactor_sources();
        let shape = session.shape.as_ref().unwrap();
        let fields = session
            .checklist
            .as_ref()
            .unwrap()
            .selected()
            .map(|index| shape.members[index].name.as_ref().unwrap().range.clone())
            .collect::<Vec<_>>();
        cx.spawn_in(window, async move |this, cx| {
            let result =
                accessor_plan(
                    AccessorTarget {
                        key: &target.key,
                        version: target.version,
                        encoding,
                        sources: &sources,
                        root: &root,
                    },
                    &fields,
                    async |query| {
                        let incoming = this
                            .update_in(cx, |view, _, _| {
                                if view.popup_generation == popup_generation
                                    && session.current(view).is_some()
                                    && view.intentions_target().as_ref() == Some(&target)
                                {
                                    view.intentions_request(&target, query)
                                } else {
                                    None
                                }
                            })
                            .ok()
                            .flatten()
                            .ok_or("The document changed")?;
                        incoming.await.ok().and_then(Result::ok).ok_or_else(|| {
                            "The TypeScript accessor request did not complete".into()
                        })
                    },
                )
                .await;
            let _ = this.update_in(cx, |view, _, cx| {
                if view.popup_generation != popup_generation
                    || session.current(view).is_none()
                    || view.intentions_target().as_ref() != Some(&target)
                {
                    return;
                }
                match result {
                    Ok(plan) => view.start_refactor(plan, Origin::new("Generate Accessors"), cx),
                    Err(error) => view.generate_failed(Command::Accessors, error, cx),
                }
            });
        })
        .detach();
    }

    fn load_implementations(
        &mut self,
        shape: ClassShape,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(target), Some(connection), Some(root)) = (
            self.intentions_target(),
            self.lsp_status.connection.as_ref(),
            self.project_root.clone(),
        ) else {
            return;
        };
        let encoding = connection.encoding;
        let generation = self.popup_generation;
        let sources = self.refactor_sources();
        cx.spawn_in(window, async move |this, cx| {
            let result = implementations(
                AccessorTarget {
                    key: &target.key,
                    version: target.version,
                    encoding,
                    sources: &sources,
                    root: &root,
                },
                &shape,
                async |query| {
                    let incoming = this
                        .update_in(cx, |view, _, _| {
                            if view.generate_lookup_is_current(generation, &target) {
                                view.intentions_request(&target, query)
                            } else {
                                None
                            }
                        })
                        .ok()
                        .flatten()
                        .ok_or("The document changed")?;
                    incoming
                        .await
                        .map_err(|error| error.to_string())?
                        .map_err(|error| error.to_string())
                },
            )
            .await;
            let _ = this.update_in(cx, |view, window, cx| {
                if !view.generate_lookup_is_current(generation, &target) {
                    return;
                }
                match result {
                    Ok(members) if !members.names().is_empty() => {
                        let checklist =
                            Checklist::members(Command::Implement, members.names().iter().cloned());
                        view.refactor_gen.generate.as_mut().unwrap().implementations =
                            Some(members);
                        view.show_generate_checklist(checklist, window, cx);
                    }
                    Ok(_) => {
                        view.close_popup(window, cx);
                        view.generate_failed(Command::Implement, "No missing members".into(), cx);
                    }
                    Err(error) => {
                        view.close_popup(window, cx);
                        view.generate_failed(Command::Implement, error, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn generate_lookup_is_current(
        &self,
        generation: u64,
        target: &crate::state::intention_bulb::Target,
    ) -> bool {
        self.popup_generation == generation
            && self.owned_popup() == Some(&Owned::Generate)
            && self.intentions_target().as_ref() == Some(target)
            && self
                .refactor_gen
                .generate
                .as_ref()
                .is_some_and(|session| session.current(self).is_some())
    }

    fn load_overrides(&mut self, shape: ClassShape, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(target), Some(root), Some(session)) = (
            self.intentions_target(),
            self.project_root.clone(),
            self.refactor_gen.generate.as_ref(),
        ) else {
            return;
        };
        let generation = self.popup_generation;
        let typescript = session.typescript;
        let Some(buffer) = session.current(self).and_then(|doc| doc.buffer.as_ref()) else {
            return;
        };
        let buffer = buffer.snapshot();
        let path = target.key.path().to_owned();
        let open = Arc::new(
            self.documents
                .tabs
                .iter()
                .filter_map(|doc| {
                    if doc.is_diff() {
                        return None;
                    }
                    Some((
                        doc.key()?.path().to_owned(),
                        OpenSource {
                            buffer: doc.buffer.as_ref()?.snapshot(),
                            document: doc.id,
                            version: doc.version,
                            modified: doc.file.as_ref()?.known_mtime(),
                        },
                    ))
                })
                .collect::<HashMap<_, _>>(),
        );
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let (source, no_implicit_override) = executor
                .spawn(async move {
                    let flag = typescript
                        && tempest_resolve::compiler_options(&root, &path, true)
                            .no_implicit_override
                            .unwrap_or_default();
                    (Source::parse(path, buffer), flag)
                })
                .await;
            let Some(source) = source else { return };
            let mut snapshots = HashMap::new();
            let mut result = override_members::inherited_methods(
                Base {
                    source: Arc::new(source),
                    shape,
                },
                typescript,
                no_implicit_override,
                async |source, heritage| {
                    let query = override_members::definition_query(source, heritage);
                    let incoming = this
                        .update_in(cx, |view, _, _| {
                            if view.generate_lookup_is_current(generation, &target) {
                                view.intentions_request(&target, query)
                            } else {
                                None
                            }
                        })
                        .ok()
                        .flatten()
                        .ok_or("The document changed")?;
                    let Answer::Definitions(definitions) = incoming
                        .await
                        .map_err(|error| error.to_string())?
                        .map_err(|error| error.to_string())?
                    else {
                        return Err(UNRESOLVED_BASE.into());
                    };
                    let open = open.clone();
                    let bases = executor
                        .spawn(
                            async move { override_members::read_definitions(definitions, &open) },
                        )
                        .await;
                    for base in &bases {
                        if let Some(snapshot) = &base.source.snapshot {
                            snapshots
                                .entry(base.source.path.clone())
                                .or_insert_with(|| snapshot.clone());
                        }
                    }
                    Ok(bases)
                },
            )
            .await;
            if let Ok(methods) = &mut result {
                let mut checked = HashMap::new();
                for method in methods.iter_mut().filter(|method| method.reason.is_none()) {
                    let mut reason = None;
                    for dependency in method.unresolved() {
                        let key = (dependency.path.clone(), dependency.position);
                        let available = match checked.get(&key) {
                            Some(&available) => available,
                            None => {
                                let Some(reply) = this
                                    .update_in(cx, |view, _, _| {
                                        view.generate_lookup_is_current(generation, &target)
                                            .then(|| {
                                                view.intentions_request(&target, dependency.query())
                                            })
                                            .flatten()
                                    })
                                    .ok()
                                    .flatten()
                                else {
                                    return;
                                };
                                let available = matches!(
                                    reply.await,
                                    Ok(Ok(Answer::Definitions(definitions)))
                                        if definitions.iter().any(|item| dependency.visible(item))
                                );
                                checked.insert(key, available);
                                available
                            }
                        };
                        if !available {
                            reason = Some(format!(
                                "{} cannot be resolved in the derived file",
                                dependency.name
                            ));
                            break;
                        }
                    }
                    method.reason = reason;
                }
            }
            let _ = this.update_in(cx, |view, window, cx| {
                if !view.generate_lookup_is_current(generation, &target) {
                    return;
                }
                match result {
                    Ok(methods) if !methods.is_empty() => {
                        let checklist = Checklist::overrides(&methods);
                        let session = view.refactor_gen.generate.as_mut().unwrap();
                        session.overrides = methods;
                        session.override_bases = snapshots.into_values().collect();
                        view.show_generate_checklist(checklist, window, cx);
                    }
                    Err(reason) if reason == UNRESOLVED_BASE => {
                        let session = view.refactor_gen.generate.as_mut().unwrap();
                        let index = session
                            .commands
                            .iter()
                            .position(|row| *row == Some(Command::Override))
                            .unwrap();
                        session.rows[index] = Item {
                            text: format!("{} · {reason}", Command::Override.title()),
                            enabled: false,
                        };
                        view.show_generate_menu(window, cx);
                    }
                    result => {
                        let reason = result
                            .err()
                            .unwrap_or_else(|| "No inherited methods to override".into());
                        view.close_popup(window, cx);
                        view.generate_failed(Command::Override, reason, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn generate_failed(&mut self, command: Command, message: String, cx: &mut Context<Self>) {
        let operation = match command {
            Command::Accessors => "generate accessors".into(),
            Command::TestFile => "open test file".into(),
            _ => command.title().to_lowercase(),
        };
        self.replace_dialog(Some(Dialog::notice(format!("Cannot {operation}"), message)));
        cx.notify();
    }

    fn apply_generate(
        &mut self,
        session: &Session,
        types: &HashMap<usize, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = session.current(self) else {
            return;
        };
        let Some(plan) = generate(
            doc.buffer.as_ref().unwrap(),
            &doc.selections,
            session.shape.as_ref().unwrap(),
            session.checklist.as_ref().unwrap(),
            doc.indentation(&self.settings),
            session.typescript,
            types,
        ) else {
            return;
        };
        self.apply_editor_transaction(plan.transaction, EditKind::Isolated, cx);
        if let Some(doc) = self.documents.get_mut(session.document)
            && doc.version != session.version
        {
            doc.snippet = SnippetSession::start(plan.stops, &doc.selections);
        }
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn render_generate(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        self.render_refactor_gen_list(
            List {
                id: "generate-popup",
                anchor: self.refactor_gen.generate.as_ref()?.anchor,
                placeholder: "Filter generation actions",
                mnemonic: |_| None,
                accept: Self::accept_generate,
            },
            a,
            window,
            cx,
        )
    }

    pub(crate) fn render_generate_members(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.refactor_gen.generate.as_ref()?;
        let checklist = session.checklist.as_ref()?;
        let popup = self.popup.as_ref()?;
        let (anchor, area) = self.caret_anchor_rect(session.anchor, window, cx)?;
        let s = &a.scales;
        let c = &a.theme.color;
        let ring = a.theme.shadow.popover.ring;
        let count = popup.state.items.len();
        let width = s
            .metric
            .refactor_gen_checklist_width
            .min(area.width - 2. * s.space.step_2);
        let room = [Side::Above, Side::Below]
            .map(|side| room(anchor, area, side, s.metric.anchored_gap, s.space.step_2));
        let controls = s.metric.toolbar_button_height + 2. * s.space.step_2 + s.border.hairline;
        let heading = s.metric.picker_row_height;
        let fits =
            ((room[0].max(room[1]) - controls - heading) / s.metric.picker_row_height) as usize;
        let height = count
            .min(fits.max(1))
            .min(s.metric.picker_max_rows as usize) as f32
            * s.metric.picker_row_height;
        let enabled = checklist.selected().next().is_some();
        let list = uniform_list(
            "generate-members-list",
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .map(|row| this.render_generate_member(row, cx))
                    .collect()
            }),
        )
        .w_full()
        .h(length(height))
        .track_scroll(&popup.scroll);
        let panel = div()
            .id("generate-checklist")
            .debug_selector(|| "generate-checklist".into())
            .w(length(width.max(0.)))
            .rounded(length(s.radius.md))
            .bg(color(c.surface_raised))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(ring.width))
            .border_color(color(ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(length(s.space.step_2))
                    .h(length(heading))
                    .flex()
                    .items_center()
                    .text_color(color(c.text_primary))
                    .child(checklist.command.title()),
            )
            .child(list)
            .child(
                div()
                    .p(length(s.space.step_2))
                    .border_t(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .flex()
                    .gap(length(s.space.step_1))
                    .child(
                        button("generate-all", "Select all", true, false, a).on_click(
                            cx.listener(|this, _, _, cx| this.set_all_generate_members(true, cx)),
                        ),
                    )
                    .child(
                        button("generate-none", "Select none", enabled, false, a).on_click(
                            cx.listener(|this, _, _, cx| this.set_all_generate_members(false, cx)),
                        ),
                    )
                    .child(div().flex_1())
                    .child(button("generate-ok", "OK", enabled, false, a).on_click(
                        cx.listener(|this, _, window, cx| this.insert_generate_members(window, cx)),
                    )),
            );
        Some(
            div()
                .absolute()
                .size_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(Self::dismiss_generate_members),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(Self::dismiss_generate_members),
                )
                .child(AnchoredLayer {
                    anchor,
                    area,
                    prefer: Side::Below,
                    gap: s.metric.anchored_gap,
                    margin: s.space.step_2,
                    bounds: self.refactor_gen.list_bounds.clone(),
                    child: panel.into_any_element(),
                })
                .into_any_element(),
        )
    }

    fn dismiss_generate_members(
        &mut self,
        _: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.close_popup(window, cx);
    }

    fn render_generate_member(&self, row: usize, cx: &Context<Self>) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let popup = &self.popup.as_ref().unwrap().state;
        let item = &popup.items[row];
        let checked = self.generate_checklist().unwrap().checked(row);
        div()
            .id(("generate-member", row))
            .debug_selector(move || format!("generate-member-{row}"))
            .w_full()
            .h(length(s.metric.picker_row_height))
            .px(length(s.space.step_2))
            .flex()
            .items_center()
            .gap(length(s.space.step_1))
            .text_size(length(s.typography.ui_sm.size))
            .text_color(color(if item.enabled {
                c.text_primary
            } else {
                c.text_disabled
            }))
            .when(popup.selected == Some(row), |el| {
                el.bg(color(c.fill_selected))
            })
            .when(item.enabled, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_generate_member(row, cx);
                    }))
            })
            .child(checkbox(
                "generate-member-checkbox",
                if checked { Check::On } else { Check::Off },
                item.enabled,
                a,
            ))
            .child(
                div()
                    .min_w(Pixels::ZERO)
                    .truncate()
                    .child(item.text.clone()),
            )
    }
}
