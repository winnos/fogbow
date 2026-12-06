use futures::future::{Either, select};
use gpui::{AppContext, Context};
use tempest_lsp::web::ServerKind;

use crate::{
    foundation::Foundation,
    state::{
        documents::DocumentId,
        lsp::{Answer, Query},
        symbols::{SymbolSession, distinct_targets},
        web_lsp::primary,
    },
    web_completion::Target,
};

impl Foundation {
    fn python_definition_target(&self, id: DocumentId) -> Option<Target<'_>> {
        let doc = self.documents.get(id)?;
        if primary(&doc.path)?.0 != ServerKind::Python {
            return None;
        }
        let (session, connection, key, server) =
            self.web_document_server_for(id, ServerKind::Python)?;
        Some(Target::new(
            session,
            connection,
            key,
            Some((server, connection.generation)),
        ))
    }

    pub(crate) fn python_definition_generation(&self) -> Option<u64> {
        self.python_definition_target(self.documents.active?)?
            .definition_generation()
    }

    pub(crate) fn start_python_definition(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.documents.active.filter(|&id| {
            self.documents.get(id).is_some_and(|doc| {
                primary(&doc.path).is_some_and(|(kind, _)| kind == ServerKind::Python)
            })
        }) else {
            return false;
        };
        self.sync_language_server(cx);
        self.sync_web_document_for_action(id, cx);
        let Some(target) = self.python_definition_target(id) else {
            return false;
        };
        let Some(generation) = target.definition_generation() else {
            return false;
        };
        let doc = self.documents.get(id).unwrap();
        let incoming = target.send(
            doc.version,
            Query::Definitions {
                byte: doc.selections.selections[0].head,
            },
        );
        let Some(request) = self.navigation.request(&self.documents, generation) else {
            return false;
        };
        self.tooltips.hide_on_input();
        self.definition_pending += 1;
        cx.spawn(async move |this, cx| {
            let answer = match select(incoming, Box::pin(request.cancelled())).await {
                Either::Left((Ok(Ok(Answer::Definitions(definitions))), _)) => Some(definitions),
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                this.definition_pending -= 1;
                cx.notify();
                if !this.definition_current(&request) || this.project_switch_waiting {
                    return;
                }
                let Some(definitions) = answer else {
                    return;
                };
                let targets = distinct_targets(
                    definitions
                        .into_iter()
                        .map(|definition| definition.target)
                        .collect(),
                );
                match targets.len() {
                    0 => (),
                    1 => this.navigate_symbol_target(
                        request,
                        targets.into_iter().next().unwrap(),
                        cx,
                    ),
                    _ => {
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
                                            && view.definition_current(&symbols.origin)
                                            && !view.project_switch_waiting
                                        {
                                            view.open_target_list(symbols, window, cx);
                                        }
                                    });
                                });
                            }
                        });
                    }
                }
            });
        })
        .detach();
        true
    }
}
