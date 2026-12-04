//! Safe Delete commands and the shared modal's response.
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gpui::{Context, Task, Window};
use tempest_project::DocumentKey;
use tempest_syntax::removal::{Removal, removable_at};
use tempest_text::Buffer;

use crate::{
    find_usages::{UsageDelivery, UsageResult, grouped_usages},
    find_window::Focus,
    foundation::Foundation,
    refactor::Origin,
    state::{
        dialog::{Choice, Dialog, Kind},
        documents::DocumentId,
        find_results::{GroupKind, Source},
        find_usages::{Scope, UsageFile, UsageQuery},
        intention_bulb::Target,
        lsp::Query,
        safe_delete::{
            SymbolUsages, UsageCheck, symbol_plan, symbol_text_occurrences, symbol_usages,
        },
    },
};

const TITLE: &str = "Safe Delete";
const SERVER_UNAVAILABLE: &str = "the language server is not ready";
const SCRIPTS_CHANGED: &str = "an open script changed during the check";

#[derive(Clone)]
struct Symbol {
    id: DocumentId,
    version: u64,
    key: DocumentKey,
    before: Buffer,
    byte: usize,
}

impl Symbol {
    fn is_current(&self, view: &Foundation) -> bool {
        view.documents
            .get(self.id)
            .is_some_and(|doc| doc.version == self.version && doc.key() == Some(&self.key))
    }
}

pub(crate) struct Session {
    subject: Symbol,
    removal: Removal,
    root: PathBuf,
    query: UsageQuery,
    usages: SymbolUsages,
    text: Vec<UsageFile>,
    text_error: Option<String>,
    text_task: Option<Task<()>>,
    cancel_text: Arc<AtomicBool>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel_text.store(true, Ordering::Relaxed);
    }
}

impl Foundation {
    pub(crate) fn open_safe_delete_symbol(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.file_operation {
            return;
        }
        self.refactor_gen.safe_delete_scan = None;
        self.flush_pending_command(cx);
        self.break_edit_run();
        self.sync_language_server(cx);
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let Some(doc) = self.documents.active() else {
            return;
        };
        let (Some(before), Some(key), Some(selection)) = (
            doc.buffer.as_ref(),
            doc.key(),
            doc.selections.selections.first(),
        ) else {
            return;
        };
        if doc.read_only_reason.is_some()
            || !crate::state::change_signature::project_script(key.path(), &root)
        {
            self.safe_delete_notice("Select a writable project declaration.", cx);
            return;
        }
        let subject = Symbol {
            id: doc.id,
            version: doc.version,
            key: key.clone(),
            before: before.snapshot(),
            byte: selection.head,
        };
        let tree = doc.syntax.tree(doc.version).cloned();
        self.refactor_gen.safe_delete_request = Some(cx.spawn(async move |owner, cx| {
            let worker = cx.background_executor().spawn(async move {
                let tree = tree.or_else(|| {
                    crate::state::move_symbol::parse(subject.key.path(), &subject.before)
                });
                let removal = tree
                    .ok_or_else(|| "Syntax is unavailable.".to_owned())
                    .and_then(|tree| {
                        removable_at(&tree, &subject.before, subject.byte)
                            .map_err(|reason| reason.to_string())
                    });
                (subject, removal)
            });
            let (subject, removal) = worker.await;
            let request = owner
                .update(cx, |view, cx| {
                    if !view.safe_delete_symbol_is_current(&subject, &root) {
                        return None;
                    }
                    let removal = match removal {
                        Ok(removal) => removal,
                        Err(reason) => {
                            view.safe_delete_notice(reason, cx);
                            return None;
                        }
                    };
                    Some((
                        view.safe_delete_references(&subject, removal.name.start),
                        removal,
                        view.safe_delete_overlays(),
                        view.safe_delete_script_versions(),
                    ))
                })
                .ok()
                .flatten();
            let Some((request, removal, overlays, script_versions)) = request else {
                return;
            };
            let (target, answer) = if let Some((target, reply)) = request {
                let answer = match reply.await {
                    Ok(answer) => answer.map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                };
                (Some(target), answer)
            } else {
                (None, Err(SERVER_UNAVAILABLE.into()))
            };
            let worker = cx.background_executor().spawn(async move {
                let usages = symbol_usages(
                    answer,
                    &subject.key,
                    &subject.before,
                    &removal,
                    &root,
                    &overlays,
                );
                (subject, removal, usages, root)
            });
            let (subject, removal, mut usages, root) = worker.await;
            if usages.check == UsageCheck::None && removal.exported {
                let request = owner
                    .update(cx, |view, _| {
                        let target = target.as_ref()?;
                        if !view.safe_delete_symbol_is_current(&subject, &root)
                            || !view.action_document_is_live(target)
                        {
                            return None;
                        }
                        view.intentions_request(target, Query::TypeScriptProjectConfigured)
                    })
                    .ok()
                    .flatten();
                let configured = if let Some(request) = request {
                    matches!(
                        request.await,
                        Ok(Ok(crate::state::lsp::Answer::TypeScriptProjectConfigured(
                            true
                        )))
                    )
                } else {
                    false
                };
                usages.require_configured_project(configured);
            }
            let _ = owner.update(cx, |view, cx| {
                if !view.safe_delete_symbol_is_current(&subject, &root) {
                    return;
                }
                if target.is_some_and(|target| !view.action_document_is_live(&target)) {
                    usages.check =
                        UsageCheck::Unknown("the language server changed during the check".into());
                    usages.files.clear();
                }
                if usages.check == UsageCheck::None
                    && script_versions != view.safe_delete_script_versions()
                {
                    usages.check = UsageCheck::Unknown(SCRIPTS_CHANGED.into());
                }
                view.finish_symbol_safe_delete(subject, removal, usages, root, cx);
            });
        }));
    }

    fn safe_delete_symbol_is_current(&self, subject: &Symbol, root: &std::path::Path) -> bool {
        self.dialog.is_none()
            && !self.file_operation
            && self.documents.active == Some(subject.id)
            && self.canonical_file_operation_root.as_deref() == Some(root)
            && subject.is_current(self)
    }

    fn safe_delete_references(
        &self,
        subject: &Symbol,
        byte: usize,
    ) -> Option<(
        Target,
        tokio::sync::oneshot::Receiver<Result<crate::state::lsp::Answer, tempest_lsp::rpc::Error>>,
    )> {
        let connection = self.lsp_status.connection.as_ref()?;
        let doc = self.documents.get(subject.id)?;
        if !connection.capabilities.references
            || self.lsp_attached.get(&doc.id) != Some(&subject.key)
            || !doc.mode.language_features_enabled()
        {
            return None;
        }
        let target = Target {
            epoch: self.lsp_epoch,
            generation: connection.generation,
            document: doc.id,
            version: subject.version,
            key: subject.key.clone(),
            selection: *doc.selections.selections.first()?,
        };
        let reply = self.intentions_request(&target, Query::References { byte })?;
        Some((target, reply))
    }

    pub(crate) fn safe_delete_notice(&mut self, reason: impl Into<String>, cx: &mut Context<Self>) {
        self.replace_dialog(Some(Dialog::notice(TITLE.into(), reason.into())));
        cx.notify();
    }

    fn safe_delete_overlays(&self) -> HashMap<DocumentKey, Buffer> {
        self.documents
            .tabs
            .iter()
            .filter(|doc| doc.view.is_none() && doc.valid_utf8)
            .filter_map(|doc| Some((doc.key()?.clone(), doc.buffer.as_ref()?.snapshot())))
            .collect()
    }

    fn safe_delete_script_versions(&self) -> HashMap<DocumentId, (DocumentKey, u64)> {
        self.documents
            .tabs
            .iter()
            .filter(|doc| doc.view.is_none() && doc.valid_utf8 && doc.buffer.is_some())
            .filter_map(|doc| {
                let key = doc.key()?;
                crate::refactor_gen::script_language(key.path())?;
                Some((doc.id, (key.clone(), doc.version)))
            })
            .collect()
    }

    fn finish_symbol_safe_delete(
        &mut self,
        subject: Symbol,
        removal: Removal,
        usages: SymbolUsages,
        root: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let symbol = subject
            .before
            .slice(removal.name.clone())
            .unwrap()
            .to_string();
        let query = UsageQuery {
            origin: subject.key.clone(),
            byte: removal.name.start,
            symbol,
            scope: Scope::AllPlaces,
        };
        let session = Session {
            subject,
            removal,
            root,
            query,
            usages,
            text: Vec::new(),
            text_error: None,
            cancel_text: Arc::new(AtomicBool::new(false)),
            text_task: None,
        };
        if session.usages.check == UsageCheck::None {
            self.apply_symbol_safe_delete(&session, cx);
        } else {
            let confirm = matches!(session.usages.check, UsageCheck::Found(_));
            let path = session
                .subject
                .key
                .path()
                .strip_prefix(&session.root)
                .unwrap_or(session.subject.key.path())
                .display()
                .to_string();
            let body = symbol_message(&session, false);
            self.refactor_gen.safe_delete_file = None;
            self.refactor_gen.safe_delete = Some(session);
            self.replace_dialog(Some(Dialog::usages_detected(path, body, confirm)));
            self.tooltips.hide_on_input();
            cx.notify();
        }
    }

    fn apply_symbol_safe_delete(&mut self, session: &Session, cx: &mut Context<Self>) {
        if !session.subject.is_current(self)
            || self.canonical_file_operation_root.as_deref() != Some(&session.root)
        {
            self.safe_delete_notice("The declaration changed. Run Safe Delete again.", cx);
            return;
        }
        if session.removal.parameter {
            self.delete_parameter(session, cx);
            return;
        }
        let result = symbol_plan(
            &session.subject.key,
            Some(session.subject.version),
            &session.removal,
            &self.refactor_sources(),
            &session.root,
        );
        match result {
            Ok(plan) => self.start_refactor(plan, Origin::new(TITLE), cx),
            Err(error) => self.safe_delete_notice(error.to_string(), cx),
        }
    }

    pub(crate) fn respond_safe_delete_dialog(
        &mut self,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(Kind::SafeDelete { .. }) = self.dialog.as_ref().map(|dialog| dialog.kind) else {
            return false;
        };
        if let Some(file) = self.refactor_gen.safe_delete_file.take() {
            self.replace_dialog(None);
            if choice == Choice::DeleteAnyway
                && self.canonical_file_operation_root.as_deref() == Some(file.root.as_path())
            {
                self.start_refactor(file.plan, Origin::new(TITLE), cx);
            }
            cx.notify();
            return true;
        }
        let Some(mut session) = self.refactor_gen.safe_delete.take() else {
            self.replace_dialog(None);
            cx.notify();
            return true;
        };
        match choice {
            Choice::ToggleTextOccurrences => {
                self.refactor_gen.safe_delete = Some(session);
                self.toggle_safe_delete_text(cx);
                return true;
            }
            Choice::DeleteAnyway => {
                self.replace_dialog(None);
                self.apply_symbol_safe_delete(&session, cx);
            }
            Choice::ViewUsages if matches!(session.usages.check, UsageCheck::Found(_)) => {
                self.replace_dialog(None);
                self.begin_find_session(
                    Source::Usages(session.query.clone()),
                    Focus::Tree,
                    window,
                    cx,
                );
                let id = self.find_window.window.active().unwrap().id;
                let (inbox, _) = self.attach_usage_drain(id, cx);
                let usages = std::mem::take(&mut session.usages.files);
                let text = std::mem::take(&mut session.text);
                let task = cx.background_executor().spawn(async move {
                    let (mut groups, mut summary) = grouped_usages(&usages, None, false);
                    let (text, text_summary) =
                        grouped_usages(&text, Some(&tempest_scopes::Membership::All), false);
                    groups.extend(
                        text.into_iter()
                            .map(|(_, file)| (GroupKind::TextOccurrences, file)),
                    );
                    summary.matches += text_summary.matches;
                    inbox.lock().unwrap().usages = Some(UsageDelivery {
                        request: None,
                        result: Ok(UsageResult::Grouped(groups, summary)),
                    });
                });
                self.find_window.set_usage_task(id, task);
            }
            _ => self.replace_dialog(None),
        }
        cx.notify();
        true
    }

    fn toggle_safe_delete_text(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        let Kind::SafeDelete {
            text_occurrences,
            checkbox: true,
        } = &mut dialog.kind
        else {
            return;
        };
        let Some(session) = self.refactor_gen.safe_delete.as_mut() else {
            return;
        };
        *text_occurrences = !*text_occurrences;
        session.cancel_text.store(true, Ordering::Relaxed);
        session.text_task = None;
        session.text.clear();
        session.text_error = None;
        let selected = *text_occurrences;
        if selected {
            let root = session.root.clone();
            let symbol = session.query.symbol.clone();
            let token = Arc::new(AtomicBool::new(false));
            session.cancel_text = token.clone();
            let overlays = self.safe_delete_overlays();
            let background_token = token.clone();
            let worker = cx.background_executor().spawn(async move {
                symbol_text_occurrences(&root, &symbol, &overlays, &background_token)
            });
            let task = cx.spawn(async move |owner, cx| {
                let result = worker.await;
                let _ = owner.update(cx, |view, cx| {
                    let Some(session) = view
                        .refactor_gen
                        .safe_delete
                        .as_mut()
                        .filter(|session| Arc::ptr_eq(&session.cancel_text, &token))
                    else {
                        return;
                    };
                    let Some(dialog) = view.dialog.as_mut() else {
                        return;
                    };
                    match result {
                        Ok(text) => session.text = text,
                        Err(reason) => session.text_error = Some(reason),
                    }
                    session.text_task.take();
                    dialog.body = symbol_message(session, false);
                    cx.notify();
                });
            });
            let session = self.refactor_gen.safe_delete.as_mut().unwrap();
            session.text_task = Some(task);
        }
        let session = self.refactor_gen.safe_delete.as_ref().unwrap();
        self.dialog.as_mut().unwrap().body = symbol_message(session, selected);
        cx.notify();
    }
}

fn symbol_message(session: &Session, searching_text: bool) -> String {
    match &session.usages.check {
        UsageCheck::Unknown(reason) => format!("Usages could not be checked: {reason}"),
        UsageCheck::Found(code) => {
            let count = code
                + session
                    .text
                    .iter()
                    .map(|file| file.usages.len())
                    .sum::<usize>();
            let files = session
                .usages
                .files
                .iter()
                .chain(&session.text)
                .map(|file| &file.path)
                .collect::<HashSet<_>>()
                .len();
            let mut body = usage_count(count, files);
            if searching_text {
                body.push_str("\n\nSearching comments and strings…");
            } else if let Some(reason) = &session.text_error {
                body.push_str(&format!(
                    "\n\nText occurrences could not be checked: {reason}"
                ));
            } else if !session.text.is_empty() {
                body.push_str(&format!("\n\nText occurrences: {}", count - code));
            }
            body
        }
        UsageCheck::None => String::new(),
    }
}

fn usage_count(count: usize, files: usize) -> String {
    let usages = if count == 1 { "usage" } else { "usages" };
    let paths = if files == 1 { "file" } else { "files" };
    format!("{count} {usages} in {files} {paths}.")
}

#[cfg(test)]
#[path = "safe_delete_tests.rs"]
mod safe_delete_tests;

impl Foundation {
    fn delete_parameter(&mut self, session: &Session, cx: &mut Context<Self>) {
        use crate::state::lsp::Answer;
        use crate::state::safe_delete::ParameterRemoval;
        use tempest_syntax::call_sites::Kind;

        let symbol = session.subject.clone();
        let root = session.root.clone();
        let removal = session.removal.clone();
        self.refactor_gen.safe_delete_request = Some(cx.spawn(async move |owner, cx| {
            let worker = cx.background_executor().spawn(async move {
                let param = ParameterRemoval::find(symbol.key.path(), &symbol.before, &removal);
                (symbol, param)
            });
            let (symbol, parameter) = worker.await;
            let request = owner.update(cx, |view, cx| {
                if !view.safe_delete_symbol_is_current(&symbol, &root) {
                    return None;
                }
                let parameter = match parameter {
                    Ok(parameter) => parameter,
                    Err(error) => {
                        view.safe_delete_notice(error, cx);
                        return None;
                    }
                };
                let byte = parameter.callable().symbol.start;
                let Some((target, references)) = view.safe_delete_references(&symbol, byte) else {
                    view.safe_delete_notice("Call sites could not be checked. The language server is not ready.", cx);
                    return None;
                };
                let implementations = (parameter.callable().kind == Kind::Method
                    && view.lsp_status.connection.as_ref().is_some_and(|session| session.capabilities.implementation))
                    .then(|| view.intentions_request(&target, Query::Locations {
                        kind: tempest_lsp::locations::Kind::Implementation,
                        byte,
                    })).flatten();
                Some((target, references, implementations, parameter, view.refactor_sources().versions()))
            }).ok().flatten();
            let Some((target, references, implementations, parameter, versions)) = request else { return };
            let refs = match references.await {
                Ok(Ok(Answer::References { targets, capped: false, .. })) => Some(targets),
                _ => None,
            };
            let implementations = if let Some(implementations) = implementations {
                match implementations.await {
                    Ok(Ok(Answer::Locations(targets))) => Some(targets),
                    _ => None,
                }
            } else {
                Some(Vec::new())
            };
            let worker = owner.update(cx, |view, cx| {
                if !view.safe_delete_symbol_is_current(&symbol, &root)
                    || !view.action_document_is_live(&target) {
                    return None;
                }
                let (Some(refs), Some(implementations)) = (refs, implementations) else {
                    view.safe_delete_notice("Call sites could not be checked. Run Safe Delete again when references are available.", cx);
                    return None;
                };
                let sources = view.refactor_sources().at_request(&versions, None);
                let work_root = root.clone();
                Some(cx.background_executor().spawn(async move {
                    let plan = parameter.plan(
                        (&symbol.key, symbol.version, &symbol.before),
                        refs, implementations, &sources, &work_root,
                    );
                    (symbol, plan)
                }))
            }).ok().flatten();
            let Some(worker) = worker else { return };
            let (symbol, plan) = worker.await;
            let _ = owner.update(cx, |view, cx| {
                if !view.safe_delete_symbol_is_current(&symbol, &root)
                    || !view.action_document_is_live(&target) {
                    return;
                }
                match plan {
                    Ok(plan) => {
                        let mut origin = Origin::new(TITLE);
                        origin.preview = true;
                        origin.atomic_preview = true;
                        view.start_refactor(plan, origin, cx);
                    }
                    Err(error) => view.safe_delete_notice(error, cx),
                }
            });
        }));
    }
}

pub(crate) struct FileSession {
    plan: crate::state::refactor::EditPlan,
    root: PathBuf,
    importers: Vec<crate::state::safe_delete::Importer>,
}

pub(crate) struct FileScan {
    _task: Task<()>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for FileScan {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Foundation {
    pub(crate) fn open_safe_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::state::{actions::ActionId, focus::FocusRegion};

        if self.dialog.is_some() || self.file_operation {
            return;
        }
        if self.menu_target.is_some() {
            self.run_menu_action(ActionId::SafeDelete, window, cx);
        } else if self.focus.owns(FocusRegion::Tree) {
            if let Some(path) = self.selected_move_source(cx) {
                self.open_safe_delete_file(path, cx);
            }
        } else if self.focus.owns(FocusRegion::Editor) {
            self.open_safe_delete_symbol(cx);
        }
    }

    pub(crate) fn open_safe_delete_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        use crate::state::refactor::DeleteBaseline;
        use tempest_lsp::code_action::EditSource;
        use tempest_project::TrustStore;

        if self.dialog.is_some() || self.file_operation || path.is_dir() {
            return;
        }
        if crate::refactor_gen::script_language(&path).is_none() {
            self.safe_delete_notice("Select a JavaScript or TypeScript file.", cx);
            return;
        }
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let baseline = match DeleteBaseline::capture(&root, &path) {
            Ok(baseline) => baseline,
            Err(conflict) => return self.safe_delete_notice(conflict.reason, cx),
        };
        let sources = self.refactor_sources();
        let overlays = self.safe_delete_overlays();
        let script_versions = self.safe_delete_script_versions();
        let trust_dir = self
            .folder_trust
            .as_ref()
            .map(|trust| trust.store().directory().to_owned());
        let cancelled = Arc::new(AtomicBool::new(false));
        let token = cancelled.clone();
        let work_root = root.clone();
        let worker = cx.background_executor().spawn(async move {
            let mut plan =
                crate::state::refactor::EditPlan::empty(TITLE, EditSource::Inline, &work_root)
                    .map_err(|error| error.to_string())?;
            plan.push_delete_from(baseline, &sources)
                .map_err(|conflict| conflict.reason)?;
            let result = match trust_dir {
                Some(dir) => crate::state::safe_delete::file_usages(
                    &work_root,
                    &path,
                    &TrustStore::load(dir),
                    &overlays,
                    &token,
                ),
                None => (
                    UsageCheck::Unknown("the project is not trusted".into()),
                    Vec::new(),
                ),
            };
            Ok::<_, String>((plan, result))
        });
        self.refactor_gen.safe_delete_request = None;
        self.refactor_gen.safe_delete_scan = Some(FileScan {
            _task: cx.spawn(async move |owner, cx| {
                let result = worker.await;
                let _ = owner.update(cx, |view, cx| {
                    if view.dialog.is_some()
                        || view.file_operation
                        || view.canonical_file_operation_root.as_deref() != Some(root.as_path())
                    {
                        return;
                    }
                    match result {
                        Ok((plan, (mut check, importers))) => {
                            if check == UsageCheck::None
                                && script_versions != view.safe_delete_script_versions()
                            {
                                check = UsageCheck::Unknown(SCRIPTS_CHANGED.into());
                            }
                            let [crate::state::refactor::FsOp::Delete { path }] =
                                plan.ops.as_slice()
                            else {
                                return;
                            };
                            let label = path
                                .strip_prefix(&root)
                                .unwrap_or(path)
                                .display()
                                .to_string();
                            view.finish_file_safe_delete(
                                FileSession {
                                    plan,
                                    root,
                                    importers,
                                },
                                label,
                                check,
                                cx,
                            );
                        }
                        Err(reason) => view.safe_delete_notice(reason, cx),
                    }
                });
            }),
            cancelled,
        });
    }

    fn finish_file_safe_delete(
        &mut self,
        session: FileSession,
        label: String,
        check: UsageCheck,
        cx: &mut Context<Self>,
    ) {
        match check {
            UsageCheck::None => self.start_refactor(session.plan, Origin::new(TITLE), cx),
            UsageCheck::Found(_) | UsageCheck::Unknown(_) => {
                let body = match check {
                    UsageCheck::Found(count) => {
                        let unique = session
                            .importers
                            .iter()
                            .map(|row| &row.path)
                            .collect::<HashSet<_>>();
                        usage_count(count, unique.len())
                    }
                    UsageCheck::Unknown(reason) => format!("Usages could not be checked: {reason}"),
                    UsageCheck::None => unreachable!(),
                };
                self.refactor_gen.safe_delete = None;
                self.refactor_gen.safe_delete_file = Some(session);
                self.replace_dialog(Some(Dialog::usages_detected(label, body, false)));
                self.tooltips.hide_on_input();
                cx.notify();
            }
        }
    }

    pub(crate) fn safe_delete_importers(
        &self,
        a: &crate::theme_adapter::ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        use crate::theme_adapter::{color, length};
        use gpui::{div, prelude::*, uniform_list};
        let session = self.refactor_gen.safe_delete_file.as_ref()?;
        if !self
            .dialog
            .as_ref()
            .is_some_and(|d| matches!(d.kind, Kind::SafeDelete { .. }))
            || session.importers.is_empty()
        {
            return None;
        }
        let s = &a.scales;
        let c = &a.theme.color;
        let total = session.importers.len();
        let rows = total.min(s.metric.picker_max_rows as usize);
        Some(
            div()
                .debug_selector(|| "safe-delete-importers".into())
                .h(length(rows as f32 * s.metric.picker_row_height))
                .rounded(length(s.radius.sm))
                .border(length(s.border.hairline))
                .border_color(color(c.border_default))
                .overflow_hidden()
                .child(
                    uniform_list(
                        "safe-delete-importers-list",
                        total,
                        cx.processor(|view, visible: std::ops::Range<usize>, _, cx| {
                            let a = cx.global::<crate::theme_adapter::ThemeAdapter>();
                            let s = &a.scales;
                            let c = &a.theme.color;
                            let files = &view
                                .refactor_gen
                                .safe_delete_file
                                .as_ref()
                                .unwrap()
                                .importers;
                            visible
                                .filter_map(|index| files.get(index))
                                .map(|row| {
                                    div()
                                        .h(length(s.metric.picker_row_height))
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap(length(s.space.step_2))
                                        .px(length(s.space.step_2))
                                        .child(
                                            div()
                                                .flex_1()
                                                .truncate()
                                                .text_color(color(c.text_primary))
                                                .child(format!(
                                                    "{}:{}",
                                                    row.path.display(),
                                                    row.line
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_color(color(c.text_muted))
                                                .child(row.specifier.clone()),
                                        )
                                })
                                .collect()
                        }),
                    )
                    .size_full(),
                )
                .into_any_element(),
        )
    }
}

impl Foundation {
    pub(crate) fn arrange_safe_delete_scene(
        &mut self,
        file: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::focus::FocusRegion;

        let root = self
            .canonical_file_operation_root
            .clone()
            .expect("scene root");
        if file {
            let path = self
                .documents
                .active()
                .unwrap()
                .key()
                .unwrap()
                .path()
                .to_owned();
            let selected = self
                .selected_move_source(cx)
                .and_then(|path| path.canonicalize().ok());
            if selected.as_deref() != Some(path.as_path()) {
                let relative = path.strip_prefix(&root).unwrap();
                let shown = self.project_root.as_ref().unwrap().join(relative);
                let id = self.documents.active.unwrap();
                let owner = cx.entity().downgrade();
                self.project.as_ref().unwrap().update(cx, |tree, cx| {
                    tree.reveal(shown, owner, id, cx);
                });
                self.focus_region(FocusRegion::Tree, window, cx);
                return;
            }
            self.focus_region(FocusRegion::Tree, window, cx);
            let targets = fixture_usage_targets(&root, false);
            let importer = root.join("src/refactor-gen/legacy-report-user.ts");
            let before = targets.1.values().next().unwrap();
            let tree = crate::state::move_symbol::parse(&importer, before).unwrap();
            let imports = tempest_syntax::module_refs::specifiers(&tree, before)
                .into_iter()
                .map(|(range, specifier)| crate::state::safe_delete::Importer {
                    path: importer.strip_prefix(&root).unwrap().to_owned(),
                    line: before.byte_to_line(range.start) + 1,
                    specifier,
                })
                .collect::<Vec<_>>();
            let mut plan = crate::state::refactor::EditPlan::empty(
                TITLE,
                tempest_lsp::code_action::EditSource::Inline,
                &root,
            )
            .unwrap();
            plan.push_delete(&path, &self.refactor_sources()).unwrap();
            let check = UsageCheck::Found(imports.len());
            self.finish_file_safe_delete(
                FileSession {
                    plan,
                    root: root.clone(),
                    importers: imports,
                },
                path.strip_prefix(root).unwrap().display().to_string(),
                check,
                cx,
            );
        } else {
            self.seed_safe_delete_symbol(false, root, window, cx);
        }
        self.document_scene_ready = true;
        self.hold_scene_caret(cx);
    }

    fn seed_safe_delete_symbol(
        &mut self,
        perf: bool,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc = self.documents.active().unwrap();
        let before = doc.buffer.as_ref().unwrap().snapshot();
        let byte = before.to_string().find("legacyReport").unwrap();
        let subject = Symbol {
            id: doc.id,
            version: doc.version,
            key: doc.key().unwrap().clone(),
            before,
            byte,
        };
        let removal =
            removable_at(doc.syntax.tree(doc.version).unwrap(), &subject.before, byte).unwrap();
        self.focus_editor(window, cx);
        self.select_at(byte, false, false, cx);
        let work = move || {
            let (targets, overlays) = fixture_usage_targets(&root, perf);
            let answer = crate::state::lsp::Answer::References {
                answered: std::time::Instant::now(),
                targets,
                capped: false,
            };
            let usages = symbol_usages(
                Ok(answer),
                &subject.key,
                &subject.before,
                &removal,
                &root,
                &overlays,
            );
            (subject, removal, usages, root)
        };
        if perf {
            let worker = cx.background_executor().spawn(async move { work() });
            cx.spawn(async move |owner, cx| {
                let (subject, removal, usages, root) = worker.await;
                let _ = owner.update(cx, |view, cx| {
                    if let UsageCheck::Found(count) = usages.check {
                        crate::measurement::record(|m| {
                            m.safe_delete.as_mut().unwrap().usages = count
                        });
                    }
                    view.finish_symbol_safe_delete(subject, removal, usages, root, cx);
                });
            })
            .detach();
        } else {
            let (subject, removal, usages, root) = work();
            self.finish_symbol_safe_delete(subject, removal, usages, root, cx);
        }
    }

    pub fn start_perf_safe_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::state::measurement::SafeDeleteReadings;
        let root = self
            .canonical_file_operation_root
            .clone()
            .expect("Safe Delete perf root");
        crate::measurement::record(|m| {
            m.safe_delete = Some(SafeDeleteReadings::begin(crate::measurement::now()));
        });
        self.seed_safe_delete_symbol(true, root, window, cx);
    }

    pub fn perf_safe_delete_view_usages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        assert!(self.respond_safe_delete_dialog(Choice::ViewUsages, window, cx));
    }

    pub fn perf_safe_delete_find_ready(&self) -> bool {
        let Some(tab) = self.find_window.window.active() else {
            return false;
        };
        matches!(&tab.run.status, crate::state::find_results::Status::Done(summary)
            if summary.matches == crate::state::measurement::SafeDeleteReadings::USAGES)
    }

    pub fn perf_safe_delete_scroll(&mut self, index: usize, cx: &mut Context<Self>) {
        assert!(self.perf_safe_delete_find_ready());
        let time = crate::measurement::now();
        crate::measurement::record(|m| m.safe_delete.as_mut().unwrap().request_scroll(time));
        self.find_window
            .scroll
            .scroll_to_item_strict(index, gpui::ScrollStrategy::Top);
        cx.notify();
    }
}

fn fixture_usage_targets(
    root: &std::path::Path,
    perf: bool,
) -> (
    Vec<crate::state::lsp::UsageTarget>,
    HashMap<DocumentKey, Buffer>,
) {
    use crate::state::{lsp::UsageTarget, measurement::SafeDeleteReadings};
    use tempest_lsp::{lifecycle::Encoding, sync::Range};

    let path = root.join("src/refactor-gen/legacy-report-user.ts");
    let key = DocumentKey::new(&path).unwrap();
    let source = if perf {
        "legacyReport(\"Weekly totals\");\n".repeat(SafeDeleteReadings::USAGES)
    } else {
        std::fs::read_to_string(&path).expect("Safe Delete users fixture")
    };
    let buffer = Buffer::new(&source);
    let targets = source
        .match_indices("legacyReport")
        .map(|(byte, name)| UsageTarget {
            key: key.clone(),
            encoding: Encoding::Utf16,
            range: Range {
                start: Encoding::Utf16.position(&buffer, byte),
                end: Encoding::Utf16.position(&buffer, byte + name.len()),
            },
        })
        .collect();
    (targets, HashMap::from([(key, buffer)]))
}
