//! Resolve and publish document styles independently of the editor's input path.
use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures::{
    FutureExt,
    channel::oneshot,
    future::{BoxFuture, Shared},
};
use gpui::{Context, Task};
use tempest_lsp::configuration::Style;
use tempest_project::DocumentKey;
use tempest_project::editorconfig::{EditorConfig, Sources, resolve_with_sources};

use crate::{
    eslint::StyleWorker,
    foundation::Foundation,
    state::{
        analysis::Passive,
        code_style::{self, CodeStyle, EslintInput, Inputs, Origin, PrettierInput, PrettierValues},
        documents::{Document, DocumentId},
        lsp::{Command, Session},
        settings::Settings,
        test_subject::is_script_path,
    },
};

const PRETTIER_TIMEOUT: Duration = Duration::from_secs(10);

struct Scope {
    root: PathBuf,
    path_env: OsString,
    trusted: bool,
    prettier: bool,
    eslint: bool,
}

#[derive(Clone)]
struct Target {
    id: DocumentId,
    path: PathBuf,
    generation: u64,
}

struct Read {
    target: Target,
    cancelled: Arc<AtomicBool>,
    exit: Shared<BoxFuture<'static, ()>>,
}

impl Read {
    fn start<T: Send + 'static>(
        target: Target,
        name: &str,
        work: impl FnOnce(Arc<AtomicBool>) -> T + Send + 'static,
    ) -> (Self, oneshot::Receiver<T>) {
        let (finished, exit) = oneshot::channel();
        let exit = exit.map(|_| ()).boxed().shared();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel = cancelled.clone();
        let (send, result) = oneshot::channel();
        // Reaping must complete even while quit is blocking the GPUI executor.
        if let Err(error) = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let result = work(cancel);
                let _ = finished.send(());
                let _ = send.send(result);
            })
        {
            eprintln!("Could not start {name}: {error}");
        }
        (
            Self {
                target,
                cancelled,
                exit,
            },
            result,
        )
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

enum PendingRead {
    Preparing(Task<()>),
    Reading(Read),
}

#[derive(Default)]
struct FileInputs {
    editorconfig: Option<(EditorConfig, Sources)>,
    prettier: Option<Option<PrettierInput>>,
    eslint: Option<Option<EslintInput>>,
    resolved: Option<Arc<CodeStyle>>,
}

#[derive(Default)]
pub(crate) struct Host {
    generation: u64,
    scope: Option<Scope>,
    // A tool can select different rules for two filenames in the same directory.
    directories: HashMap<PathBuf, HashMap<PathBuf, FileInputs>>,
    formatting: Option<PendingRead>,
    eslint: Option<PendingRead>,
    server_styles: HashMap<DocumentId, Style>,
    // Settings can show the last resolved values during a read.
    last_page_styles: HashMap<DocumentId, (PathBuf, Arc<CodeStyle>)>,
    frozen_for_driver: bool,
}

impl Host {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    fn invalidate(&mut self) {
        self.generation += 1;
        self.directories.clear();
        if let Some(PendingRead::Reading(read)) = &self.formatting {
            read.cancel();
        }
    }

    fn entry(&mut self, path: &Path) -> &mut FileInputs {
        let parent = path.parent().expect("project file has a parent");
        if !self.directories.contains_key(parent) {
            self.directories.insert(parent.to_owned(), HashMap::new());
        }
        let directory = self.directories.get_mut(parent).unwrap();
        if !directory.contains_key(path) {
            directory.insert(path.to_owned(), FileInputs::default());
        }
        directory.get_mut(path).unwrap()
    }

    pub(crate) fn opened_on_server(
        &mut self,
        session: &Session,
        doc: &Document,
        key: &DocumentKey,
        settings: &Settings,
    ) {
        self.server_styles.remove(&doc.id);
        self.publish_server_style(session, doc, key, settings);
    }

    fn publish_server_style(
        &mut self,
        session: &Session,
        doc: &Document,
        key: &DocumentKey,
        settings: &Settings,
    ) -> bool {
        let indent = doc.indentation(settings);
        let tab_width = indent.tab_width as u32;
        let style = if let Some(style) = &doc.code_style {
            style.server_style(tab_width)
        } else {
            Style {
                indent_size: indent.size as u32,
                tab_size: tab_width,
                insert_spaces: indent.insert_spaces,
                semicolons: settings.code_style_semicolons.into(),
                quote: settings.code_style_quotes.into(),
                space_inside_braces: settings.code_style_space_inside_braces,
                space_inside_brackets: settings.code_style_space_inside_brackets,
                type_only_imports: settings.code_style_type_only_imports,
                import_path: settings.code_style_import_path.into(),
            }
        };
        if self.server_styles.get(&doc.id) == Some(&style) {
            return false;
        }
        session.send(Command::Style {
            key: key.clone(),
            style: Arc::new(style.clone()),
        });
        let import_path = style.import_path;
        self.server_styles
            .insert(doc.id, style)
            .is_some_and(|previous| previous.import_path != import_path)
    }
}

fn script(doc: &Document) -> bool {
    doc.valid_utf8 && doc.mode.language_features_enabled() && is_script_path(&doc.path)
}

impl Foundation {
    pub(crate) fn seed_style_editorconfig(
        &mut self,
        id: DocumentId,
        generation: u64,
        sources: Sources,
    ) {
        if generation == self.code_style.generation
            && let Some(doc) = self.documents.get(id)
            && let Some(config) = &doc.editorconfig
            && self
                .canonical_file_operation_root
                .as_ref()
                .is_some_and(|root| doc.path.starts_with(root))
        {
            self.code_style.entry(&doc.path).editorconfig = Some((config.clone(), sources));
        }
    }

    pub(crate) fn sync_code_style(&mut self, cx: &mut Context<Self>) {
        if self.code_style.frozen_for_driver
            || self.code_quality.is_shutting_down()
            || self.project_switch_waiting
            || self.lsp_restart_running
        {
            return;
        }
        let allows_reads = self.analysis_allows_project(Passive::CodeStyle);
        let trusted = self.server_trust() == Some(true);
        let prettier = trusted && self.settings.prettier_enabled;
        let eslint = trusted && self.settings.eslint_enabled;
        let root = self.canonical_file_operation_root.as_ref();
        let host = &mut self.code_style;
        let same_project = host
            .scope
            .as_ref()
            .is_some_and(|scope| Some(&scope.root) == root && scope.trusted == trusted);
        if !same_project {
            host.last_page_styles.clear();
        }
        if !host.scope.as_ref().is_some_and(|scope| {
            Some(&scope.root) == root
                && scope.trusted == trusted
                && scope.prettier == prettier
                && scope.eslint == eslint
                && scope.path_env == self.lsp_environment.path
        }) && (root.is_some() || host.scope.is_some())
        {
            host.scope = root.map(|root| Scope {
                root: root.clone(),
                path_env: self.lsp_environment.path.clone(),
                trusted,
                prettier,
                eslint,
            });
            host.invalidate();
        }
        let Some(root) = root else {
            return;
        };
        if host.last_page_styles.len() > self.documents.tabs.len() {
            host.last_page_styles
                .retain(|id, _| self.documents.get(*id).is_some());
        }
        if let Some(PendingRead::Reading(read)) = &host.formatting
            && !self
                .documents
                .get(read.target.id)
                .is_some_and(|doc| doc.path == read.target.path)
        {
            read.cancel();
        }
        if !allows_reads {
            for doc in &mut self.documents.tabs {
                if !same_project
                    || host
                        .last_page_styles
                        .get(&doc.id)
                        .is_some_and(|(path, _)| *path != doc.path)
                {
                    doc.code_style = None;
                }
            }
            self.sync_server_styles();
            return;
        }
        let mut formatting_request = None;
        let mut eslint_request = None;
        let formatting_busy = host.formatting.is_some();
        let eslint_busy = host.eslint.is_some();
        let generation = host.generation;
        for doc in &mut self.documents.tabs {
            if doc.file.is_none() || doc.view.is_some() || !doc.path.starts_with(root) {
                host.last_page_styles.remove(&doc.id);
                doc.code_style = None;
                continue;
            }
            let script = script(doc);
            let entry = host.entry(&doc.path);
            let target = || Target {
                id: doc.id,
                path: doc.path.clone(),
                generation,
            };
            if !formatting_busy
                && formatting_request.is_none()
                && (entry.editorconfig.is_none()
                    || (prettier && script && entry.prettier.is_none()))
            {
                formatting_request =
                    Some((target(), entry.editorconfig.clone(), prettier && script));
            }
            if !eslint_busy
                && eslint_request.is_none()
                && eslint
                && script
                && entry.eslint.is_none()
            {
                eslint_request = Some(target());
            }
            if let Some(editorconfig) = &entry.editorconfig {
                let config = &editorconfig.0;
                if doc.editorconfig.as_ref() != Some(config) {
                    doc.editorconfig = Some(config.clone());
                }
                if trusted
                    && script
                    && (!prettier || entry.prettier.is_some())
                    && (!eslint || entry.eslint.is_some())
                    && entry.resolved.is_none()
                {
                    entry.resolved = Some(Arc::new(code_style::resolve(&Inputs {
                        settings: &self.settings,
                        editorconfig: Some(editorconfig),
                        tab_width: config.tab_width.unwrap_or(self.settings.tab_size),
                        prettier: entry.prettier.as_ref().and_then(Option::as_ref),
                        eslint: entry.eslint.as_ref().and_then(Option::as_ref),
                        trusted,
                    })));
                }
            }
            match (&doc.code_style, &entry.resolved) {
                (Some(current), Some(next)) if Arc::ptr_eq(current, next) => {}
                (None, None) => {}
                (_, next) => {
                    doc.code_style = next.clone();
                    if let Some(style) = &doc.code_style {
                        host.last_page_styles
                            .insert(doc.id, (doc.path.clone(), style.clone()));
                    }
                }
            }
        }
        if let Some((target, editorconfig, prettier)) = formatting_request {
            self.start_style_formatting_read(root.clone(), target, editorconfig, prettier, cx);
        }
        if let Some(target) = eslint_request {
            self.start_style_eslint_read(target, cx);
        }
        self.sync_server_styles();
    }

    fn sync_server_styles(&mut self) {
        self.code_style
            .server_styles
            .retain(|id, _| self.lsp_attached.contains_key(id));
        let Some(session) = &self.lsp_session else {
            return;
        };
        let mut active_import_path_changed = false;
        for doc in &self.documents.tabs {
            if let Some(key) = self.lsp_attached.get(&doc.id)
                && doc.key() == Some(key)
            {
                let import_path_changed =
                    self.code_style
                        .publish_server_style(session, doc, key, &self.settings);
                active_import_path_changed |=
                    import_path_changed && self.documents.active == Some(doc.id);
            }
        }
        if active_import_path_changed {
            // TypeScript completion items cache the import path when listed.
            self.close_completion();
        }
    }

    fn style_target_current(&self, target: &Target) -> bool {
        !self.code_quality.is_shutting_down()
            && !self.lsp_restart_running
            && target.generation == self.code_style.generation
            && self.canonical_file_operation_root.as_ref()
                == self.code_style.scope.as_ref().map(|scope| &scope.root)
            && self
                .documents
                .get(target.id)
                .is_some_and(|doc| doc.path == target.path)
    }

    fn start_style_formatting_read(
        &mut self,
        root: PathBuf,
        target: Target,
        editorconfig: Option<(EditorConfig, Sources)>,
        prettier: bool,
        cx: &mut Context<Self>,
    ) {
        let path = target.path.clone();
        let path_env = self.lsp_environment.path.clone();
        let trust_directory = self
            .folder_trust
            .as_ref()
            .map(|trust| trust.store().directory().to_owned());
        let prepare = cx.background_executor().spawn(async move {
            let config = editorconfig.unwrap_or_else(|| resolve_with_sources(&path, &root));
            let tool = if prettier
                && trust_directory.is_some_and(|directory| {
                    tempest_project::TrustStore::load(directory).is_trusted(&root)
                })
                && tempest_format::discover(
                    tempest_format::Tool::Prettier,
                    &root,
                    &path,
                    true,
                    Some(&path_env),
                )
                .is_ok()
            {
                Some((root, path_env))
            } else {
                None
            };
            (config, tool)
        });
        let preparing = cx.spawn(async move |this, cx| {
            let (config, tool) = prepare.await;
            let _ = this.update(cx, |this, cx| {
                this.code_style.formatting = None;
                if this.style_target_current(&target) {
                    let entry = this.code_style.entry(&target.path);
                    entry.editorconfig = Some(config);
                    if this.analysis_allows_project(Passive::CodeStyle) {
                        if let Some((root, path_env)) = tool {
                            this.read_prettier_style(target, root, path_env, cx);
                        } else if prettier {
                            this.code_style.entry(&target.path).prettier = Some(None);
                        }
                    }
                }
                this.sync_code_style(cx);
                cx.notify();
            });
        });
        self.code_style.formatting = Some(PendingRead::Preparing(preparing));
    }

    fn read_prettier_style(
        &mut self,
        target: Target,
        root: PathBuf,
        path_env: OsString,
        cx: &mut Context<Self>,
    ) {
        let path = target.path.clone();
        let (read, job) = Read::start(target.clone(), "tempest-prettier-style", move |cancelled| {
            let document = tempest_format::Document {
                project_root: &root,
                path: &path,
                text: "",
                trusted: true,
                path_env: Some(&path_env),
            };
            let style =
                tempest_format::prettier_style(&document, PRETTIER_TIMEOUT, &cancelled).ok()?;
            Some(PrettierInput {
                with_editorconfig: PrettierValues::from_config(&style.with_editorconfig),
                without_editorconfig: PrettierValues::from_config(&style.without_editorconfig),
                file: style.config_file,
            })
        });
        self.code_style.formatting = Some(PendingRead::Reading(read));
        cx.spawn(async move |this, cx| {
            let style = job.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                let cancelled = matches!(this.code_style.formatting.take(), Some(PendingRead::Reading(read))
                    if read.cancelled.load(Ordering::Relaxed));
                if !cancelled && this.style_target_current(&target) {
                    this.code_style.entry(&target.path).prettier = Some(style);
                }
                this.sync_code_style(cx);
                cx.notify();
            });
        }).detach();
    }

    fn start_style_eslint_read(&mut self, target: Target, cx: &mut Context<Self>) {
        // Worker acquisition can update the UI. Track the actual request separately
        // so shutdown can wait for it without needing the UI executor to run.
        let worker = self.eslint_style_worker(target.id, cx);
        let acquisition = cx.spawn(async move |this, cx| {
            let worker = match worker {
                Some(worker) => worker.await,
                None => None,
            };
            let _ = this.update(cx, |this, cx| {
                if !this.style_target_current(&target)
                    || !this.analysis_allows_project(Passive::CodeStyle)
                {
                    this.code_style.eslint = None;
                    this.sync_code_style(cx);
                    cx.notify();
                } else if let Some(worker) = worker {
                    this.read_eslint_style(target, worker, cx);
                } else {
                    this.finish_eslint_style(target, None, cx);
                }
            });
        });
        self.code_style.eslint = Some(PendingRead::Preparing(acquisition));
    }

    fn read_eslint_style(&mut self, target: Target, worker: StyleWorker, cx: &mut Context<Self>) {
        let root = self.canonical_file_operation_root.clone().unwrap();
        let path = target.path.clone();
        let path_env = self.lsp_environment.path.clone();
        let (read, job) = Read::start(target.clone(), "tempest-eslint-style", move |cancelled| {
            worker.read(root, path, path_env, cancelled)
        });
        self.code_style.eslint = Some(PendingRead::Reading(read));
        cx.spawn(async move |this, cx| {
            let style = job.await.ok().flatten();
            let _ = this.update(cx, |this, cx| this.finish_eslint_style(target, style, cx));
        })
        .detach();
    }

    fn finish_eslint_style(
        &mut self,
        target: Target,
        style: Option<EslintInput>,
        cx: &mut Context<Self>,
    ) {
        let cancelled = matches!(self.code_style.eslint.take(), Some(PendingRead::Reading(read))
            if read.cancelled.load(Ordering::Relaxed));
        if !cancelled && self.style_target_current(&target) {
            self.code_style.entry(&target.path).eslint = Some(style);
        }
        self.sync_code_style(cx);
        cx.notify();
    }

    pub(crate) fn code_style_config_changed(&mut self, cx: &mut Context<Self>) {
        self.code_style.invalidate();
        cx.notify();
    }

    pub(crate) fn code_style_settings_changed(&self, settings: &Settings) -> bool {
        let previous = &self.settings;
        previous.tab_size != settings.tab_size
            || previous.insert_spaces != settings.insert_spaces
            || previous.prettier_enabled != settings.prettier_enabled
            || previous.eslint_enabled != settings.eslint_enabled
            || previous.code_style_quotes != settings.code_style_quotes
            || previous.code_style_semicolons != settings.code_style_semicolons
            || previous.code_style_trailing_commas != settings.code_style_trailing_commas
            || previous.code_style_space_inside_braces != settings.code_style_space_inside_braces
            || previous.code_style_space_inside_brackets
                != settings.code_style_space_inside_brackets
            || previous.code_style_type_only_imports != settings.code_style_type_only_imports
            || previous.code_style_import_path != settings.code_style_import_path
    }

    pub(crate) fn code_style_document_saved(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        if self.documents.get(id).is_some_and(|doc| {
            doc.path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(is_style_config)
        }) {
            self.code_style_config_changed(cx);
        }
    }

    pub(crate) fn shutdown_code_style(&mut self) -> Vec<BoxFuture<'static, ()>> {
        let mut exits = Vec::new();
        for pending in [&mut self.code_style.formatting, &mut self.code_style.eslint] {
            if let Some(PendingRead::Preparing(task)) =
                pending.take_if(|read| matches!(read, PendingRead::Preparing(_)))
            {
                drop(task);
            }
            if let Some(PendingRead::Reading(read)) = pending {
                read.cancel();
                exits.push(read.exit.clone().boxed());
            }
        }
        exits
    }

    pub(crate) fn restart_code_style(&mut self) -> Vec<BoxFuture<'static, ()>> {
        let eslint_pending = self.code_style.eslint.is_some();
        let mut exits = self.shutdown_code_style();
        if eslint_pending {
            exits.extend(self.retire_eslint_style_worker());
        }
        exits
    }

    pub fn code_style_settled(&self) -> bool {
        self.code_style.formatting.is_none() && self.code_style.eslint.is_none()
    }

    pub fn code_style_for_page(&self) -> CodeStyle {
        let active = self.code_style_document_for_page();
        if let Some(style) = active.and_then(|doc| doc.code_style.as_deref()) {
            return style.clone();
        }
        self.fallback_code_style_for_page(active)
    }

    pub(crate) fn code_style_document_for_page(&self) -> Option<&Document> {
        self.documents.active().filter(|doc| script(doc))
    }

    pub(crate) fn previous_code_style_for_page(&self) -> Option<&CodeStyle> {
        let doc = self.code_style_document_for_page()?;
        let root = self.canonical_file_operation_root.as_ref()?;
        let scope = self.code_style.scope.as_ref()?;
        if scope.root != *root
            || self.server_trust() != Some(true)
            || !scope.trusted
            || !doc.path.starts_with(root)
            || doc.code_style.is_some()
        {
            return None;
        }
        let (path, style) = self.code_style.last_page_styles.get(&doc.id)?;
        (*path == doc.path).then_some(style.as_ref())
    }

    pub(crate) fn code_style_snapshot_for_page(&self) -> (CodeStyle, bool) {
        if let Some(style) = self.previous_code_style_for_page() {
            return (style.clone(), true);
        }
        if !self.code_style.frozen_for_driver
            && self.server_trust() == Some(true)
            && self.code_style_document_for_page().is_some_and(|doc| {
                doc.file.is_some()
                    && doc.view.is_none()
                    && doc.code_style.is_none()
                    && self
                        .canonical_file_operation_root
                        .as_ref()
                        .is_some_and(|root| doc.path.starts_with(root))
            })
        {
            return (self.fallback_code_style_for_page(None), true);
        }
        (self.code_style_for_page(), false)
    }

    fn fallback_code_style_for_page(&self, active: Option<&Document>) -> CodeStyle {
        let fallback = active
            .and_then(|doc| doc.editorconfig.clone())
            .map(|config| (config, Sources::default()));
        let config = active
            .and_then(|doc| {
                self.code_style
                    .directories
                    .get(doc.path.parent()?)?
                    .get(&doc.path)?
                    .editorconfig
                    .as_ref()
            })
            .or(fallback.as_ref());
        let width = active.map_or(self.settings.tab_size, |doc| {
            doc.indentation(&self.settings).tab_width as u32
        });
        let mut style = code_style::resolve(&Inputs {
            settings: &self.settings,
            editorconfig: config,
            tab_width: width,
            prettier: None,
            eslint: None,
            trusted: self.server_trust() == Some(true),
        });
        if let Some(doc) = active {
            let indentation = doc.indentation(&self.settings);
            if style.indent_size.value != indentation.size as u32 {
                style.indent_size.value = indentation.size as u32;
                style.indent_size.origin = config
                    .and_then(|(_, sources)| sources.indent_size.as_ref())
                    .map(|source| Origin::EditorConfig {
                        file: source.file.clone(),
                        line: source.line,
                    })
                    .unwrap_or(
                        if self.settings.tab_size
                            == crate::state::settings::Settings::default().tab_size
                        {
                            Origin::Default
                        } else {
                            Origin::Settings
                        },
                    );
            }
            style.insert_spaces.value = indentation.insert_spaces;
        }
        style
    }

    pub(crate) fn freeze_code_style_for_driver(&mut self) {
        self.code_style.frozen_for_driver = true;
    }
}

pub(crate) fn is_style_config(name: &str) -> bool {
    matches!(
        name,
        ".editorconfig" | ".prettierrc" | ".eslintrc" | "package.json"
    ) || [
        ".prettierrc.",
        "prettier.config.",
        ".eslintrc.",
        "eslint.config.",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::is_style_config;

    #[test]
    fn style_config_names_are_recognised() {
        for name in [
            ".editorconfig",
            ".prettierrc",
            ".prettierrc.json",
            "prettier.config.mjs",
            "eslint.config.ts",
            ".eslintrc",
            ".eslintrc.yml",
            "package.json",
        ] {
            assert!(is_style_config(name), "{name}");
        }
        for name in [
            ".prettierignore",
            ".eslintignore",
            ".editorconfig.bak",
            "package-lock.json",
            "index.ts",
        ] {
            assert!(!is_style_config(name), "{name}");
        }
    }
}
