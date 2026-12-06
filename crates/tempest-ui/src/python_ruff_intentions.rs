use gpui::{Context, Window};
use tempest_lsp::{
    code_action::{Delivered, Purpose, Trigger},
    lifecycle::Encoding,
    sync::key_to_uri,
    web::ServerKind,
    workspace_edit::Operation,
};
use tempest_project::DocumentKey;
use tempest_text::Selection;

use crate::{
    foundation::Foundation,
    state::{
        actions::ActionContext,
        documents::DocumentId,
        lsp::{Answer, Query},
        quality_edit::{ComputedEdit, EditVersion, StepFailure, language_request_notice},
        refactor::{Sources, resolve_with_source},
    },
    theme_adapter::ThemeAdapter,
    web_completion::Target,
};

use super::IntentionsPopup;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Intention {
    document: DocumentId,
    key: DocumentKey,
    version: EditVersion,
    selection: Selection,
    origin: crate::state::completion::WebOrigin,
}

impl Foundation {
    fn ruff_intention(&self) -> Option<(Intention, Target<'_>, Encoding)> {
        let doc = self.documents.active()?;
        if doc.read_only_reason.is_some() || doc.view.is_some() || self.rename.holds(doc.id) {
            return None;
        }
        let version = self.quality_edit_version(doc.id)?;
        if !self.quality_edit_is_current(doc.id, version) {
            return None;
        }
        let (session, connection, key, server) =
            self.web_document_server_for(doc.id, ServerKind::Ruff)?;
        connection.capabilities.code_action.as_ref()?;
        let origin = (server, connection.generation);
        Some((
            Intention {
                document: doc.id,
                key: key.clone(),
                version,
                selection: *doc.selections.selections.first()?,
                origin,
            },
            Target::new(session, connection, key, Some(origin)),
            connection.encoding,
        ))
    }

    pub(crate) fn ruff_intention_action_context(&self, context: &mut ActionContext) {
        context.ruff_intention = self
            .documents
            .active
            .and_then(|id| self.web_document_server_for(id, ServerKind::Ruff))
            .is_some_and(|(_, connection, _, _)| connection.capabilities.code_action.is_some());
    }

    pub(super) fn open_ruff_intentions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(document) = self.documents.active else {
            return false;
        };
        if self.ruff_intention().is_none() {
            return false;
        }
        self.sync_web_document_for_action(document, cx);
        let Some((intention, target, _)) = self.ruff_intention() else {
            return false;
        };
        let incoming = target.send(
            intention.version.document,
            Query::CodeActions {
                range: intention.selection.range(),
                only: vec!["quickfix".into()],
                trigger: Trigger::Invoked,
            },
        );
        self.close_completion();
        self.close_signature();
        let mut popup = IntentionsPopup::new(
            document,
            intention.selection.head,
            cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
        );
        popup.window = Some(window.window_handle());
        popup.ruff = Some(intention);
        popup.fetch = Some(cx.spawn(async move |this, cx| {
            let response = incoming.await;
            let _ = this.update(cx, |this, cx| {
                if this.ensure_current_ruff_intentions(cx) != Some(true) {
                    return;
                }
                this.intentions
                    .as_mut()
                    .unwrap()
                    .fetch
                    .take()
                    .unwrap()
                    .detach();
                match response {
                    Ok(Ok(Answer::CodeActions(mut actions))) => {
                        actions.retain(|action| {
                            action.is_supported()
                                && action.kind.as_deref().is_some_and(|kind| {
                                    kind == "quickfix" || kind.starts_with("quickfix.")
                                })
                        });
                        if actions.is_empty() {
                            this.close_intentions(cx);
                        } else {
                            this.adopt_intentions(actions, cx);
                        }
                    }
                    Ok(Err(error)) => {
                        this.close_intentions(cx);
                        this.intention_failed(language_request_notice(&error), cx);
                    }
                    _ => this.close_intentions(cx),
                }
            });
        }));
        self.intentions = Some(popup);
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    pub(super) fn ensure_current_ruff_intentions(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let intention = self.intentions.as_ref()?.ruff.as_ref()?;
        let current = self
            .ruff_intention()
            .is_some_and(|(current, _, _)| current == *intention);
        if !current {
            self.close_intentions(cx);
        }
        Some(current)
    }

    pub(super) fn accept_ruff_intention(&mut self, cx: &mut Context<Self>) -> bool {
        let popup = self.intentions.as_ref().unwrap();
        if popup.ruff.is_none() {
            return false;
        }
        let Some(action) = popup
            .list
            .selected()
            .and_then(|row| row.choices.first())
            .cloned()
        else {
            return true;
        };
        let Some((intention, target, encoding)) = self.ruff_intention() else {
            return true;
        };
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return true;
        };
        let sources = Sources::capture(&self.documents, |key| {
            self.web_document_version_for(ServerKind::Ruff, key)
        });
        // Resolve inline or deferred text edits without executing a server command.
        let incoming = target.send(
            intention.version.document,
            Query::Deliver {
                action,
                purpose: Purpose::Preview,
            },
        );
        let Intention {
            document,
            key,
            version,
            ..
        } = intention;
        self.intentions.as_mut().unwrap().fetch = Some(cx.spawn(async move |this, cx| {
            let edit = match incoming.await {
                Ok(Ok(Answer::Delivered(Delivered::Edit { edit, source, .. }))) => cx
                    .background_executor()
                    .spawn(async move {
                        let uri = key_to_uri(&key).map_err(|error| language_request_notice(&error))?;
                        if edit.operations.iter().any(|operation| {
                            !matches!(operation, Operation::Edit { uri: target, .. } if target == &uri)
                        }) {
                            return Err("This action would change other files".into());
                        }
                        let plan = resolve_with_source(&edit, encoding, &sources, &root, source)
                            .map_err(|_| "Ruff returned an invalid or stale edit")?;
                        if !plan.conflicts.is_empty() {
                            return Err("Ruff's edit needs confirmation or conflicts with the document".into());
                        }
                        let changes = plan.files.into_iter().flat_map(|file| file.changes).collect();
                        Ok(ComputedEdit::new(version, changes))
                    })
                    .await,
                Ok(Err(error)) => Err(language_request_notice(&error)),
                _ => Err("Ruff did not return a document edit".into()),
            };
            let _ = this.update(cx, |this, cx| {
                if this.ensure_current_ruff_intentions(cx) != Some(true) {
                    return;
                }
                this.intentions.as_mut().unwrap().fetch.take().unwrap().detach();
                this.close_intentions(cx);
                let result = edit.and_then(|edit| {
                    this.break_edit_run();
                    this.apply_quality_edit(document, edit, cx).map_err(|error| match error {
                        StepFailure::Stale => "The document changed before Ruff's fix arrived".into(),
                        StepFailure::Failed(reason) | StepFailure::Unavailable(reason) | StepFailure::NotApplicable(reason) => reason,
                    })
                });
                if let Err(reason) = result {
                    this.intention_failed(reason, cx);
                }
            });
        }));
        true
    }
}

#[cfg(test)]
#[path = "python_ruff_intentions_tests.rs"]
mod tests;
