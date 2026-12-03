//! Hover requests for the primary web session use the editor's existing card.
use crate::{
    foundation::Foundation,
    state::{
        documents::DocumentId,
        hover::WordKey,
        lsp::{Command, HoverAnswer, Query, Session},
    },
    web_lsp::{Incoming, receive_with_tailwind},
};
use gpui::BackgroundExecutor;
use tokio::sync::oneshot;

impl Foundation {
    pub(crate) fn web_hover_available(&self, id: DocumentId) -> bool {
        if let Some(doc) = self.documents.get(id)
            && crate::vue_bridge::is_vue(doc)
            && crate::vue_bridge::script_position(doc, doc.selections.selections[0].head)
                != Some(false)
        {
            return self
                .vue_guest_target(id)
                .is_some_and(|target| target.supports_hover());
        }
        if let Some(doc) = self.documents.get(id)
            && [
                self.inline_angular_target(id, doc.selections.selections[0].head),
                self.external_angular_target(id),
            ]
            .into_iter()
            .flatten()
            .any(|target| target.supports_hover())
        {
            return true;
        }
        self.web_document_server(id)
            .is_some_and(|(_, connection, _, _)| connection.capabilities.hover)
            || self
                .tailwind_document_server(id)
                .is_some_and(|(_, connection, _, _)| connection.capabilities.hover)
    }

    pub(crate) fn request_web_hover(&self, key: &WordKey) -> Option<Incoming> {
        let (session, connection, document_key, _) = self.web_document_server(key.document)?;
        request(session, connection, document_key, key)
    }

    pub(crate) fn hover_routes(&self, key: &WordKey) -> [Option<Incoming>; 2] {
        let primary = if self
            .documents
            .get(key.document)
            .is_some_and(|doc| crate::state::web_lsp::primary(&doc.path).is_some())
        {
            self.request_web_hover(key)
        } else {
            self.lsp_session
                .as_ref()
                .zip(self.lsp_status.connection.as_ref())
                .zip(self.lsp_attached.get(&key.document))
                .and_then(|((session, connection), doc)| request(session, connection, doc, key))
        };
        let secondary = self
            .tailwind_document_server(key.document)
            .and_then(|(session, connection, doc, _)| request(session, connection, doc, key));
        [primary, secondary]
    }
}

fn request(
    session: &Session,
    connection: &tempest_lsp::lifecycle::Connection,
    document: &tempest_project::DocumentKey,
    key: &WordKey,
) -> Option<Incoming> {
    if !connection.capabilities.hover {
        return None;
    }
    let (reply, incoming) = oneshot::channel();
    session.send(Command::Request {
        key: Some(document.clone()),
        version: key.version,
        generation: connection.generation,
        query: Query::Hover {
            byte: key.range.start,
        },
        reply,
    });
    Some(incoming)
}

pub(crate) async fn merge_hover(
    routes: [Option<Incoming>; 2],
    invoked: bool,
    executor: BackgroundExecutor,
) -> Option<HoverAnswer> {
    let (primary, secondary) = receive_with_tailwind(
        routes,
        &executor,
        |reply| crate::hover::hover_answer(reply, invoked),
        |_| true,
    )
    .await;
    merge_answers(primary, secondary)
}

pub(crate) fn merge_answers(
    primary: Option<HoverAnswer>,
    secondary: Option<HoverAnswer>,
) -> Option<HoverAnswer> {
    let Some(mut primary) = primary else {
        return secondary;
    };
    if let Some(secondary) = secondary {
        primary.contents.extend(secondary.contents);
    }
    Some(primary)
}
