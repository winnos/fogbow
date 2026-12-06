use crate::{
    foundation::Foundation,
    state::{
        documents::DocumentId,
        lsp::{Answer, Query},
        symbols::{SymbolSession, distinct_targets},
        web_lsp::primary,
    },
    vue_bridge::{is_vue, script_position},
    web_completion::Target,
};
use futures::future::{Either, select};
use gpui::{AppContext, Context};

impl Foundation {
    fn framework_definition_target(&self, id: DocumentId) -> Option<Target<'_>> {
        if self.web_action_server_kind(id).is_some() {
            return self.language_action_target(id);
        }
        let doc = self.documents.get(id)?;
        let (kind, _) = primary(&doc.path)?;
        tempest_lsp::framework::name(kind)?;
        if is_vue(doc) && script_position(doc, doc.selections.selections[0].head)? {
            return self.vue_guest_target(id);
        }
        let (session, connection, key, server) = self.web_document_server_for(id, kind)?;
        Some(Target::new(
            session,
            connection,
            key,
            Some((server, connection.generation)),
        ))
    }

    pub(crate) fn framework_definition_generation(&self) -> Option<u64> {
        self.framework_definition_target(self.documents.active?)?
            .definition_generation()
    }

    pub(crate) fn start_framework_definition(&mut self, cx: &mut Context<Self>) -> bool {
        self.start_alias_definition(cx) || self.start_language_framework_definition(cx)
    }

    pub(crate) fn continue_framework_definition(&mut self, cx: &mut Context<Self>) {
        if !self.start_language_framework_definition(cx) && !self.start_web_definition(cx) {
            self.go_to_server_definition(cx);
        }
    }

    fn start_language_framework_definition(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        if self.web_action_server_kind(doc.id).is_none()
            && primary(&doc.path)
                .and_then(|(kind, _)| tempest_lsp::framework::name(kind))
                .is_none()
            && !self.web_lsp.angular.angular(&doc.path)
        {
            return false;
        }
        let id = doc.id;
        let starting_rust = self.rust_definition_can_start();
        self.sync_language_server(cx);
        self.sync_web_document_for_action(id, cx);
        let Some(doc) = self.documents.get(id) else {
            return false;
        };
        let byte = doc.selections.selections[0].head;
        let script = is_vue(doc) && script_position(doc, byte) == Some(true);
        let Some(target) = self
            .angular_definition_target(id)
            .or_else(|| self.framework_definition_target(id))
        else {
            return starting_rust && self.defer_starting_rust_definition(id);
        };
        let Some(generation) = target.definition_generation() else {
            return false;
        };
        let web_origin = self.web_action_server_kind(id).and(target.origin);
        let incoming = target.send(doc.version, Query::Definitions { byte });
        let Some(mut request) = self.navigation.request(&self.documents, generation) else {
            return false;
        };
        request.web_origin = web_origin;
        self.tooltips.hide_on_input();
        self.definition_pending += 1;
        cx.spawn(async move |this, cx| {
            let reply = match select(incoming, Box::pin(request.cancelled())).await {
                Either::Left((reply, _)) => Some(reply),
                Either::Right(_) => None,
            };
            let _ = this.update(cx, |this, cx| {
                this.definition_pending -= 1;
                cx.notify();
                if !this.definition_current(&request)
                    || this.project_switch_waiting
                    || reply.is_none()
                {
                    return;
                }
                let targets = match reply {
                    Some(Ok(Ok(Answer::Definitions(definitions)))) => distinct_targets(
                        definitions
                            .into_iter()
                            .map(|definition| definition.target)
                            .collect(),
                    ),
                    _ => Vec::new(),
                };
                if targets.is_empty() {
                    if !script && !this.start_web_definition(cx) {
                        this.go_to_server_definition(cx);
                    }
                } else if targets.len() == 1 {
                    this.navigate_symbol_target(request, targets.into_iter().next().unwrap(), cx);
                } else {
                    let root = this
                        .canonical_file_operation_root
                        .as_deref()
                        .unwrap_or(std::path::Path::new(""));
                    let mut symbols = Some(SymbolSession::targets(
                        targets,
                        request,
                        &this.documents,
                        root,
                    ));
                    let owner = cx.entity().downgrade();
                    cx.defer(move |cx| {
                        for handle in cx.windows() {
                            let _ = cx.update_window(handle, |_, window, cx| {
                                let _ = owner.update(cx, |view, cx| {
                                    if view.focus_handle.is_focused(window)
                                        && let Some(symbols) = symbols.take()
                                    {
                                        view.open_target_list(symbols, window, cx);
                                    }
                                });
                            });
                        }
                    });
                }
            });
        })
        .detach();
        true
    }
}

#[cfg(test)]
#[path = "framework_definition_tests.rs"]
mod framework_definition_tests;
