//! Hover requests for the primary web session use the editor's existing card.
use crate::{
    foundation::Foundation,
    state::{
        documents::DocumentId,
        hover::WordKey,
        lsp::{Answer, Command, Query},
    },
};
use tempest_lsp::rpc::Error;
use tokio::sync::oneshot;

impl Foundation {
    pub(crate) fn web_hover_available(&self, id: DocumentId) -> bool {
        self.web_document_server(id)
            .is_some_and(|(_, connection, _, _)| connection.capabilities.hover)
    }

    pub(crate) fn request_web_hover(
        &self,
        key: &WordKey,
    ) -> Option<oneshot::Receiver<Result<Answer, Error>>> {
        let (session, connection, document_key, _) = self.web_document_server(key.document)?;
        if !connection.capabilities.hover {
            return None;
        }
        let (reply, incoming) = oneshot::channel();
        session.send(Command::Request {
            key: Some(document_key.clone()),
            version: key.version,
            generation: connection.generation,
            query: Query::Hover {
                byte: key.range.start,
            },
            reply,
        });
        Some(incoming)
    }
}
