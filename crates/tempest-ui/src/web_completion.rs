//! Primary web completion capability and resolve routing.
use crate::{
    foundation::Foundation,
    state::{
        completion::List,
        documents::{Document, DocumentId},
        lsp::Session,
        web_lsp::primary,
    },
};
use tempest_lsp::{capabilities::CompletionOptions, lifecycle::ServerId};
use tempest_project::DocumentKey;

impl Foundation {
    pub(crate) fn web_completion_available(&self, doc: &Document) -> bool {
        self.composition().is_none()
            && doc.syntax.pending_command.is_none()
            && doc.completion.pending.is_none()
            && doc.read_only_reason.is_none()
            && self.completion_options(doc.id).is_some()
    }

    pub(crate) fn completion_options(&self, id: DocumentId) -> Option<&CompletionOptions> {
        if primary(&self.documents.get(id)?.path).is_some() {
            return self
                .web_document_server(id)?
                .1
                .capabilities
                .completion
                .as_ref();
        }
        self.lsp_status
            .connection
            .as_ref()?
            .capabilities
            .completion
            .as_ref()
    }

    pub(crate) fn completion_can_resolve(&self, id: DocumentId, list: &List) -> bool {
        if let Some(origin) = list.web_origin {
            return self
                .web_document_server(id)
                .is_some_and(|(_, connection, _, server)| {
                    server == origin
                        && connection.generation == list.ticket.generation
                        && connection
                            .capabilities
                            .completion
                            .as_ref()
                            .is_some_and(|options| options.resolve)
                });
        }
        self.documents
            .get(id)
            .is_some_and(|doc| primary(&doc.path).is_none())
            && self
                .completion_options(id)
                .is_some_and(|options| options.resolve)
    }

    pub(crate) fn completion_target(
        &self,
        id: DocumentId,
        origin: Option<ServerId>,
    ) -> Option<(&Session, Option<DocumentKey>, Option<ServerId>)> {
        if primary(&self.documents.get(id)?.path).is_some() {
            let (session, _, key, server) = self.web_document_server(id)?;
            return origin
                .is_none_or(|origin| origin == server)
                .then(|| (session, Some(key.clone()), Some(server)));
        }
        origin.is_none().then_some((
            self.lsp_session.as_ref()?,
            self.lsp_attached.get(&id).cloned(),
            None,
        ))
    }
}

pub(crate) fn scene_answer(
    version: u64,
    labels: &[&str],
    kind: u32,
) -> crate::state::lsp::CompletionAnswer {
    use crate::state::lsp::{
        Additional, CompletionAnswer, ItemAnswer, ItemPayload, ItemRanges, MainEdit,
    };
    CompletionAnswer {
        version,
        items: labels
            .iter()
            .map(|&label| ItemAnswer {
                payload: ItemPayload {
                    label: label.into(),
                    label_detail: None,
                    label_description: None,
                    kind,
                    detail: None,
                    documentation: None,
                    deprecated: false,
                    preselect: false,
                    sort_text: None,
                    filter_text: label.into(),
                    insert: label.into(),
                    snippet: false,
                    edit_text: None,
                    raw: std::sync::Arc::new(serde_json::json!({"label": label})),
                },
                ranges: ItemRanges {
                    version,
                    main: MainEdit::Default { invalid: false },
                    additional: Additional::Valid(Vec::new()),
                },
            })
            .collect(),
        incomplete: false,
        truncated: false,
    }
}
