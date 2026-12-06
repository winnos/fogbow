//! Async disk operations publish results back into the document state.
use crate::{
    foundation::Foundation,
    state::{
        dialog::{Choice, Dialog},
        documents::{CloseDecision, DocumentId},
    },
};
use gpui::Context;
use std::path::PathBuf;
use tempest_text::{Selection, SelectionSet, Transaction};

enum SaveKind {
    Manual,
    Hunk(crate::hunk_popup::WriteRequest),
    Refactor(
        crate::state::refactor::SaveRequest,
        tokio::sync::oneshot::Sender<crate::state::refactor::SaveCompletion>,
    ),
    Pipeline {
        buffer: tempest_text::Buffer,
        version: u64,
        bookmarks: crate::state::bookmarks::Positions,
    },
}

fn save_cleanup(doc: &crate::state::documents::Document) -> Option<Transaction> {
    if doc.read_only_reason.is_some() || !doc.valid_utf8 || !doc.mode.language_features_enabled() {
        return None;
    }
    let config = doc.editorconfig.as_ref()?;
    if config.trim_trailing_whitespace != Some(true) && config.insert_final_newline.is_none() {
        return None;
    }
    let source = doc.buffer.as_ref()?.to_string();
    let changes = crate::state::reformat::cleanup_changes(&source, config);
    if changes.is_empty() {
        return None;
    }
    // Deletions collapse positions inside removed whitespace to its start.
    // The optional appended newline leaves a caret at EOF before that newline.
    let position = |byte: usize| {
        let mut removed = 0;
        for change in &changes {
            if byte < change.range.start {
                break;
            }
            if byte <= change.range.end {
                return change.range.start - removed;
            }
            removed += change.range.len();
        }
        byte - removed
    };
    let mut after = SelectionSet {
        selections: doc
            .selections
            .selections
            .iter()
            .map(|selection| Selection {
                anchor: position(selection.anchor),
                head: position(selection.head),
            })
            .collect(),
    };
    after.normalize();
    Some(Transaction::new(changes, doc.selections.clone(), after))
}

pub(crate) type ConfiguredOpen = (
    tempest_project::OpenedFile,
    tempest_project::editorconfig::EditorConfig,
);

/// Blocking reads share the same configuration boundary on every opening route.
pub(crate) fn read_document(
    path: PathBuf,
    project_root: Option<PathBuf>,
) -> Result<ConfiguredOpen, tempest_project::OpenError> {
    read_document_with_sources(path, project_root).map(|(configured, _)| configured)
}

fn read_document_with_sources(
    path: PathBuf,
    project_root: Option<PathBuf>,
) -> Result<(ConfiguredOpen, tempest_project::editorconfig::Sources), tempest_project::OpenError> {
    let opened = tempest_project::open_file_with_limit(
        &path,
        crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes,
    )?;
    let (config, sources) = project_root
        .as_deref()
        .or_else(|| path.parent())
        .map(|root| {
            tempest_project::editorconfig::resolve_with_sources(opened.disk.key().path(), root)
        })
        .unwrap_or_default();
    Ok(((opened, config), sources))
}

impl Foundation {
    pub fn open_document(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.project_switch_waiting {
            return;
        }
        if self.refactor_path_busy(&path) {
            self.refactor_busy_notice(cx);
            return;
        }
        if self.rename_destination_reserved(&path) {
            let request = self.navigation.checkpoint(&self.documents, 0);
            let activation = self.documents.active().map(|doc| doc.last_activation);
            self.open_after_rename(move |view, cx| {
                if view.navigation.origin_current(&request, &view.documents)
                    && view.documents.active().map(|doc| doc.last_activation) == activation
                {
                    view.open_document(path.canonicalize().unwrap_or(path), cx);
                }
            });
            return;
        }
        if self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&path))
        {
            self.flush_pending_command(cx);
        }
        self.break_edit_run();
        self.restore_editor_from_dock(cx);
        let Some(request) = self.documents.request_open(path, None) else {
            if let Some(id) = self.documents.active {
                self.maybe_open_merge(id, cx);
            }
            self.ensure_active_tab_visible();
            cx.notify();
            return;
        };
        self.ensure_active_tab_visible();
        let requested = crate::measurement::now();
        crate::measurement::record(|m| {
            m.files.push(crate::state::measurement::FileTiming {
                document: request.id,
                path: request.path.to_string_lossy().into_owned(),
                requested,
                text: None,
                coloured: None,
            })
        });
        let root = self.project_root.clone();
        let style_generation = self.code_style.generation();
        let config_directory = self.config_directory.clone().filter(|directory| {
            self.config_comment_paths
                .as_ref()
                .is_none_or(|paths| paths.directory() != directory)
        });
        let task = cx.background_executor().spawn(async move {
            let result = read_document_with_sources(request.path, root);
            let paths = config_directory
                .as_deref()
                .map(tempest_syntax::CommentConfigPaths::resolve);
            (result, paths)
        });
        cx.spawn(async move |this, cx| {
            let (result, paths) = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(paths) = paths
                    && this.config_directory.as_deref() == Some(paths.directory())
                    && this
                        .config_comment_paths
                        .as_ref()
                        .is_none_or(|cached| cached.directory() != paths.directory())
                {
                    this.config_comment_paths = Some(paths);
                }
                if let Err(tempest_project::OpenError::TooLarge { size_bytes, .. }) = result {
                    let name = this.documents.get(request.id).map(|d| d.name());
                    this.documents.close(request.id);
                    if let Some(name) = name {
                        this.replace_dialog(Some(Dialog::notice(
                            format!("\"{name}\" is too large to open"),
                            format!(
                                "{} MB. Tempest opens files up to {} MB.",
                                size_bytes.div_ceil(1_000_000),
                                crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes
                                    / 1_000_000
                            ),
                        )));
                    }
                } else {
                    let sources = result.as_ref().ok().map(|(_, sources)| sources.clone());
                    let result = result.map(|(configured, _)| configured);
                    let result = result.map_err(|error| error.to_string());
                    let error = result.as_ref().err().cloned();
                    this.documents.complete_configured_open(request.id, result);
                    this.sync_bookmarks(cx);
                    this.reconcile_document_bookmarks(request.id);
                    if let Some(sources) = sources {
                        this.seed_style_editorconfig(request.id, style_generation, sources);
                    }
                    this.maybe_open_merge(request.id, cx);
                    if let Some(error) = error {
                        this.replace_dialog(Some(Dialog::notice(
                            "Could not open file".into(),
                            error,
                        )));
                    }
                }
                this.ensure_active_tab_visible();
                this.sync_git_markers(cx);
                this.sync_test_discovery(cx);
                this.advance_document_scene(cx);
                this.request_syntax(request.id, Vec::new(), cx);
                this.sync_language_server(cx);
                this.refresh_prettier_declarations(false, cx);
                if this
                    .documents
                    .get(request.id)
                    .is_some_and(|doc| doc.path.extension().is_some_and(|ext| ext == "rs"))
                {
                    this.sync_cargo_run_documents(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub fn documents_ready(&self) -> bool {
        self.documents.tabs.iter().all(|doc| {
            doc.diff().map_or_else(
                || doc.buffer.is_some() && doc.error.is_none(),
                |tab| tab.content.as_ref().is_some_and(Result::is_ok),
            )
        })
    }
    pub fn open_document_ids(&self) -> Vec<DocumentId> {
        self.documents.tabs.iter().map(|doc| doc.id).collect()
    }
    pub fn close_document(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        if self.refactor_document_busy(id) {
            self.refactor_busy_notice(cx);
            return;
        }
        self.navigation.invalidate();
        self.commit_composition();
        if self.dialog.is_some() {
            return;
        }
        self.flush_document_syntax(id, cx);
        self.sync_language_server(cx);
        if let CloseDecision::Ask(id) = self.documents.request_close(id) {
            let doc = self.documents.get(id).unwrap();
            let path = self.scratch_label(&doc.path).unwrap_or_else(|| {
                doc.path
                    .strip_prefix(self.project_root.as_ref().unwrap_or(&doc.path))
                    .unwrap_or(&doc.path)
                    .to_string_lossy()
                    .into_owned()
            });
            self.dialog = Some(Dialog::dirty(id, &doc.name(), path));
            self.tooltips.hide_on_input();
        }
        self.sync_language_server(cx);
        self.ensure_active_tab_visible();
        cx.notify();
    }
    pub(crate) fn respond_dialog(&mut self, choice: Choice, cx: &mut Context<Self>) {
        if self.dialog.as_ref().is_some_and(|d| d.busy) {
            return;
        }
        if self.respond_refactor_dialog(choice, cx) {
            return;
        }
        if self.respond_hunk_dialog(choice, cx) {
            return;
        }
        if self.respond_branch_delete(choice, cx) {
            return;
        }
        if self.respond_drop_stash(choice, cx) {
            return;
        }
        if matches!(
            choice,
            Choice::TrustRepository | Choice::DontTrustRepository
        ) {
            self.answer_repository_trust(choice == Choice::TrustRepository, cx);
            return;
        }
        if self.trust_dialog_visible() {
            self.answer_folder_trust(choice == Choice::Trust, cx);
            return;
        }
        if self.dialog.as_ref().is_some_and(|d| d.is_unsaved()) {
            self.respond_unsaved(choice, cx);
            return;
        }
        let close = self.dialog.as_ref().is_some_and(|d| d.close_after_save);
        let id = self.dialog.as_ref().and_then(|d| d.document);
        match (id, choice) {
            (_, Choice::MarkResolved) => self.confirm_mark_resolved(cx),
            (_, Choice::UpdateProject | Choice::ResolveConflicts) => {
                self.respond_vcs_sync(choice, cx)
            }
            (Some(id), Choice::DontSave) => {
                self.sync_language_server(cx);
                self.documents.close(id);
                self.dialog = None;
            }
            (Some(id), Choice::Save) => {
                self.start_save(id, true, false, cx);
            }
            (Some(id), Choice::Overwrite) => {
                self.start_save(id, close, true, cx);
            }
            (Some(id), Choice::Reload) => self.reload_document(id, cx),
            _ => {
                self.dialog = None;
                self.save_batch = None;
            }
        }
        self.ensure_active_tab_visible();
        self.reset_caret(cx);
        cx.notify();
    }
    pub fn save_document(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.save_batch.is_some() || self.saving_with_actions(id) {
            return;
        }
        self.break_edit_run();
        if !self.start_save_actions(id, cx) {
            self.start_save(id, false, false, cx);
        }
    }
    pub(crate) fn write_save_actions(
        &mut self,
        id: DocumentId,
        buffer: tempest_text::Buffer,
        version: u64,
        bookmarks: crate::state::bookmarks::Positions,
        cx: &mut Context<Self>,
    ) {
        self.save_document_snapshot(
            id,
            false,
            false,
            SaveKind::Pipeline {
                buffer,
                version,
                bookmarks,
            },
            cx,
        );
    }
    pub(crate) fn start_save(
        &mut self,
        id: DocumentId,
        close: bool,
        force: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.save_document_snapshot(id, close, force, SaveKind::Manual, cx)
    }
    pub(crate) fn start_hunk_save(
        &mut self,
        request: crate::hunk_popup::WriteRequest,
        cx: &mut Context<Self>,
    ) -> bool {
        self.break_edit_run();
        self.save_document_snapshot(request.document, false, false, SaveKind::Hunk(request), cx)
    }
    pub(crate) fn save_refactor_document(
        &mut self,
        request: crate::state::refactor::SaveRequest,
        cx: &mut Context<Self>,
    ) -> tokio::sync::oneshot::Receiver<crate::state::refactor::SaveCompletion> {
        let (reply, saved) = tokio::sync::oneshot::channel();
        self.save_document_snapshot(
            request.id,
            false,
            false,
            SaveKind::Refactor(request, reply),
            cx,
        );
        saved
    }
    fn save_document_snapshot(
        &mut self,
        id: DocumentId,
        close: bool,
        force: bool,
        mut kind: SaveKind,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.refactor_document_busy(id) && !matches!(kind, SaveKind::Refactor(..)) {
            self.refactor_busy_notice(cx);
            return false;
        }
        if self.refuse_merge_save(id, cx) {
            return true;
        }
        if !matches!(kind, SaveKind::Pipeline { .. }) {
            self.abandon_save_actions(id);
        }
        self.flush_document_syntax(id, cx);
        let now = self.input_now();
        let Some(doc) = self.documents.get_mut(id) else {
            return false;
        };
        if doc.is_diff() || doc.read_only_reason.is_some() || doc.file.is_none() {
            return false;
        }
        if matches!(&kind, SaveKind::Hunk(request) if !request.matches(doc)) {
            return false;
        }
        if let SaveKind::Refactor(request, _) = &kind
            && (doc.history.version() != request.history_version
                || doc.key().is_none_or(|key| key.path() != request.path())
                || self.rename_conflicts.contains(&id))
        {
            return false;
        }
        if !force && self.rename_conflicts.contains(&id) {
            self.show_save_conflict(id, close);
            cx.notify();
            return true;
        }
        let records = if matches!(kind, SaveKind::Manual)
            && let Some(cleanup) = save_cleanup(doc)
        {
            match doc.apply(&cleanup, tempest_text::EditKind::Isolated, now) {
                Ok(records) => records,
                Err(error) => {
                    self.replace_dialog(Some(Dialog::notice("Could not save file".into(), error)));
                    return false;
                }
            }
        } else {
            Vec::new()
        };
        let (buffer, version) = match &kind {
            SaveKind::Pipeline {
                buffer, version, ..
            } => (buffer.snapshot(), *version),
            _ => {
                let Some(buffer) = doc.buffer.as_ref().map(|b| b.snapshot()) else {
                    return false;
                };
                (buffer, doc.history.version())
            }
        };
        let Some(mut disk) = doc.file.take() else {
            return false;
        };
        if !matches!(kind, SaveKind::Pipeline { .. }) {
            doc.history.break_group();
        }
        if !records.is_empty() {
            doc.viewport.borrow_mut().reveal_caret = true;
            self.request_syntax(id, Vec::new(), cx);
        }
        let pipeline_write = matches!(kind, SaveKind::Pipeline { .. });
        let bookmark_positions = match &mut kind {
            SaveKind::Pipeline { bookmarks, .. } => std::mem::take(bookmarks),
            SaveKind::Manual | SaveKind::Hunk(_) => self.bookmark_save_positions(id),
            SaveKind::Refactor(..) => Vec::new(),
        };
        let recorder = self.history_recorder();
        let hunk = match kind {
            SaveKind::Refactor(request, reply) => {
                let write_request = request.clone();
                let todo_buffer = buffer.snapshot();
                let task = cx.background_executor().spawn(async move {
                    let capture = recorder
                        .and_then(|recorder| recorder.prepare_save(disk.key().path(), &buffer));
                    (write_request.write_tracked(disk, &buffer), capture)
                });
                cx.spawn(async move |this, cx| {
                    let (write, capture) = task.await;
                    let _ = this.update(cx, |this, cx| {
                        let completion = request.complete(&mut this.documents, write);
                        if completion.0.is_some()
                            && let Some(capture) = capture
                        {
                            capture.saved();
                        }
                        if completion.1.is_ok() {
                            this.language_server_saved(id, cx);
                            this.prettier_document_saved(id, cx);
                            this.todo_document_saved(request.path(), &todo_buffer, cx);
                            this.scopes_document_saved(request.path(), cx);
                            this.cargo_manifest_saved(request.path(), cx);
                        }
                        let _ = reply.send(completion);
                        cx.notify();
                    });
                })
                .detach();
                return true;
            }
            SaveKind::Hunk(request) => Some(request),
            SaveKind::Manual | SaveKind::Pipeline { .. } => None,
        };
        let bookmark_buffer = buffer.snapshot();
        let batch_save = self.save_batch.is_some();
        let owns_dialog = self.dialog.as_mut().is_some_and(|dialog| {
            if dialog.document == Some(id) {
                dialog.busy = true;
                true
            } else {
                false
            }
        });
        let task = cx.background_executor().spawn(async move {
            let capture =
                recorder.and_then(|recorder| recorder.prepare_save(disk.key().path(), &buffer));
            match disk.save(&buffer, force) {
                Ok(_) => {
                    if let Some(capture) = capture {
                        capture.saved();
                    }
                    Ok(disk)
                }
                Err(error) => Err((disk, error)),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.documents.complete_save(id, version, result) {
                    Ok(clean) => {
                        this.rename_conflicts.remove(&id);
                        this.language_server_saved(id, cx);
                        this.eslint_document_saved(id, cx);
                        this.stylelint_document_saved(id, cx);
                        this.prettier_document_saved(id, cx);
                        this.code_style_document_saved(id, cx);
                        this.request_git_status();
                        if let Some(key) = this.documents.get(id).and_then(|doc| doc.key()).cloned()
                        {
                            this.todo_document_saved(key.path(), &bookmark_buffer, cx);
                            this.scopes_document_saved(key.path(), cx);
                            this.cargo_manifest_saved(key.path(), cx);
                        }
                        this.save_bookmarks(id, clean, &bookmark_buffer, bookmark_positions);
                        this.invalidate_code_vision(cx);
                        if clean && !pipeline_write {
                            this.clear_save_actions_report(id);
                        }
                        if close && clean {
                            this.documents.close(id);
                        }
                        if this.save_batch.is_none()
                            && owns_dialog
                            && this
                                .dialog
                                .as_ref()
                                .is_some_and(|dialog| dialog.busy && dialog.document == Some(id))
                        {
                            this.dialog = None;
                        }
                        if batch_save {
                            if clean {
                                this.advance_save_batch(cx);
                                this.finish_vcs_save(cx);
                            } else if this.save_batch.take().is_some() {
                                this.cancel_vcs_save();
                                this.dialog = None;
                            }
                        }
                        if let Some(request) = hunk {
                            this.finish_hunk_save(request, clean, cx);
                        }
                    }
                    Err(tempest_project::SaveError::Conflict) => {
                        this.cancel_vcs_save();
                        this.show_save_conflict(id, close);
                    }
                    Err(error) => {
                        this.cancel_vcs_save();
                        this.save_batch = None;
                        this.replace_dialog(Some(Dialog::notice(
                            "Could not save file".into(),
                            format!("{}: {error}", this.document_path(id)),
                        )));
                    }
                };
                this.ensure_active_tab_visible();
                cx.notify();
            });
        })
        .detach();
        true
    }
    pub(crate) fn refuse_merge_save(&mut self, id: DocumentId, cx: &mut Context<Self>) -> bool {
        if !self
            .documents
            .get(id)
            .is_some_and(|doc| doc.merge().is_some())
        {
            return false;
        }
        self.save_batch = None;
        self.replace_dialog(Some(Dialog::notice(
            "Could not save merge result".into(),
            crate::merge_view::MERGE_SAVE_NOTICE.into(),
        )));
        cx.notify();
        true
    }
    pub(crate) fn show_save_conflict(&mut self, id: DocumentId, close: bool) {
        if !self.save_batch.as_ref().is_some_and(|batch| {
            matches!(batch.purpose, crate::state::documents::SavePurpose::Quit)
        }) {
            self.save_batch = None;
        }
        if let Some(doc) = self.documents.get(id) {
            self.replace_dialog(Some(Dialog::conflict(
                id,
                &doc.name(),
                self.document_path(id),
                close,
            )));
            self.tooltips.hide_on_input();
            self.diagnostic_hover.hide();
        }
    }
    pub(crate) fn replace_dialog(&mut self, dialog: Option<Dialog>) {
        self.refactor.dismiss_prompt();
        if self.close_targets.take().is_some() {
            self.pending_project = None;
        }
        if !dialog.as_ref().is_some_and(|dialog| {
            matches!(dialog.kind, crate::state::dialog::Kind::SafeDelete { .. })
        }) {
            self.refactor_gen.safe_delete = None;
            self.refactor_gen.safe_delete_file = None;
        }
        self.dialog = dialog;
    }
    fn document_path(&self, id: DocumentId) -> String {
        let doc = self.documents.get(id).expect("open document");
        if let Some(label) = self.scratch_label(&doc.path) {
            return label;
        }
        self.project_root
            .as_ref()
            .and_then(|root| doc.path.strip_prefix(root).ok())
            .unwrap_or(&doc.path)
            .to_string_lossy()
            .into_owned()
    }
    pub(crate) fn reload_document(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        if self.refactor_document_busy(id) {
            self.refactor_busy_notice(cx);
            return;
        }
        self.flush_document_syntax(id, cx);
        let Some(doc) = self.documents.get_mut(id) else {
            return;
        };
        if doc.is_diff() || doc.merge().is_some() {
            return;
        }
        let Some(disk) = doc.file.take() else {
            return;
        };
        let version = doc.version;
        if let Some(dialog) = &mut self.dialog {
            dialog.busy = true;
        }
        let task = cx.background_executor().spawn(async move {
            let result = tempest_project::open_file_with_limit(
                disk.key().path(),
                crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes,
            );
            (disk, result)
        });
        cx.spawn(async move |this, cx| {
            let (disk, result) = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(doc) = this.documents.get_mut(id) else {
                    return;
                };
                doc.file = Some(disk);
                let result = result.map_err(|e| e.to_string()).and_then(|opened| {
                    this.flush_document_syntax(id, cx);
                    this.documents.complete_reload(id, version, opened)
                });
                if result.is_ok() {
                    this.rename_conflicts.remove(&id);
                    this.reconcile_document_bookmarks(id);
                }
                this.replace_dialog(
                    result
                        .err()
                        .map(|e| Dialog::notice("Could not reload file".into(), e)),
                );
                if this.dialog.is_none() {
                    this.advance_save_batch(cx);
                } else {
                    this.save_batch = None;
                }
                this.request_syntax(id, Vec::new(), cx);
                this.sync_language_server(cx);
                this.reset_caret(cx);
                cx.notify();
            });
        })
        .detach();
    }
    pub fn save_conflict_visible(&self) -> bool {
        self.dialog
            .as_ref()
            .is_some_and(|d| d.is_conflict() && !d.busy)
    }
    pub fn arrange_save_conflict(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        let id = doc.id;
        let path = doc.path.clone();
        let task = cx.background_executor().spawn(async move {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .append(true)
                .open(path)?
                .write_all(b"\n// External change\n")
        });
        cx.spawn(async move |this, cx| {
            let result: std::io::Result<()> = task.await;
            let _ = this.update(cx, |this, cx| {
                result.expect("scene external change");
                let doc = this.documents.get_mut(id).expect("scene document");
                let end = doc.buffer.as_ref().unwrap().len_bytes();
                doc.apply(
                    &tempest_text::Transaction::new(
                        vec![tempest_text::Change::new(end..end, " ")],
                        doc.selections.clone(),
                        doc.selections.clone(),
                    ),
                    tempest_text::EditKind::Isolated,
                    std::time::Duration::ZERO,
                )
                .expect("scene edit");
                this.save_document(id, cx);
            });
        })
        .detach();
    }
    pub fn arrange_documents(&mut self, dirty_close: bool, cx: &mut Context<Self>) {
        self.document_scene = Some(dirty_close);
        self.document_scene_ready = false;
        if let Some(root) = self.project_root.clone() {
            for path in ["src/session/store.ts", "src/view.tsx", "bad-utf8.ts"] {
                self.open_document(root.join(path), cx);
            }
        }
        self.advance_document_scene(cx);
    }
    pub(crate) fn advance_document_scene(&mut self, cx: &mut Context<Self>) {
        let Some(close) = self.document_scene else {
            return;
        };
        if self.documents.tabs.len() != 3 || self.documents.tabs.iter().any(|d| d.buffer.is_none())
        {
            return;
        }
        if self.document_scene_ready {
            return;
        }
        let id = self.documents.tabs[0].id;
        let doc = self.documents.get_mut(id).unwrap();
        use tempest_text::{Change, EditKind, Selection, SelectionSet, Transaction};
        let selection = doc.selections.clone();
        let buffer = doc.buffer.as_ref().unwrap();
        let end = buffer.len_bytes();
        let after = buffer
            .line(27)
            .and_then(|line| {
                line.to_string().find("session").map(|column| {
                    let start = buffer.line_to_byte(27) + column;
                    SelectionSet {
                        selections: vec![Selection {
                            anchor: start,
                            head: start + "session".len(),
                        }],
                    }
                })
            })
            .unwrap_or_else(|| SelectionSet::caret(0));
        doc.apply(
            &Transaction::new(vec![Change::new(end..end, " ")], selection, after),
            EditKind::Isolated,
            std::time::Duration::ZERO,
        )
        .expect("scene transaction");
        self.documents.switch(id);
        self.sync_language_server(cx);
        self.ensure_active_tab_visible();
        self.document_scene_ready = true;
        if close {
            self.close_document(id, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{foundation::Foundation, state::theme::Appearance, theme_adapter::ThemeAdapter};
    use gpui::TestAppContext;
    #[test]
    fn save_cleanup_skips_read_only_large_and_invalid_utf8_documents() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(
            temp.path().join(".editorconfig"),
            "[*]\ntrim_trailing_whitespace=true\ninsert_final_newline=true\n",
        )
        .unwrap();
        for (name, bytes, reason) in [
            (
                "readonly.txt",
                b"body \t".as_slice(),
                Some("Read-only definition target".into()),
            ),
            ("invalid.txt", b"\xff \t".as_slice(), None),
            ("large.txt", b"body \t".as_slice(), None),
        ] {
            let path = temp.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            if name == "large.txt" {
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_len(crate::state::file_policy::FILE_THRESHOLDS.large_file_bytes + 1)
                    .unwrap();
            }
            let mut docs = crate::state::documents::Documents::default();
            let request = docs.request_open(path.clone(), reason).unwrap();
            docs.complete_configured_open(
                request.id,
                super::read_document(path, Some(temp.path().into())).map_err(|e| e.to_string()),
            );
            let doc = docs.active().unwrap();
            assert!(super::save_cleanup(doc).is_none(), "{name}");
            assert_eq!(doc.version, 0);
            assert!(!doc.history.can_undo());
        }
    }
    #[gpui::test]
    fn document_scenes_pin_find_and_replace_carets_during_blink_off(cx: &mut TestAppContext) {
        use crate::{input::tests::setup, state::find::Field};
        let (_temp, owner, mut visual) = setup(cx, b"word");
        for (field, keys) in [(Field::Find, "cmd-f"), (Field::Replace, "alt-cmd-f tab")] {
            visual.simulate_keystrokes(keys);
            visual.run_until_parked();
            for ready in [false, true] {
                owner.update(&mut visual, |view, cx| {
                    assert!(view.find_focused());
                    assert_eq!(view.find.as_ref().unwrap().focused, field);
                    assert!(view.text_target().is_some());
                    view.document_scene_ready = ready;
                    view.freeze_caret_blink_off(cx);
                    assert_eq!(view.caret_visible(cx), ready, "{field:?} scene={ready}");
                });
            }
        }
        for picker in [true, false] {
            visual.update(|window, app| {
                owner.update(app, |view, cx| {
                    if picker {
                        view.open_palette(window, cx);
                    } else {
                        view.open_go_to_line(window, cx);
                    }
                    assert!(view.document_scene_ready);
                    assert!(view.text_target().is_some());
                    assert!(!view.find_focused());
                    view.freeze_caret_blink_off(cx);
                    assert!(!view.caret_visible(cx), "popup blink must remain live");
                });
            });
        }
    }
    #[gpui::test]
    fn main_scene_selects_session_on_line_28_through_the_document_transaction(
        cx: &mut TestAppContext,
    ) {
        let temp = tempfile::Builder::new()
            .prefix("Dự án thử ")
            .tempdir()
            .unwrap();
        std::fs::create_dir_all(temp.path().join("src/session")).unwrap();
        std::fs::write(
            temp.path().join("src/session/store.ts"),
            include_str!("../../../fixtures/ts-sample/src/session/store.ts"),
        )
        .unwrap();
        std::fs::write(temp.path().join("src/view.tsx"), "view").unwrap();
        std::fs::write(temp.path().join("bad-utf8.ts"), [255]).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_project(temp.path().into(), cx);
            view.arrange_documents(false, cx);
            view
        });
        cx.run_until_parked();
        window.root(cx).unwrap().read_with(cx, |view, _| {
            let doc = view.documents.active().unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            let selection = doc.selections.selections[0];
            assert_eq!(buffer.byte_to_line(selection.head), 27);
            assert_eq!(
                buffer.slice(selection.range()).unwrap().to_string(),
                "session"
            );
            assert!(doc.dirty);
            assert_eq!(doc.version, 1);
        });
        window.root(cx).unwrap().update(cx, |view, cx| {
            view.freeze_caret_blink_off(cx);
        });
        window.root(cx).unwrap().read_with(cx, |view, cx| {
            assert!(
                view.caret_visible(cx),
                "the arranged scene pins the caret during blink-off"
            );
        });
    }
}

#[cfg(test)]
mod size_tests {
    use crate::{
        foundation::Foundation,
        state::{dialog::Choice, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };
    use gpui::{TestAppContext, VisualTestContext};
    #[gpui::test]
    fn refused_file_leaves_no_tab_and_uses_the_shared_info_dialog(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("giant.js");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes + 1)
            .unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_document(path, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        owner.update(&mut visual, |view, _| {
            assert!(view.documents.tabs.is_empty());
            let dialog = view.dialog.as_mut().unwrap();
            assert_eq!(dialog.title, "\"giant.js\" is too large to open");
            assert_eq!(dialog.body, "257 MB. Tempest opens files up to 256 MB.");
            assert_eq!(dialog.glyph, "icons/info.svg");
            assert_eq!(dialog.buttons.len(), 1);
            assert_eq!(dialog.key("enter", false, false), Some(Choice::Ok));
            assert_eq!(dialog.key("escape", false, false), Some(Choice::Ok));
        });
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| assert!(view.dialog.is_none()));
    }
}
