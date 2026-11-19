//! Definition replies and disk reads complete off the UI thread, then recheck the origin.
use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        lsp::{Command, DefinitionTarget},
        navigation::Request,
    },
};
use gpui::Context;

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
        self.break_edit_run();
        self.sync_language_server(cx);
        let connection = self.lsp_status.connection.as_ref().unwrap();
        let Some(request) = self
            .navigation
            .request(&self.documents, connection.generation)
        else {
            return false;
        };
        let doc = self.documents.active().unwrap();
        let (reply, incoming) = tokio::sync::oneshot::channel();
        self.lsp_session
            .as_ref()
            .unwrap()
            .send(Command::Definition {
                key: doc.key().unwrap().clone(),
                byte: doc.selections.selections[0].head,
                version: doc.version,
                generation: request.generation,
                reply,
            });
        self.definition_pending += 1;
        let measured = crate::measurement::record(|m| {
            m.definition_requests
                .push((crate::measurement::now(), None));
            m.definition_requests.len() - 1
        });
        self.tooltips.hide_on_input();
        cx.spawn(async move |this, cx| {
            match incoming.await {
                Ok(Ok(Some(target))) => {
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
                            .spawn(async move {
                                tempest_project::open_file_with_limit(
                                    path,
                                    crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes,
                                )
                            })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if !this.definition_current(&request) {
                                return;
                            }
                            match opened {
                                Ok(opened) => {
                                    this.finish_definition(&request, &target, Some(opened), cx)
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
                Ok(Err(error)) => eprintln!("tempest-definition-failed: {error}"),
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
    pub fn definition_pending(&self) -> bool {
        self.definition_pending != 0
    }
    fn definition_current(&self, request: &Request) -> bool {
        self.dialog.is_none()
            && self.menu.is_none()
            && self.navigation.current(
                request,
                &self.documents,
                self.lsp_status.connection.as_ref().map(|c| c.generation),
            )
    }
    fn finish_definition(
        &mut self,
        request: &Request,
        target: &DefinitionTarget,
        opened: Option<tempest_project::OpenedFile>,
        cx: &mut Context<Self>,
    ) {
        if !self.definition_current(request) {
            return;
        }
        // A tree open may still own the canonical target's loading slot; keep
        // the access policy chosen by its creator when completing that read.
        if opened.is_none()
            && !self
                .documents
                .tabs
                .iter()
                .any(|doc| doc.key() == Some(&target.key))
        {
            return;
        }
        self.documents.request_navigation(&target.key);
        if let Some(opened) = opened
            && let Some(id) = self.documents.active
        {
            self.documents.complete_open(id, Ok(opened));
        }
        let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
        else {
            return;
        };
        let Some(buffer) = &doc.buffer else {
            return;
        };
        let byte = target.encoding.byte(buffer, target.position);
        doc.selections = tempest_text::SelectionSet::caret(byte);
        doc.history.break_group();
        doc.viewport.borrow_mut().reveal_caret = true;
        let id = doc.id;
        self.ensure_active_tab_visible();
        self.reset_caret(cx);
        self.request_syntax(id, Vec::new(), cx);
        self.sync_language_server(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
