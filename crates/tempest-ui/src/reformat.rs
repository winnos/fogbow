//! Reformat the active buffer through the selected formatter.
use gpui::{Context, Div, Stateful, Task, prelude::*};
use std::{
    collections::HashMap,
    ops::Range,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
use tempest_format::{ToolError, Unavailable, prettier_format_if_declared};
use tempest_lsp::{formatting::FormattingOptions, web::ServerKind};
use tempest_text::{LineEnding, Transaction};

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        documents::{Document, DocumentId},
        lsp::{Answer, Command, Query},
        quality_edit::{ComputedEdit, StepFailure, changed_lines},
        reformat::{apply_text_edits, format_changes},
        settings::Settings,
        test_subject::is_script_path,
        web_lsp::primary,
    },
};

const UNAVAILABLE: &str = "The TypeScript server cannot format this file";
const NO_RANGE_FORMATTING: &str = "The TypeScript server cannot format a selection";
const CHANGED: &str = "The file changed before Reformat Code finished";
const PRETTIER_TIMEOUT: Duration = Duration::from_secs(10);
const PRETTIER_UNTRUSTED: &str =
    "Folder is not trusted. Reopen it and choose Trust to run Prettier.";
type FormatTask = Task<Result<ComputedEdit, StepFailure>>;
type PrettierTask = Task<Result<Option<ComputedEdit>, StepFailure>>;

#[derive(Default)]
pub(crate) struct PrettierDeclarations {
    root: Option<PathBuf>,
    documents: HashMap<DocumentId, (PathBuf, bool)>,
    refresh: Option<Task<()>>,
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    if ActionId::ReformatCode.spec().enabled(context, true) {
        element.on_action(cx.listener(|this, _: &actions::ReformatCode, _, cx| {
            this.reformat_code(cx);
        }))
    } else {
        element
    }
}

fn formattable(doc: &Document) -> bool {
    doc.read_only_reason.is_none()
        && doc.view.is_none()
        && doc.valid_utf8
        && doc.mode.language_features_enabled()
        && doc.buffer.is_some()
        && (is_script_path(&doc.path) || crate::state::web_lsp::primary(&doc.path).is_some())
}

fn formats_with_rust_analyzer(doc: &Document) -> bool {
    matches!(primary(&doc.path), Some((ServerKind::Rust, _)))
}

pub(crate) fn options(doc: &Document, settings: &Settings) -> FormattingOptions {
    let indentation = doc.indentation(settings);
    let config = doc.editorconfig.as_ref();
    let final_newline = config.and_then(|config| config.insert_final_newline);
    FormattingOptions {
        tab_size: indentation.tab_width,
        indent_size: Some(indentation.size),
        insert_spaces: indentation.insert_spaces,
        trim_trailing_whitespace: config.and_then(|config| config.trim_trailing_whitespace),
        insert_final_newline: final_newline,
        trim_final_newlines: final_newline.map(|insert| !insert),
    }
}

impl Foundation {
    pub(crate) fn prettier_document_saved(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        if self.documents.get(id).is_some_and(|doc| {
            doc.path
                .file_name()
                .is_some_and(|name| name == "package.json")
        }) {
            self.refresh_prettier_declarations(true, cx);
        }
    }

    pub(crate) fn refresh_prettier_declarations(
        &mut self,
        invalidate: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let cache = &mut self.code_quality.prettier;
        if invalidate || cache.root.as_ref() != Some(&root) {
            cache.documents.clear();
            cache.root = Some(root.clone());
        }
        cache
            .documents
            .retain(|id, (path, _)| self.documents.get(*id).is_some_and(|doc| doc.path == *path));
        let pending: Vec<_> = self
            .documents
            .tabs
            .iter()
            .filter(|doc| formattable(doc) && !cache.documents.contains_key(&doc.id))
            .map(|doc| (doc.id, doc.path.clone()))
            .collect();
        if pending.is_empty() {
            return;
        }
        let task = cx.background_executor().spawn(async move {
            let results: Vec<_> = pending
                .into_iter()
                .map(|(id, path)| {
                    let declared = tempest_format::prettier_declared(&root, &path);
                    (id, (path, declared))
                })
                .collect();
            (root, results)
        });
        cache.refresh = Some(cx.spawn(async move |this, cx| {
            let (root, results) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.canonical_file_operation_root.as_ref() == Some(&root) {
                    this.code_quality.prettier.documents.extend(results);
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) fn reformat_action_context(&self, context: &mut ActionContext) {
        let server_can_format = context.server_ready
            && self
                .lsp_status
                .connection
                .as_ref()
                .is_some_and(|connection| connection.capabilities.formatting);
        context.can_reformat = self
            .documents
            .active()
            .filter(|doc| formattable(doc))
            .is_some_and(|doc| {
                let can_format = if crate::state::web_lsp::primary(&doc.path).is_some() {
                    self.web_formatter_available(doc) || context.rust_lsp_can_start
                } else {
                    server_can_format
                };
                if crate::python_status::is_python(&doc.path) {
                    return can_format;
                }
                can_format || self.prettier_selected_for(doc)
            });
    }

    pub(crate) fn prettier_selected_for(&self, doc: &Document) -> bool {
        !formats_with_rust_analyzer(doc)
            && self.settings.prettier_enabled
            && self.code_quality.prettier.root == self.canonical_file_operation_root
            && self
                .code_quality
                .prettier
                .documents
                .get(&doc.id)
                .is_some_and(|(path, declared)| *declared && *path == doc.path)
    }

    pub(crate) fn rust_reformat_disabled_reason(&self) -> Option<&str> {
        let doc = self.documents.active()?;
        (formattable(doc)
            && formats_with_rust_analyzer(doc)
            && self.web_document_server(doc.id).is_none())
        .then(|| self.web_formatter_unavailable(ServerKind::Rust))
    }

    /// Compute an edit without applying it. The caller can cancel a local tool run.
    pub(crate) fn format_edit(
        &mut self,
        id: DocumentId,
        selection: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) -> (FormatTask, Option<Arc<AtomicBool>>) {
        self.compute_format_edit(id, selection, true, cx)
    }

    pub(crate) fn format_save_edit(
        &mut self,
        id: DocumentId,
        cx: &mut Context<Self>,
    ) -> (FormatTask, Option<Arc<AtomicBool>>) {
        self.compute_format_edit(id, None, false, cx)
    }

    fn compute_format_edit(
        &mut self,
        id: DocumentId,
        selection: Option<Range<usize>>,
        include_cleanup: bool,
        cx: &mut Context<Self>,
    ) -> (FormatTask, Option<Arc<AtomicBool>>) {
        let Some(version) = self
            .quality_edit_version(id)
            .filter(|_| self.documents.get(id).is_some_and(formattable))
        else {
            return (
                Task::ready(Err(StepFailure::Unavailable(UNAVAILABLE.into()))),
                None,
            );
        };
        if self
            .documents
            .get(id)
            .is_some_and(|doc| crate::python_status::is_python(&doc.path))
        {
            return (
                self.python_format_edit(id, selection, include_cleanup, version, cx),
                None,
            );
        }
        if self
            .documents
            .get(id)
            .is_some_and(formats_with_rust_analyzer)
            || !self.settings.prettier_enabled
            || self.canonical_file_operation_root.is_none()
        {
            return (
                self.server_format_edit(id, selection, include_cleanup, cx),
                None,
            );
        }
        let (prettier, cancel) = self.prettier_format_edit(id, selection.clone(), cx);
        let task = cx.spawn(async move |this, cx| {
            if let Some(edit) = prettier.await? {
                return Ok(edit);
            }
            let request = this
                .update(cx, |this, cx| {
                    if !this.quality_edit_is_current(id, version)
                        || this.code_quality.is_shutting_down()
                    {
                        return Err(StepFailure::Stale);
                    }
                    Ok(this.server_format_edit(id, selection, include_cleanup, cx))
                })
                .unwrap_or(Err(StepFailure::Stale))?;
            request.await
        });
        (task, cancel)
    }

    fn prettier_format_edit(
        &mut self,
        id: DocumentId,
        selection: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) -> (PrettierTask, Option<Arc<AtomicBool>>) {
        let (Some(root), Some((path, snapshot)), Some(version)) = (
            self.canonical_file_operation_root.clone(),
            self.documents
                .get(id)
                .and_then(|doc| Some((doc.path.clone(), doc.server_snapshot()?))),
            self.quality_edit_version(id),
        ) else {
            return (
                Task::ready(Err(StepFailure::Unavailable(
                    "Prettier cannot format this file".into(),
                ))),
                None,
            );
        };
        let path_env = self.lsp_environment.path.clone();
        let trusted = self.server_trust() == Some(true);
        let (cancel, finished) = self.code_quality.register();
        let cancelled = cancel.clone();
        let (send, receive) = futures::channel::oneshot::channel();
        // Quit waits for reaping without polling GPUI, including its test executor.
        let worker = std::thread::Builder::new()
            .name("tempest-prettier".into())
            .spawn(move || {
                let text = snapshot.serialize();
                let stdin_range = selection.clone().map(|range| match snapshot.line_ending() {
                    LineEnding::Lf => range,
                    LineEnding::Crlf => {
                        range.start + snapshot.byte_to_line(range.start)
                            ..range.end + snapshot.byte_to_line(range.end)
                    }
                });
                let document = tempest_format::Document {
                    project_root: &root,
                    path: &path,
                    text: &text,
                    trusted,
                    path_env: Some(&path_env),
                };
                let formatted = prettier_format_if_declared(
                    &document,
                    stdin_range,
                    PRETTIER_TIMEOUT,
                    &cancelled,
                );
                if matches!(
                    &formatted,
                    Err(ToolError::Unavailable(
                        Unavailable::NotDeclared | Unavailable::OutsideProject
                    ))
                ) {
                    let _ = send.send(Ok(None));
                    let _ = finished.send(());
                    return;
                }
                let edit = formatted
                    .map_err(|error| match error {
                        ToolError::Unavailable(Unavailable::Untrusted) => {
                            StepFailure::Unavailable(PRETTIER_UNTRUSTED.into())
                        }
                        ToolError::Unavailable(reason) => {
                            StepFailure::Unavailable(reason.to_string())
                        }
                        error => {
                            let project_prefix = format!("{}/", root.display());
                            let reason = error.to_string().replace(&project_prefix, "");
                            StepFailure::Failed(reason.lines().collect::<Vec<_>>().join(" "))
                        }
                    })
                    .and_then(|output| {
                        let mut changes = changed_lines(&snapshot, &output.text);
                        let line_ending =
                            selection.is_none().then_some(output.line_ending).flatten();
                        if selection.is_some() {
                            changes = format_changes(&snapshot, changes, selection, None)
                                .map_err(|error| StepFailure::Failed(error.to_string()))?;
                        }
                        Ok(Some(ComputedEdit {
                            version,
                            changes,
                            line_ending,
                        }))
                    });
                let _ = send.send(edit);
                let _ = finished.send(());
            });
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => {
                let failure = StepFailure::Failed(format!("Could not start Prettier. {error}"));
                return (Task::ready(Err(failure)), None);
            }
        };
        let task = cx.background_executor().spawn(async move {
            let edit = receive.await;
            let _ = worker.join();
            edit.unwrap_or_else(|_| Err(StepFailure::Failed("Prettier worker stopped".into())))
        });
        (task, Some(cancel))
    }

    pub(crate) fn server_format_edit(
        &mut self,
        id: DocumentId,
        selection: Option<Range<usize>>,
        include_cleanup: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<ComputedEdit, StepFailure>> {
        self.sync_language_server(cx);
        if include_cleanup {
            self.sync_web_document_for_action(id, cx);
        } else {
            self.sync_web_document_on_save(id, cx);
        }
        let kind = self
            .documents
            .get(id)
            .and_then(|doc| primary(&doc.path).map(|(kind, _)| kind));
        let web = kind.is_some();
        let python = self
            .documents
            .get(id)
            .is_some_and(|doc| crate::python_status::is_python(&doc.path));
        let unavailable = || {
            let reason = kind.map_or(UNAVAILABLE, |kind| self.web_formatter_unavailable(kind));
            let reason = if python {
                crate::python_reformat::UNAVAILABLE
            } else {
                reason
            };
            Task::ready(Err(StepFailure::Unavailable(reason.into())))
        };
        let Some(doc) = self.documents.get(id) else {
            return unavailable();
        };
        let Some(version) = self.quality_edit_version(id) else {
            return unavailable();
        };
        let target = if web {
            self.web_document_server(id)
                .map(|(session, connection, key, _)| (session, connection, key))
        } else {
            self.lsp_session
                .as_ref()
                .zip(self.lsp_status.connection.as_ref())
                .zip(
                    doc.key()
                        .filter(|key| self.lsp_attached.get(&id) == Some(*key)),
                )
                .map(|((session, connection), key)| (session, connection, key))
        };
        let target = if python {
            self.web_document_server_for(id, tempest_lsp::web::ServerKind::Ruff)
                .map(|(session, connection, key, _)| (session, connection, key))
        } else {
            target
        };
        let Some((session, connection, key)) = target else {
            return unavailable();
        };
        if !connection.capabilities.formatting && !(web && selection.is_some()) {
            return unavailable();
        }
        if selection.is_some() && !connection.capabilities.range_formatting {
            let reason = if web {
                crate::web_reformat::NO_RANGE_FORMATTING
            } else {
                NO_RANGE_FORMATTING
            };
            let reason = if python {
                crate::python_reformat::NO_RANGE_FORMATTING
            } else {
                reason
            };
            return Task::ready(Err(StepFailure::Unavailable(reason.into())));
        }
        let Some(snapshot) = doc.server_snapshot() else {
            return unavailable();
        };
        let config = include_cleanup.then(|| doc.editorconfig.clone()).flatten();
        let config = if python && selection.is_some() {
            None
        } else {
            config
        };
        let mut options = options(doc, &self.settings);
        if !include_cleanup {
            options.trim_trailing_whitespace = Some(false);
            options.insert_final_newline = Some(false);
            options.trim_final_newlines = Some(false);
        }
        let (reply, incoming) = tokio::sync::oneshot::channel();
        session.send(Command::Request {
            key: Some(key.clone()),
            version: version.document,
            generation: connection.generation,
            query: Query::Formatting {
                range: selection.clone(),
                options,
            },
            reply,
        });
        // Ruff can expand a selected range to the enclosing expression.
        let selection = if python { None } else { selection };
        cx.background_executor().spawn(async move {
            let edits = match incoming.await {
                Ok(Ok(Answer::TextEdits(edits))) => edits,
                Ok(Ok(Answer::Stale)) | Err(_) => return Err(StepFailure::Stale),
                Ok(Err(error)) => {
                    return Err(StepFailure::Failed(format!(
                        "Could not reformat the file. {}",
                        crate::state::quality_edit::language_request_notice(&error)
                    )));
                }
                Ok(Ok(_)) => {
                    return Err(StepFailure::Failed("Unexpected formatting response".into()));
                }
            };
            let changes = format_changes(&snapshot, edits, selection, config.as_ref())
                .map_err(|error| StepFailure::Failed(error.to_string()))?;
            Ok(ComputedEdit::new(version, changes))
        })
    }

    fn reformat_code(&mut self, cx: &mut Context<Self>) {
        if !ActionId::ReformatCode
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        if self.defer_starting_rust_action(cx, Self::reformat_code) {
            return;
        }
        let Some(id) = self.documents.active else {
            return;
        };
        self.break_edit_run();
        self.flush_document_syntax(id, cx);
        let Some(doc) = self.documents.get(id) else {
            return;
        };
        let selection = doc
            .selections
            .selections
            .iter()
            .find(|selection| !selection.is_empty())
            .map(|selection| selection.range());
        let key = doc.key().cloned();
        let (request, _) = self.format_edit(id, selection, cx);
        let epoch = self.lsp_epoch;
        cx.spawn(async move |this, cx| {
            let edit = request.await;
            let _ = this.update(cx, |this, cx| {
                if this.lsp_epoch != epoch || this.code_quality.is_shutting_down() {
                    return;
                }
                let result = edit.and_then(|edit| {
                    if !this
                        .documents
                        .get(id)
                        .is_some_and(|doc| formattable(doc) && doc.key() == key.as_ref())
                        || this.rename.holds(id)
                    {
                        return Err(StepFailure::Stale);
                    }
                    this.apply_quality_edit_with(id, edit, keep_caret_on_line, cx)
                });
                match result {
                    Ok(_) => (),
                    Err(StepFailure::Stale) => this.quality_notice(CHANGED.into(), cx),
                    Err(
                        StepFailure::Unavailable(reason)
                        | StepFailure::Failed(reason)
                        | StepFailure::NotApplicable(reason),
                    ) => {
                        this.quality_notice(reason, cx);
                    }
                }
            });
        })
        .detach();
    }
}

fn keep_caret_on_line(
    doc: &Document,
    mut transaction: Transaction,
) -> Result<Transaction, StepFailure> {
    let original = doc.buffer.as_ref().ok_or(StepFailure::Stale)?;
    let primary = transaction.selections_before.selections[0];
    let position = original.byte_to_utf16_position(primary.head);
    let output = apply_text_edits(original, &transaction.changes)
        .map_err(|error| StepFailure::Failed(error.to_string()))?;
    let head = output.utf16_position_to_byte(position);
    let after = &mut transaction.selections_after;
    after.selections[0].head = head;
    if primary.is_empty() {
        after.selections[0].anchor = head;
    }
    after.normalize();
    Ok(transaction)
}
