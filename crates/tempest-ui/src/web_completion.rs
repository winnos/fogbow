//! Primary web completion capability and resolve routing.
use crate::{
    foundation::Foundation,
    state::{
        completion::{List, WebOrigin},
        documents::{Document, DocumentId},
        lsp::{Command, ItemPayload, Query, Session},
        web_lsp::primary,
    },
    web_lsp::Incoming,
};
use tempest_lsp::{
    capabilities::CompletionOptions, completion::Trigger, hover::MarkupKind, lifecycle::Connection,
};
use tempest_project::DocumentKey;
use tempest_syntax::structure::TailwindContext;
use tokio::sync::oneshot;

pub(crate) fn tailwind_trigger_only(ch: char) -> bool {
    matches!(ch, ' ' | '-' | ':' | '/' | '!' | '[' | ']' | '(')
}

pub(crate) fn completion_swatch(item: &ItemPayload) -> Option<tempest_syntax::color::Rgba> {
    let doc = item.documentation.as_ref()?;
    (item.kind == 16 && doc.kind == MarkupKind::PlainText && doc.text.starts_with("#"))
        .then(|| tempest_syntax::color::parse(&doc.text))
        .flatten()
}

pub(crate) struct Target<'a> {
    pub(crate) session: &'a Session,
    pub(crate) connection: &'a Connection,
    pub(crate) key: Option<&'a DocumentKey>,
    pub(crate) origin: Option<WebOrigin>,
}

impl<'a> Target<'a> {
    pub(crate) fn new(
        session: &'a Session,
        connection: &'a Connection,
        key: &'a DocumentKey,
        origin: Option<WebOrigin>,
    ) -> Self {
        Self {
            session,
            connection,
            key: Some(key),
            origin,
        }
    }
}

impl Target<'_> {
    pub(crate) fn send(&self, version: u64, query: Query) -> Incoming {
        let (reply, incoming) = oneshot::channel();
        self.session.send(Command::Request {
            key: self.key.cloned(),
            version,
            generation: self.connection.generation,
            query,
            reply,
        });
        incoming
    }

    pub(crate) fn supports_hover(&self) -> bool {
        self.connection.capabilities.hover
    }

    pub(crate) fn definition_generation(&self) -> Option<u64> {
        self.connection
            .capabilities
            .definition
            .then_some(u64::from(self.connection.process_id))
    }

    fn completion(&self) -> Option<&CompletionOptions> {
        self.connection.capabilities.completion.as_ref()
    }
}

impl Foundation {
    pub(crate) fn web_completion_available(&self, doc: &Document) -> bool {
        self.composition().is_none()
            && doc.syntax.pending_command.is_none()
            && doc.completion.pending.is_none()
            && doc.read_only_reason.is_none()
            && self.completion_options(doc.id).is_some()
    }

    pub(crate) fn completion_options(&self, id: DocumentId) -> Option<&CompletionOptions> {
        self.primary_completion_target(id)
            .and_then(|target| target.connection.capabilities.completion.as_ref())
            .or_else(|| {
                self.external_angular_target(id)?
                    .connection
                    .capabilities
                    .completion
                    .as_ref()
            })
            .or_else(|| {
                self.tailwind_document_server(id)?
                    .1
                    .capabilities
                    .completion
                    .as_ref()
            })
    }

    pub(crate) fn completion_can_resolve(&self, id: DocumentId, list: &List, item: u32) -> bool {
        if list
            .payload
            .get(item as usize)
            .is_some_and(|item| item.raw.is_null())
        {
            return false;
        }
        self.completion_target(id, list.origin_at(item))
            .is_some_and(|target| target.completion().is_some_and(|options| options.resolve))
    }

    fn primary_completion_target(&self, id: DocumentId) -> Option<Target<'_>> {
        let doc = self.documents.get(id)?;
        if let Some(target) = self.inline_angular_target(id, doc.selections.selections[0].head) {
            return Some(target);
        }
        if crate::vue_bridge::is_vue(doc)
            && crate::vue_bridge::script_position(doc, doc.selections.selections[0].head)?
        {
            return self.vue_guest_target(id);
        }
        if primary(&self.documents.get(id)?.path).is_some() {
            let (session, connection, key, server) = self.web_document_server(id)?;
            return Some(Target {
                session,
                connection,
                key: Some(key),
                origin: Some((server, connection.generation)),
            });
        }
        Some(Target {
            session: self.lsp_session.as_ref()?,
            connection: self.lsp_status.connection.as_ref()?,
            key: Some(self.lsp_attached.get(&id)?),
            origin: None,
        })
    }

    fn tailwind_completion_target(&self, id: DocumentId) -> Option<Target<'_>> {
        let (session, connection, key, server) = self.tailwind_document_server(id)?;
        Some(Target {
            session,
            connection,
            key: Some(key),
            origin: Some((server, connection.generation)),
        })
    }

    pub(crate) fn completion_target(
        &self,
        id: DocumentId,
        origin: Option<WebOrigin>,
    ) -> Option<Target<'_>> {
        self.primary_completion_target(id)
            .filter(|target| target.origin == origin)
            .or_else(|| {
                self.tailwind_completion_target(id)
                    .filter(|target| target.origin == origin)
            })
            .or_else(|| {
                self.angular_target(id)
                    .filter(|target| target.origin == origin)
            })
    }

    pub(crate) fn tailwind_context(&self, doc: &Document, byte: usize) -> Option<TailwindContext> {
        self.tailwind_document_server(doc.id)?;
        let language = crate::state::tailwind::language(&doc.path)?;
        Some(tempest_syntax::structure::tailwind_trigger_context(
            doc.syntax.tree(doc.version)?,
            doc.buffer.as_ref()?,
            byte,
            matches!(language, "css" | "less" | "scss"),
            tempest_lsp::web::TAILWIND_CLASS_ATTRIBUTES,
        ))
    }

    pub(crate) fn completion_has_trigger(&self, id: DocumentId, ch: char) -> bool {
        self.completion_targets(id)
            .into_iter()
            .chain([self.external_angular_target(id)])
            .flatten()
            .any(|target| {
                target
                    .completion()
                    .is_some_and(|options| options.trigger.contains(&ch))
            })
    }

    pub(crate) fn angular_completion(
        &self,
        id: DocumentId,
        trigger: Trigger,
    ) -> Option<Target<'_>> {
        self.external_angular_target(id).filter(|target| {
            target.completion().is_some_and(|options| {
            !matches!(trigger, Trigger::Character(ch) if !options.trigger.contains(&ch))
        })
        })
    }

    fn completion_targets(&self, id: DocumentId) -> [Option<Target<'_>>; 2] {
        [
            self.primary_completion_target(id),
            self.tailwind_completion_target(id),
        ]
    }

    pub(crate) fn completion_routes(
        &self,
        id: DocumentId,
        trigger: Trigger,
        context: TailwindContext,
    ) -> [Option<Target<'_>>; 2] {
        let [primary, tailwind] = self.completion_targets(id);
        let supports = |target: &Target, ch| {
            target
                .completion()
                .is_some_and(|options| options.trigger.contains(&ch))
        };
        if let Trigger::Character(ch) = trigger {
            let tailwind =
                tailwind.filter(|target| context != TailwindContext::Other && supports(target, ch));
            let primary = primary.filter(|target| {
                supports(target, ch)
                    && !(tailwind.is_some()
                        && context == TailwindContext::ClassAttribute
                        && tailwind_trigger_only(ch))
            });
            [primary, tailwind]
        } else {
            [primary, tailwind].map(|target| target.filter(|target| target.completion().is_some()))
        }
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

pub(crate) fn tailwind_scene_answer(
    version: u64,
    colors: impl IntoIterator<Item = (String, [u8; 3])>,
) -> crate::state::lsp::CompletionAnswer {
    use tempest_lsp::hover::Markup;
    let mut answer = scene_answer(version, &[], 16);
    for (label, [r, g, b]) in colors {
        let mut item = scene_answer(version, &[&label], 16).items.pop().unwrap();
        item.payload.documentation = Some(Markup {
            kind: MarkupKind::PlainText,
            text: format!("#{r:02x}{g:02x}{b:02x}"),
        });
        answer.items.push(item);
    }
    answer
}
