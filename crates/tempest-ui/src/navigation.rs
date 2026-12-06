//! Definition replies and disk reads complete off the UI thread, then recheck the origin.
use crate::{
    document_view::ConfiguredOpen,
    foundation::Foundation,
    state::{
        actions::ActionId,
        lsp::{Command, DefinitionTarget},
        navigation::Request,
    },
};
use gpui::{AppContext, Context};

#[derive(Default)]
pub(crate) enum DefinitionScene {
    #[default]
    Start,
    OpenOrigin,
    Waiting(crate::state::documents::DocumentId),
    Done,
}
impl Foundation {
    /// The main scene reaches its read-only tab through the same request as F12.
    pub fn arrange_main_definition(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.definition_scene {
            DefinitionScene::Start
                if self.document_scene_ready
                    && self.documents_ready()
                    && self.active_diagnostic_codes() == ["6133", "2322"] =>
            {
                if let Some(id) = self
                    .documents
                    .tabs
                    .iter()
                    .find(|doc| doc.name() == "bad-utf8.ts")
                    .map(|doc| doc.id)
                {
                    self.close_document(id, cx);
                }
                if let Some(root) = &self.project_root {
                    self.open_document(root.join("uses-pkg.ts"), cx);
                    self.definition_scene = DefinitionScene::OpenOrigin;
                }
            }
            DefinitionScene::OpenOrigin
                if self.documents_ready() && self.language_server_settled() =>
            {
                if let Some(doc) = self
                    .documents
                    .active()
                    .filter(|doc| doc.name() == "uses-pkg.ts")
                {
                    let id = doc.id;
                    let source = doc.buffer.as_ref().unwrap().to_string();
                    if let Some(byte) = source.rfind("createSourceFile") {
                        self.select_at(byte, false, false, cx);
                        if self.go_to_definition(cx) {
                            self.definition_scene = DefinitionScene::Waiting(id);
                        }
                    }
                }
            }
            DefinitionScene::Waiting(origin)
                if !self.definition_pending()
                    && self.documents.active().is_some_and(|doc| {
                        doc.id != origin
                            && doc.read_only_reason.is_some()
                            && doc.path.extension().is_some_and(|ext| ext == "ts")
                    }) =>
            {
                self.close_document(origin, cx);
                if let Some(id) = self
                    .documents
                    .tabs
                    .iter()
                    .find(|doc| doc.name() == "store.ts")
                    .map(|doc| doc.id)
                {
                    self.switch_document(id, window, cx);
                    self.definition_scene = DefinitionScene::Done;
                }
            }
            _ => (),
        }
        matches!(self.definition_scene, DefinitionScene::Done)
    }

    pub fn go_to_definition(&mut self, cx: &mut Context<Self>) -> bool {
        if !ActionId::GoToDefinition
            .spec()
            .enabled(&self.action_context(), true)
            || self.menu.is_some()
        {
            return false;
        }
        self.flush_pending_command(cx);
        self.break_edit_run();
        if self.start_python_definition(cx) {
            return true;
        }
        if self.defer_starting_rust_action(cx, |this, cx| {
            this.go_to_definition(cx);
        }) {
            return true;
        }
        if self.start_framework_definition(cx) {
            return true;
        }
        if self.start_web_definition(cx) {
            return true;
        }
        self.go_to_server_definition(cx)
    }

    pub(crate) fn go_to_server_definition(&mut self, cx: &mut Context<Self>) -> bool {
        self.sync_language_server(cx);
        let Some(id) = self.documents.active else {
            return false;
        };
        let stylesheet = self
            .documents
            .get(id)
            .is_some_and(|doc| tempest_syntax::css_index::is_stylesheet(&doc.path));
        if stylesheet {
            self.sync_web_document_for_action(id, cx);
        }
        let Some(doc) = self.documents.get(id) else {
            return false;
        };
        let (session, connection, key, generation) = if stylesheet {
            let Some((session, connection, key, _)) = self.web_document_server(id) else {
                return false;
            };
            if !connection.capabilities.definition {
                return false;
            }
            (session, connection, key, u64::from(connection.process_id))
        } else {
            let Some(target) = self
                .language_action_target(id)
                .filter(|target| target.origin.is_none())
            else {
                return false;
            };
            let Some(key) = target.key else {
                return false;
            };
            (
                target.session,
                target.connection,
                key,
                target.connection.generation,
            )
        };
        let (reply, incoming) = tokio::sync::oneshot::channel();
        session.send(Command::Definition {
            key: key.clone(),
            byte: doc.selections.selections[0].head,
            version: doc.version,
            generation: connection.generation,
            reply,
        });
        let Some(request) = self.navigation.request(&self.documents, generation) else {
            return false;
        };
        self.definition_pending += 1;
        let measured = crate::measurement::record(|m| {
            m.definition_requests
                .push((crate::measurement::now(), None));
            m.definition_requests.len() - 1
        });
        self.tooltips.hide_on_input();
        let root = self.project_root.clone();
        cx.spawn(async move |this, cx| {
            let outcome =
                match futures::future::select(Box::pin(incoming), Box::pin(request.cancelled()))
                    .await
                {
                    futures::future::Either::Left((result, _)) => Some(result),
                    futures::future::Either::Right(_) => None,
                };
            match outcome {
                Some(Ok(Ok(Some(target)))) => {
                    let needs_read = this
                        .update(cx, |this, cx| {
                            if !this.definition_current(&request) {
                                return false;
                            }
                            if this
                                .documents
                                .tabs
                                .iter()
                                .any(|doc| doc.key() == Some(&target.key))
                            {
                                this.finish_definition(&request, &target, None, cx);
                                false
                            } else {
                                true
                            }
                        })
                        .unwrap_or(false);
                    if needs_read {
                        let path = target.key.path().to_owned();
                        let opened = cx
                            .background_executor()
                            .spawn(async move { crate::document_view::read_document(path, root) })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if !this.definition_current(&request) {
                                return;
                            }
                            match opened {
                                Ok(opened) => {
                                    this.finish_definition(&request, &target, Some(opened), cx);
                                }
                                Err(error) => {
                                    this.dialog = Some(crate::state::dialog::Dialog::notice(
                                        "Could not open definition".into(),
                                        error.to_string(),
                                    ));
                                    cx.notify();
                                }
                            }
                        });
                    }
                }
                Some(Ok(Err(error))) => eprintln!("tempest-definition-failed: {error}"),
                _ => (),
            }
            let _ = this.update(cx, |this, cx| {
                this.definition_pending -= 1;
                if let Some(index) = measured {
                    crate::measurement::record(|m| {
                        m.definition_requests[index].1 = Some(crate::measurement::now())
                    });
                }
                cx.notify();
            });
        })
        .detach();
        true
    }
    pub fn go_to_type_definition(&mut self, cx: &mut Context<Self>) -> bool {
        self.go_to_locations(
            tempest_lsp::locations::Kind::TypeDefinition,
            ActionId::GoToTypeDefinition,
            cx,
        )
    }
    pub fn go_to_implementation(&mut self, cx: &mut Context<Self>) -> bool {
        self.go_to_locations(
            tempest_lsp::locations::Kind::Implementation,
            ActionId::GoToImplementation,
            cx,
        )
    }
    fn go_to_locations(
        &mut self,
        kind: tempest_lsp::locations::Kind,
        action: ActionId,
        cx: &mut Context<Self>,
    ) -> bool {
        if !action.spec().enabled(&self.action_context(), true) || self.menu.is_some() {
            return false;
        }
        self.flush_pending_command(cx);
        self.break_edit_run();
        self.go_to_locations_at(kind, None, cx)
    }

    pub(crate) fn go_to_locations_at(
        &mut self,
        kind: tempest_lsp::locations::Kind,
        declaration: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sync_language_server(cx);
        let Some(connection) = self.lsp_status.connection.as_ref() else {
            return false;
        };
        let Some(request) = self
            .navigation
            .request(&self.documents, connection.generation)
        else {
            return false;
        };
        let doc = self.documents.active().unwrap();
        let origin = declaration.map(|(byte, start)| {
            (
                doc.key().unwrap().clone(),
                doc.buffer.as_ref().unwrap().clone(),
                byte,
                start,
            )
        });
        let (reply, incoming) = tokio::sync::oneshot::channel();
        self.lsp_session.as_ref().unwrap().send(Command::Request {
            key: Some(doc.key().unwrap().clone()),
            version: doc.version,
            generation: request.generation,
            query: crate::state::lsp::Query::Locations {
                kind,
                byte: declaration.map_or(doc.selections.selections[0].head, |(byte, _)| byte),
            },
            reply,
        });
        self.definition_pending += 1;
        self.tooltips.hide_on_input();
        let root = self.project_root.clone();
        cx.spawn(async move |this, cx| {
            let outcome =
                match futures::future::select(Box::pin(incoming), Box::pin(request.cancelled()))
                    .await
                {
                    futures::future::Either::Left((result, _)) => Some(result),
                    futures::future::Either::Right(_) => None,
                };
            #[cfg(test)]
            if LOCATION_HOLD.with(|hold| hold.get()) {
                LOCATION_ARRIVED.with(|arrived| arrived.set(true));
                while LOCATION_HOLD.with(|hold| hold.get()) {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1))
                        .await;
                }
            }
            let target = match outcome {
                Some(Ok(Ok(crate::state::lsp::Answer::Locations(targets)))) => {
                    let mut targets = crate::state::symbols::distinct_targets(targets);
                    if let Some((key, buffer, byte, start)) = origin {
                        targets.retain(|target| {
                            if target.key != key {
                                return true;
                            }
                            let target = target.encoding.byte(&buffer, target.position);
                            target != byte && target != start
                        });
                    }
                    if targets.len() > 1 {
                        let request = request.clone();
                        let _ = this.update(cx, |this, cx| {
                            let symbols = crate::state::symbols::SymbolSession::targets(
                                targets,
                                request,
                                &this.documents,
                                this.canonical_file_operation_root
                                    .as_deref()
                                    .or(this.project_root.as_deref())
                                    .unwrap_or(std::path::Path::new("")),
                            );
                            let owner = cx.entity().downgrade();
                            cx.defer(move |cx| {
                                let mut symbols = Some(symbols);
                                for handle in cx.windows() {
                                    let _ = cx.update_window(handle, |_, window, cx| {
                                        let _ = owner.update(cx, |this, cx| {
                                            if this.focus_handle.is_focused(window)
                                                && let Some(symbols) = symbols.take()
                                            {
                                                this.open_target_list(symbols, window, cx);
                                            }
                                        });
                                    });
                                }
                            });
                        });
                        None
                    } else {
                        targets.into_iter().next()
                    }
                }
                None => None,
                _ => {
                    location_failed();
                    None
                }
            };
            match target {
                Some(target) => {
                    let needs_read = this
                        .update(cx, |this, cx| {
                            if !this.definition_current(&request) {
                                return false;
                            }
                            if this
                                .documents
                                .tabs
                                .iter()
                                .any(|doc| doc.key() == Some(&target.key))
                            {
                                this.finish_location(&request, &target, None, cx);
                                false
                            } else {
                                true
                            }
                        })
                        .unwrap_or(false);
                    if needs_read {
                        let path = target.key.path().to_owned();
                        let executor = cx.background_executor().clone();
                        let opened = executor
                            .clone()
                            .spawn(async move {
                                #[cfg(test)]
                                LOCATION_READS
                                    .lock()
                                    .unwrap()
                                    .push((path.clone(), executor.is_main_thread()));
                                crate::document_view::read_document(path, root)
                            })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if !this.definition_current(&request) {
                                return;
                            }
                            match opened {
                                Ok(opened) => {
                                    this.finish_location(&request, &target, Some(opened), cx);
                                }
                                Err(error) => {
                                    this.dialog = Some(crate::state::dialog::Dialog::notice(
                                        "Could not open definition".into(),
                                        error.to_string(),
                                    ));
                                    cx.notify();
                                }
                            }
                        });
                    }
                }
                _ => (),
            }
            let _ = this.update(cx, |this, cx| {
                this.definition_pending -= 1;
                cx.notify();
            });
        })
        .detach();
        true
    }
    pub fn definition_pending(&self) -> bool {
        self.definition_pending != 0
    }
    pub(crate) fn definition_current(&self, request: &Request) -> bool {
        self.dialog.is_none()
            && self.menu.is_none()
            && self.navigation.current(
                request,
                &self.documents,
                self.definition_generation(request),
            )
    }
    pub(crate) fn definition_generation(&self, request: &Request) -> Option<u64> {
        if let Some(origin) = request.web_origin {
            return self
                .language_action_target(self.documents.active?)
                .filter(|target| target.origin == Some(origin))?
                .definition_generation();
        }
        if let Some(generation) = self
            .documents
            .active
            .and_then(|id| self.angular_definition_target(id))
            .and_then(|target| target.definition_generation())
            .filter(|generation| *generation == request.generation)
        {
            return Some(generation);
        }
        if request.generation != crate::web_definition::LOCAL_DEFINITION_GENERATION
            && self.documents.active().is_some_and(|doc| {
                crate::state::web_lsp::primary(&doc.path)
                    .is_some_and(|(kind, _)| kind == tempest_lsp::web::ServerKind::Python)
            })
        {
            return self.python_definition_generation();
        }
        if request.generation != crate::web_definition::LOCAL_DEFINITION_GENERATION
            && let Some(generation) = self.framework_definition_generation()
        {
            return Some(generation);
        }
        if request.generation == crate::web_definition::LOCAL_DEFINITION_GENERATION {
            self.canonical_file_operation_root
                .as_ref()
                .map(|_| request.generation)
        } else if let Some(doc) = self.documents.active()
            && tempest_syntax::css_index::is_stylesheet(&doc.path)
        {
            self.web_document_server(doc.id)
                .map(|(_, connection, _, _)| u64::from(connection.process_id))
        } else {
            self.lsp_status
                .connection
                .as_ref()
                .map(|connection| connection.generation)
        }
    }
    pub(crate) fn activate_configured_navigation(
        &mut self,
        key: &tempest_project::DocumentKey,
        opened: Option<ConfiguredOpen>,
    ) -> Option<crate::state::documents::DocumentId> {
        if self.project_switch_waiting {
            return None;
        }
        match opened {
            Some((opened, config)) => {
                let opened_key = opened.disk.key().clone();
                let already_open = self.documents.tabs.iter().any(|doc| {
                    doc.buffer.is_some()
                        && (doc.matches_file_path(key.path()) || doc.key() == Some(&opened_key))
                });
                let id = self.documents.activate_navigation(key, Some(opened));
                self.documents.configure_open(&opened_key, config);
                if !already_open && let Some(id) = id {
                    self.reconcile_document_bookmarks(id);
                }
                id
            }
            None => self.documents.activate_navigation(key, None),
        }
    }
    fn finish_definition(
        &mut self,
        request: &Request,
        target: &DefinitionTarget,
        opened: Option<ConfiguredOpen>,
        cx: &mut Context<Self>,
    ) {
        if !self.definition_current(request) {
            return;
        }
        if self.rename_destination_reserved(target.key.path()) {
            let request = request.clone();
            let target = target.clone();
            self.open_after_rename(move |view, cx| {
                view.finish_definition(&request, &target, opened, cx)
            });
            return;
        }
        self.sync_navigation_history();
        let origin = crate::state::navigation::Location::active(&self.documents);
        let Some(id) = self.activate_configured_navigation(&target.key, opened) else {
            return;
        };
        let buffer = self.documents.get(id).unwrap().buffer.as_ref().unwrap();
        let byte = target.encoding.byte(buffer, target.position);
        if let Some(origin) = origin {
            self.history.jumped(
                origin,
                crate::state::navigation::Location {
                    key: target.key.clone(),
                    byte,
                },
            );
        }
        self.place_navigation(id, byte, cx);
    }
    fn finish_location(
        &mut self,
        request: &Request,
        target: &DefinitionTarget,
        opened: Option<ConfiguredOpen>,
        cx: &mut Context<Self>,
    ) {
        if !self.definition_current(request) {
            return;
        }
        self.finish_definition(request, target, opened, cx);
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        self.close_signature();
        self.notify_selection_changed(cx);
    }
    pub(crate) fn navigate_symbol_target(
        &mut self,
        request: Request,
        target: DefinitionTarget,
        cx: &mut Context<Self>,
    ) {
        if !self.definition_current(&request) {
            return;
        }
        self.flush_pending_command(cx);
        if self
            .documents
            .tabs
            .iter()
            .any(|doc| doc.key() == Some(&target.key))
        {
            self.finish_location(&request, &target, None, cx);
            return;
        }
        let root = self.project_root.clone();
        self.definition_pending += 1;
        cx.spawn(async move |this, cx| {
            let path = target.key.path().to_owned();
            let executor = cx.background_executor().clone();
            let opened = executor
                .clone()
                .spawn(async move {
                    #[cfg(test)]
                    LOCATION_READS
                        .lock()
                        .unwrap()
                        .push((path.clone(), executor.is_main_thread()));
                    crate::document_view::read_document(path, root)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.definition_current(&request) {
                    match opened {
                        Ok(opened) => {
                            this.finish_location(&request, &target, Some(opened), cx);
                        }
                        Err(error) => {
                            this.dialog = Some(crate::state::dialog::Dialog::notice(
                                "Could not open definition".into(),
                                error.to_string(),
                            ));
                        }
                    }
                }
                this.definition_pending -= 1;
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn place_navigation(
        &mut self,
        id: crate::state::documents::DocumentId,
        byte: usize,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_syntax(cx);
        let doc = self.documents.get_mut(id).unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let byte = crate::state::input::landing(buffer, byte);
        doc.selections = tempest_text::SelectionSet::caret(byte);
        doc.history.break_group();
        doc.viewport.borrow_mut().reveal_caret = true;
        self.ensure_active_tab_visible();
        self.reset_caret(cx);
        self.request_syntax(id, Vec::new(), cx);
        self.sync_language_server(cx);
        cx.notify();
    }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
thread_local! { static LOCATION_FAILURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
fn location_failed() {
    #[cfg(test)]
    LOCATION_FAILURES.with(|n| n.set(n.get() + 1));
    eprintln!("tempest-lsp-failed: navigation request did not complete");
}

#[cfg(test)]
pub(crate) static LOCATION_READS: std::sync::Mutex<Vec<(std::path::PathBuf, bool)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
thread_local! {
    static LOCATION_HOLD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LOCATION_ARRIVED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
