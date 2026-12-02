//! Tailwind discovery and watched-file delivery for the secondary web session.
use crate::{
    foundation::Foundation,
    state::tailwind::{self, Inputs},
    tree::{ProjectFilesChanged, ProjectTree, TailwindInputsRescan},
};
use gpui::{AppContext, Context, Entity, Task};
use std::{collections::BTreeMap, path::PathBuf};
use tempest_lsp::{sync::path_to_uri, web::ServerKind};
use tempest_project::{ChangeKind, ProjectChange};

pub(crate) struct LocalTailwindInstallChanged(pub ProjectChange);
impl gpui::EventEmitter<LocalTailwindInstallChanged> for ProjectTree {}

#[derive(Default)]
pub(crate) struct Detection {
    inputs: Option<Inputs>,
    checked: bool,
    pending: BTreeMap<PathBuf, ChangeKind>,
    rescan: bool,
    task: Option<Task<()>>,
    watched: Vec<serde_json::Value>,
    pub(crate) detected: bool,
}

impl Detection {
    pub(crate) fn inputs_updating(&self) -> bool {
        self.task.is_some() || self.rescan || !self.pending.is_empty() || !self.watched.is_empty()
    }

    pub(crate) fn dark_markers(&self) -> impl Iterator<Item = &String> {
        self.inputs.iter().flat_map(Inputs::dark_markers)
    }
}

impl Foundation {
    pub(crate) fn tailwind_document_server(
        &self,
        id: crate::state::documents::DocumentId,
    ) -> Option<(
        &crate::state::lsp::Session,
        &tempest_lsp::lifecycle::Connection,
        &tempest_project::DocumentKey,
        tempest_lsp::lifecycle::ServerId,
    )> {
        self.web_document_server_for(id, ServerKind::Tailwind)
    }

    pub(crate) fn attach_tailwind_watcher(
        &mut self,
        project: &Entity<ProjectTree>,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe(project, |this, project, event: &ProjectFilesChanged, cx| {
            if this.project.as_ref() == Some(&project) {
                this.tailwind_inputs_changed(&event.0, cx);
            }
        })
        .detach();
        cx.subscribe(project, |this, project, _: &TailwindInputsRescan, cx| {
            if this.project.as_ref() == Some(&project) {
                this.invalidate_tailwind_unknown_classes();
                this.web_lsp.tailwind.rescan = true;
                this.sync_tailwind_detection(cx);
            }
        })
        .detach();
        cx.subscribe(
            project,
            |this, project, event: &LocalTailwindInstallChanged, cx| {
                if this.project.as_ref() == Some(&project) {
                    this.tailwind_inputs_changed(std::slice::from_ref(&event.0), cx);
                }
            },
        )
        .detach();
    }

    pub(crate) fn tailwind_inputs_changed(
        &mut self,
        changes: &[ProjectChange],
        cx: &mut Context<Self>,
    ) {
        if self.server_trust() != Some(true) {
            return;
        }
        if changes
            .iter()
            .any(|change| tailwind::relevant(&change.path) || change.kind == ChangeKind::Removed)
        {
            self.invalidate_tailwind_unknown_classes();
        }
        let detection = &mut self.web_lsp.tailwind;
        detection.pending.extend(
            changes
                .iter()
                .filter(|change| {
                    tailwind::relevant(&change.path) || change.kind == ChangeKind::Removed
                })
                .map(|change| (change.path.clone(), change.kind)),
        );
        self.sync_tailwind_detection(cx);
    }

    pub(crate) fn sync_tailwind_detection(&mut self, cx: &mut Context<Self>) {
        if self.lsp_shutdown_started
            || self.quit_started
            || self.pending_project.is_some()
            || self.project_switch_waiting
            || self.web_lsp.seeded_features
        {
            return;
        }
        if self.server_trust() != Some(true) {
            self.web_lsp.tailwind = Detection::default();
            self.retire_web_language_server(ServerKind::Tailwind, cx);
            return;
        }
        if self.power_save() {
            return;
        }
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let detection = &mut self.web_lsp.tailwind;
        if detection.task.is_some() {
            return;
        }
        if detection.checked && !detection.rescan && detection.pending.is_empty() {
            let watched = std::mem::take(&mut detection.watched);
            if detection.detected {
                if !watched.is_empty() {
                    self.notify_tailwind_watched_files(watched);
                }
                self.start_detected_tailwind(cx);
            } else {
                self.retire_web_language_server(ServerKind::Tailwind, cx);
            }
            return;
        }
        let previous = detection.inputs.clone().filter(|_| !detection.rescan);
        detection.rescan = false;
        let changes: Vec<_> = std::mem::take(&mut detection.pending)
            .into_iter()
            .map(|(path, kind)| ProjectChange { path, kind })
            .collect();
        let work = cx.background_spawn(async move {
            let inputs = tempest_lsp::web::local_tailwind_server(&root).map(|_| {
                let mut inputs = previous.unwrap_or_else(|| Inputs::scan(&root));
                inputs.update(&root, &changes);
                inputs
            });
            let watched: Vec<_> = changes
                .into_iter()
                .filter_map(|change| {
                    let uri = path_to_uri(root.join(change.path)).ok()?;
                    let kind = match change.kind {
                        ChangeKind::Changed => 2,
                        ChangeKind::Removed => 3,
                    };
                    Some(serde_json::json!({"uri": uri, "type": kind}))
                })
                .collect();
            (inputs, watched)
        });
        detection.task = Some(cx.spawn(async move |this, cx| {
            let (inputs, watched) = work.await;
            let _ = this.update(cx, |this, cx| {
                let detection = &mut this.web_lsp.tailwind;
                detection.task = None;
                detection.checked = true;
                detection.detected = inputs.as_ref().is_some_and(Inputs::has_configuration);
                detection.inputs = inputs;
                detection.watched.extend(watched);
                this.sync_language_server(cx);
                cx.notify();
            });
        }));
    }

    pub(crate) fn tailwind_unknown_input_saved(
        &mut self,
        id: crate::state::documents::DocumentId,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self
            .documents
            .get(id)
            .and_then(|doc| doc.key())
            .and_then(|key| {
                key.path()
                    .strip_prefix(self.canonical_file_operation_root.as_deref()?)
                    .ok()
            })
            .filter(|path| {
                tailwind::config(path) || path.extension().is_some_and(|ext| ext == "css")
            })
        {
            self.tailwind_inputs_changed(
                &[ProjectChange {
                    path: path.to_owned(),
                    kind: ChangeKind::Changed,
                }],
                cx,
            );
        }
    }
}
