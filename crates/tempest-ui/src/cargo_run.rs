//! Cargo metadata discovery for the Run selector.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use futures::{
    FutureExt,
    channel::oneshot,
    future::{BoxFuture, Either, Shared, select},
};
use gpui::{Context, Entity, Window};
use tempest_project::{ChangeKind, ProjectChange, TrustStore};
use tempest_run::{CargoPackage, CargoTarget, CargoWorkspace, RunConfiguration, discover_cargo};

use crate::{
    foundation::Foundation,
    state::{
        documents::{Document, DocumentId},
        label::single_line,
        menu::Row,
        rust_settings::cargo_features,
        tooltip::Rect,
    },
    tree::{ProjectFilesChanged, ProjectTree},
};

const MANIFEST: &str = "Cargo.toml";

type Discovery = Shared<BoxFuture<'static, Option<DiscoveryResult>>>;
type ImplicitTargets = HashMap<PathBuf, HashSet<PathBuf>>;

#[derive(Clone)]
struct DiscoveryResult {
    workspaces: Arc<[CargoWorkspace]>,
    implicit_targets: Arc<ImplicitTargets>,
    error: Option<String>,
}

struct Probe {
    cancelled: Arc<AtomicBool>,
    cancel_path: oneshot::Sender<()>,
    result: Discovery,
}

impl Probe {
    fn stop(self) -> BoxFuture<'static, ()> {
        self.cancelled.store(true, Ordering::Release);
        let _ = self.cancel_path.send(());
        self.result.map(|_| ()).boxed()
    }
}

#[derive(Default)]
pub(crate) struct CargoRun {
    pub(crate) workspaces: Arc<[CargoWorkspace]>,
    implicit_targets: Arc<ImplicitTargets>,
    manifests: Vec<PathBuf>,
    package_dirs: HashMap<PathBuf, PathBuf>,
    main_rows: RefCell<HashMap<DocumentId, (u64, Option<usize>)>>,
    probe: Option<Probe>,
    dirty: bool,
    requested: bool,
    failed: Option<String>,
    pub(crate) menu_scroll: Option<gpui::UniformListScrollHandle>,
    pub(crate) gutter_menu: Option<(DocumentId, u64, usize)>,
}

impl Foundation {
    pub(crate) fn attach_cargo_run(
        &mut self,
        project: &Entity<ProjectTree>,
        cx: &mut Context<Self>,
    ) {
        if let Some(exit) = self.shutdown_cargo_run() {
            let shutdown = crate::project_switch::track_exit(exit, cx);
            cx.background_executor().spawn(shutdown).detach();
        }
        self.cargo_run = CargoRun::default();
        cx.subscribe(project, |this, project, event: &ProjectFilesChanged, cx| {
            if this.project.as_ref() == Some(&project)
                && event.0.iter().any(|change| {
                    is_manifest(&change.path) || this.cargo_implicit_target_changed(change)
                })
            {
                this.refresh_cargo_run(cx);
            }
        })
        .detach();
    }

    fn cargo_implicit_target_changed(&self, change: &ProjectChange) -> bool {
        let Some(root) = &self.canonical_file_operation_root else {
            return false;
        };
        let path = root.join(&change.path);
        if change.kind == ChangeKind::Removed {
            // The watcher can represent removal of a subtree with one path.
            let known = self
                .cargo_run
                .implicit_targets
                .values()
                .flatten()
                .any(|target| target.starts_with(&path));
            if known || self.cargo_run.probe.is_none() {
                return known;
            }
            // An in-flight probe may already include a target missing from the cache.
        }
        if change.path.extension().is_none_or(|ext| ext != "rs") {
            return false;
        }
        self.cargo_run.workspaces.iter().any(|workspace| {
            let known = self
                .cargo_run
                .implicit_targets
                .get(&workspace.workspace_root)
                .is_some_and(|targets| targets.contains(&path));
            !known
                && workspace
                    .packages
                    .iter()
                    .any(|package| implicit_target_path(&package.manifest_path, &path))
        })
    }

    fn cargo_manifests(&mut self) -> Vec<PathBuf> {
        self.cargo_run.package_dirs.clear();
        self.cargo_run
            .main_rows
            .get_mut()
            .retain(|id, _| self.documents.get(*id).is_some());
        let Some(root) = self.canonical_file_operation_root.as_deref() else {
            return Vec::new();
        };
        let root_manifest = root.join(MANIFEST);
        let mut manifests: Vec<_> = root_manifest
            .is_file()
            .then_some(root_manifest)
            .into_iter()
            .collect();
        for doc in &self.documents.tabs {
            let Some(key) = doc.key() else {
                continue;
            };
            let path = key.path();
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let package_dir = path
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(root))
                .find(|dir| dir.join(MANIFEST).is_file());
            if let Some(dir) = package_dir {
                self.cargo_run
                    .package_dirs
                    .insert(path.to_owned(), dir.to_owned());
                let manifest = dir.join(MANIFEST);
                if !manifests.contains(&manifest) {
                    manifests.push(manifest);
                }
            }
        }
        manifests
    }

    pub(crate) fn sync_cargo_run_documents(&mut self, cx: &mut Context<Self>) {
        let manifests = self.cargo_manifests();
        if self.server_trust() == Some(true) && manifests != self.cargo_run.manifests {
            self.refresh_cargo_run(cx);
        }
    }

    pub(crate) fn cargo_manifest_saved(&mut self, path: &Path, cx: &mut Context<Self>) {
        if is_manifest(path)
            && self
                .canonical_file_operation_root
                .as_deref()
                .is_some_and(|root| path.starts_with(root))
        {
            self.refresh_cargo_run(cx);
        }
    }

    pub(crate) fn refresh_cargo_run(&mut self, cx: &mut Context<Self>) {
        self.cargo_run.dirty = true;
        self.refresh_pending_cargo_run(false, cx);
    }

    pub(crate) fn refresh_pending_cargo_run(&mut self, explicit: bool, cx: &mut Context<Self>) {
        if self.project_switch_waiting || self.quit_started || (!explicit && !self.cargo_run.dirty)
        {
            return;
        }
        let manifests = self.cargo_manifests();
        if self.server_trust() != Some(true) {
            return;
        }
        if explicit
            && (manifests != self.cargo_run.manifests
                || (self.cargo_run.probe.is_none() && self.cargo_run.failed.is_some()))
        {
            self.cargo_run.dirty = true;
        }
        self.cargo_run.requested |= explicit && self.cargo_run.dirty;
        if !self.cargo_run.dirty
            || self.cargo_run.probe.is_some()
            || (self.power_save() && !self.cargo_run.requested)
        {
            return;
        }
        let (Some(root), Some(trust)) = (
            self.canonical_file_operation_root.clone(),
            self.folder_trust.as_ref(),
        ) else {
            return;
        };
        let trust_dir = trust.store().directory().to_owned();
        self.cargo_run.manifests.clone_from(&manifests);
        self.cargo_run.dirty = false;
        self.cargo_run.requested = false;
        if manifests.is_empty() {
            if !self.cargo_run.workspaces.is_empty() {
                self.cargo_run.workspaces = Arc::default();
                self.cargo_run.implicit_targets = Arc::default();
                if !explicit {
                    self.refresh_open_cargo_run_menu(cx);
                }
            }
            if self.cargo_run.failed.take().is_some() {
                self.refresh_open_cargo_gutter_menu(cx);
            }
            return;
        }
        let path = crate::run_environment::path(
            self.run_environment.as_ref(),
            &mut self.runs.path_probe,
            cx,
        );
        let (cancel_path, cancellation) = oneshot::channel();
        let (send, receive) = oneshot::channel();
        let result = receive.map(Result::ok).boxed().shared();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.cargo_run.probe = Some(Probe {
            cancelled: cancelled.clone(),
            cancel_path,
            result: result.clone(),
        });
        let worker_cancelled = cancelled.clone();
        let previous = self.cargo_run.workspaces.clone();
        let previous_targets = self.cargo_run.implicit_targets.clone();
        thread::spawn(move || {
            if let Either::Right((resolution, _)) =
                futures::executor::block_on(select(cancellation, path))
            {
                let trusted = TrustStore::load(trust_dir).is_trusted(&root);
                let mut workspaces: Vec<CargoWorkspace> = Vec::new();
                let mut implicit_targets = ImplicitTargets::new();
                let mut failed_manifests = Vec::new();
                let mut error = None;
                for manifest in manifests {
                    if workspaces
                        .iter()
                        .any(|workspace| contains_manifest(workspace, &manifest))
                    {
                        continue;
                    }
                    match discover_cargo(&root, &manifest, &resolution.path, trusted, &|| {
                        worker_cancelled.load(Ordering::Acquire)
                    }) {
                        Ok(mut workspace)
                            if !workspaces
                                .iter()
                                .any(|known| known.workspace_root == workspace.workspace_root) =>
                        {
                            let targets = implicit_targets
                                .entry(workspace.workspace_root.clone())
                                .or_default();
                            for package in &mut workspace.packages {
                                // Keep the metadata spelling for file events, even
                                // when the document is opened through a symlink.
                                let canonical_manifest = package.manifest_path.canonicalize().ok();
                                for target in &mut package.targets {
                                    if implicit_target_path(
                                        &package.manifest_path,
                                        &target.src_path,
                                    ) {
                                        targets.insert(target.src_path.clone());
                                    }
                                    if let Ok(path) = target.src_path.canonicalize() {
                                        if !targets.contains(&path)
                                            && implicit_target_path(
                                                canonical_manifest
                                                    .as_deref()
                                                    .unwrap_or(&package.manifest_path),
                                                &path,
                                            )
                                        {
                                            targets.insert(path.clone());
                                        }
                                        target.src_path = path;
                                    }
                                }
                                if let Some(path) = canonical_manifest {
                                    package.manifest_path = path;
                                }
                            }
                            workspaces.push(workspace);
                        }
                        Ok(_) => {}
                        Err(reason) => {
                            error.get_or_insert(reason);
                            failed_manifests.push(manifest);
                        }
                    }
                }
                for workspace in previous.iter() {
                    if failed_manifests
                        .iter()
                        .any(|manifest| contains_manifest(workspace, manifest))
                        && !workspaces
                            .iter()
                            .any(|known| known.workspace_root == workspace.workspace_root)
                    {
                        if let Some(targets) = previous_targets.get(&workspace.workspace_root) {
                            implicit_targets
                                .insert(workspace.workspace_root.clone(), targets.clone());
                        }
                        workspaces.push(workspace.clone());
                    }
                }
                let _ = send.send(DiscoveryResult {
                    workspaces: Arc::from(workspaces),
                    implicit_targets: Arc::new(implicit_targets),
                    error,
                });
            }
        });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            let _ = this.update(cx, |this, cx| {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                this.cargo_run.probe = None;
                if !this.cargo_run.dirty
                    && let Some(result) = result
                {
                    let workspaces_changed = this.cargo_run.workspaces != result.workspaces;
                    let error_changed = this.cargo_run.failed != result.error;
                    this.cargo_run.workspaces = result.workspaces;
                    this.cargo_run.implicit_targets = result.implicit_targets;
                    this.cargo_run.failed = result.error;
                    if workspaces_changed {
                        this.refresh_open_cargo_run_menu(cx);
                    }
                    if workspaces_changed || error_changed {
                        this.refresh_open_cargo_gutter_menu(cx);
                    }
                }
                this.refresh_pending_cargo_run(false, cx);
            });
        })
        .detach();
    }

    pub(crate) fn shutdown_cargo_run(&mut self) -> Option<BoxFuture<'static, ()>> {
        self.cargo_run.probe.take().map(Probe::stop)
    }

    #[cfg(test)]
    pub(crate) fn cargo_metadata_pending(&self) -> bool {
        self.cargo_run.probe.is_some()
    }

    fn cargo_run_choices(&self) -> impl Iterator<Item = RunConfiguration> + '_ {
        let root = self.canonical_file_operation_root.as_deref();
        let features = cargo_features(&self.settings);
        self.cargo_run
            .workspaces
            .iter()
            .filter(move |_| self.server_trust() == Some(true))
            .flat_map(move |workspace| {
                let directory = root
                    .and_then(|root| workspace.workspace_root.strip_prefix(root).ok())
                    .filter(|path| !path.as_os_str().is_empty());
                workspace
                    .configurations(&features)
                    .into_iter()
                    .map(move |mut entry| {
                        if let Some(path) = directory {
                            entry.name = format!("{} · {}", entry.name, path.display());
                        }
                        entry.name = single_line(&entry.name);
                        entry
                    })
            })
            .filter(|entry| {
                !self
                    .run_configs
                    .saved
                    .iter()
                    .chain(&self.run_configs.temporary)
                    .any(|existing| existing.target == entry.target)
            })
    }

    pub(crate) fn append_cargo_run_rows(&self, rows: &mut Vec<Row>) {
        let first = rows.len();
        rows.extend(
            self.cargo_run_choices()
                .enumerate()
                .map(|(index, entry)| Row::configuration(entry.name, first + index, false, None)),
        );
    }

    pub(crate) fn cargo_run_choice(
        &self,
        index_after_saved_and_temporary: usize,
    ) -> Option<RunConfiguration> {
        let index = index_after_saved_and_temporary.checked_sub(self.angular_run_choice_count())?;
        self.cargo_run_choices().nth(index)
    }

    fn cargo_target(&self, path: &Path) -> Option<(&CargoWorkspace, &CargoPackage, &CargoTarget)> {
        for workspace in self.cargo_run.workspaces.iter() {
            for package in &workspace.packages {
                if let Some(target) = package
                    .targets
                    .iter()
                    .filter(|target| target.run_flag().is_some())
                    .find(|target| target.src_path == path)
                {
                    return Some((workspace, package, target));
                }
            }
        }
        None
    }

    fn cargo_main_name<'a>(&'a self, path: &'a Path) -> Option<&'a str> {
        if let Some((_, _, target)) = self.cargo_target(path) {
            return Some(&target.name);
        }
        let package_dir = self.cargo_run.package_dirs.get(path)?;
        let name = conventional_main_name(path.strip_prefix(package_dir).ok()?)?;
        let has_metadata = self.cargo_run.workspaces.iter().any(|workspace| {
            workspace.workspace_root == *package_dir
                || workspace
                    .packages
                    .iter()
                    .any(|package| package.manifest_path.parent() == Some(package_dir.as_path()))
        });
        (!has_metadata).then_some(name)
    }

    pub(crate) fn cargo_main_row(&self, doc: &Document) -> Option<usize> {
        self.cargo_main(doc).map(|(row, _)| row)
    }

    pub(crate) fn cargo_gutter_scene_ready(&self) -> bool {
        self.cargo_run.probe.is_none()
            && self.documents.active().is_some_and(|doc| {
                self.cargo_main_row(doc).is_some()
                    && doc
                        .key()
                        .and_then(|key| self.cargo_target(key.path()))
                        .is_some()
            })
    }

    fn cargo_main<'a>(&'a self, doc: &'a Document) -> Option<(usize, &'a str)> {
        if doc.is_diff()
            || doc.merge().is_some()
            || !tempest_syntax::rust_symbols::supports(&doc.path)
        {
            return None;
        }
        let name = self.cargo_main_name(doc.key()?.path())?;
        let mut rows = self.cargo_run.main_rows.borrow_mut();
        if let Some(&(version, row)) = rows.get(&doc.id)
            && version == doc.version
        {
            return row.map(|row| (row, name));
        }
        let row = tempest_syntax::rust_symbols::main_row_in_snapshot(
            doc.syntax.tree(doc.version)?,
            doc.buffer.as_ref()?,
        );
        rows.insert(doc.id, (doc.version, row));
        row.map(|row| (row, name))
    }

    pub(crate) fn open_cargo_gutter_menu(
        &mut self,
        row: usize,
        anchor: Rect,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.show_cargo_gutter_menu(row, anchor, cx) {
            return false;
        }
        self.refresh_pending_cargo_run(true, cx);
        true
    }

    pub(crate) fn show_cargo_gutter_menu(
        &mut self,
        row: usize,
        anchor: Rect,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let Some((main_row, name)) = self.cargo_main(doc) else {
            return false;
        };
        if main_row != row {
            return false;
        }
        let name = single_line(name);
        let mut choice = Row::choice(format!("Run '{name}'"), 0);
        let disabled = if self.server_trust() != Some(true) {
            Some(crate::npm_scripts::TRUST_NOTICE)
        } else if doc
            .key()
            .and_then(|key| self.cargo_target(key.path()))
            .is_none()
        {
            choice.disabled_reason_detail = self.cargo_run.failed.as_deref().map(single_line);
            Some("Cargo target metadata is unavailable")
        } else {
            None
        };
        let target = (doc.id, doc.version, row);
        choice.enabled = disabled.is_none();
        choice.disabled_reason = disabled;
        self.diagnostic_hover.hide();
        self.open_choice_menu(vec![choice], anchor, cx);
        self.cargo_run.gutter_menu = Some(target);
        true
    }

    pub(crate) fn pick_cargo_gutter_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.cargo_run.gutter_menu;
        let entry = self.documents.active().and_then(|doc| {
            let (id, version, row) = target?;
            if doc.id != id || doc.version != version || self.cargo_main_row(doc) != Some(row) {
                return None;
            }
            let (workspace, package, target) = self.cargo_target(doc.key()?.path())?;
            workspace.run_configuration(package, target, &cargo_features(&self.settings))
        });
        self.clear_menu(cx);
        if let Some(entry) = entry
            && self.can_start_run()
        {
            self.run_configs.record_temporary(&entry.name, entry.target);
            self.run_selected(window, cx);
        }
    }
}

fn contains_manifest(workspace: &CargoWorkspace, manifest: &Path) -> bool {
    workspace.workspace_root.join(MANIFEST) == manifest
        || workspace
            .packages
            .iter()
            .any(|package| package.manifest_path == manifest)
}

fn is_manifest(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == MANIFEST)
}

fn implicit_target_path(manifest: &Path, path: &Path) -> bool {
    manifest
        .parent()
        .and_then(|dir| path.strip_prefix(dir).ok())
        .and_then(conventional_main_name)
        .is_some()
}

fn conventional_main_name(relative: &Path) -> Option<&str> {
    if relative.extension()? != "rs" {
        return None;
    }
    let parent = relative.parent()?;
    let stem = relative.file_stem()?.to_str()?;
    if (parent == Path::new("src") && stem == "main")
        || parent == Path::new("src/bin")
        || parent == Path::new("examples")
    {
        return Some(stem);
    }
    if stem == "main"
        && parent
            .parent()
            .is_some_and(|dir| dir == Path::new("src/bin") || dir == Path::new("examples"))
    {
        return parent.file_name()?.to_str();
    }
    None
}
