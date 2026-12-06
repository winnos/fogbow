//! Apply workspace edits and route multi-file history through the workbench.
use crate::{
    foundation::Foundation,
    refactor_preview::RefactorPreview,
    state::{
        actions::{ActionContext, ActionId},
        dialog::{Choice, Dialog},
        documents::{DocumentId, Documents},
        focus::FocusRegion,
        intention_bulb::Target,
        lsp::{ApplyOwner, ApplyResponder, Event, workspace_edit_offsets},
        refactor::{
            Application, Conflict, Direction, EditPlan, Entry, FsOp, SourceVersions, Sources,
            resolve,
        },
    },
};
use gpui::{Context, Task, Window};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};
use tempest_lsp::{
    code_action::EditSource,
    lifecycle::Encoding,
    sync::{Position, Range},
};
use tempest_text::Change;

#[derive(Clone)]
pub(crate) struct ExtractRename {
    target: Target,
    position: Position,
    changes: Vec<Change>,
    field_members: Option<Arc<[String]>>,
}

impl ExtractRename {
    pub(crate) fn new(target: Target, position: Position, plan: &EditPlan) -> Option<Self> {
        let changes = plan
            .files
            .iter()
            .find(|file| file.key.path() == target.key.path())?
            .changes
            .clone();
        Some(Self {
            target,
            position,
            changes,
            field_members: None,
        })
    }

    pub(crate) fn with_field_members(mut self, names: Vec<String>) -> Self {
        self.field_members = Some(names.into());
        self
    }

    fn applies_to(&self, plan: &EditPlan) -> bool {
        plan.files
            .iter()
            .any(|file| file.key.path() == self.target.key.path() && file.changes == self.changes)
    }

    fn begin(self, view: &mut Foundation, from_preview: bool, cx: &mut Context<Foundation>) {
        if from_preview && view.dock.maximized() {
            // Closing the preview keeps the maximized dock in control of focus.
            return;
        }
        let Some(target) = view.rename_target() else {
            return;
        };
        if target.document != self.target.document
            || target.key != self.target.key
            || target.epoch != self.target.epoch
            || target.generation != self.target.generation
        {
            return;
        }
        let document = view.documents.active().unwrap();
        let Some(buffer) = document.buffer.as_ref() else {
            return;
        };
        let Some(range) = workspace_edit_offsets(
            buffer,
            Encoding::Utf16,
            std::iter::once(Range {
                start: self.position,
                end: self.position,
            }),
        )
        .and_then(|offsets| offsets.into_iter().next()) else {
            return;
        };
        let version = document.history.version();
        if view
            .workspace_history
            .candidate(target.document, version, Direction::Undo)
            .is_none()
        {
            return;
        }
        let preview = crate::state::dock::ToolWindowId::RefactorPreview;
        if from_preview
            && view.focus.owns(FocusRegion::Dock)
            && view.dock.focused_side(&view.focus) == Some(view.dock.side_of(preview))
            && view.dock.showing(preview)
        {
            view.focus.set(FocusRegion::Editor);
        }
        view.begin_extract_rename(
            range.start,
            version,
            view.workspace_history.revision(),
            self.field_members,
            cx,
        );
    }
}

pub(crate) struct Origin {
    pub(crate) label: String,
    pub(crate) preview: bool,
    pub(crate) continuation: Option<ExtractRename>,
    pub(crate) continue_history: Option<u64>,
    pub(crate) followup: Option<(Target, tempest_lsp::command::Command)>,
    held: Option<HeldEdit>,
    pub(crate) tree_rename: Option<crate::file_ops::TreeRename>,
    pub(crate) warn_copy_imports: bool,
    pub(crate) history: HistoryMark,
    pub(crate) open_created: Option<(DocumentId, PathBuf)>,
    pub(crate) atomic_preview: bool,
    pub(crate) client_followup: Option<(Target, tempest_lsp::code_action::ClientFollowup)>,
}

pub(crate) enum HistoryMark {
    Refactor,
    Revert,
}

struct HeldEdit {
    owner: ApplyOwner,
    target: Target,
    responder: ApplyResponder,
    members: Vec<DocumentId>,
}

impl HeldEdit {
    fn has_closed_member(&self, documents: &Documents) -> bool {
        self.members.iter().any(|id| documents.get(*id).is_none())
    }
}

pub(crate) struct PendingAction {
    pub(crate) id: u64,
    pub(crate) target: Rc<Target>,
    pub(crate) versions: Rc<SourceVersions>,
    pub(crate) continue_history: Option<u64>,
    pub(crate) task: Task<()>,
}

impl Origin {
    pub(crate) fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            preview: false,
            continuation: None,
            continue_history: None,
            followup: None,
            held: None,
            tree_rename: None,
            warn_copy_imports: false,
            history: HistoryMark::Refactor,
            open_created: None,
            atomic_preview: false,
            client_followup: None,
        }
    }

    fn answer(&mut self, result: Result<(), &str>) {
        if let Some(held) = self.held.take() {
            answer(held.responder, result);
        }
    }

    pub(crate) fn is_held(&self) -> bool {
        self.held.is_some()
    }
}

#[derive(Default)]
pub(crate) struct RefactorState {
    prompt: Option<Prompt>,
    pub(crate) applying: bool,
    paths: Vec<PathBuf>,
    documents: Vec<DocumentId>,
    pub(crate) pending_action: Option<PendingAction>,
    pub(crate) preview: Option<RefactorPreview>,
    pub(crate) request_id: u64,
    #[cfg(test)]
    after_disk_write: Option<fn(&mut Foundation, &mut Context<Foundation>)>,
    #[cfg(test)]
    pub(crate) defer_preview_dock_close: bool,
}

enum Prompt {
    Replay(Direction),
    ReplayOthers(Direction),
}

impl RefactorState {
    pub(crate) fn dismiss_prompt(&mut self) {
        self.prompt = None;
    }

    pub(crate) fn cancel_pending_preview(&mut self) {
        self.clear_preview();
        self.pending_action = None;
    }

    fn clear_preview(&mut self) {
        self.preview = None;
        self.request_id += 1;
    }
}

impl Foundation {
    pub(crate) fn refactor_sources(&self) -> Sources {
        Sources::capture(&self.documents, |key| {
            self.lsp_versions
                .get(&(self.lsp_status.server?, key.clone()))
                .copied()
        })
    }

    pub(crate) fn action_document_is_live(&self, target: &Target) -> bool {
        if self.web_action_server_kind(target.document).is_some() {
            return self.intentions_connection(target).is_some();
        }
        self.lsp_epoch == target.epoch
            && self
                .lsp_status
                .connection
                .as_ref()
                .is_some_and(|c| c.generation == target.generation)
            && self
                .documents
                .get(target.document)
                .is_some_and(|doc| doc.key() == Some(&target.key))
    }

    pub(crate) fn invalidate_held_preview(&mut self) {
        let origin_closed = self
            .refactor
            .pending_action
            .as_ref()
            .is_some_and(|pending| !self.action_document_is_live(&pending.target));
        let preview_invalid = self.refactor.preview.as_ref().is_some_and(|preview| {
            preview
                .origin
                .as_ref()
                .and_then(|origin| origin.held.as_ref())
                .is_some_and(|held| {
                    !held.responder.is_pending() || held.has_closed_member(&self.documents)
                })
        });
        if origin_closed || preview_invalid {
            self.refactor.cancel_pending_preview();
        }
    }

    pub(crate) fn receive_apply_edit(&mut self, event: Event, cx: &mut Context<Self>) {
        if let Event::ApplyEdit { responder, .. } = event {
            responder.respond(Ok(serde_json::json!({
                "applied": false, "failureReason": "No current refactoring command is awaiting edits"
            })));
            return;
        }
        let Event::HeldApplyEdit {
            server,
            encoding,
            label,
            edit,
            responder,
            owner,
            ..
        } = event
        else {
            return;
        };
        let Some(pending) = self.refactor.pending_action.as_ref().filter(|pending| {
            let target = &pending.target;
            owner.owner_id == pending.id
                && owner.key == target.key
                && owner.generation == target.generation
                && owner.version == target.version
                && self.action_document_is_live(target)
                && self
                    .documents
                    .get(target.document)
                    .is_some_and(|doc| doc.version == owner.version)
        }) else {
            answer(
                responder,
                Err("No current refactoring command is awaiting edits"),
            );
            return;
        };
        let versions = pending.versions.clone();
        let target = (*pending.target).clone();
        let continue_history = pending.continue_history;
        let Some(root) = self.canonical_file_operation_root.clone() else {
            answer(responder, Err("No project is open"));
            return;
        };
        let mut origin = Origin::new(label.unwrap_or_else(|| "Refactor".into()));
        origin.continue_history = continue_history;
        origin.held = Some(HeldEdit {
            owner,
            target,
            responder,
            members: Vec::new(),
        });
        if self.refactor_blocked(&mut origin, cx) {
            return;
        }
        self.refactor.clear_preview();
        let request_id = self.refactor.request_id;
        cx.notify();
        let sources = Sources::capture(&self.documents, |key| {
            self.lsp_versions.get(&(server, key.clone())).copied()
        })
        .at_request(&versions, None);
        let open_paths: Vec<_> = self
            .documents
            .tabs
            .iter()
            .filter_map(|doc| doc.key().map(|key| (doc.id, key.clone())))
            .collect();
        let task = cx
            .background_executor()
            .spawn(async move { resolve(&edit, encoding, &sources, &root) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.refactor.request_id != request_id {
                    return;
                }
                if let Ok(plan) = &result {
                    let members = &mut origin.held.as_mut().unwrap().members;
                    members.extend(plan.files.iter().filter_map(|file| match file.target {
                        crate::state::refactor::Target::Open { id, .. } => Some(id),
                        _ => None,
                    }));
                    let paths: Vec<_> = plan.ops.iter().flat_map(resource_paths).collect();
                    members.extend(open_paths.into_iter().filter_map(|(id, key)| {
                        paths
                            .iter()
                            .any(|path| key.path().starts_with(path))
                            .then_some(id)
                    }));
                }
                if this.refactor_blocked(&mut origin, cx) {
                    return;
                }
                match result {
                    Ok(mut plan) => {
                        plan.source = EditSource::HeldApplyEdit;
                        this.start_refactor_ready(plan, origin, false, cx);
                    }
                    Err(error) => this.refactor_failed(origin, error.to_string(), cx),
                }
            });
        })
        .detach();
    }

    pub(crate) fn start_refactor(
        &mut self,
        plan: EditPlan,
        mut origin: Origin,
        cx: &mut Context<Self>,
    ) {
        if self.refactor_blocked(&mut origin, cx) {
            return;
        }
        self.start_refactor_ready(plan, origin, false, cx);
    }

    fn start_refactor_ready(
        &mut self,
        mut plan: EditPlan,
        origin: Origin,
        gate_held: bool,
        cx: &mut Context<Self>,
    ) {
        let record_dock_open = self
            .refactor
            .preview
            .as_ref()
            .is_none_or(|panel| panel.record_dock_open);
        if origin.is_held() {
            self.refactor.clear_preview();
        } else {
            self.refactor.cancel_pending_preview();
        }
        plan.label.clone_from(&origin.label);
        // The planner's non-blocking conflict rows are change confirmations.
        if origin.preview
            || origin.is_held()
            || ((origin.tree_rename.is_some() || plan.is_tree_copy()) && !plan.conflicts.is_empty())
            || plan.conflicts.iter().any(|row| !row.blocking)
        {
            if gate_held {
                self.finish_refactor_gate();
            }
            self.refactor.preview = Some(RefactorPreview::new(plan, origin, record_dock_open));
            cx.notify();
            return;
        }
        if plan.has_blocking_conflict() {
            if gate_held {
                self.finish_refactor_gate();
            }
            self.refactor_failed(origin, conflict_text(&plan.conflicts), cx);
            return;
        }
        self.apply_refactor_ready(plan, origin, false, cx);
    }

    fn refactor_blocked(&mut self, origin: &mut Origin, cx: &mut Context<Self>) -> bool {
        if origin
            .held
            .as_ref()
            .is_some_and(|held| held.has_closed_member(&self.documents))
        {
            origin.answer(Err("A document in the refactoring preview closed"));
            return true;
        }
        if origin.held.as_ref().is_some_and(|held| {
            !held.responder.is_pending()
                || !self.action_document_is_live(&held.target)
                || self
                    .refactor
                    .pending_action
                    .as_ref()
                    .is_none_or(|pending| *pending.target != held.target)
                || self
                    .documents
                    .get(held.target.document)
                    .is_none_or(|doc| doc.version != held.owner.version)
        }) {
            origin.answer(Err("The refactoring request is no longer current"));
            return true;
        }
        if self.file_operation
            || self.tree_edit.is_some()
            || self.pending_project.is_some()
            || self.project_switch_waiting
            || self.quit_started
            || self.save_batch.is_some()
            || self.dialog.is_some()
        {
            origin.answer(Err("Another file operation is in progress"));
            self.refactor_busy_notice(cx);
            return true;
        }
        if self.composition().is_some() {
            origin.answer(Err("Text composition is in progress"));
            return true;
        }
        false
    }

    pub(crate) fn refactor_busy_notice(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_none() {
            self.replace_dialog(Some(Dialog::notice(
                "File operation in progress".into(),
                "Try again after the current operation completes.".into(),
            )));
            cx.notify();
        }
    }

    pub(crate) fn refactor_path_busy(&self, path: &Path) -> bool {
        if !self.refactor.applying {
            return false;
        }
        let canonical = self
            .project_root
            .as_ref()
            .zip(self.canonical_file_operation_root.as_ref())
            .and_then(|(root, canonical)| path.strip_prefix(root).ok().map(|p| canonical.join(p)));
        let path = canonical.as_deref().unwrap_or(path);
        self.refactor
            .paths
            .iter()
            .any(|member| path.starts_with(member))
    }

    pub(crate) fn refactor_document_busy(&self, id: DocumentId) -> bool {
        self.refactor.documents.contains(&id)
    }

    pub(crate) fn active_refactor_document_busy(&self) -> bool {
        self.documents
            .active
            .is_some_and(|id| self.refactor_document_busy(id))
    }

    pub(crate) fn run_refactor_gated_tree_action(
        &mut self,
        id: ActionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.refactor.applying {
            self.clear_menu(cx);
            self.refactor_busy_notice(cx);
        } else {
            self.run_menu_action(id, window, cx);
        }
    }

    pub(crate) fn quit_when_refactor_idle(&mut self, cx: &mut Context<Self>) {
        if self.refactor.applying {
            self.refactor_busy_notice(cx);
        } else {
            self.request_quit(cx);
        }
    }

    pub(crate) fn apply_refactor(
        &mut self,
        plan: EditPlan,
        mut origin: Origin,
        from_preview: bool,
        cx: &mut Context<Self>,
    ) {
        if self.refactor_blocked(&mut origin, cx) {
            if from_preview {
                self.refactor.preview = None;
                cx.notify();
            }
            return;
        }
        self.apply_refactor_ready(plan, origin, from_preview, cx);
    }

    fn apply_refactor_ready(
        &mut self,
        plan: EditPlan,
        mut origin: Origin,
        from_preview: bool,
        cx: &mut Context<Self>,
    ) {
        if origin.followup.is_some() && !plan.ops.is_empty() {
            self.refactor_failed(
                origin,
                "A follow-up command for resource changes is unsupported".into(),
                cx,
            );
            return;
        }
        if origin.is_held()
            && let Some(revision) = origin.continue_history
            && !self
                .workspace_history
                .can_continue_plan(revision, &plan, &self.documents)
        {
            self.refactor.preview = None;
            self.refactor_failed(
                origin,
                "The follow-up edits cannot join the original undo entry".into(),
                cx,
            );
            return;
        }
        self.file_operation = true;
        self.refactor.applying = true;
        self.clear_menu(cx);
        let resources: Vec<_> = plan.ops.iter().flat_map(resource_paths).cloned().collect();
        self.refactor.paths = plan
            .files
            .iter()
            .map(|file| file.key.path().to_owned())
            .chain(resources.iter().cloned())
            .collect();
        self.refactor.documents = self
            .documents
            .tabs
            .iter()
            .filter(|doc| {
                self.refactor_path_busy(&doc.path)
                    || doc
                        .key()
                        .is_some_and(|key| self.refactor_path_busy(key.path()))
            })
            .map(|doc| doc.id)
            .collect();
        let can_continue_rename = origin
            .continuation
            .as_ref()
            .is_some_and(|rename| rename.applies_to(&plan));
        let before = self.refactor_documents();
        let now = self.input_now();
        let application = match Application::begin(plan, &mut self.documents, now) {
            Ok(application) => application,
            Err(error) => {
                self.finish_refactor_gate();
                self.refresh_refactor(&before, &[], false, cx);
                if let Some(panel) = self.refactor.preview.as_mut().filter(|_| from_preview) {
                    panel.origin = Some(origin);
                    panel.changed(error.to_string());
                    cx.notify();
                } else {
                    self.refactor_failed(origin, error.to_string(), cx);
                }
                return;
            }
        };
        if from_preview {
            self.refactor.preview = None;
        }
        self.refresh_refactor(&before, &[], false, cx);
        let executor = cx.background_executor().clone();
        let tree_rename = origin.tree_rename.is_some();
        let recorder = self.history_recorder();
        let history = self.begin_refactor_history(application.plan(), &origin);
        let disk_history = history.clone();
        let disk = executor.spawn(async move {
            let mut application = application;
            let result = application
                .write_disk_with(|path, bytes| {
                    disk_history.as_ref()?.prepare_write(path, None, bytes)
                })
                .map_err(|error| error.to_string());
            (application, result)
        });
        cx.spawn(async move |this, cx| {
            let (mut application, mut result) = disk.await;
            #[cfg(test)]
            let _ = this.update(cx, |this, cx| {
                if let Some(after_disk_write) = this.refactor.after_disk_write.take() {
                    after_disk_write(this, cx);
                }
            });
            if result.is_ok() {
                for request in application.pending_saves() {
                    let saved = this.update(cx, |this, cx| {
                        this.save_refactor_document(request.clone(), cx)
                    });
                    let Ok(saved) = saved else { return };
                    let (published, saved) = saved.await.unwrap_or_else(|_| {
                        (None, Err("The document changed before saving".into()))
                    });
                    if let Some(published) = published {
                        application.record_saved(&request, published);
                    }
                    result =
                        saved.map_err(|error| format!("{}: {error}", request.path().display()));
                    if result.is_err() {
                        break;
                    }
                }
            }
            if result.is_ok() {
                if let Some(rename) = origin.tree_rename.clone() {
                    let baseline = application.tree_rename_baseline();
                    let done = this.update(cx, |this, cx| {
                        this.rename_after_import_updates(rename, baseline, cx)
                    });
                    let Ok(done) = done else { return };
                    let (completed, renamed) = done
                        .await
                        .unwrap_or_else(|_| (None, Err("The rename did not finish".into())));
                    if let Some(rename) = completed {
                        application.record_tree_rename(rename);
                    }
                    result = renamed;
                } else {
                    let ops_history = history.clone();
                    (application, result) = executor
                        .spawn(async move {
                            let result = application
                                .apply_ops_with(
                                    |path, bytes| {
                                        ops_history.as_ref()?.prepare_write(path, None, bytes)
                                    },
                                    |from, to| {
                                        let receipt =
                                            recorder.as_ref()?.expect_rename(from, to, false)?;
                                        Some(move || receipt.saved())
                                    },
                                    |path| {
                                        let receipt = recorder.as_ref()?.snapshot_trash(path)?;
                                        Some(move || receipt.saved())
                                    },
                                )
                                .map_err(|error| error.to_string());
                            (application, result)
                        })
                        .await;
                }
            }
            drop(history);
            let _ = this.update(cx, |this, cx| {
                let result = result.and_then(|()| {
                    if tree_rename {
                        Ok(())
                    } else {
                        application
                            .retarget_documents(&mut this.documents)
                            .map_err(|error| error.to_string())
                    }
                });
                match result {
                    Ok(()) => {
                        let entry = application.finish();
                        let previous_revision = this.workspace_history.revision();
                        if origin.continue_history == Some(this.workspace_history.revision()) {
                            this.workspace_history.continue_entry(entry);
                        } else {
                            this.workspace_history.record(entry);
                        }
                        this.finish_refactor_gate();
                        this.refresh_refactor(&before, &resources, false, cx);
                        if origin.warn_copy_imports {
                            this.show_tree_import_notice(cx);
                        }
                        origin.answer(Ok(()));
                        if let Some((target, command)) = origin.followup.take() {
                            let revision = this.workspace_history.revision();
                            this.run_intention_followup(
                                target,
                                command,
                                (revision != previous_revision).then_some(revision),
                                cx,
                            );
                        }
                        if can_continue_rename
                            && let Some(continuation) = origin.continuation.take()
                        {
                            continuation.begin(this, from_preview, cx);
                        }
                        if let Some((source, path)) = origin.open_created.take()
                            && this.documents.active == Some(source)
                        {
                            this.open_document(path, cx);
                        }
                        if let Some((target, command)) = origin.client_followup.take() {
                            this.run_client_intention_followup(&target, command, from_preview, cx);
                        }
                    }
                    Err(error) => {
                        let now = this.input_now();
                        let conflicts = application.rollback_with_history(
                            &mut this.documents,
                            &mut this.workspace_history,
                            now,
                        );
                        this.finish_refactor_gate();
                        this.refresh_refactor(&before, &resources, true, cx);
                        let error = if conflicts.is_empty() {
                            error
                        } else {
                            format!(
                                "{error}\n\nCould not restore:\n{}",
                                conflict_text(&conflicts)
                            )
                        };
                        this.refactor_failed(origin, error, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn finish_refactor_gate(&mut self) {
        self.file_operation = false;
        self.refactor.applying = false;
        self.refactor.paths.clear();
        self.refactor.documents.clear();
    }

    pub(crate) fn start_tree_rename_request(
        &mut self,
        origin: &mut Origin,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.refactor_blocked(origin, cx) {
            return false;
        }
        self.refactor.cancel_pending_preview();
        self.file_operation = true;
        self.refactor.applying = true;
        true
    }

    pub(crate) fn finish_tree_rename_request(
        &mut self,
        result: Result<EditPlan, String>,
        origin: Origin,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(plan) if self.composition().is_none() => {
                self.start_refactor_ready(plan, origin, true, cx)
            }
            result => {
                self.finish_refactor_gate();
                let reason = result
                    .err()
                    .unwrap_or_else(|| "Text composition is in progress".into());
                self.refactor_failed(origin, reason, cx);
            }
        }
    }

    fn refactor_failed(&mut self, mut origin: Origin, reason: String, cx: &mut Context<Self>) {
        origin.answer(Err(&reason));
        let title = if origin.tree_rename.is_some() {
            "Could not rename item"
        } else {
            "Could not refactor"
        };
        self.replace_dialog(Some(Dialog::notice(title.into(), reason)));
        cx.notify();
    }

    fn show_refactor_prompt(&mut self, dialog: Dialog, prompt: Prompt, cx: &mut Context<Self>) {
        self.replace_dialog(Some(dialog));
        self.refactor.prompt = Some(prompt);
        self.tooltips.hide_on_input();
        cx.notify();
    }

    pub(crate) fn respond_refactor_dialog(
        &mut self,
        choice: Choice,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self
            .dialog
            .as_ref()
            .is_some_and(Dialog::has_refactor_choice)
        {
            return false;
        }
        let prompt = self.refactor.prompt.take();
        self.dialog = None;
        match (prompt, choice) {
            (Some(Prompt::Replay(direction)), Choice::ReplayRefactor) => {
                self.replay_refactor(direction, false, cx)
            }
            (Some(Prompt::ReplayOthers(direction)), Choice::ReplayRefactorOthers) => {
                self.replay_refactor(direction, true, cx)
            }
            _ => (),
        }
        cx.notify();
        true
    }

    pub(crate) fn refactor_action_context(&self, context: &mut ActionContext) {
        context.refactor_preview_open = self.refactor.preview.is_some();
        if self.text_target().is_none() && self.focus.owner() != FocusRegion::Dock {
            context.workspace_can_undo = self.refactor_replay_entry(Direction::Undo).is_some();
            context.workspace_can_redo = self.refactor_replay_entry(Direction::Redo).is_some();
        }
    }

    fn refactor_replay_entry(&self, direction: Direction) -> Option<(&Entry, bool)> {
        let newest = self.workspace_history.newest(direction)?;
        if self.focus.owns(FocusRegion::Tree) {
            return Some((newest, true));
        }
        if let Some(doc) = self.documents.active() {
            if let Some(entry) =
                self.workspace_history
                    .candidate(doc.id, doc.history.version(), direction)
            {
                return Some((entry, false));
            }
            let has_local = match direction {
                Direction::Undo => doc.history.can_undo(),
                Direction::Redo => doc.history.can_redo(),
            };
            if has_local {
                return None;
            }
        }
        (!newest.has_open_member(&self.documents)).then_some((newest, true))
    }

    pub(crate) fn workspace_history_action(
        &mut self,
        id: ActionId,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.focus.owns(FocusRegion::Dock) {
            return false;
        }
        if self.active_refactor_document_busy() {
            self.refactor_busy_notice(cx);
            return true;
        }
        let direction = if id == ActionId::Undo {
            Direction::Undo
        } else {
            Direction::Redo
        };
        let Some((entry, confirm)) = self.refactor_replay_entry(direction) else {
            return false;
        };
        if self.file_operation {
            self.refactor_busy_notice(cx);
        } else if let Some(newest) = self
            .workspace_history
            .newest(direction)
            .filter(|newest| !std::ptr::eq(*newest, entry))
        {
            let action = replay_action(direction);
            self.replace_dialog(Some(Dialog::notice(
                format!("{action} '{}' first", newest.label),
                format!(
                    "Use the Project tree to {verb} '{}' across all its files.",
                    newest.label,
                    verb = action.to_lowercase()
                ),
            )));
            cx.notify();
        } else if confirm {
            let paths: BTreeSet<_> = entry.touched_paths().collect();
            let count = paths.len();
            let files = if count == 1 { "file" } else { "files" };
            let action = replay_action(direction);
            let title = format!("{action} {} ({count} {files})?", entry.label);
            self.show_refactor_prompt(
                Dialog::refactor_history(title, action, None),
                Prompt::Replay(direction),
                cx,
            );
        } else {
            self.replay_refactor(direction, false, cx);
        }
        true
    }

    fn replay_refactor(&mut self, direction: Direction, others: bool, cx: &mut Context<Self>) {
        if self.file_operation {
            self.refactor_busy_notice(cx);
            return;
        }
        let Some(entry) = self.workspace_history.newest(direction) else {
            return;
        };
        let paths = entry
            .touched_paths()
            .map(Path::to_owned)
            .collect::<Vec<_>>();
        self.sync_bookmarks(cx);
        let before = self.refactor_documents();
        let now = self.input_now();
        self.file_operation = true;
        let result = self
            .workspace_history
            .replay(&mut self.documents, direction, others, now);
        self.file_operation = false;
        if result.is_ok() {
            for (from, to) in self.workspace_history.replayed_renames(direction) {
                self.move_bookmarks(&from, &to);
            }
        }
        self.refresh_refactor(&before, &paths, true, cx);
        let action = replay_action(direction);
        match result {
            Ok(_) => (),
            Err(error) if !others => {
                let dialog = Dialog::refactor_history(
                    format!("Could not {action} all refactoring changes"),
                    if direction == Direction::Undo {
                        "Undo Others"
                    } else {
                        "Redo Others"
                    },
                    Some(error.to_string()),
                );
                self.show_refactor_prompt(dialog, Prompt::ReplayOthers(direction), cx);
            }
            Err(error) => {
                self.replace_dialog(Some(Dialog::notice(
                    format!("Could not {action} refactoring"),
                    error.to_string(),
                )));
                cx.notify();
            }
        }
    }

    fn refactor_documents(&self) -> HashMap<DocumentId, (PathBuf, u64)> {
        self.documents
            .tabs
            .iter()
            .map(|doc| (doc.id, (doc.path.clone(), doc.version)))
            .collect()
    }

    fn refresh_refactor(
        &mut self,
        before: &HashMap<DocumentId, (PathBuf, u64)>,
        paths: &[PathBuf],
        replay: bool,
        cx: &mut Context<Self>,
    ) {
        let mut parents: BTreeSet<_> = paths
            .iter()
            .filter_map(|path| path.parent())
            .map(Path::to_owned)
            .collect();
        let touched = self
            .documents
            .tabs
            .iter()
            .filter_map(|doc| {
                let (path, version) = before.get(&doc.id)?;
                if *path != doc.path {
                    parents.extend(
                        [path.parent(), doc.path.parent()]
                            .into_iter()
                            .flatten()
                            .map(Path::to_owned),
                    );
                }
                (*path != doc.path || *version != doc.version)
                    .then_some((doc.id, replay && !doc.dirty && *version != doc.version))
            })
            .collect::<Vec<_>>();
        for (id, saved) in touched {
            if let Some(doc) = self.documents.get(id) {
                doc.viewport.borrow_mut().reveal_caret = true;
            }
            self.request_syntax(id, Vec::new(), cx);
            if saved {
                self.language_server_saved(id, cx);
            }
        }
        if !parents.is_empty() {
            self.quick_open_index = None;
            if let Some(tree) = &self.project {
                tree.update(cx, |tree, cx| {
                    for path in parents {
                        tree.refresh_after_file_operation(path, None, cx);
                    }
                });
            }
        }
        self.sync_language_server(cx);
        self.sync_git_markers(cx);
        self.request_git_status();
        self.ensure_active_tab_visible();
        self.reset_caret(cx);
        cx.notify();
    }
}

fn answer(responder: ApplyResponder, result: Result<(), &str>) {
    let value = match result {
        Ok(()) => serde_json::json!({"applied": true}),
        Err(reason) => serde_json::json!({"applied": false, "failureReason": reason}),
    };
    responder.respond(Ok(value));
}

fn conflict_text(conflicts: &[Conflict]) -> String {
    conflicts
        .iter()
        .map(|conflict| format!("{}: {}", conflict.path.display(), conflict.reason))
        .collect::<Vec<_>>()
        .join("\n")
}

fn resource_paths(op: &FsOp) -> impl Iterator<Item = &PathBuf> {
    let paths = match op {
        FsOp::Create { path } | FsOp::Delete { path } => [Some(path), None],
        FsOp::Rename { from, to } => [Some(from), Some(to)],
    };
    paths.into_iter().flatten()
}

fn replay_action(direction: Direction) -> &'static str {
    match direction {
        Direction::Undo => "Undo",
        Direction::Redo => "Redo",
    }
}

#[cfg(test)]
#[path = "refactor_tests.rs"]
mod refactor_tests;
