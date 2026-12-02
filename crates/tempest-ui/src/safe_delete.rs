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
    find_usages::{UsageDelivery, grouped_usages},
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
                    ))
                })
                .ok()
                .flatten();
            let Some((request, removal, overlays)) = request else {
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
            let _ = owner.update(cx, |view, cx| {
                if !view.safe_delete_symbol_is_current(&subject, &root) {
                    return;
                }
                if target.is_some_and(|target| !view.action_document_is_live(&target)) {
                    usages.check =
                        UsageCheck::Unknown("the language server changed during the check".into());
                    usages.files.clear();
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
                let (id, inbox, _) = self.attach_usage_drain(cx);
                let usages = std::mem::take(&mut session.usages.files);
                let text = std::mem::take(&mut session.text);
                let task = cx.background_executor().spawn(async move {
                    let (mut groups, mut summary) =
                        grouped_usages(&usages, Scope::AllPlaces, false);
                    let (text, text_summary) = grouped_usages(&text, Scope::Project, false);
                    groups.extend(
                        text.into_iter()
                            .map(|(_, file)| (GroupKind::TextOccurrences, file)),
                    );
                    summary.matches += text_summary.matches;
                    inbox.lock().unwrap().usages = Some(UsageDelivery {
                        request: None,
                        result: Ok((groups, summary)),
                        timing: None,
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
                    Ok(plan) => view.start_refactor(plan, Origin::new(TITLE), cx),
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
        let sources = self.refactor_sources();
        let overlays = self.safe_delete_overlays();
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
            plan.push_delete(&path, &sources)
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
                        Ok((plan, (check, importers))) => {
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
