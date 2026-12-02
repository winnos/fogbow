use std::{
    collections::{HashMap, hash_map::Entry},
    ffi::OsString,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use futures::{
    channel::oneshot,
    future::{Either, select},
};
use gpui::{Context, Task};
use tempest_format::{
    StylelintDiagnostic, StylelintSeverity, StylelintWorker, StylelintWorkerError,
    is_stylelint_config, stylelint_config,
};
use tempest_lsp::{
    diagnostics::{Batch, Diagnostic},
    lifecycle::Encoding,
    sync::{Position, Range, key_to_uri},
};
use tempest_project::DocumentKey;
use tempest_text::Buffer;

use crate::{
    analysis::document_allows,
    foundation::Foundation,
    state::{
        analysis::Passive,
        documents::{Document, DocumentId},
        eslint::Scheduler,
        quality_edit::{EditVersion, StepFailure},
        stylelint::SERVER,
    },
};

mod session;
use session::{Exit, Session};

const EDIT_LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    root: PathBuf,
    opened_root: PathBuf,
    path: OsString,
    epoch: u64,
}

#[derive(Default)]
pub(crate) struct Stylelint {
    scope: Option<Scope>,
    automatic: bool,
    generation: u64,
    scheduler: Scheduler,
    wake: Option<(Instant, Task<()>)>,
    session: Option<Session>,
    retiring: Option<Exit>,
    configs: HashMap<DocumentId, ConfigCheck>,
    #[cfg(test)]
    pub(crate) command: Option<Box<dyn Fn() -> tempest_process::Spec>>,
}

struct ConfigCheck {
    key: DocumentKey,
    found: Option<bool>,
    _task: Task<()>,
}

pub(crate) struct ConfigChanged;
impl gpui::EventEmitter<ConfigChanged> for crate::tree::ProjectTree {}

impl Stylelint {
    pub(crate) fn stop(&mut self) -> Option<Exit> {
        self.wake = None;
        self.generation = self.generation.wrapping_add(1);
        self.session
            .take()
            .map(|session| session.exit.clone())
            .or_else(|| self.retiring.take())
    }

    #[cfg(test)]
    pub(crate) fn lint_in_flight(&self) -> bool {
        self.scheduler.is_running()
    }

    fn gate_document(&mut self, doc: &mut Document) {
        self.scheduler.gate(doc.id);
        clear_rows(doc);
    }

    fn worker(&mut self, scope: &Scope) -> Result<&StylelintWorker, StylelintWorkerError> {
        if self.session.is_none() {
            self.session = Some(Session::start(
                &scope.opened_root,
                &scope.path,
                #[cfg(test)]
                self.command.as_ref().map(|command| command()),
            )?);
        }
        Ok(&self
            .session
            .as_ref()
            .expect("active Stylelint session")
            .worker)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FixTarget {
    pub(crate) id: DocumentId,
    pub(crate) key: DocumentKey,
    pub(crate) version: EditVersion,
    epoch: u64,
    generation: u64,
}

struct Snapshot {
    id: DocumentId,
    key: DocumentKey,
    version: u64,
    buffer: Buffer,
}

fn candidate<'a>(doc: &'a Document, root: &Path) -> Option<&'a DocumentKey> {
    let key = doc.key()?;
    (key.path().starts_with(root)
        && doc.view.is_none()
        && doc.buffer.is_some()
        && doc.valid_utf8
        && doc.mode.language_features_enabled()
        && key
            .path()
            .extension()
            .is_some_and(|ext| matches!(ext.to_str(), Some("css" | "scss" | "less"))))
    .then_some(key)
}

fn clear_rows(doc: &mut Document) {
    for store in [&mut doc.diagnostics, &mut doc.held] {
        if store.entries.iter().any(|row| row.server == SERVER) {
            store.remove_server(SERVER);
        }
    }
}

impl Foundation {
    fn stylelint_root(&self) -> Option<&Path> {
        (self.settings.stylelint_enabled
            && self.server_trust() == Some(true)
            && !self.web_lsp.seeded_features
            && !self.code_quality.is_shutting_down())
        .then_some(self.canonical_file_operation_root.as_deref())
        .flatten()
    }

    fn stylelint_scope(&self) -> Option<Scope> {
        self.analysis_allows_project(Passive::StylelintLint)
            .then(|| self.stylelint_worker_scope())
            .flatten()
    }

    fn stylelint_worker_scope(&self) -> Option<Scope> {
        let root = self.stylelint_root()?;
        Some(Scope {
            root: root.to_owned(),
            opened_root: self.project_root.clone()?,
            path: self.lsp_environment.path.clone(),
            epoch: self.lsp_epoch,
        })
    }

    pub(crate) fn sync_stylelint(&mut self, cx: &mut Context<Self>) {
        if self.code_quality.is_shutting_down() {
            return;
        }
        let scope = self.stylelint_worker_scope();
        let automatic = scope.is_some() && self.analysis_allows_project(Passive::StylelintLint);
        let host = &mut self.code_quality.stylelint;
        let scope_changed = host.scope != scope;
        if scope_changed {
            host.configs.clear();
        }
        if scope_changed || host.automatic != automatic {
            host.scope = scope.clone();
            host.automatic = automatic;
            self.reset_stylelint(cx);
        }
        let Some(scope) = scope else {
            return;
        };
        self.sync_stylelint_configs(&scope.root, cx);
        if !automatic {
            return;
        }
        let host = &mut self.code_quality.stylelint;
        if host.retiring.is_some() {
            return;
        }
        let now = cx.background_executor().now();
        host.scheduler.retain(|id, key| {
            self.documents
                .get(id)
                .and_then(|doc| candidate(doc, &scope.root))
                == Some(key)
        });
        for doc in &mut self.documents.tabs {
            if let Some(key) = candidate(doc, &scope.root) {
                if document_allows(Passive::StylelintLint, doc) {
                    host.scheduler.observe(doc.id, key, doc.version, now);
                } else {
                    host.gate_document(doc);
                }
            }
        }
        let Some((when, id)) = host.scheduler.next() else {
            host.wake = None;
            return;
        };
        if when > now {
            if host
                .wake
                .as_ref()
                .is_none_or(|(previous, _)| *previous != when)
            {
                let timer = cx.background_executor().timer(when.duration_since(now));
                host.wake = Some((
                    when,
                    cx.spawn(async move |this, cx| {
                        timer.await;
                        let _ = this.update(cx, |this, cx| this.sync_stylelint(cx));
                    }),
                ));
            }
            return;
        }
        host.wake = None;
        let doc = self
            .documents
            .get(id)
            .expect("scheduled Stylelint document");
        let snapshot = Snapshot {
            id,
            key: doc.key().expect("scheduled Stylelint file").clone(),
            version: doc.version,
            buffer: doc.server_snapshot().expect("scheduled Stylelint text"),
        };
        host.scheduler.start(id);
        self.start_stylelint_lint(scope, snapshot, cx);
    }

    fn sync_stylelint_configs(&mut self, root: &Path, cx: &mut Context<Self>) {
        // Action availability is read during rendering, so keep discovery off the UI thread.
        let configs = &mut self.code_quality.stylelint.configs;
        configs.retain(|&id, config| {
            self.documents.get(id).and_then(|doc| candidate(doc, root)) == Some(&config.key)
        });
        for (id, key) in self
            .documents
            .tabs
            .iter()
            .filter_map(|doc| Some((doc.id, candidate(doc, root)?)))
        {
            let Entry::Vacant(config) = configs.entry(id) else {
                continue;
            };
            let root = root.to_owned();
            let path = key.path().to_owned();
            let work = cx
                .background_executor()
                .spawn(async move { stylelint_config(&root, &path).is_some() });
            let task = cx.spawn(async move |this, cx| {
                let found = work.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(config) = this.code_quality.stylelint.configs.get_mut(&id) {
                        config.found = Some(found);
                        cx.notify();
                    }
                });
            });
            config.insert(ConfigCheck {
                key: key.clone(),
                found: None,
                _task: task,
            });
        }
    }

    fn reset_stylelint(&mut self, cx: &mut Context<Self>) {
        let host = &mut self.code_quality.stylelint;
        let exit = host.stop();
        host.scheduler = Scheduler::default();
        host.retiring = exit.clone();
        if let Some(exit) = exit {
            let generation = host.generation;
            cx.spawn(async move |this, cx| {
                exit.await;
                let _ = this.update(cx, |this, cx| {
                    if this.code_quality.stylelint.generation == generation {
                        this.code_quality.stylelint.retiring = None;
                        this.sync_stylelint(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        for doc in &mut self.documents.tabs {
            clear_rows(doc);
        }
        self.validate_diagnostic_hover();
    }

    pub(crate) fn cancel_stylelint_save_fix(&mut self, cx: &mut Context<Self>) {
        self.reset_stylelint(cx);
        self.sync_stylelint(cx);
    }

    pub(crate) fn stylelint_config_changed(&mut self, cx: &mut Context<Self>) {
        if self.stylelint_worker_scope().is_some() {
            self.code_quality.stylelint.configs.clear();
            self.reset_stylelint(cx);
            self.sync_stylelint(cx);
            cx.notify();
        }
    }

    pub(crate) fn stylelint_document_saved(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        let Some(scope) = self.stylelint_worker_scope() else {
            return;
        };
        let Some(doc) = self.documents.get(id) else {
            return;
        };
        let Some(key) = doc.key().filter(|key| key.path().starts_with(&scope.root)) else {
            return;
        };
        if key
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_stylelint_config)
        {
            self.stylelint_config_changed(cx);
            return;
        }
        if candidate(doc, &scope.root).is_some() && document_allows(Passive::StylelintLint, doc) {
            let now = cx.background_executor().now();
            let scheduler = &mut self.code_quality.stylelint.scheduler;
            scheduler.observe(id, key, doc.version, now);
            scheduler.saved(id, now);
            self.sync_stylelint(cx);
        }
    }

    fn start_stylelint_lint(&mut self, scope: Scope, snapshot: Snapshot, cx: &mut Context<Self>) {
        let host = &mut self.code_quality.stylelint;
        if let Err(error) = host.worker(&scope) {
            self.finish_stylelint_lint(snapshot, Err(error), cx);
            return;
        }
        let generation = host.generation;
        let key = snapshot.key.clone();
        let buffer = snapshot.buffer.snapshot();
        let text = cx
            .background_executor()
            .spawn(async move { buffer.serialize() });
        cx.spawn(async move |this, cx| {
            let text = text.await;
            let (send, receive) = oneshot::channel();
            let started = this
                .update(cx, |this, _| {
                    let host = &this.code_quality.stylelint;
                    if host.generation != generation
                        || this.stylelint_scope().as_ref() != Some(&scope)
                    {
                        return false;
                    }
                    let doc = this.documents.get(snapshot.id);
                    if doc.is_none_or(|doc| {
                        doc.key() != Some(&snapshot.key)
                            || doc.version != snapshot.version
                            || !document_allows(Passive::StylelintLint, doc)
                    }) {
                        return false;
                    }
                    host.session
                        .as_ref()
                        .expect("active Stylelint session")
                        .worker
                        .lint(key.path().to_owned(), text, move |result| {
                            let _ = send.send(result);
                        });
                    true
                })
                .unwrap_or(false);
            let result = if started {
                receive.await.unwrap_or(Err(StylelintWorkerError::Stopped))
            } else {
                Ok(Vec::new())
            };
            let _ = this.update(cx, |this, cx| {
                if this.code_quality.stylelint.generation == generation
                    && this.stylelint_scope().as_ref() == Some(&scope)
                {
                    this.finish_stylelint_lint(snapshot, result, cx);
                }
            });
        })
        .detach();
    }

    fn finish_stylelint_lint(
        &mut self,
        snapshot: Snapshot,
        result: Result<Vec<StylelintDiagnostic>, StylelintWorkerError>,
        cx: &mut Context<Self>,
    ) {
        let current = self.documents.get(snapshot.id).is_some_and(|doc| {
            doc.key() == Some(&snapshot.key)
                && doc.version == snapshot.version
                && document_allows(Passive::StylelintLint, doc)
        });
        self.code_quality.stylelint.scheduler.finish(
            snapshot.id,
            &snapshot.key,
            current.then_some(snapshot.version),
            false,
        );
        if current {
            let diagnostics = result.unwrap_or_else(|error| {
                if !matches!(error, StylelintWorkerError::Unavailable(_)) {
                    eprintln!("tempest-stylelint: {error}");
                }
                Vec::new()
            });
            self.publish_stylelint(snapshot, diagnostics);
        }
        self.sync_stylelint(cx);
        cx.notify();
    }

    fn publish_stylelint(&mut self, snapshot: Snapshot, diagnostics: Vec<StylelintDiagnostic>) {
        let doc = self
            .documents
            .get(snapshot.id)
            .expect("current Stylelint snapshot");
        if diagnostics.is_empty()
            && !doc
                .diagnostics
                .entries
                .iter()
                .any(|row| row.server == SERVER)
        {
            return;
        }
        let Ok(uri) = key_to_uri(&snapshot.key) else {
            return;
        };
        let batch = Batch {
            server: SERVER,
            uri,
            version: Some(i32::try_from(snapshot.version).unwrap_or(i32::MAX)),
            diagnostics: diagnostics.into_iter().map(lsp_diagnostic).collect(),
        };
        self.receive_diagnostics(
            snapshot.key,
            batch,
            snapshot.version,
            snapshot.buffer,
            Encoding::Utf16,
        );
    }

    pub(crate) fn stylelint_settled(&self) -> bool {
        let Some(scope) = self.stylelint_scope() else {
            return true;
        };
        let host = &self.code_quality.stylelint;
        host.retiring.is_none()
            && host.configs.values().all(|config| config.found.is_some())
            && self.documents.tabs.iter().all(|doc| {
                candidate(doc, &scope.root).is_none_or(|key| {
                    !document_allows(Passive::StylelintLint, doc)
                        || host.scheduler.settled(doc.id, key, doc.version)
                })
            })
    }

    pub fn stylelint_worker_pid(&self) -> Option<u32> {
        self.code_quality.stylelint.session.as_ref()?.worker.pid()
    }

    pub(crate) fn stylelint_fix_target(&self, id: DocumentId) -> Option<FixTarget> {
        let doc = self.documents.get(id)?;
        let key = candidate(doc, self.stylelint_root()?)?;
        if doc.read_only_reason.is_some()
            || doc.file.is_none()
            || self.rename.holds(id)
            || self.refactor_path_busy(key.path())
            || self.quit_started
            || self.pending_project.is_some()
        {
            return None;
        }
        Some(FixTarget {
            id,
            key: key.clone(),
            version: self.quality_edit_version(id)?,
            epoch: self.lsp_epoch,
            generation: self.code_quality.stylelint.generation,
        })
    }

    pub(crate) fn configured_stylelint_fix_target(&self, id: DocumentId) -> Option<FixTarget> {
        let target = self.stylelint_fix_target(id)?;
        let config = self.code_quality.stylelint.configs.get(&id)?;
        (config.key == target.key && config.found == Some(true)).then_some(target)
    }

    pub(crate) fn stylelint_fix_is_current(&self, target: &FixTarget) -> bool {
        self.stylelint_fix_target(target.id).as_ref() == Some(target)
            && self.quality_edit_is_current(target.id, target.version)
    }

    pub(crate) fn stylelint_work<T: 'static>(
        &mut self,
        target: FixTarget,
        text: Task<String>,
        request: impl FnOnce(
            &StylelintWorker,
            PathBuf,
            String,
            oneshot::Sender<Result<T, StylelintWorkerError>>,
        ) + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<T, StepFailure>> {
        self.sync_stylelint(cx);
        let host = &self.code_quality.stylelint;
        let retiring = host.retiring.clone();
        let timeout = cx.background_executor().timer(EDIT_LIMIT);
        cx.spawn(async move |this, cx| {
            let work = async {
                let text = text.await;
                if let Some(retiring) = retiring {
                    retiring.await;
                }
                let (send, receive) = oneshot::channel();
                this.update(cx, |this, _| {
                    if !this.stylelint_fix_is_current(&target) {
                        return Err(StepFailure::Stale);
                    }
                    let scope = this.stylelint_worker_scope().ok_or(StepFailure::Stale)?;
                    let host = &mut this.code_quality.stylelint;
                    let worker = host.worker(&scope).map_err(stylelint_failure)?;
                    request(worker, target.key.path().to_owned(), text, send);
                    Ok(())
                })
                .map_err(|_| StepFailure::Stale)??;
                let result = receive.await.map_err(|_| StepFailure::Stale)?;
                let current = this.update(cx, |this, _| this.stylelint_fix_is_current(&target));
                if current.unwrap_or(false) {
                    result.map_err(stylelint_failure)
                } else {
                    Err(StepFailure::Stale)
                }
            };
            match select(std::pin::pin!(work), timeout).await {
                Either::Left((result, _)) => result,
                Either::Right(_) => Err(StepFailure::Failed("Stylelint request timed out".into())),
            }
        })
    }
}

fn stylelint_failure(error: StylelintWorkerError) -> StepFailure {
    match error {
        StylelintWorkerError::Unavailable(reason) => StepFailure::Unavailable(reason.to_string()),
        _ => StepFailure::Failed(error.to_string()),
    }
}

pub(crate) fn lsp_diagnostic(row: StylelintDiagnostic) -> Diagnostic {
    Diagnostic {
        range: Range {
            start: Position {
                line: row.start.line,
                character: row.start.column,
            },
            end: Position {
                line: row.end.line,
                character: row.end.column,
            },
        },
        severity: Some(match row.severity {
            StylelintSeverity::Error => 1,
            StylelintSeverity::Warning => 2,
        }),
        source: Some("stylelint".into()),
        code: row.rule.map(serde_json::Value::String),
        message: row.message,
        tags: Vec::new(),
        data: None,
    }
}
