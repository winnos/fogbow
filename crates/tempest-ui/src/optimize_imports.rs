//! Organize imports through the existing language-session code-action path.
use gpui::{AsyncApp, Context, Div, Stateful, Task, WeakEntity, prelude::*};
use tempest_lsp::{
    code_action::{Delivered, Purpose, Trigger},
    command::Command as FollowupCommand,
    lifecycle::{Encoding, ServerId},
    rpc::Error,
    sync::path_to_uri,
    workspace_edit::{Operation, WorkspaceEdit},
};
use tempest_project::DocumentKey;
use tempest_text::{Buffer, Change, UndoGroupToken};
use tokio::sync::oneshot;

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        documents::DocumentId,
        lsp::{Answer, Command, Query, workspace_edit_offsets},
        quality_edit::{ComputedEdit, EditVersion, StepFailure, changed_lines},
        reformat::apply_text_edits,
    },
};

const REMOVE_UNUSED: &str = "source.removeUnusedImports.ts";
const ORGANIZE: &str = "source.organizeImports";
const UNAVAILABLE: &str = "The TypeScript server cannot optimize imports in this file";
const CHANGED: &str = "The file changed before Optimize Imports finished";
const OTHER_FILES: &str = "Optimize Imports was not applied: it would change other files";
const INLINE_REQUIRED: &str = "Optimize Imports requires an inline document edit from the server";

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    if ActionId::OptimizeImports.spec().enabled(context, true) {
        element.on_action(cx.listener(|this, _: &actions::OptimizeImports, _, cx| {
            this.optimize_imports(cx);
        }))
    } else {
        element
    }
}

struct Target {
    document: DocumentId,
    key: DocumentKey,
    uri: String,
    epoch: u64,
    server: ServerId,
    generation: u64,
    encoding: Encoding,
    permitted: Box<dyn Fn(&Foundation) -> bool>,
}

impl Target {
    fn check(&self, view: &Foundation, version: EditVersion) -> Result<(), StepFailure> {
        if !(self.permitted)(view)
            || view.lsp_epoch != self.epoch
            || view.lsp_status.server != Some(self.server)
            || !view
                .lsp_status
                .connection
                .as_ref()
                .is_some_and(|connection| connection.generation == self.generation)
            || !view.quality_edit_is_current(self.document, version)
            || view.lsp_attached.get(&self.document) != Some(&self.key)
            || !view.documents.get(self.document).is_some_and(|doc| {
                doc.key() == Some(&self.key) && doc.read_only_reason.is_none() && doc.view.is_none()
            })
            || view.rename.holds(self.document)
            || view.code_quality.is_shutting_down()
        {
            Err(StepFailure::Stale)
        } else {
            Ok(())
        }
    }

    fn request(
        &self,
        view: &Foundation,
        version: EditVersion,
        query: Query,
    ) -> Result<oneshot::Receiver<Result<Answer, Error>>, StepFailure> {
        self.check(view, version)?;
        let session = view.lsp_session.as_ref().ok_or(StepFailure::Stale)?;
        let (reply, incoming) = oneshot::channel();
        session.send(Command::Request {
            key: Some(self.key.clone()),
            version: version.document,
            generation: self.generation,
            query,
            reply,
        });
        Ok(incoming)
    }

    async fn organize_imports_edit(
        &self,
        version: EditVersion,
        kind: &str,
        this: &WeakEntity<Foundation>,
        cx: &mut AsyncApp,
    ) -> Result<(ComputedEdit, Option<FollowupCommand>), StepFailure> {
        let (snapshot, incoming) = this
            .update(cx, |view, cx| {
                view.sync_language_server(cx);
                let snapshot = view
                    .documents
                    .get(self.document)
                    .and_then(|doc| doc.server_snapshot())
                    .ok_or(StepFailure::Stale)?;
                let incoming = self.request(
                    view,
                    version,
                    Query::CodeActions {
                        range: 0..snapshot.len_bytes(),
                        only: vec![kind.into()],
                        trigger: Trigger::Invoked,
                    },
                )?;
                Ok((snapshot, incoming))
            })
            .map_err(|_| StepFailure::Stale)??;
        let Answer::CodeActions(actions) = answer(incoming).await? else {
            return Err(StepFailure::Failed(
                "Unexpected code-action response".into(),
            ));
        };
        let action = actions.into_iter().find(|action| {
            action.kind.as_deref().is_some_and(|value| {
                value == kind
                    || value
                        .strip_prefix(kind)
                        .is_some_and(|tail| tail.starts_with('.'))
            })
        });
        let (changes, followup) = if let Some(action) = action {
            // Deliver can execute a command for apply-only actions. This
            // command must inspect the edit before allowing any changes.
            if action.edit.is_none() {
                return Err(StepFailure::Failed(INLINE_REQUIRED.into()));
            }
            let (incoming, protocol) = this
                .update(cx, |view, _| {
                    let incoming = self.request(
                        view,
                        version,
                        Query::Deliver {
                            action,
                            purpose: Purpose::Apply,
                        },
                    )?;
                    let protocol = view
                        .lsp_versions
                        .get(&(self.server, self.key.clone()))
                        .filter(|(local, _)| *local == version.document)
                        .map(|(_, protocol)| *protocol);
                    Ok((incoming, protocol))
                })
                .map_err(|_| StepFailure::Stale)??;
            let Answer::Delivered(delivered) = answer(incoming).await? else {
                return Err(StepFailure::Failed(
                    "Unexpected code-action delivery".into(),
                ));
            };
            let uri = self.uri.clone();
            let encoding = self.encoding;
            cx.background_executor()
                .spawn(async move { local_changes(&snapshot, &uri, protocol, encoding, delivered) })
                .await?
        } else {
            (Vec::new(), None)
        };
        Ok((ComputedEdit::new(version, changes), followup))
    }
}

async fn answer(result: oneshot::Receiver<Result<Answer, Error>>) -> Result<Answer, StepFailure> {
    match result.await {
        Ok(Ok(Answer::Stale)) | Err(_) => Err(StepFailure::Stale),
        Ok(Err(error)) => Err(StepFailure::Failed(format!(
            "Could not optimize imports. {}",
            crate::state::quality_edit::language_request_notice(&error)
        ))),
        Ok(Ok(answer)) => Ok(answer),
    }
}

fn local_changes(
    snapshot: &Buffer,
    uri: &str,
    protocol_version: Option<i32>,
    encoding: Encoding,
    delivered: Delivered,
) -> Result<(Vec<Change>, Option<FollowupCommand>), StepFailure> {
    let (edit, followup) = match delivered {
        Delivered::Edit { edit, .. } => (edit, None),
        Delivered::EditThenCommand { edit, command, .. } => (edit, Some(command)),
        Delivered::Held | Delivered::PreviewUnavailable => {
            return Err(StepFailure::Failed(INLINE_REQUIRED.into()));
        }
    };
    let WorkspaceEdit {
        operations,
        annotations,
    } = edit;
    let mut edits = Vec::new();
    for operation in operations {
        match operation {
            Operation::Edit {
                uri: target,
                version,
                edits: batch,
            } => {
                if target != uri {
                    return Err(StepFailure::Failed(OTHER_FILES.into()));
                }
                if version.is_some() && version != protocol_version {
                    return Err(StepFailure::Stale);
                }
                if batch.iter().any(|edit| {
                    edit.annotation.as_ref().is_some_and(|id| {
                        annotations
                            .get(id)
                            .is_none_or(|entry| entry.needs_confirmation)
                    })
                }) {
                    return Err(StepFailure::Failed(
                        "Optimize Imports requires confirmation for this edit".into(),
                    ));
                }
                edits.extend(batch);
            }
            Operation::Create { .. }
            | Operation::Rename { .. }
            | Operation::Delete { .. }
            | Operation::AnnotatedResource { .. } => {
                return Err(StepFailure::Failed(OTHER_FILES.into()));
            }
        }
    }
    let offsets =
        workspace_edit_offsets(snapshot, encoding, edits.iter().map(|edit| edit.range))
            .ok_or_else(|| StepFailure::Failed("Invalid Optimize Imports edit range".into()))?;
    let mut changes = offsets
        .into_iter()
        .zip(edits)
        .map(|(range, edit)| Change::new(range, edit.new_text))
        .collect::<Vec<_>>();
    changes.sort_by_key(|change| (change.range.start, change.range.end));
    let output = apply_text_edits(snapshot, &changes)
        .map_err(|error| StepFailure::Failed(error.to_string()))?;
    Ok((changed_lines(snapshot, &output.to_string()), followup))
}

impl Foundation {
    /// Run the import passes for a document. Each applied pass reports the updated
    /// undo token synchronously so a save pipeline can keep its last safe snapshot.
    /// Dropping the task cancels the pending pass and leaves applied edits undoable.
    pub(crate) fn organize_imports(
        &mut self,
        document: DocumentId,
        cx: &mut Context<Self>,
        applied: impl FnMut(&mut Self, UndoGroupToken) + 'static,
    ) -> Task<Result<(), StepFailure>> {
        self.organize_imports_while(document, cx, |_| true, applied)
    }

    pub(crate) fn organize_imports_while(
        &mut self,
        document: DocumentId,
        cx: &mut Context<Self>,
        permitted: impl Fn(&Self) -> bool + 'static,
        mut applied: impl FnMut(&mut Self, UndoGroupToken) + 'static,
    ) -> Task<Result<(), StepFailure>> {
        self.sync_language_server(cx);
        let unavailable = || Task::ready(Err(StepFailure::Unavailable(UNAVAILABLE.into())));
        let Some(doc) = self.documents.get(document) else {
            return unavailable();
        };
        let Some(key) = doc
            .key()
            .filter(|key| self.lsp_attached.get(&document) == Some(*key))
        else {
            return unavailable();
        };
        let (Some(mut version), Some(connection), Some(server), Ok(uri)) = (
            self.quality_edit_version(document),
            self.lsp_status.connection.as_ref(),
            self.lsp_status.server,
            path_to_uri(key.path()),
        ) else {
            return unavailable();
        };
        if self.server_trust() != Some(true) || connection.capabilities.code_action.is_none() {
            return unavailable();
        }
        let target = Target {
            document,
            key: key.clone(),
            uri,
            epoch: self.lsp_epoch,
            server,
            generation: connection.generation,
            encoding: connection.encoding,
            permitted: Box::new(permitted),
        };
        let remove_unused = connection
            .capabilities
            .code_action_kinds
            .iter()
            .any(|kind| kind == REMOVE_UNUSED);
        if !remove_unused && let Some(session) = &self.lsp_session {
            session.send(Command::Trace(format!(
                "Optimize Imports skipped removal because the server does not advertise {REMOVE_UNUSED}"
            )));
        }

        cx.spawn(async move |this, cx| {
            let mut group = None;
            for kind in remove_unused
                .then_some(REMOVE_UNUSED)
                .into_iter()
                .chain([ORGANIZE])
            {
                let (edit, followup) = target
                    .organize_imports_edit(version, kind, &this, cx)
                    .await?;
                let changed = edit.has_changes();
                (version, group) = this
                    .update(cx, |view, cx| {
                        target.check(view, version)?;
                        let next = view.apply_joined_quality_edit(document, edit, group, cx)?;
                        let version = view
                            .quality_edit_version(document)
                            .ok_or(StepFailure::Stale)?;
                        if next != group
                            && let Some(token) = next
                        {
                            applied(view, token);
                        }
                        Ok((version, next))
                    })
                    .map_err(|_| StepFailure::Stale)??;
                if let Some(command) = followup.filter(|_| changed) {
                    let incoming = this
                        .update(cx, |view, _| {
                            target.request(
                                view,
                                version,
                                Query::Followup {
                                    command,
                                    owner_id: 0,
                                },
                            )
                        })
                        .map_err(|_| StepFailure::Stale)??;
                    answer(incoming).await?;
                }
            }
            Ok(())
        })
    }

    fn optimize_imports(&mut self, cx: &mut Context<Self>) {
        if !ActionId::OptimizeImports
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        let Some(document) = self.documents.active else {
            return;
        };
        self.break_edit_run();
        let task = self.organize_imports(document, cx, |_, _| {});
        let epoch = self.lsp_epoch;
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.lsp_epoch != epoch || view.code_quality.is_shutting_down() {
                    return;
                }
                match result {
                    Ok(()) => (),
                    Err(StepFailure::Stale) => view.quality_notice(CHANGED.into(), cx),
                    Err(
                        StepFailure::Unavailable(reason)
                        | StepFailure::Failed(reason)
                        | StepFailure::NotApplicable(reason),
                    ) => {
                        view.quality_notice(reason, cx);
                    }
                }
            });
        })
        .detach();
    }
}
