use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use gpui::{Context, Div, Stateful, Task, prelude::*};
use serde_json::json;
use tempest_format::{
    EslintReport, EslintWorkerError, Severity, Tool, Unavailable, discover, eslint_config,
};
use tempest_lsp::{
    diagnostics::{Batch, Diagnostic},
    lifecycle::Encoding,
    sync::key_to_uri,
};
use tempest_project::DocumentKey;
use tempest_text::Buffer;

use crate::{
    actions,
    analysis::document_allows,
    eslint_actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        analysis::Passive,
        documents::{Document, DocumentId},
        eslint::Scheduler,
        quality_edit::{ComputedEdit, StepFailure, changed_lines},
        test_subject::is_script_path,
    },
};

mod session;
use session::{Exit, Ready, Session, Worker};

pub(crate) use crate::state::eslint::ESLINT_SERVER;
const LINT_LIMIT: Duration = Duration::from_secs(75);
pub(crate) const FIX_LIMIT: Duration = Duration::from_secs(10);
const UNTRUSTED: &str = "This folder is not trusted. Reopen it and choose Trust to run ESLint.";
const NOT_CONFIGURED: &str = "ESLint is not configured";

pub(crate) fn is_eslint_config(filename: &str) -> bool {
    matches!(filename, "package.json" | ".eslintrc")
        || filename.starts_with("eslint.config.")
        || filename.starts_with(".eslintrc.")
}

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    root: PathBuf,
    path: OsString,
    epoch: u64,
}

#[derive(Default)]
pub(crate) struct Eslint {
    scope: Option<Scope>,
    generation: u64,
    scheduler: Scheduler,
    wake: Option<(Instant, Task<()>)>,
    session: Option<Session>,
    retiring: Option<Exit>,
    pub(crate) stopped: Option<String>,
    fixing: bool,
    #[cfg(test)]
    pub(crate) command: Option<Box<dyn Fn() -> tempest_process::Spec>>,
    deferred_config: bool,
}

impl Eslint {
    pub(crate) fn gate_document(&mut self, doc: &mut Document) {
        if document_allows(Passive::EslintLint, doc) {
            return;
        }
        self.scheduler.gate(doc.id);
        for store in [&mut doc.diagnostics, &mut doc.held] {
            if store.entries.iter().any(|row| row.server == ESLINT_SERVER) {
                store.remove_server(ESLINT_SERVER);
            }
        }
    }

    pub(crate) fn stop(&mut self) -> Option<Exit> {
        self.wake = None;
        self.generation = self.generation.wrapping_add(1);
        self.session
            .take()
            .map(|session| session.exit.clone())
            .or_else(|| self.retiring.take())
    }

    #[cfg(test)]
    pub(crate) fn scheduler_running(&self) -> bool {
        self.scheduler.is_running()
    }

    #[cfg(test)]
    pub(crate) fn tracks_project(&self) -> bool {
        self.scope.is_some() || self.session.is_some() || self.scheduler.is_running()
    }
}

struct Snapshot {
    id: DocumentId,
    key: DocumentKey,
    version: u64,
    buffer: Buffer,
}

impl Snapshot {
    fn new(doc: &Document) -> Option<Self> {
        Some(Self {
            id: doc.id,
            key: doc.key()?.clone(),
            version: doc.version,
            buffer: doc.server_snapshot()?,
        })
    }
}

fn candidate<'a>(doc: &'a Document, root: &Path) -> Option<&'a DocumentKey> {
    let key = doc.key()?;
    (key.path().starts_with(root)
        && doc.view.is_none()
        && doc.buffer.is_some()
        && doc.valid_utf8
        && doc.mode.language_features_enabled()
        && is_script_path(&doc.path))
    .then_some(key)
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    if ActionId::FixAllEslintProblems.spec().enabled(context, true) {
        element.on_action(
            cx.listener(|this, _: &actions::FixAllEslintProblems, _, cx| {
                this.fix_all_eslint(cx);
            }),
        )
    } else {
        element
    }
}

impl Foundation {
    fn eslint_scope(&self) -> Option<Scope> {
        let root = self.canonical_file_operation_root.as_ref()?;
        (self.settings.eslint_enabled
            && self.server_trust() == Some(true)
            && !self.code_quality.is_shutting_down())
        .then(|| Scope {
            root: root.clone(),
            path: self.lsp_environment.path.clone(),
            epoch: self.lsp_epoch,
        })
    }

    pub(crate) fn sync_eslint(&mut self, cx: &mut Context<Self>) {
        if self.code_quality.is_shutting_down() {
            return;
        }
        let scope = self.eslint_scope();
        if self.code_quality.eslint.scope != scope {
            let eslint = &mut self.code_quality.eslint;
            let exit = eslint.stop();
            eslint.scope = scope.clone();
            eslint.scheduler = Scheduler::default();
            eslint.deferred_config = false;
            eslint.stopped = None;
            eslint.fixing = false;
            eslint.retiring = exit.clone();
            self.clear_eslint_diagnostics();
            self.clear_intentions_eslint(cx);
            self.await_eslint_retirement(exit, cx);
        }
        let Some(scope) = scope else {
            return;
        };
        if self.analysis_allows_project(Passive::EslintConfigReload)
            && std::mem::take(&mut self.code_quality.eslint.deferred_config)
        {
            self.reload_eslint_config(cx);
        }
        let eslint = &mut self.code_quality.eslint;
        if eslint.retiring.is_some() || eslint.stopped.is_some() {
            return;
        }
        let now = cx.background_executor().now();
        eslint.scheduler.retain(|id, key| {
            self.documents
                .get(id)
                .and_then(|doc| candidate(doc, &scope.root))
                == Some(key)
        });
        for doc in &self.documents.tabs {
            if let Some(key) = candidate(doc, &scope.root)
                && document_allows(Passive::EslintLint, doc)
            {
                eslint.scheduler.observe(doc.id, key, doc.version, now);
            }
        }
        let Some((when, id)) = eslint.scheduler.next() else {
            eslint.wake = None;
            return;
        };
        if when > now {
            if eslint
                .wake
                .as_ref()
                .is_none_or(|(previous, _)| *previous != when)
            {
                let timer = cx.background_executor().timer(when.duration_since(now));
                eslint.wake = Some((
                    when,
                    cx.spawn(async move |this, cx| {
                        timer.await;
                        let _ = this.update(cx, |this, cx| this.sync_eslint(cx));
                    }),
                ));
            }
            return;
        }
        eslint.wake = None;
        let snapshot = Snapshot::new(self.documents.get(id).unwrap()).unwrap();
        eslint.scheduler.start(id);
        self.start_eslint_lint(scope, snapshot, cx);
    }

    pub(crate) fn cancel_eslint_save_fix(&mut self, cx: &mut Context<Self>) {
        let eslint = &mut self.code_quality.eslint;
        let exit = eslint.stop();
        eslint.retiring = exit.clone();
        eslint.scheduler = Scheduler::default();
        eslint.fixing = false;
        self.clear_intentions_eslint(cx);
        self.await_eslint_retirement(exit, cx);
        self.sync_eslint(cx);
    }

    fn await_eslint_retirement(&self, exit: Option<Exit>, cx: &mut Context<Self>) {
        if let Some(exit) = exit {
            let generation = self.code_quality.eslint.generation;
            cx.spawn(async move |this, cx| {
                exit.await;
                let _ = this.update(cx, |this, cx| {
                    if this.code_quality.eslint.generation == generation {
                        this.code_quality.eslint.retiring = None;
                        this.sync_eslint(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn start_eslint_lint(&mut self, scope: Scope, snapshot: Snapshot, cx: &mut Context<Self>) {
        let generation = self.code_quality.eslint.generation;
        let ready = self.eslint_worker(&scope, snapshot.key.clone(), false, cx);
        cx.spawn(async move |this, cx| {
            let buffer = snapshot.buffer.snapshot();
            let key = snapshot.key.clone();
            let result = match ready.await {
                Ok(worker) => worker
                    .request(move |worker| {
                        let text = buffer.serialize();
                        let mut result = worker.lint(key.path(), &text, LINT_LIMIT);
                        if matches!(result, Err(EslintWorkerError::Failed(_))) {
                            // The worker can recover once. Keep the last publish while it does.
                            result = worker.lint(key.path(), &text, LINT_LIMIT);
                        }
                        result.map(Some)
                    })
                    .await
                    .map_err(EslintWorkerError::Failed)
                    .and_then(|result| result),
                Err(StepFailure::Unavailable(_) | StepFailure::NotApplicable(_)) => Ok(None),
                Err(StepFailure::Failed(message)) => Err(EslintWorkerError::Failed(message)),
                Err(StepFailure::Stale) => Err(EslintWorkerError::Superseded),
            };
            let _ = this.update(cx, |this, cx| {
                if this.code_quality.eslint.generation != generation
                    || this.eslint_scope().as_ref() != Some(&scope)
                {
                    return;
                }
                this.finish_eslint_lint(snapshot, result, cx);
            });
        })
        .detach();
    }

    fn finish_eslint_lint(
        &mut self,
        snapshot: Snapshot,
        result: Result<Option<EslintReport>, EslintWorkerError>,
        cx: &mut Context<Self>,
    ) {
        let eslint = &mut self.code_quality.eslint;
        let doc = self
            .documents
            .get(snapshot.id)
            .filter(|doc| doc.key() == Some(&snapshot.key));
        let (configured, report) = match result {
            _ if doc.is_some_and(|doc| !document_allows(Passive::EslintLint, doc)) => {
                eslint.scheduler.gate(snapshot.id);
                (
                    eslint.scheduler.configured(snapshot.id, &snapshot.key),
                    None,
                )
            }
            Ok(report) => (report.is_some(), Some(report)),
            Err(EslintWorkerError::Unavailable(_) | EslintWorkerError::NotConfigured) => {
                (false, Some(None))
            }
            Err(error) => {
                eprintln!("tempest-eslint: {error}");
                (
                    eslint.scheduler.configured(snapshot.id, &snapshot.key),
                    None,
                )
            }
        };
        let linted = doc
            .filter(|doc| doc.version == snapshot.version)
            .and_then(|_| report.as_ref().map(|_| snapshot.version));
        eslint
            .scheduler
            .finish(snapshot.id, &snapshot.key, linted, configured);
        if eslint.stopped.is_none()
            && doc.is_some()
            && let Some(report) = report
        {
            self.publish_eslint(
                snapshot.id,
                snapshot.version,
                snapshot.key,
                snapshot.buffer,
                report,
            );
        }
        self.sync_eslint(cx);
        cx.notify();
    }

    pub(crate) fn publish_eslint(
        &mut self,
        id: DocumentId,
        version: u64,
        key: DocumentKey,
        buffer: Buffer,
        report: Option<EslintReport>,
    ) {
        let Some(doc) = self.documents.get(id).filter(|doc| doc.key() == Some(&key)) else {
            return;
        };
        let Ok(uri) = key_to_uri(&key) else {
            return;
        };
        let diagnostics: Vec<_> = report.filter(|report| !report.ignored).into_iter()
            .flat_map(|report| report.diagnostics)
            .map(|entry| {
                serde_json::from_value::<Diagnostic>(json!({
                    "range": {
                        "start": { "line": entry.start.line, "character": entry.start.column },
                        "end": { "line": entry.end.line, "character": entry.end.column }
                    },
                    "severity": match entry.severity { Severity::Error => 1, Severity::Warning => 2 },
                    "source": "eslint",
                    "code": entry.rule,
                    "message": entry.message,
                })).expect("ESLint diagnostic in LSP shape")
            }).collect();
        // Keep the diagnostic revision stable when ESLint has nothing to clear.
        if diagnostics.is_empty()
            && !doc
                .diagnostics
                .entries
                .iter()
                .chain(doc.held.entries.iter())
                .any(|entry| entry.server == ESLINT_SERVER)
        {
            return;
        }
        let batch = Batch {
            server: ESLINT_SERVER,
            uri,
            version: Some(i32::try_from(version).unwrap_or(i32::MAX)),
            diagnostics,
        };
        self.receive_diagnostics(key, batch, version, buffer, Encoding::Utf16);
    }

    fn clear_eslint_diagnostics(&mut self) {
        for doc in &mut self.documents.tabs {
            doc.diagnostics.remove_server(ESLINT_SERVER);
            doc.held.remove_server(ESLINT_SERVER);
        }
        self.validate_diagnostic_hover();
    }

    pub(crate) fn eslint_document_saved(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        let Some(scope) = self.eslint_scope() else {
            return;
        };
        let Some(doc) = self.documents.get(id) else {
            return;
        };
        let Some(key) = doc.key() else {
            return;
        };
        let filename = key
            .path()
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or_default();
        if !key.path().starts_with(&scope.root) {
            return;
        }
        if is_eslint_config(filename) {
            self.eslint_config_changed(cx);
        } else if self.analysis_allows(Passive::EslintLint, doc) {
            self.code_quality
                .eslint
                .scheduler
                .saved(id, cx.background_executor().now());
        }
        self.sync_eslint(cx);
    }

    pub(crate) fn eslint_config_changed(&mut self, cx: &mut Context<Self>) {
        if self.eslint_scope().is_some() {
            if self.analysis_allows_project(Passive::EslintConfigReload) {
                self.reload_eslint_config(cx);
            } else {
                self.code_quality.eslint.deferred_config = true;
            }
        }
    }

    fn reload_eslint_config(&mut self, cx: &mut Context<Self>) {
        let eslint = &mut self.code_quality.eslint;
        if let Some(Ok(worker)) = eslint
            .session
            .as_ref()
            .and_then(|session| session.ready.peek())
        {
            worker.client.invalidate_config();
        }
        eslint
            .scheduler
            .config_saved(cx.background_executor().now());
        self.clear_intentions_eslint(cx);
    }

    fn eslint_worker(
        &mut self,
        scope: &Scope,
        key: DocumentKey,
        background_style: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<std::sync::Arc<Worker>, StepFailure>> {
        let eslint = &self.code_quality.eslint;
        if let Some(reason) = &eslint.stopped {
            return Task::ready(Err(StepFailure::Failed(format!(
                "ESLint stopped: {reason}"
            ))));
        }
        if let Some(session) = &eslint.session {
            let ready = session.ready.clone();
            return cx.spawn(async move |_, _| ready.await.map_err(StepFailure::Failed));
        }
        let scope = scope.clone();
        let probe = scope.clone();
        let retirement = eslint.retiring.clone();
        let generation = eslint.generation;
        let configured = cx.background_executor().spawn(async move {
            if eslint_config(&probe.root, key.path()).is_none() {
                return Err(StepFailure::NotApplicable(NOT_CONFIGURED.into()));
            }
            discover(
                Tool::Eslint,
                &probe.root,
                key.path(),
                true,
                Some(&probe.path),
            )
            .map_err(eslint_unavailable)
        });
        cx.spawn(async move |this, cx| {
            configured.await?;
            if let Some(exit) = retirement {
                exit.await;
            }
            let ready = this
                .update(cx, |this, cx| {
                    if this.code_quality.eslint.generation != generation
                        || this.eslint_scope().as_ref() != Some(&scope)
                        || (background_style && !this.analysis_allows_project(Passive::CodeStyle))
                    {
                        return Err(StepFailure::Stale);
                    }
                    this.start_eslint_worker(&scope, cx)
                })
                .unwrap_or(Err(StepFailure::Stale))?;
            ready.await.map_err(StepFailure::Failed)
        })
    }

    fn start_eslint_worker(
        &mut self,
        scope: &Scope,
        cx: &mut Context<Self>,
    ) -> Result<Ready, StepFailure> {
        let eslint = &mut self.code_quality.eslint;
        if let Some(session) = &eslint.session {
            return Ok(session.ready.clone());
        }
        let (session, dead) = match Session::start(
            scope.root.clone(),
            scope.path.clone(),
            #[cfg(test)]
            eslint.command.as_ref().map(|command| command()),
        ) {
            Ok(started) => started,
            Err(error) => {
                eslint.stopped = Some(error.to_string());
                cx.notify();
                return Err(StepFailure::Failed(error.to_string()));
            }
        };
        let ready = session.ready.clone();
        eslint.session = Some(session);
        let generation = eslint.generation;
        cx.spawn(async move |this, cx| {
            if let Ok(reason) = dead.await {
                let _ = this.update(cx, |this, cx| {
                    if this.code_quality.eslint.generation == generation {
                        this.code_quality.eslint.stopped = Some(reason);
                        this.clear_eslint_diagnostics();
                        this.clear_intentions_eslint(cx);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        Ok(ready)
    }

    pub(crate) fn eslint_action_context(&self, context: &mut ActionContext) {
        let eslint = &self.code_quality.eslint;
        context.eslint_active = self.settings.eslint_enabled
            && self.server_trust() == Some(true)
            && !self.code_quality.is_shutting_down()
            && eslint.stopped.is_none()
            && !eslint.fixing
            && self.documents.active().is_some_and(|doc| {
                doc.key()
                    .is_some_and(|key| eslint.scheduler.configured(doc.id, key))
                    || (!self.analysis_allows(Passive::EslintLint, doc)
                        && self
                            .canonical_file_operation_root
                            .as_ref()
                            .is_some_and(|root| candidate(doc, root).is_some()))
            });
    }

    pub(crate) fn eslint_intentions_allowed(&self, id: DocumentId) -> bool {
        self.code_quality.eslint.stopped.is_none()
            && self.eslint_scope().is_some_and(|scope| {
                self.documents
                    .get(id)
                    .is_some_and(|doc| candidate(doc, &scope.root).is_some())
            })
    }

    pub(crate) fn eslint_intention_actions(
        &mut self,
        id: DocumentId,
        cancelled: Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) -> Option<Task<Option<eslint_actions::Actions>>> {
        let scope = self.eslint_scope()?;
        let snapshot = Snapshot::new(self.documents.get(id)?)?;
        let ready = self.eslint_worker(&scope, snapshot.key.clone(), false, cx);
        Some(cx.spawn(async move |_, _| {
            let worker = ready.await.ok()?;
            worker
                .request(move |worker| {
                    eslint_actions::load(worker, snapshot.key.path(), &snapshot.buffer, &cancelled)
                })
                .await
                .ok()
                .flatten()
        }))
    }

    pub(crate) fn eslint_fix_edit(
        &mut self,
        id: DocumentId,
        cx: &mut Context<Self>,
    ) -> Task<Result<ComputedEdit, StepFailure>> {
        let Some(scope) = self.eslint_scope() else {
            let failure = if self.server_trust() != Some(true) {
                StepFailure::Unavailable(UNTRUSTED.into())
            } else {
                StepFailure::NotApplicable("ESLint is disabled".into())
            };
            return Task::ready(Err(failure));
        };
        let Some((snapshot, version)) = self
            .documents
            .get(id)
            .filter(|doc| candidate(doc, &scope.root).is_some())
            .and_then(Snapshot::new)
            .zip(self.quality_edit_version(id))
        else {
            return Task::ready(Err(StepFailure::NotApplicable(
                "ESLint is not configured for this file".into(),
            )));
        };
        let ready = self.eslint_worker(&scope, snapshot.key.clone(), false, cx);
        cx.spawn(async move |_, _| {
            let worker = ready.await?;
            worker
                .request(move |worker| {
                    let fixed = worker
                        .fix(snapshot.key.path(), &snapshot.buffer.serialize(), FIX_LIMIT)
                        .map_err(|error| match error {
                            EslintWorkerError::Unavailable(reason) => eslint_unavailable(reason),
                            EslintWorkerError::NotConfigured => {
                                StepFailure::NotApplicable(NOT_CONFIGURED.into())
                            }
                            _ => StepFailure::Failed(error.to_string()),
                        })?;
                    if let Some(error) =
                        fixed.remaining.diagnostics.iter().find(|entry| entry.fatal)
                    {
                        return Err(StepFailure::Failed(error.message.clone()));
                    }
                    Ok(ComputedEdit {
                        version,
                        changes: changed_lines(&snapshot.buffer, &fixed.formatted.text),
                        line_ending: fixed.formatted.line_ending,
                    })
                })
                .await
                .map_err(StepFailure::Failed)?
        })
    }

    pub(crate) fn fix_all_eslint(&mut self, cx: &mut Context<Self>) {
        if !ActionId::FixAllEslintProblems
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        let Some(id) = self.documents.active else {
            return;
        };
        let key = self.documents.get(id).and_then(Document::key).cloned();
        self.break_edit_run();
        self.flush_document_syntax(id, cx);
        let work = self.eslint_fix_edit(id, cx);
        let generation = self.code_quality.eslint.generation;
        let scope = self.eslint_scope();
        self.code_quality.eslint.fixing = true;
        cx.spawn(async move |this, cx| {
            let edit = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.code_quality.eslint.generation != generation || this.eslint_scope() != scope
                {
                    return;
                }
                this.code_quality.eslint.fixing = false;
                let message = match edit.and_then(|edit| {
                    if this.documents.get(id).and_then(Document::key) != key.as_ref() {
                        return Err(StepFailure::Stale);
                    }
                    this.apply_quality_edit(id, edit, cx)
                }) {
                    Ok(true) => return,
                    Ok(false) => "No ESLint fixes to apply".into(),
                    Err(StepFailure::Stale) => {
                        "ESLint fixes were not applied: the file changed".into()
                    }
                    Err(
                        StepFailure::Unavailable(reason)
                        | StepFailure::Failed(reason)
                        | StepFailure::NotApplicable(reason),
                    ) => reason,
                };
                this.quality_notice(message, cx);
            });
        })
        .detach();
        cx.notify();
    }

    pub fn eslint_worker_pid(&self) -> Option<u32> {
        self.code_quality
            .eslint
            .session
            .as_ref()?
            .ready
            .peek()?
            .as_ref()
            .ok()?
            .client
            .pid()
    }
}

fn eslint_unavailable(reason: Unavailable) -> StepFailure {
    match reason {
        Unavailable::NotDeclared | Unavailable::OutsideProject => {
            StepFailure::NotApplicable(reason.to_string())
        }
        _ => StepFailure::Unavailable(reason.to_string()),
    }
}

pub(crate) struct StyleWorker(Arc<Worker>);

impl StyleWorker {
    pub(crate) fn read(
        self,
        root: PathBuf,
        path: PathBuf,
        path_env: OsString,
        cancelled: Arc<AtomicBool>,
    ) -> Option<crate::state::code_style::EslintInput> {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let style = self
            .0
            .client
            .style(
                &tempest_format::Document {
                    project_root: &root,
                    path: &path,
                    text: "",
                    trusted: true,
                    path_env: Some(&path_env),
                },
                LINT_LIMIT,
            )
            .ok()?;
        Some(crate::state::code_style::EslintInput::from_rules(
            &style.rules,
            style.config_file,
        ))
    }
}

impl Foundation {
    pub(crate) fn eslint_style_worker(
        &mut self,
        id: DocumentId,
        cx: &mut Context<Self>,
    ) -> Option<Task<Option<StyleWorker>>> {
        let scope = self.eslint_scope()?;
        let key = candidate(self.documents.get(id)?, &scope.root)?.clone();
        let root = scope.root.clone();
        let directory = self.folder_trust.as_ref()?.store().directory().to_owned();
        let trusted = cx
            .background_executor()
            .spawn(async move { tempest_project::TrustStore::load(directory).is_trusted(&root) });
        Some(cx.spawn(async move |this, cx| {
            if !trusted.await {
                return None;
            }
            let worker = this
                .update(cx, |this, cx| {
                    (this.eslint_scope().as_ref() == Some(&scope)
                        && this.analysis_allows_project(Passive::CodeStyle))
                    .then(|| this.eslint_worker(&scope, key, true, cx))
                })
                .ok()
                .flatten()?;
            worker.await.ok().map(StyleWorker)
        }))
    }

    pub(crate) fn retire_eslint_style_worker(
        &mut self,
    ) -> Option<futures::future::BoxFuture<'static, ()>> {
        use futures::FutureExt as _;
        let eslint = &mut self.code_quality.eslint;
        let exit = eslint.stop()?;
        eslint.retiring = Some(exit.clone());
        Some(exit.boxed())
    }
}
