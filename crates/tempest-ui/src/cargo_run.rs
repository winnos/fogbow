//! Cargo metadata discovery for the Run selector.

use std::{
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
use gpui::{Context, Entity};
use tempest_project::TrustStore;
use tempest_run::{CargoWorkspace, RunConfiguration, discover_cargo};

use crate::{
    foundation::Foundation,
    state::{label::single_line, menu::Row, rust_settings::cargo_features},
    tree::{ProjectFilesChanged, ProjectTree},
};

const MANIFEST: &str = "Cargo.toml";

type Discovery = Shared<BoxFuture<'static, Option<Arc<[CargoWorkspace]>>>>;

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
    manifests: Vec<PathBuf>,
    probe: Option<Probe>,
    dirty: bool,
    requested: bool,
    pub(crate) menu_scroll: Option<gpui::UniformListScrollHandle>,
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
                && event.0.iter().any(|change| is_manifest(&change.path))
            {
                this.refresh_cargo_run(cx);
            }
        })
        .detach();
    }

    fn cargo_manifests(&self) -> Vec<PathBuf> {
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
            let manifest = path
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(root))
                .map(|dir| dir.join(MANIFEST))
                .find(|manifest| manifest.is_file());
            if let Some(manifest) = manifest
                && !manifests.contains(&manifest)
            {
                manifests.push(manifest);
            }
        }
        manifests
    }

    pub(crate) fn sync_cargo_run_documents(&mut self, cx: &mut Context<Self>) {
        if self.server_trust() == Some(true) && self.cargo_manifests() != self.cargo_run.manifests {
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
        if self.server_trust() != Some(true) || self.project_switch_waiting || self.quit_started {
            return;
        }
        if explicit && self.cargo_manifests() != self.cargo_run.manifests {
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
        let manifests = self.cargo_manifests();
        self.cargo_run.manifests.clone_from(&manifests);
        self.cargo_run.dirty = false;
        self.cargo_run.requested = false;
        if manifests.is_empty() {
            if !self.cargo_run.workspaces.is_empty() {
                self.cargo_run.workspaces = Arc::default();
                if !explicit {
                    self.refresh_open_cargo_run_menu(cx);
                }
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
        thread::spawn(move || {
            if let Either::Right((resolution, _)) =
                futures::executor::block_on(select(cancellation, path))
            {
                let trusted = TrustStore::load(trust_dir).is_trusted(&root);
                let mut workspaces: Vec<CargoWorkspace> = Vec::new();
                for manifest in manifests {
                    if workspaces.iter().any(|workspace| {
                        workspace.workspace_root.join(MANIFEST) == manifest
                            || workspace
                                .packages
                                .iter()
                                .any(|pkg| pkg.manifest_path == manifest)
                    }) {
                        continue;
                    }
                    if let Ok(workspace) =
                        discover_cargo(&root, &manifest, &resolution.path, trusted, &|| {
                            worker_cancelled.load(Ordering::Acquire)
                        })
                        && !workspaces
                            .iter()
                            .any(|known| known.workspace_root == workspace.workspace_root)
                    {
                        workspaces.push(workspace);
                    }
                }
                let _ = send.send(Arc::from(workspaces));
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
                    && let Some(workspaces) = result
                    && this.cargo_run.workspaces != workspaces
                {
                    this.cargo_run.workspaces = workspaces;
                    this.refresh_open_cargo_run_menu(cx);
                }
                this.refresh_pending_cargo_run(false, cx);
            });
        })
        .detach();
    }

    pub(crate) fn shutdown_cargo_run(&mut self) -> Option<BoxFuture<'static, ()>> {
        self.cargo_run.probe.take().map(Probe::stop)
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
}

fn is_manifest(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == MANIFEST)
}
